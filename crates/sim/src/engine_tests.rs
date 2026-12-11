use alloy_primitives::{I256, U256};
use std::sync::Arc;

use lpbot_data::gas::BlockFees;
use lpbot_data::lake::TimedEvent;
use lpbot_data::synth::{generate, SynthConfig};
use lpbot_data::zone_map::DAY;
use lpbot_risk::LossLimit;
use lpbot_strategy::FixedRule;
use lpbot_venues::uniswap_v3::events::PoolEvent;
use lpbot_venues::uniswap_v3::liquidity_amounts::get_liquidity_for_amount1;
use lpbot_venues::uniswap_v3::pool::{fees_earned, Pool, PoolSnapshot, Replay, SwapEvent};
use lpbot_venues::uniswap_v3::tick_math::get_sqrt_ratio_at_tick;

use crate::agent::{AgentAction, AgentDecision, AgentPlan};
use crate::engine::{
    after_protocol, diluted_fee_growth, run, share_of, thinnest_liquidity, to_f64, Dollar, Fill,
    FollowSpan, GasModel, MoveDirection, Output, Place, Policy, RandomEntry, Regime, RoutePool,
    Settings, Shape, SimError, Token, UsdReference,
};

const T0: u64 = 1_800_000_000;
const HOUR: u64 = 3_600;
/// Liquidity of the test pool between ticks -10,000 and 10,000.
const DEEP: u128 = 1_000_000_000_000_000_000_000_000;

/// One thing that happens to the test pool.
#[derive(Debug, Clone, Copy)]
enum Step {
    /// A swap that leaves the price exactly on this tick's price.
    To(i32),
    /// A flash loan that pays these fees in token0 and token1.
    Flash(u128, u128),
    /// The protocol's fee share is switched on, as denominators.
    FeeProtocol(u8, u8),
}

/// A pool at tick 0 with `base` liquidity spread evenly between ticks
/// -10,000 and 10,000 plus the `extra` positions, and the events of each
/// block's steps, blocks one hour and 300 block numbers apart.
fn history_of(
    base: u128,
    extra: &[(i32, i32, u128)],
    blocks: &[&[Step]],
) -> (PoolSnapshot, Vec<TimedEvent>) {
    let mut pool = Pool::new(500, 10);
    pool.initialize(get_sqrt_ratio_at_tick(0).unwrap()).unwrap();
    pool.mint(-10_000, 10_000, base).unwrap();
    for (lower, upper, liquidity) in extra {
        pool.mint(*lower, *upper, *liquidity).unwrap();
    }
    let snapshot = pool.snapshot();

    let huge = I256::try_from(10u128.pow(32)).unwrap();
    let mut events = Vec::new();
    for (i, steps) in blocks.iter().enumerate() {
        let hours = i as u64 + 1;
        for (log_index, step) in steps.iter().enumerate() {
            let event = match *step {
                Step::To(target) => {
                    let limit = get_sqrt_ratio_at_tick(target).unwrap();
                    let zero_for_one = limit < pool.sqrt_price_x96();
                    let amounts = pool.swap(zero_for_one, huge, limit, &mut ()).unwrap();
                    PoolEvent::Swap(SwapEvent {
                        amount0: amounts.amount0,
                        amount1: amounts.amount1,
                        sqrt_price_x96: pool.sqrt_price_x96(),
                        liquidity: pool.liquidity(),
                        tick: pool.tick(),
                    })
                }
                Step::Flash(paid0, paid1) => {
                    let (paid0, paid1) = (U256::from(paid0), U256::from(paid1));
                    pool.flash(paid0, paid1).unwrap();
                    PoolEvent::Flash { paid0, paid1 }
                }
                Step::FeeProtocol(fee_protocol0, fee_protocol1) => {
                    pool.set_fee_protocol(fee_protocol0, fee_protocol1);
                    PoolEvent::SetFeeProtocol {
                        fee_protocol0,
                        fee_protocol1,
                    }
                }
            };
            events.push(TimedEvent {
                block: 1_000 + 300 * hours,
                time: T0 + HOUR * hours,
                log_index: log_index as u32,
                event,
            });
        }
    }
    (snapshot, events)
}

/// The deep pool, and the events of moving its price to each target tick
/// in turn, one swap per block.
fn history(targets: &[i32]) -> (PoolSnapshot, Vec<TimedEvent>) {
    let steps: Vec<[Step; 1]> = targets.iter().map(|t| [Step::To(*t)]).collect();
    let blocks: Vec<&[Step]> = steps.iter().map(|s| s.as_slice()).collect();
    history_of(DEEP, &[], &blocks)
}

fn settings(rule: FixedRule) -> Settings {
    Settings {
        value: Token::One,
        shape: Shape::OneSided,
        dollar: Dollar::Other,
        usd_reference: None,
        decimals0: 18,
        decimals1: 18,
        width: 20,
        max_gap: 20,
        min_gap: 0,
        capital: U256::from(10u128.pow(18)),
        capital_share: 1.0,
        max_share_of_in_range_liquidity: None,
        loss_limit: LossLimit::new(50.0).unwrap(),
        policy: Policy::Fixed(rule),
        decide_every: HOUR,
        check_every: HOUR,
        latency_blocks: 1,
        fill: Fill::BlockStart,
        lookbacks: vec![7 * DAY, 30 * DAY],
        signal_step: 600,
        vol_window: DAY,
        move_margin: 1.5,
        min_passes_per_day: 0.0,
        max_vol_to_width: None,
        max_daily_vol_ticks: None,
        min_gas_multiple: None,
        max_gas_gwei: None,
        max_seconds_beyond: None,
        exit_vol_to_width: None,
        recenter_after: None,
        max_hold: None,
        max_loss_pct: None,
        max_drawdown_pct: None,
        max_exit_gas_pct: None,
        max_exit_gas_gwei: None,
        max_exit_gas_wait: None,
        exit_on_return_ticks: None,
        after_round_trips: None,
        cooldown: None,
        reposition: true,
        place: Place::Zone,
        after_move_ticks: None,
        move_window: 4 * HOUR,
        move_direction: MoveDirection::Any,
        regime: Regime::off(),
        random_entry: None,
        width_vol_multiple: None,
        follow: None,
        follow_join_within: HOUR,
        agent: None,
        agent_forward: false,
        gas: GasModel::free(),
        routes: Vec::new(),
        block_fees: None,
        series_every: HOUR,
        score_horizon: None,
        trade_from: T0,
        trade_to: T0 + 1_000 * HOUR,
    }
}

/// Down through the first range, a little further, then back up above it.
const THERE_AND_BACK: [i32; 8] = [5, 6, -50, -52, 30, 31, 32, 33];

fn there_and_back(rule: FixedRule) -> Output {
    let (snapshot, events) = history(&THERE_AND_BACK);
    run(snapshot, &events, &settings(rule)).unwrap()
}

fn assert_conserved(out: &Output) {
    let from_campaigns: f64 = out.campaigns.iter().map(|c| c.result).sum();
    let total = out.summary.end_capital - out.summary.start_capital;
    assert!(
        (from_campaigns - total).abs() < 1e-12,
        "campaigns {from_campaigns} vs run {total}"
    );
}

#[test]
fn a_campaign_can_close_once_back_in_the_value_token() {
    // Down through the range (-20, 0) and back up above it: one round trip.
    let (snapshot, events) = history(&THERE_AND_BACK);
    let once = Settings {
        after_round_trips: Some(1),
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot.clone(), &events, &once).unwrap();
    let first = &out.campaigns[0];
    assert_eq!((first.tick_lower, first.tick_upper), (-20, 0));
    assert_eq!(first.exit_reason, "round_trip_exit");
    assert_eq!(first.passes, 2);
    // Back above the range at hour 5 (tick 30); out in the next block.
    assert_eq!(first.closed_time, T0 + 6 * HOUR);
    assert!(
        first.result > 0.0,
        "the value token back, with two passes of fees"
    );
    assert_conserved(&out);

    // Two round trips asked: the one there is not enough.
    let twice = Settings {
        after_round_trips: Some(2),
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot.clone(), &events, &twice).unwrap();
    assert_ne!(out.campaigns[0].exit_reason, "round_trip_exit");

    let zero = Settings {
        after_round_trips: Some(0),
        ..settings(FixedRule::Wait)
    };
    assert!(run(snapshot, &events, &zero).is_err());
}

#[test]
fn a_cooldown_keeps_the_run_out_after_a_campaign_ends() {
    // Out after the first round trip at hour 6; without a cooldown the next
    // campaign starts at the next look, with one it waits a day.
    let (snapshot, events) = history(&[5, 6, -50, -52, 30, 31, 32, 33, 34, 35]);
    let quick = Settings {
        after_round_trips: Some(1),
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot.clone(), &events, &quick).unwrap();
    assert_eq!(out.campaigns[0].closed_time, T0 + 6 * HOUR);
    assert!(out.campaigns.len() >= 2, "entered again");
    assert!(out.campaigns[1].opened_time <= T0 + 8 * HOUR);

    let patient = Settings {
        cooldown: Some(DAY),
        ..quick
    };
    let out = run(snapshot, &events, &patient).unwrap();
    assert_eq!(out.campaigns.len(), 1, "the history ends within the day");
    assert_conserved(&out);
}

#[test]
fn a_resting_range_can_be_left_where_it_was_placed() {
    // Price runs up away from the first range (-20, 0) and stays there.
    let (snapshot, events) = history(&[5, 6, 60, 61, 62, 63, 64, 65]);
    let moving = run(snapshot.clone(), &events, &settings(FixedRule::Wait)).unwrap();
    assert_eq!(moving.campaigns[0].exit_reason, "repositioned");
    assert!(moving.campaigns.len() >= 2);

    let still = Settings {
        reposition: false,
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &still).unwrap();
    assert_eq!(out.campaigns.len(), 1);
    assert_eq!(
        (out.campaigns[0].tick_lower, out.campaigns[0].tick_upper),
        (-20, 0)
    );
    assert_eq!(out.campaigns[0].exit_reason, "window_end");
    assert_conserved(&out);
}

fn decision(look: u64, action: AgentAction, next_look: u64) -> AgentDecision {
    AgentDecision {
        look,
        at: None,
        action,
        next_look,
        note: String::new(),
    }
}

fn agent(decisions: Vec<AgentDecision>) -> Settings {
    Settings {
        agent: Some(AgentPlan { decisions }),
        ..settings(FixedRule::Wait)
    }
}

#[test]
fn an_agent_run_stops_at_the_first_look_without_a_decision() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let out = run(snapshot, &events, &agent(vec![])).unwrap();
    let pending = out.pending.expect("the first look asks");
    assert_eq!(pending.look, T0, "trading starts at T0");
    assert_eq!(pending.looks_before, 0);
    assert!(pending.position.is_none());
    assert_eq!(pending.scales.len(), 7);
    assert!(out.campaigns.is_empty());
    assert_eq!(out.summary.events, 1, "stopped at the first block");
}

#[test]
fn an_agent_enters_where_it_says_and_exits_when_it_says() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    // A range 0.1% to 1% above the volatile token's price: the value
    // token's side, so one-sided. Looked at again two hours later, at the
    // block of hour 3, where it exits.
    let enter = AgentAction::Enter {
        lower_pct: 0.1,
        upper_pct: 1.0,
    };
    let first = agent(vec![decision(T0, enter, 2 * HOUR)]);
    let out = run(snapshot.clone(), &events, &first).unwrap();
    let pending = out.pending.expect("the second look asks");
    assert_eq!(pending.look, T0 + 3 * HOUR);
    assert_eq!(pending.looks_before, 1);
    let position = pending.position.expect("a position is open");
    assert!(position.lower_pct < position.upper_pct);
    assert_eq!(out.campaigns.len(), 1);
    assert_eq!(out.campaigns[0].exit_reason, "agent_pending");
    assert_eq!(
        (out.campaigns[0].tick_lower, out.campaigns[0].tick_upper),
        (-100, 0)
    );
    assert_eq!(out.decisions[0].leg, "agent");
    assert_eq!(out.decisions[0].action, "enter");

    let both = agent(vec![
        decision(T0, enter, 2 * HOUR),
        decision(T0 + 3 * HOUR, AgentAction::Exit, 30 * DAY),
    ]);
    let out = run(snapshot.clone(), &events, &both).unwrap();
    assert!(
        out.pending.is_none(),
        "the history ends before the next look"
    );
    assert_eq!(out.campaigns.len(), 1);
    assert_eq!(out.campaigns[0].exit_reason, "agent_exit");
    assert_eq!(out.campaigns[0].closed_time, T0 + 4 * HOUR);
    assert_conserved(&out);

    // A decision for a look that is not the one asked is not used.
    let stale = agent(vec![decision(T0 + 1, enter, HOUR)]);
    let out = run(snapshot, &events, &stale).unwrap();
    assert_eq!(out.pending.map(|p| p.look), Some(T0));
    assert_eq!(out.unused_decisions, 1);
}

fn forward(decisions: Vec<AgentDecision>) -> Settings {
    Settings {
        agent_forward: true,
        ..agent(decisions)
    }
}

#[test]
fn a_forward_run_shows_a_due_look_at_the_newest_block() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    // Due at T0, still undecided: shown at the last block, hour 8.
    let out = run(snapshot.clone(), &events, &forward(vec![])).unwrap();
    let pending = out.pending.expect("the first look asks");
    assert_eq!(pending.look, T0, "the look keeps the time it was due");
    assert_eq!((pending.time, pending.block), (T0 + 8 * HOUR, 3_400));
    assert_eq!(pending.looks_before, 0);
    assert_eq!(out.summary.events, 8, "every block is replayed");
    assert_eq!(out.next_look, None);

    // The second look, due two hours after the first was acted on, is
    // shown at the newest block too.
    let enter = AgentAction::Enter {
        lower_pct: 0.1,
        upper_pct: 1.0,
    };
    let first = AgentDecision {
        at: Some(T0 + 3 * HOUR),
        ..decision(T0, enter, 2 * HOUR)
    };
    let out = run(snapshot, &events, &forward(vec![first])).unwrap();
    let pending = out.pending.expect("the second look asks");
    assert_eq!(pending.look, T0 + 5 * HOUR);
    assert_eq!(pending.time, T0 + 8 * HOUR);
    assert_eq!(pending.looks_before, 1);
    assert!(pending.position.is_some());
    assert_eq!(out.campaigns[0].exit_reason, "agent_pending");
}

#[test]
fn a_decision_is_acted_on_where_its_look_was_shown() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let enter = AgentAction::Enter {
        lower_pct: 0.1,
        upper_pct: 1.0,
    };
    let opened = |at: Option<u64>, settings: fn(Vec<AgentDecision>) -> Settings| {
        let d = AgentDecision {
            at,
            ..decision(T0, enter, 30 * DAY)
        };
        let out = run(snapshot.clone(), &events, &settings(vec![d])).unwrap();
        assert!(out.pending.is_none(), "the next look is past the history");
        assert_eq!(out.next_look.map(|t| t > T0 + 8 * HOUR), Some(true));
        assert_eq!(out.campaigns.len(), 1);
        out.campaigns[0].opened_time
    };
    // Due at T0, acted on at the first block, carried out a block later.
    assert_eq!(opened(None, agent), T0 + 2 * HOUR);
    // Shown at hour 3: nothing happens before it, in either mode.
    assert_eq!(opened(Some(T0 + 3 * HOUR), agent), T0 + 4 * HOUR);
    assert_eq!(opened(Some(T0 + 3 * HOUR), forward), T0 + 4 * HOUR);
    // An `at` before the look's time changes nothing.
    assert_eq!(opened(Some(T0 - HOUR), agent), T0 + 2 * HOUR);

    // Shown at the newest block, the history has no block left to carry
    // it out: the next look is due a day after that block.
    let d = AgentDecision {
        at: Some(T0 + 8 * HOUR),
        ..decision(T0, enter, DAY)
    };
    let out = run(snapshot, &events, &forward(vec![d])).unwrap();
    assert!(out.pending.is_none() && out.campaigns.is_empty());
    assert_eq!(out.next_look, Some(T0 + 8 * HOUR + DAY));
    assert_eq!(out.unused_decisions, 0);
}

#[test]
fn an_agent_moves_a_position_by_entering_another_range() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let first = AgentAction::Enter {
        lower_pct: 0.1,
        upper_pct: 1.0,
    };
    let second = AgentAction::Enter {
        lower_pct: 2.0,
        upper_pct: 3.0,
    };
    let out = run(
        snapshot,
        &events,
        &agent(vec![
            decision(T0, first, 2 * HOUR),
            decision(T0 + 3 * HOUR, second, 30 * DAY),
        ]),
    )
    .unwrap();
    assert_eq!(out.campaigns.len(), 2);
    assert_eq!(out.campaigns[0].exit_reason, "agent_move");
    assert_ne!(
        (out.campaigns[1].tick_lower, out.campaigns[1].tick_upper),
        (out.campaigns[0].tick_lower, out.campaigns[0].tick_upper)
    );
    assert_conserved(&out);
}

#[test]
fn time_in_range_is_counted_block_by_block() {
    // Into the range (-20, 0) for three hours, then back just above it,
    // where the position rests until the window ends.
    let (snapshot, events) = history(&[5, 6, -5, -6, -7, 3, 4, 5]);
    let out = run(snapshot, &events, &settings(FixedRule::Wait)).unwrap();
    assert_eq!(out.campaigns.len(), 1);
    let c = &out.campaigns[0];
    assert_eq!((c.tick_lower, c.tick_upper), (-20, 0));
    assert_eq!(c.opened_time, T0 + 2 * HOUR);
    assert_eq!(c.exit_reason, "window_end");
    assert_eq!(c.seconds_in_range, 3 * HOUR);
    let s = &out.summary;
    assert_eq!(s.seconds_in_range, 3 * HOUR);
    assert_eq!(s.seconds_out_of_range, 3 * HOUR, "open six hours in all");
    assert_eq!(s.seconds_flat, 2 * HOUR, "before the entry");
}

#[test]
fn a_range_next_to_the_price_goes_in_whether_or_not_price_crossed_it() {
    // Price sits between ticks 5 and 6 for three days: the range below it,
    // (-20, 0), is never crossed.
    let targets: Vec<i32> = (0..72).map(|i| 5 + i % 2).collect();
    let (snapshot, events) = history(&targets);
    let once = |place| Settings {
        max_hold: Some(2 * HOUR),
        cooldown: Some(2 * DAY),
        place,
        ..settings(FixedRule::Wait)
    };
    // The zone choice goes in at the start, before there is history to
    // rank on, and then stays out: nothing below the price was crossed.
    let zone = run(snapshot.clone(), &events, &once(Place::Zone)).unwrap();
    assert_eq!(zone.campaigns.len(), 1);
    // Next to the price, it goes in again once the cooldown is over.
    let nearest = run(snapshot, &events, &once(Place::Nearest)).unwrap();
    assert_eq!(nearest.campaigns.len(), 2);
    assert_eq!(
        (
            nearest.campaigns[1].tick_lower,
            nearest.campaigns[1].tick_upper
        ),
        (-20, 0)
    );
    assert_conserved(&nearest);
}

#[test]
fn a_range_placed_at_a_distance_waits_for_price_to_come_to_it() {
    // Price sits between ticks 5 and 6, falls through tick -60 for two
    // hours and comes back.
    let (snapshot, events) = history(&[5, 6, 5, 6, -65, -66, 5, 6, 5, 6]);
    let ahead = |min_gap| Settings {
        min_gap,
        place: Place::Nearest,
        ..settings(FixedRule::Wait)
    };
    let range = |out: &Output| (out.campaigns[0].tick_lower, out.campaigns[0].tick_upper);

    // Without a distance, the range right under the price.
    let near = run(snapshot.clone(), &events, &ahead(0)).unwrap();
    assert_eq!(range(&near), (-20, 0));
    // At least 40 ticks away: the nearest range that far below it, placed
    // at the same look and left there while price stays where it was.
    let far = run(snapshot.clone(), &events, &ahead(40)).unwrap();
    assert_eq!(range(&far), (-60, -40));
    assert_eq!(far.campaigns.len(), 1);
    let c = &far.campaigns[0];
    assert_eq!(c.opened_time, near.campaigns[0].opened_time);
    // Price went down through it and back up: two passes of fees, and the
    // value token back.
    assert_eq!((c.passes, c.exit_reason.as_str()), (2, "window_end"));
    assert!(c.result > 0.0, "{}", c.result);
    assert_conserved(&far);

    // A distance price never covers: the range rests untouched, and the
    // run pays only for placing it.
    let never = run(snapshot.clone(), &events, &ahead(200)).unwrap();
    assert_eq!(range(&never), (-220, -200));
    assert_eq!(never.campaigns[0].passes, 0);
    assert_eq!(never.campaigns[0].seconds_in_range, 0);

    // The zone choice keeps its reach, counted from the distance: every
    // range it may pick is at least that far from the price.
    let zone = run(
        snapshot.clone(),
        &events,
        &Settings {
            min_gap: 40,
            max_gap: 60,
            ..settings(FixedRule::Wait)
        },
    )
    .unwrap();
    let (lower, upper) = range(&zone);
    assert!(upper <= -40 && lower >= -120, "({lower}, {upper})");
}

#[test]
fn a_distance_from_the_price_counts_on_the_entry_side_in_either_token_order() {
    // The mirror image: value in token0, the range above the price, the
    // path turned upside down.
    let (snapshot, events) = history(&[-5, -6, -5, -6, 65, 66, -5, -6, -5, -6]);
    let out = run(
        snapshot,
        &events,
        &Settings {
            value: Token::Zero,
            min_gap: 40,
            place: Place::Nearest,
            ..settings(FixedRule::Wait)
        },
    )
    .unwrap();
    let c = &out.campaigns[0];
    assert_eq!((c.tick_lower, c.tick_upper), (40, 60));
    assert_eq!(c.passes, 2);
    assert!(c.result > 0.0, "{}", c.result);
    assert_conserved(&out);
}

#[test]
fn zone_lookbacks_may_be_shorter_than_a_day() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let out = run(
        snapshot.clone(),
        &events,
        &Settings {
            lookbacks: vec![HOUR, 6 * HOUR],
            ..settings(FixedRule::Wait)
        },
    )
    .unwrap();
    let mut lookbacks: Vec<f64> = out.zones.iter().map(|z| z.lookback_days).collect();
    lookbacks.dedup();
    assert!(lookbacks.contains(&(1.0 / 24.0)), "{lookbacks:?}");
    assert!(lookbacks.contains(&0.25), "{lookbacks:?}");
    // A range and lookback is recorded at most once an hour.
    let mut seen = std::collections::HashSet::new();
    for z in &out.zones {
        let key = (
            z.tick_lower,
            z.tick_upper,
            z.lookback_days.to_bits(),
            z.time / HOUR,
        );
        assert!(seen.insert(key), "{z:?} twice in one hour");
    }
    for bad in [
        Settings {
            lookbacks: vec![HOUR, 0],
            ..settings(FixedRule::Wait)
        },
        Settings {
            signal_step: 0,
            ..settings(FixedRule::Wait)
        },
        Settings {
            vol_window: 0,
            ..settings(FixedRule::Wait)
        },
    ] {
        assert!(run(snapshot.clone(), &events, &bad).is_err());
    }
}

#[test]
fn a_round_trip_returns_the_value_token_plus_twice_the_fee() {
    let out = there_and_back(FixedRule::Wait);
    let first = &out.campaigns[0];
    assert_eq!((first.tick_lower, first.tick_upper), (-20, 0));
    assert_eq!(first.exit_reason, "round_trip_complete");
    assert_eq!((first.passes, first.flips), (2, 0));
    // All the capital went in, and it came back with about 0.1% on top:
    // two passes at the 0.05% fee tier.
    assert!(first.amount_in > 0.999_999 && first.amount_in <= 1.0);
    let gain = first.result / first.amount_in;
    assert!((0.000_95..0.001_05).contains(&gain), "{gain}");
    assert!((first.fees / first.amount_in - gain).abs() < 0.000_01);
    // One hour beyond the range until price came back, counted from the
    // first block that saw it there.
    assert_eq!(first.seconds_beyond, 2 * HOUR);
    assert!(out.summary.result_pct > 0.09 && out.summary.result_pct < 0.11);
    assert_conserved(&out);
}

#[test]
fn nothing_is_filled_on_the_block_it_was_decided_on() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let out = run(snapshot.clone(), &events, &settings(FixedRule::Wait)).unwrap();
    // Decided at the end of the first event's block, filled in the next
    // block that has an event.
    assert_eq!(out.campaigns[0].opened_block, events[1].block);
    assert!(out.campaigns[0].opened_block > events[0].block);

    // With two hours of latency the same decision fills two events later,
    // on the price then.
    let slow = Settings {
        latency_blocks: 600,
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &slow).unwrap();
    assert_eq!(out.campaigns[0].opened_block, events[2].block);
}

#[test]
fn the_three_fixed_rules_rank_as_expected_when_price_comes_back() {
    let wait = there_and_back(FixedRule::Wait);
    let flip = there_and_back(FixedRule::Flip);
    let close = there_and_back(FixedRule::Close);

    // Close sold the value token through the range around tick -10 and
    // bought it back at -50: about 0.4% lost, the pass's fee and the swap
    // fee cancelling out.
    let closed = &close.campaigns[0];
    assert_eq!(closed.exit_reason, "patience_close");
    assert_eq!(closed.passes, 1);
    let loss = closed.result / closed.amount_in;
    assert!((-0.004_5..-0.003_5).contains(&loss), "{loss}");

    // Flip bought it back through the range around -30 instead: about
    // 0.2% lost on price, 0.1% earned in fees on the two passes.
    let flipped = &flip.campaigns[0];
    assert_eq!(flipped.exit_reason, "round_trip_complete");
    assert_eq!((flipped.passes, flipped.flips), (2, 1));
    let loss = flipped.result / flipped.amount_in;
    assert!((-0.001_5..-0.000_5).contains(&loss), "{loss}");

    assert!(wait.summary.result_pct > flip.summary.result_pct);
    assert!(flip.summary.result_pct > close.summary.result_pct);
    for out in [&wait, &flip, &close] {
        assert_conserved(out);
    }
}

#[test]
fn every_patience_decision_is_recorded() {
    let wait = there_and_back(FixedRule::Wait);
    // Stranded at hours 3 and 4; back in range at hour 5.
    assert_eq!(wait.decisions.len(), 2);
    assert!(wait
        .decisions
        .iter()
        .all(|d| d.action == "wait" && d.leg == "entry"));
    assert_eq!(wait.decisions[0].tick, -50);
    assert_eq!(wait.decisions[0].seconds_stranded, 0);
    assert_eq!(wait.decisions[1].seconds_stranded, HOUR);

    let flip = there_and_back(FixedRule::Flip);
    assert_eq!(flip.decisions[0].action, "flip");
    assert_eq!(
        (
            flip.decisions[0].target_lower,
            flip.decisions[0].target_upper
        ),
        (Some(-40), Some(-20))
    );
    let close = there_and_back(FixedRule::Close);
    assert_eq!(close.decisions[0].action, "close");
    assert_eq!(close.decisions[0].campaign, 1);
}

#[test]
fn the_series_follows_the_position_through_its_states() {
    let out = there_and_back(FixedRule::Wait);
    let states: Vec<&str> = out.series.iter().map(|r| r.state.as_str()).collect();
    assert_eq!(
        states,
        vec!["flat", "resting", "beyond", "beyond", "resting", "flat", "resting", "resting"]
    );
    let beyond = &out.series[2];
    assert_eq!((beyond.tick_lower, beyond.tick_upper), (Some(-20), Some(0)));
    // Marked at the pool price the stranded position is under water.
    assert!(beyond.equity < beyond.hold);
    assert!(beyond.fees > 0.0);
    // Token decimals are equal here, so the price is 1.0001^-tick.
    assert!((beyond.price - 1.0001f64.powi(50)).abs() < 1e-6);
    // The range as prices: ticks -20 and 0, low price first.
    assert_eq!(beyond.price_lower, Some(1.0));
    assert!((beyond.price_upper.unwrap() - 1.0001f64.powi(20)).abs() < 1e-12);
    assert_eq!(out.series[0].price_lower, None);
    assert!(out.series.windows(2).all(|w| w[0].time < w[1].time));
    assert!(out.summary.max_drawdown_pct > 0.3 && out.summary.max_drawdown_pct < 0.5);
}

#[test]
fn the_loss_limit_closes_everything_and_stops_the_run() {
    let (snapshot, events) = history(&[5, 6, -50, -52, -53, -54, 30, 31]);
    let tight = Settings {
        loss_limit: LossLimit::new(0.2).unwrap(),
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &tight).unwrap();
    assert!(out.summary.halted_by_loss_limit);
    assert_eq!(out.campaigns.len(), 1);
    assert_eq!(out.campaigns[0].exit_reason, "loss_limit");
    // Closed in the block after the breach, and nothing opened afterwards.
    assert_eq!(out.campaigns[0].closed_block, events[3].block);
    assert!(out.summary.result_pct < -0.2 && out.summary.result_pct > -0.5);
    assert_eq!(out.series.last().unwrap().state, "flat");
    assert_conserved(&out);
}

#[test]
fn gas_is_charged_per_action_in_the_value_token() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let free = run(snapshot.clone(), &events, &settings(FixedRule::Wait)).unwrap();
    let priced = Settings {
        gas: GasModel {
            open_units: 500_000,
            close_units: 300_000,
            swap_units: 200_000,
            gas_price_gwei: 10.0,
            // The value token is worth one ETH here.
            value_raw_per_eth: 1e18,
            tip_gwei: None,
            weth: None,
        },
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &priced).unwrap();
    // First campaign: open, close and the swap of the fee in the other token.
    let gas = out.campaigns[0].gas;
    assert!((gas - 0.010).abs() < 1e-9, "{gas}");
    // The gas set aside at entry is not deployed, so the fees are a touch lower too.
    assert!((free.campaigns[0].result - out.campaigns[0].result - gas).abs() < 1e-5);
    assert!(out.summary.gas >= gas);
    assert_conserved(&out);
}

/// Each block's gas price over `events`: a base fee rising by a gwei a
/// block from 10 gwei, and a median tip of 1 gwei.
fn rising_fees(events: &[TimedEvent]) -> Arc<BlockFees> {
    let first = events.first().unwrap().block;
    let n = events.last().unwrap().block - first + 1;
    Arc::new(
        BlockFees::new(
            first,
            (0..n).map(|i| (10 + i) * 1_000_000_000).collect(),
            vec![1_000_000_000; n as usize],
        )
        .unwrap(),
    )
}

fn gas_units() -> GasModel {
    GasModel {
        open_units: 500_000,
        close_units: 300_000,
        swap_units: 200_000,
        // Not used once the blocks' prices are given.
        gas_price_gwei: 1_000.0,
        value_raw_per_eth: 1e18,
        tip_gwei: None,
        weth: None,
    }
}

#[test]
fn each_action_pays_the_gas_price_of_its_block() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let fees = rising_fees(&events);
    let at = |block: u64, tip: Option<u64>| {
        let (base, median) = fees.at(block).unwrap();
        (base + tip.unwrap_or(median)) as f64 / 1e18
    };
    let out = run(
        snapshot.clone(),
        &events,
        &Settings {
            gas: gas_units(),
            block_fees: Some(fees.clone()),
            ..settings(FixedRule::Wait)
        },
    )
    .unwrap();
    // Opened in one block; closed, and the fee in the other token swapped,
    // in another.
    let c = &out.campaigns[0];
    assert!(c.closed_block > c.opened_block);
    let expected = 500_000.0 * at(c.opened_block, None) + 500_000.0 * at(c.closed_block, None);
    assert!((c.gas - expected).abs() < 1e-12, "{} vs {expected}", c.gas);
    assert!(out.summary.gas_gwei > 11.0, "{}", out.summary.gas_gwei);
    assert_conserved(&out);

    // A priority fee of its own replaces the block's median.
    let tipped = run(
        snapshot,
        &events,
        &Settings {
            gas: GasModel {
                tip_gwei: Some(0.0),
                ..gas_units()
            },
            block_fees: Some(fees.clone()),
            ..settings(FixedRule::Wait)
        },
    )
    .unwrap();
    let c = &tipped.campaigns[0];
    let expected =
        500_000.0 * at(c.opened_block, Some(0)) + 500_000.0 * at(c.closed_block, Some(0));
    assert!((c.gas - expected).abs() < 1e-12, "{} vs {expected}", c.gas);
}

#[test]
fn a_run_needs_the_gas_prices_of_every_block_it_trades() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let all = rising_fees(&events);
    let late = Arc::new(all.range(all.first() + 1, all.end()));
    let refused = run(
        snapshot,
        &events,
        &Settings {
            gas: gas_units(),
            block_fees: Some(late),
            ..settings(FixedRule::Wait)
        },
    );
    match refused {
        Err(SimError::Settings(message)) => {
            assert!(message.contains("lpbot gas-history"), "{message}")
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn gas_in_a_pool_with_weth_is_priced_at_the_pool_price() {
    // The same path where one token0, the WETH here, is worth half a
    // token1: the gas in the value token costs half as much.
    let half = -6_931;
    let path: Vec<i32> = THERE_AND_BACK.iter().map(|t| t + half).collect();
    let (snapshot, events) = history(&path);
    let model = GasModel {
        gas_price_gwei: 10.0,
        weth: Some(Token::Zero),
        ..gas_units()
    };
    let out = run(
        snapshot,
        &events,
        &Settings {
            gas: model,
            ..settings(FixedRule::Wait)
        },
    )
    .unwrap();
    let gas = out.campaigns[0].gas;
    assert!((gas - 0.005).abs() < 0.000_05, "{gas}");
    assert_conserved(&out);
}

#[test]
fn the_value_token_can_be_token0() {
    // The mirror image: value in token0, ranges above the price, the price
    // path turned upside down.
    let (snapshot, events) = history(&[-5, -6, 50, 52, -30, -31, -32, -33]);
    let mirrored = Settings {
        value: Token::Zero,
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &mirrored).unwrap();
    let first = &out.campaigns[0];
    assert_eq!((first.tick_lower, first.tick_upper), (0, 20));
    assert_eq!(
        (first.passes, first.exit_reason.as_str()),
        (2, "round_trip_complete")
    );
    let gain = first.result / first.amount_in;
    assert!((0.000_95..0.001_05).contains(&gain), "{gain}");
    assert_conserved(&out);
}

#[test]
fn events_before_the_trading_window_only_build_history() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let late = Settings {
        trade_from: T0 + 5 * HOUR,
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot.clone(), &events, &late).unwrap();
    assert!(out.campaigns.iter().all(|c| c.opened_time > T0 + 5 * HOUR));
    assert_eq!(out.series[0].time, T0 + 5 * HOUR);
    assert_eq!(out.summary.events, 8);

    // And nothing happens after the window closes.
    let early = Settings {
        trade_to: T0 + 3 * HOUR,
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &early).unwrap();
    assert_eq!(out.summary.events, 2);
    assert_eq!(out.campaigns.len(), 1);
    assert_eq!(out.campaigns[0].exit_reason, "window_end");
}

#[test]
fn bad_settings_are_refused_with_the_reason() {
    let (snapshot, events) = history(&[5]);
    let odd = Settings {
        width: 15,
        ..settings(FixedRule::Wait)
    };
    let error = run(snapshot.clone(), &events, &odd)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("15 ticks") && error.contains("tick spacing of 10"),
        "{error}"
    );
    let broke = Settings {
        capital: U256::ZERO,
        ..settings(FixedRule::Wait)
    };
    assert!(run(snapshot, &events, &broke).is_err());
}

#[test]
fn a_simulated_month_runs_under_every_rule_and_adds_up() {
    let config = SynthConfig {
        days: 6,
        swaps_per_day: 240,
        ..Default::default()
    };
    let pool = lpbot_data::backfill::PoolRef {
        address: alloy_primitives::Address::repeat_byte(1),
        token0: alloy_primitives::Address::repeat_byte(2),
        token1: alloy_primitives::Address::repeat_byte(3),
    };
    let history = generate(&config, pool).unwrap();
    let base = Settings {
        decimals0: 6,
        capital: U256::from(5u128 * 10u128.pow(18)),
        // The first two days only build the zone history.
        trade_from: config.start.start() + 2 * 86_400,
        trade_to: config.start.start() + 6 * 86_400,
        lookbacks: vec![DAY, 2 * DAY],
        ..settings(FixedRule::Wait)
    };
    for rule in [FixedRule::Wait, FixedRule::Flip, FixedRule::Close] {
        let s = Settings {
            policy: Policy::Fixed(rule),
            ..base.clone()
        };
        let out = run(history.snapshot.state.clone(), &history.events, &s).unwrap();
        let again = run(history.snapshot.state.clone(), &history.events, &s).unwrap();
        assert_eq!(out, again, "{rule:?} is not deterministic");
        assert!(
            !out.campaigns.is_empty() && out.series.len() > 90,
            "{rule:?}"
        );
        assert!(out.summary.passes > 0, "{rule:?}");
        assert!(!out.zones.is_empty());
        // Around 2,000 dollars per ETH, as the simulated pool is set up.
        assert!(out
            .series
            .iter()
            .all(|r| r.price > 1_800.0 && r.price < 2_200.0));
        // A made-up price says nothing about the rules; the run only has
        // to stay within reason and add up.
        assert!(
            out.summary.result_pct > -50.0 && out.summary.result_pct < 50.0,
            "{rule:?}: {}",
            out.summary.result_pct
        );
        assert_conserved(&out);
    }
}

// --- the adaptive decision ----------------------------------------------

use lpbot_strategy::adaptive::{AdaptiveParams, Conditioning};

/// Hours of history in which price swings between two ticks, followed by
/// the usual entry and a drop below the first range.
fn swinging_then_stranded(low: i32, high: i32, tail: &[i32]) -> (PoolSnapshot, Vec<TimedEvent>) {
    let mut targets: Vec<i32> = (0..48)
        .map(|i| if i % 2 == 0 { high } else { low })
        .collect();
    targets.extend_from_slice(tail);
    history(&targets)
}

fn adaptive(params: AdaptiveParams) -> Settings {
    Settings {
        policy: Policy::Adaptive(params),
        // The swings are history only; trading starts after them.
        trade_from: T0 + 48 * HOUR + 1,
        lookbacks: vec![DAY, 2 * DAY],
        ..settings(FixedRule::Wait)
    }
}

fn params() -> AdaptiveParams {
    AdaptiveParams {
        horizon: 4 * HOUR,
        switch_margin: 0.000_5,
        reinvest_credit: 0.0,
        lookback_days: 2,
        ..AdaptiveParams::default()
    }
}

#[test]
fn with_a_history_of_coming_back_the_adaptive_decision_waits() {
    // Price has swung between -60 and 10 every hour for two days. After
    // the entry at [-20, 0) it drops to -50: a move back up of 50 ticks
    // has happened within four hours from every low in the history.
    let (snapshot, events) = swinging_then_stranded(-60, 10, &[5, 6, -50, -52, 30, 31, 32]);
    let out = run(snapshot, &events, &adaptive(params())).unwrap();
    let stranded: Vec<_> = out.decisions.iter().filter(|d| d.tick <= -50).collect();
    assert!(!stranded.is_empty());
    for decision in &stranded {
        assert_eq!(decision.action, "wait", "{decision:?}");
        let (wait, close) = (
            decision.expected_wait.unwrap(),
            decision.expected_close.unwrap(),
        );
        assert!(wait > close, "{decision:?}");
        assert!(decision.expected_flip.is_some());
    }
    // And price did come back: the campaign made its round trip.
    let first = &out.campaigns[0];
    assert_eq!((first.passes, first.flips), (2, 0));
    assert!(first.result > 0.0);
    assert_conserved(&out);
}

#[test]
fn where_price_has_never_been_nothing_is_expected_to_beat_waiting() {
    // Price has only ever swung between 0 and 12. A drop to -300 leaves
    // the range 300 ticks away, in a region with no history at all: no
    // return of that size, no pass through a range down there, no zone
    // to redeploy into. Every option comes down to the swap at about
    // this price, so nothing clears the margin and the bot stays put.
    let (snapshot, events) = swinging_then_stranded(0, 12, &[25, 26, -300, -302, -304, -306]);
    let out = run(snapshot, &events, &adaptive(params())).unwrap();
    let first = out.decisions.iter().find(|d| d.tick <= -300).unwrap();
    assert_eq!(first.action, "wait", "{first:?}");
    let (wait, close) = (first.expected_wait.unwrap(), first.expected_close.unwrap());
    assert!((wait - close).abs() / close < 0.000_2, "{first:?}");
    assert!((first.expected_flip.unwrap() - close).abs() / close < 0.000_2);
    assert_conserved(&out);
}

/// Two days of swings between -60 and -20, a jump up to 45 where the bot
/// enters, and a drop back to `stranded_at` in the swinging region.
fn stranded_in_a_busy_region(stranded_at: i32) -> (PoolSnapshot, Vec<TimedEvent>) {
    swinging_then_stranded(
        -60,
        -20,
        &[45, 46, stranded_at, stranded_at - 2, -20, -18, -16],
    )
}

#[test]
fn with_a_busy_range_next_to_the_price_the_adaptive_decision_flips() {
    // Stranded at the bottom of the swings: the range above the price
    // has been passed from every low in the history, while a return of
    // 100 ticks to the entry range happened once.
    let lean = AdaptiveParams {
        switch_margin: 0.000_2,
        ..params()
    };
    let (snapshot, events) = stranded_in_a_busy_region(-60);
    let out = run(snapshot.clone(), &events, &adaptive(lean)).unwrap();
    let first = out.decisions.iter().find(|d| d.tick <= -60).unwrap();
    assert_eq!(first.action, "flip", "{first:?}");
    assert_eq!(
        (first.target_lower, first.target_upper),
        (Some(-50), Some(-30))
    );
    let (wait, flip, close) = (
        first.expected_wait.unwrap(),
        first.expected_flip.unwrap(),
        first.expected_close.unwrap(),
    );
    assert!(flip > wait && wait > close, "{first:?}");

    // The flip was made, and price passed through it on the way to -20.
    let campaign = &out.campaigns[0];
    assert_eq!((campaign.flips, campaign.passes), (1, 2));
    assert_eq!(campaign.exit_reason, "round_trip_complete");
    // It did better than closing at -60 did.
    let closing = Settings {
        policy: Policy::Fixed(FixedRule::Close),
        ..adaptive(lean)
    };
    let closed = run(snapshot, &events, &closing).unwrap();
    assert_eq!(closed.campaigns[0].exit_reason, "patience_close");
    assert!(campaign.result > closed.campaigns[0].result);
    assert_conserved(&out);
}

#[test]
fn the_margin_and_the_reinvest_credit_tip_the_decision() {
    // Stranded inside the swings, with a range right below the price
    // that every swing passes through for freed capital to go into.
    let (snapshot, events) = stranded_in_a_busy_region(-30);
    // A margin no option can clear: the bot stays put whatever the odds.
    let patient = AdaptiveParams {
        switch_margin: 0.5,
        ..params()
    };
    let out = run(snapshot.clone(), &events, &adaptive(patient)).unwrap();
    assert!(out.decisions.iter().all(|d| d.action == "wait"));

    // Credit for what freed capital could earn there raises what closing
    // is expected to leave, and nothing else.
    let plain = run(snapshot.clone(), &events, &adaptive(patient)).unwrap();
    let credited = AdaptiveParams {
        reinvest_credit: 1.0,
        ..patient
    };
    let with_credit = run(snapshot, &events, &adaptive(credited)).unwrap();
    let (a, b) = (&with_credit.decisions[0], &plain.decisions[0]);
    assert!(
        a.expected_close.unwrap() > b.expected_close.unwrap(),
        "{a:?} {b:?}"
    );
    assert_eq!(a.expected_wait, b.expected_wait);
    assert_eq!(a.expected_flip, b.expected_flip);
}

#[test]
fn without_enough_history_the_adaptive_decision_waits_and_expects_nothing() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let fresh = Settings {
        policy: Policy::Adaptive(params()),
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &fresh).unwrap();
    assert_eq!(out.decisions[0].action, "wait");
    assert_eq!(out.decisions[0].expected_wait, None);
    assert_eq!(out.decisions[0].expected_close, None);
}

// --- conditioned odds and scored decisions --------------------------------

#[test]
fn the_odds_waiting_is_counted_with_are_recorded_and_a_fallback_changes_nothing() {
    let (snapshot, events) = swinging_then_stranded(-60, 10, &[5, 6, -50, -52, 30, 31, 32]);
    let plain = run(snapshot.clone(), &events, &adaptive(params())).unwrap();
    let first = plain.decisions.iter().find(|d| d.tick <= -50).unwrap();
    assert_eq!(first.odds_basis.as_deref(), Some("unconditional"));
    assert!(first.odds_samples.unwrap() > 0);
    assert!((0.0..=1.0).contains(&first.wait_odds.unwrap()));

    // Conditioning asked for, but no state has that many matches: the
    // plain count, and every figure and choice as without it.
    let unmatched = AdaptiveParams {
        conditioning: Conditioning::DistanceAndTime,
        min_samples: 1_000_000,
        ..params()
    };
    let fallback = run(snapshot.clone(), &events, &adaptive(unmatched)).unwrap();
    assert_eq!(fallback.campaigns, plain.campaigns);
    assert_eq!(fallback.series, plain.series);
    assert_eq!(fallback.decisions.len(), plain.decisions.len());
    for (a, b) in fallback.decisions.iter().zip(&plain.decisions) {
        assert_eq!(
            (
                a.action.as_str(),
                a.expected_wait,
                a.expected_flip,
                a.expected_close
            ),
            (
                b.action.as_str(),
                b.expected_wait,
                b.expected_flip,
                b.expected_close
            )
        );
        assert_eq!((a.wait_odds, a.odds_samples), (b.wait_odds, b.odds_samples));
        if b.odds_basis.is_some() {
            assert_eq!(a.odds_basis.as_deref(), Some("fallback"));
        }
    }

    // Counted on the state, with enough matches: fewer starting points.
    let conditioned = AdaptiveParams {
        conditioning: Conditioning::Distance,
        min_samples: 1,
        ..params()
    };
    let out = run(snapshot, &events, &adaptive(conditioned)).unwrap();
    let first_given = out.decisions.iter().find(|d| d.tick <= -50).unwrap();
    assert_eq!(first_given.odds_basis.as_deref(), Some("distance"));
    assert!(first_given.odds_samples.unwrap() < first.odds_samples.unwrap());
    assert_conserved(&out);
}

/// Price drops through the entry range to -50 and then stays there: each
/// following block is a flash loan with no fee, so no price moves and no
/// fees accrue.
fn dropped_and_still() -> (PoolSnapshot, Vec<TimedEvent>) {
    let mut blocks: Vec<&[Step]> = vec![&[Step::To(5)], &[Step::To(6)], &[Step::To(-50)]];
    let still = [Step::Flash(0, 0)];
    for _ in 0..6 {
        blocks.push(&still);
    }
    history_of(DEEP, &[], &blocks)
}

fn scored(rule: FixedRule, horizon: u64) -> Settings {
    Settings {
        score_horizon: Some(horizon),
        ..settings(rule)
    }
}

/// The equity in the series at a block's end, in whole value tokens.
fn equity_at(out: &Output, time: u64) -> f64 {
    out.series.iter().find(|r| r.time == time).unwrap().equity
}

#[test]
fn with_price_standing_still_waiting_scores_nothing_and_closing_the_swap_fee() {
    let (snapshot, events) = dropped_and_still();
    let out = run(snapshot, &events, &scored(FixedRule::Wait, 3 * HOUR)).unwrap();
    let first = &out.decisions[0];
    assert_eq!((first.action.as_str(), first.tick), ("wait", -50));
    assert_eq!(first.score_horizon, Some(3 * HOUR));
    // Nothing moved for three hours: waiting changed nothing.
    assert_eq!(first.result_wait, Some(0.0));
    // A flip moves the same tokens without a swap and gas is free: all but
    // the rounding of the new position.
    assert!(first.result_flip.unwrap().abs() < 1e-15, "{first:?}");
    // Equity marks the other token after the pool's fee, so closing at an
    // unmoved price costs only the swap's price impact. Selling x of token0
    // (after the fee) through liquidity L from the square root price s
    // returns x s^2 / (1 + x s / L): the mark less a share r / (1 + r) of
    // it, r = x s / L. What it held is x s^2 in whole tokens.
    let held = equity_at(&out, first.time);
    let price = 1.0001f64.powi(-50);
    let r = held / price * 1e18 * price.sqrt() / DEEP as f64;
    let impact = -held * r / (1.0 + r);
    let close = first.result_close.unwrap();
    assert!(close < 0.0);
    // Within 1%: the fees earned on the pass, part of what it held, are in
    // the value token and are not swapped.
    assert!(
        (close - impact).abs() < 0.01 * impact.abs(),
        "{close} against {impact}"
    );
    // The last decisions' horizons reach past the history: unscored.
    let last = out.decisions.last().unwrap();
    assert_eq!(last.score_horizon, Some(3 * HOUR));
    assert_eq!((last.result_wait, last.result_close), (None, None));
}

/// An option is carried out at the decision and the run's own rule
/// decides after it. Over an hour no later decision acts, so each option
/// scores exactly what the fixed rule that always takes it did; over two,
/// the decision an hour later can differ, and only the option taken (the
/// run itself) and closing (which ends the campaign) still must. An option
/// is filled as the run's own actions are, before or after a block's events.
#[test]
fn each_option_not_taken_scores_what_the_rule_that_takes_it_did() {
    for fill in [Fill::BlockStart, Fill::BlockEnd] {
        each_option_scores_what_its_rule_did(fill);
    }
}

fn each_option_scores_what_its_rule_did(fill: Fill) {
    // Down through the range, stranded at hours 3 and 4, back up at 5.
    let (snapshot, events) = history(&THERE_AND_BACK);
    let near = |a: f64, b: f64| (a - b).abs() < 1e-12;
    for horizon in [HOUR, 2 * HOUR] {
        let runs: Vec<Output> = [FixedRule::Wait, FixedRule::Flip, FixedRule::Close]
            .into_iter()
            .map(|rule| {
                let scored = Settings {
                    fill,
                    ..scored(rule, horizon)
                };
                run(snapshot.clone(), &events, &scored).unwrap()
            })
            .collect();
        let decided = runs[0].decisions[0].time;
        // What each rule did over the horizon from the first decision, from
        // its own series.
        let did: Vec<f64> = runs
            .iter()
            .map(|out| equity_at(out, decided + horizon) - equity_at(out, decided))
            .collect();
        for (taken, out) in runs.iter().enumerate() {
            let first = &out.decisions[0];
            assert_eq!(first.time, decided);
            let scored: Vec<f64> = [first.result_wait, first.result_flip, first.result_close]
                .into_iter()
                .map(Option::unwrap)
                .collect();
            assert!(
                near(scored[taken], did[taken]),
                "{horizon}: {first:?} {did:?}"
            );
            assert!(near(scored[2], did[2]), "{horizon}: {first:?} {did:?}");
            if horizon == HOUR {
                for (scored, did) in scored.iter().zip(&did) {
                    assert!(near(*scored, *did), "{first:?} {did:?}");
                }
            }
        }
        if horizon == 2 * HOUR {
            // Price came back by then: waiting did best, closing worst.
            assert!(did[0] > did[1] && did[1] > did[2], "{did:?}");
            // Always closing took the worst option at its decision.
            let close = &runs[2].decisions[0];
            let scores = crate::engine::decision_scores(&runs[2].decisions);
            assert_eq!((scores.scored, scores.best_taken), (1, 0));
            let best = close.result_wait.unwrap().max(close.result_flip.unwrap());
            assert!(near(scores.given_up, best - did[2]));
        }
    }
}

#[test]
fn scoring_leaves_the_run_itself_unchanged() {
    for (snapshot, events, settings) in [
        {
            let (snapshot, events) = history(&THERE_AND_BACK);
            (snapshot, events, settings(FixedRule::Flip))
        },
        {
            let (snapshot, events) = swinging_then_stranded(-60, 10, &[5, 6, -50, -52, 30, 31, 32]);
            (snapshot, events, adaptive(params()))
        },
    ] {
        for fill in [Fill::BlockStart, Fill::BlockEnd] {
            let settings = Settings {
                fill,
                ..settings.clone()
            };
            let plain = run(snapshot.clone(), &events, &settings).unwrap();
            let with = Settings {
                score_horizon: Some(3 * HOUR),
                ..settings.clone()
            };
            let mut scored = run(snapshot.clone(), &events, &with).unwrap();
            assert!(scored.decisions.iter().any(|d| d.result_wait.is_some()));
            for row in &mut scored.decisions {
                row.score_horizon = None;
                row.result_wait = None;
                row.result_flip = None;
                row.result_close = None;
            }
            assert_eq!(scored, plain, "{fill:?}");
        }
    }
}

#[test]
fn decision_scores_count_the_best_option_and_what_was_given_up() {
    use crate::engine::{decision_scores, DecisionRow};
    let row = |action: &str, wait, flip, close| DecisionRow {
        action: action.into(),
        result_wait: wait,
        result_flip: flip,
        result_close: close,
        ..DecisionRow::default()
    };
    let rows = [
        // Waited, and waiting was best.
        row("wait", Some(0.3), Some(0.1), Some(-0.1)),
        // Closed when waiting would have made 0.2 more.
        row("close", Some(0.1), None, Some(-0.1)),
        // Flipped, tied with waiting for the best.
        row("flip", Some(0.2), Some(0.2), Some(0.0)),
        // Not scored: the history ended first, or a move.
        row("wait", None, None, None),
        row("recenter", Some(0.1), None, Some(0.0)),
    ];
    let scores = decision_scores(&rows);
    assert_eq!((scores.scored, scores.best_taken), (3, 2));
    assert!((scores.given_up - 0.2).abs() < 1e-12);
}

// --- fees, the share cap and gas ------------------------------------------

/// Gas at 10 gwei with the value token worth one ETH: 0.005 to open,
/// 0.003 to close and 0.002 to swap.
fn priced() -> GasModel {
    GasModel {
        open_units: 500_000,
        close_units: 300_000,
        swap_units: 200_000,
        gas_price_gwei: 10.0,
        value_raw_per_eth: 1e18,
        tip_gwei: None,
        weth: None,
    }
}

/// Everything the pool's LPs earned over `events`, in each token, with
/// `liquidity` active throughout.
fn lp_fees_paid(snapshot: &PoolSnapshot, events: &[TimedEvent], liquidity: u128) -> (U256, U256) {
    let mut pool = Pool::from_snapshot(snapshot.clone());
    for event in events {
        pool.apply_event(&event.event, Replay::Strict, &mut ())
            .unwrap();
    }
    let (growth0, growth1) = pool.fee_growth_global();
    (
        fees_earned(growth0, U256::ZERO, liquidity),
        fees_earned(growth1, U256::ZERO, liquidity),
    )
}

#[test]
fn a_position_larger_than_the_pool_never_earns_more_than_the_pool_paid() {
    // The pool holds a thousandth of the liquidity the capital buys in the
    // range: the passive model's assumption is badly broken, and the fee
    // share must still stay below the whole fee.
    let thin = 10u128.pow(18);
    let blocks: Vec<[Step; 1]> = THERE_AND_BACK.iter().map(|t| [Step::To(*t)]).collect();
    let blocks: Vec<&[Step]> = blocks.iter().map(|b| b.as_slice()).collect();
    let (snapshot, events) = history_of(thin, &[], &blocks);
    let out = run(snapshot.clone(), &events, &settings(FixedRule::Wait)).unwrap();
    let first = &out.campaigns[0];
    assert_eq!(first.passes, 2);
    assert!(first.amount_in > 0.999_999, "{first:?}");

    let (fees0, fees1) = lp_fees_paid(&snapshot, &events, thin);
    // Both tokens are worth about the same here: the price stays within
    // 60 ticks of 1.
    let paid = (to_f64(fees0) + to_f64(fees1)) / 1e18;
    assert!(first.fees > 0.0);
    assert!(first.fees < paid * 1.01, "earned {} of {paid}", first.fees);
    // Taking each step's fee times the position's liquidity over the
    // pool's would have paid it about 0.1%, two passes at 0.05%: hundreds
    // of times what the pool's LPs were paid.
    assert!(first.fees < 0.000_01, "{}", first.fees);
    assert_conserved(&out);
}

#[test]
fn the_fee_share_counts_the_position_in() {
    let fee = U256::from(1_000_000u64);
    let share = |pool: u128, position: u128| {
        fees_earned(
            diluted_fee_growth(fee, pool, position),
            U256::ZERO,
            position,
        )
    };
    // Equal liquidity: half the fee. A third, rounded down.
    assert_eq!(share(1_000, 1_000), U256::from(500_000u64));
    assert_eq!(share(2, 1), U256::from(333_333u64));
    // A small position: its pro-rata share.
    assert_eq!(share(999_000, 1_000), U256::from(1_000u64));
    // A huge one: nearly all of it, never more.
    assert!(share(1, 10u128.pow(30)) < fee);
    // Where the pool had nothing, nothing was earned.
    assert_eq!(share(0, 1_000), U256::ZERO);
    assert_eq!(diluted_fee_growth(U256::ZERO, 5, 5), U256::ZERO);
}

#[test]
fn the_thinnest_liquidity_of_a_range_is_read_from_the_tick_map() {
    let mut pool = Pool::new(500, 10);
    pool.initialize(get_sqrt_ratio_at_tick(0).unwrap()).unwrap();
    pool.mint(-100, 100, 1_000).unwrap();
    pool.mint(20, 40, 500).unwrap();
    pool.mint(-60, -40, 300).unwrap();
    pool.mint(-5_000, 5_000, 1).unwrap();
    assert_eq!(pool.liquidity(), 1_001);

    // Above the price.
    assert_eq!(thinnest_liquidity(&pool, 20, 40), 1_501);
    assert_eq!(thinnest_liquidity(&pool, 20, 60), 1_001);
    assert_eq!(thinnest_liquidity(&pool, 40, 60), 1_001);
    assert_eq!(thinnest_liquidity(&pool, 90, 120), 1);
    // Below it.
    assert_eq!(thinnest_liquidity(&pool, -60, -40), 1_301);
    assert_eq!(thinnest_liquidity(&pool, -60, -20), 1_001);
    assert_eq!(thinnest_liquidity(&pool, -120, -60), 1);
    // A gap in the pool's liquidity reads zero.
    assert_eq!(thinnest_liquidity(&pool, 4_990, 5_010), 0);
    // Around the price.
    assert_eq!(thinnest_liquidity(&pool, -10, 30), 1_001);

    // With the price on an initialized tick, reached from above: the
    // pool reports the tick below it and the liquidity below it.
    let limit = get_sqrt_ratio_at_tick(-40).unwrap();
    pool.swap(true, I256::try_from(10u64.pow(9)).unwrap(), limit, &mut ())
        .unwrap();
    assert_eq!(pool.tick(), -41);
    assert_eq!(pool.liquidity(), 1_301);
    assert_eq!(thinnest_liquidity(&pool, 20, 40), 1_501);
    assert_eq!(thinnest_liquidity(&pool, -40, -20), 1_001);
    assert_eq!(thinnest_liquidity(&pool, -60, -40), 1_301);
}

#[test]
fn an_entry_is_capped_at_its_share_of_the_liquidity_in_its_range() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let uncapped = run(snapshot.clone(), &events, &settings(FixedRule::Wait)).unwrap();
    assert_eq!(uncapped.summary.capped_entries, 0);

    // The capital buys about a tenth of a percent of the range's
    // liquidity. At a cap of a hundredth of a percent a tenth of it goes
    // in, and the rest stays as cash.
    let capped = Settings {
        max_share_of_in_range_liquidity: Some(0.000_1),
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot.clone(), &events, &capped).unwrap();
    assert!(out.summary.capped_entries >= 1);
    let first = &out.campaigns[0];
    assert!((0.099_9..0.100_1).contains(&first.amount_in), "{first:?}");
    // The smaller position earns the same on what went in.
    let gain = first.result / first.amount_in;
    assert!((0.000_95..0.001_05).contains(&gain), "{gain}");
    let full = &uncapped.campaigns[0];
    assert!((first.result / full.result - first.amount_in / full.amount_in).abs() < 1e-4);
    assert_conserved(&out);

    // A cap the capital stays under changes nothing.
    let loose = Settings {
        max_share_of_in_range_liquidity: Some(0.05),
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &loose).unwrap();
    assert_eq!(out.summary.capped_entries, 0);
    assert_eq!(out.campaigns, uncapped.campaigns);
}

#[test]
fn a_share_cap_that_is_not_a_share_is_refused() {
    let (snapshot, events) = history(&[5]);
    for share in [0.0, -0.1, 1.5, f64::NAN] {
        let odd = Settings {
            max_share_of_in_range_liquidity: Some(share),
            ..settings(FixedRule::Wait)
        };
        let error = run(snapshot.clone(), &events, &odd)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("universe.max_share_of_in_range_liquidity"),
            "{error}"
        );
    }
}

/// The usual entry at [-20, 0), price inside it at -10 when the `during`
/// block happens, then down through it and back up above it.
fn with_a_flash(during: &[Step]) -> Output {
    let blocks: [&[Step]; 8] = [
        &[Step::To(5)],
        &[Step::To(6)],
        &[Step::To(-10)],
        during,
        &[Step::To(-50)],
        &[Step::To(-52)],
        &[Step::To(30)],
        &[Step::To(31)],
    ];
    let (snapshot, events) = history_of(DEEP, &[], &blocks);
    run(snapshot, &events, &settings(FixedRule::Wait)).unwrap()
}

#[test]
fn a_flash_loan_pays_the_position_its_share_while_price_is_in_its_range() {
    // The position: the whole capital in token1 over [-20, 0).
    let liquidity = get_liquidity_for_amount1(
        get_sqrt_ratio_at_tick(-20).unwrap(),
        get_sqrt_ratio_at_tick(0).unwrap(),
        U256::from(10u128.pow(18)),
    )
    .unwrap();
    let share = |lp_fee: u128| {
        let growth = diluted_fee_growth(U256::from(lp_fee), DEEP, liquidity);
        to_f64(fees_earned(growth, U256::ZERO, liquidity)) / 1e18
    };
    let paid = 10u128.pow(15);

    // Without a protocol fee the LPs get all of it.
    let none = with_a_flash(&[Step::Flash(0, 0)]);
    let flash = with_a_flash(&[Step::Flash(0, paid)]);
    assert_eq!(none.campaigns[0].exit_reason, "round_trip_complete");
    let earned = flash.campaigns[0].fees - none.campaigns[0].fees;
    assert!(earned > 0.0);
    assert!(
        (earned - share(paid)).abs() < 1e-15,
        "{earned} {}",
        share(paid)
    );
    let gained = flash.campaigns[0].result - none.campaigns[0].result;
    assert!((gained - earned).abs() < 1e-15);
    assert_conserved(&flash);

    // With one: the protocol takes a quarter first, as the pool does.
    let none = with_a_flash(&[Step::FeeProtocol(4, 4), Step::Flash(0, 0)]);
    let flash = with_a_flash(&[Step::FeeProtocol(4, 4), Step::Flash(0, paid)]);
    let earned = flash.campaigns[0].fees - none.campaigns[0].fees;
    assert_eq!(
        after_protocol(U256::from(paid), 4),
        U256::from(paid - paid / 4)
    );
    assert!((earned - share(paid - paid / 4)).abs() < 1e-15, "{earned}");

    // A flash while price is outside the range pays the position nothing.
    let outside = |during: &[Step]| {
        let blocks: [&[Step]; 7] = [
            &[Step::To(5)],
            &[Step::To(6)],
            during,
            &[Step::To(-50)],
            &[Step::To(-52)],
            &[Step::To(30)],
            &[Step::To(31)],
        ];
        let (snapshot, events) = history_of(DEEP, &[], &blocks);
        run(snapshot, &events, &settings(FixedRule::Wait)).unwrap()
    };
    let a = outside(&[Step::Flash(0, 0)]);
    let b = outside(&[Step::Flash(paid, paid)]);
    assert_eq!(a.campaigns[0].fees, b.campaigns[0].fees);
}

#[test]
fn gas_owed_after_a_flip_counts_against_the_equity() {
    // The flip at -50 puts everything back into the pool, so the free
    // capital cannot pay its gas and it is owed until the round trip ends.
    let (snapshot, events) = history(&THERE_AND_BACK);
    let free = run(snapshot.clone(), &events, &settings(FixedRule::Flip)).unwrap();
    let gas = Settings {
        gas: priced(),
        ..settings(FixedRule::Flip)
    };
    let out = run(snapshot, &events, &gas).unwrap();
    let (a, b) = (&free.series[3], &out.series[3]);
    assert_eq!((a.state.as_str(), b.state.as_str()), ("flipped", "flipped"));
    // Open 0.005, paid; close and open again 0.008, owed. The gas set
    // aside at entry also left a slightly smaller position, marked a
    // little differently.
    let spent = a.equity - b.equity;
    assert!((spent - 0.013).abs() < 1e-4, "{spent}");
    // Settled at the end of the round trip, with the last close: the
    // campaign paid all of it.
    let paid = out.campaigns[0].gas;
    assert!((paid - 0.016).abs() < 1e-12, "{paid}");
    assert_conserved(&out);
}

#[test]
fn gas_is_charged_in_exact_integers() {
    // 100,000 gas at 2.3 gwei is 230,000 gwei. Multiplied out in floating
    // point it comes to just under, which was cut down to the unit below.
    let (snapshot, events) = history(&THERE_AND_BACK);
    let gas = Settings {
        gas: GasModel {
            open_units: 100_000,
            close_units: 0,
            swap_units: 0,
            gas_price_gwei: 2.3,
            value_raw_per_eth: 1e18,
            tip_gwei: None,
            weth: None,
        },
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &gas).unwrap();
    assert_eq!(out.campaigns[0].gas, 230_000_000_000_000.0 / 1e18);
    assert_conserved(&out);
}

#[test]
fn a_gas_price_that_is_not_a_price_is_refused() {
    let (snapshot, events) = history(&[5]);
    let odd = Settings {
        gas: GasModel {
            gas_price_gwei: -1.0,
            ..priced()
        },
        ..settings(FixedRule::Wait)
    };
    let error = run(snapshot, &events, &odd).unwrap_err().to_string();
    assert!(error.contains("costs.gas_price_gwei"), "{error}");
}

#[test]
fn a_share_of_an_amount_is_exact() {
    // Beyond what a 64-bit float holds to the unit.
    let raw = 2u128.pow(100) + 12_345;
    let amount = U256::from(raw);
    assert_eq!(share_of(amount, 1_000_000), amount);
    assert_eq!(share_of(amount, 500_000), U256::from(raw / 2));
    assert_eq!(share_of(amount, 250_000), U256::from(raw / 4));
    assert_eq!(share_of(amount, 0), U256::ZERO);
}

// --- a price exactly on a range's edge --------------------------------------

#[test]
fn a_price_exactly_on_the_far_bound_is_decided_like_any_beyond_it() {
    // Value in token1: the range [-20, 0) sits below the price. Price drops
    // through it to -50 and comes back up to exactly the price of -20 in
    // the same block. The position is wholly token0 there, while the
    // pool's tick reads -20, inside the range.
    let blocks: [&[Step]; 4] = [
        &[Step::To(5)],
        &[Step::To(6)],
        &[Step::To(-50), Step::To(-20)],
        &[Step::To(-25)],
    ];
    let (snapshot, events) = history_of(DEEP, &[], &blocks);
    let out = run(snapshot, &events, &settings(FixedRule::Close)).unwrap();
    assert_eq!(out.series[2].tick, -20);
    assert_eq!(out.series[2].state, "beyond");
    assert_eq!(out.decisions[0].action, "close", "{:?}", out.decisions);
    assert_eq!(out.campaigns[0].exit_reason, "patience_close");
    assert_eq!(out.campaigns[0].closed_block, events[4].block);

    // The mirror image, with value in token0 and the range [0, 20) above
    // the price, which runs up through it and comes back down to exactly
    // the price of 20. Liquidity starting at 20 makes that an initialized
    // tick, so the pool reports 19 there.
    let blocks: [&[Step]; 4] = [
        &[Step::To(-5)],
        &[Step::To(-6)],
        &[Step::To(50), Step::To(20)],
        &[Step::To(25)],
    ];
    let (snapshot, events) = history_of(DEEP, &[(20, 1_000, DEEP)], &blocks);
    let mirrored = Settings {
        value: Token::Zero,
        ..settings(FixedRule::Close)
    };
    let out = run(snapshot, &events, &mirrored).unwrap();
    let first = &out.campaigns[0];
    assert_eq!((first.tick_lower, first.tick_upper), (0, 20));
    assert_eq!(out.series[2].tick, 19);
    assert_eq!(out.series[2].state, "beyond");
    assert_eq!(out.decisions[0].action, "close", "{:?}", out.decisions);
    assert_eq!(first.exit_reason, "patience_close");
}

// --- what a flip records ----------------------------------------------------

#[test]
fn a_flip_records_the_range_it_went_to() {
    // Two hours of latency: decided at -50, carried out once price is at
    // -52, where the range next to the price starts one step lower.
    let (snapshot, events) = history(&THERE_AND_BACK);
    let slow = Settings {
        latency_blocks: 600,
        ..settings(FixedRule::Flip)
    };
    let out = run(snapshot, &events, &slow).unwrap();
    let flip = &out.decisions[0];
    assert_eq!((flip.action.as_str(), flip.tick), ("flip", -50));
    assert_eq!(
        (flip.target_lower, flip.target_upper),
        (Some(-50), Some(-30))
    );
    assert_eq!(out.campaigns[0].flips, 1);
    assert_eq!(out.campaigns[0].exit_reason, "round_trip_complete");
    assert_conserved(&out);
}

#[test]
fn a_flip_that_cannot_open_ends_the_campaign_as_flip_failed() {
    // One unit of the capital in a range 20,000 ticks wide: the unit of
    // token0 it turns into far below buys no liquidity in the flip's
    // range, so the flip cannot open and everything goes back to the
    // value token.
    let (snapshot, events) = history(&[5, 6, -20_050, -20_060]);
    let tiny = Settings {
        width: 20_000,
        max_gap: 20_000,
        capital: U256::from(1_000u16),
        capital_share: 0.001,
        ..settings(FixedRule::Flip)
    };
    let out = run(snapshot, &events, &tiny).unwrap();
    let flip = &out.decisions[0];
    assert_eq!(flip.action, "flip");
    assert_eq!(
        (flip.target_lower, flip.target_upper),
        (Some(-20_040), Some(-40))
    );
    let first = &out.campaigns[0];
    assert_eq!(first.exit_reason, "flip_failed");
    assert_eq!(first.flips, 0);
    assert_eq!(first.closed_block, events[3].block);
    assert_conserved(&out);
}

#[test]
fn what_a_flips_range_cannot_take_goes_back_with_a_charged_swap() {
    // A few units in a range 20,000 ticks wide, so that the flip's range
    // cannot take all of the token0 it gets: a unit is left over. It stays
    // in token0 through the flip and goes back with a swap when the round
    // trip is done, and that swap is charged like any other.
    let (snapshot, events) = history(&[5, 6, -20_050, -20_060, 10, 11]);
    let few = Settings {
        width: 20_000,
        max_gap: 20_000,
        capital: U256::from(10_000u16),
        capital_share: 0.000_5,
        // One unit of gas costs one unit of the value token.
        gas: GasModel {
            open_units: 100,
            close_units: 100,
            swap_units: 7,
            gas_price_gwei: 1.0,
            value_raw_per_eth: 1e9,
            tip_gwei: None,
            weth: None,
        },
        ..settings(FixedRule::Flip)
    };
    let out = run(snapshot, &events, &few).unwrap();
    let first = &out.campaigns[0];
    assert_eq!(
        (first.flips, first.exit_reason.as_str()),
        (1, "round_trip_complete")
    );
    // Open; close and open for the flip; close and swap at the end.
    assert_eq!(
        (first.gas * 1e18).round(),
        100.0 + 200.0 + 107.0,
        "{first:?}"
    );
    assert_conserved(&out);
}

#[test]
fn results_are_given_in_dollars_as_well_as_in_the_value_token() {
    // The other token is the dollar: dollars are value tokens times price.
    let out = there_and_back(FixedRule::Wait);
    let s = &out.summary;
    let first = &out.series[0];
    let last = out.series.last().unwrap();
    assert!((s.start_price - first.price).abs() < 1e-12);
    assert!(s.end_price > 0.0 && (s.end_price - last.price).abs() / last.price < 0.01);
    assert!((s.start_usd - s.start_capital * s.start_price).abs() < 1e-9);
    assert!((s.end_usd - s.end_capital * s.end_price).abs() < 1e-9);
    let usd = (s.end_usd / s.start_usd - 1.0) * 100.0;
    assert!((s.result_pct_usd - usd).abs() < 1e-9);
    let hold = (s.end_price / s.start_price - 1.0) * 100.0;
    assert!((s.hold_value_pct_usd - hold).abs() < 1e-9);
    for row in &out.series {
        assert!((row.equity_usd - row.equity * row.price).abs() < 1e-9);
        assert!((row.hold_usd - row.hold * row.price).abs() < 1e-9);
    }

    // The value token is the dollar: both measures are the same, and
    // holding it does nothing in dollars.
    let (snapshot, events) = history(&THERE_AND_BACK);
    let dollars = Settings {
        dollar: Dollar::Value,
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &dollars).unwrap();
    let s = &out.summary;
    assert!((s.result_pct_usd - s.result_pct).abs() < 1e-9);
    assert_eq!(s.hold_value_pct_usd, 0.0);
    assert!(out
        .series
        .iter()
        .all(|row| (row.equity_usd - row.equity).abs() < 1e-12));
}

/// Thirty wild hours swinging 800 ticks, then thirty calmer hours
/// crossing the range next to the price back and forth.
fn wild_then_calm() -> (PoolSnapshot, Vec<TimedEvent>) {
    let mut targets = Vec::new();
    for i in 0..30 {
        targets.push(if i % 2 == 0 { 400 } else { -400 });
    }
    for i in 0..30 {
        targets.push(if i % 2 == 0 { 25 } else { -25 });
    }
    history(&targets)
}

#[test]
fn the_volatility_gate_keeps_the_bot_out_of_a_wild_day_and_lets_it_in_on_a_calm_one() {
    let (snapshot, events) = wild_then_calm();
    let open = run(snapshot.clone(), &events, &settings(FixedRule::Close)).unwrap();
    assert!(open.campaigns[0].opened_time < T0 + 5 * HOUR);

    let gated = Settings {
        // A day's volatility of at most 20 widths: the calm part is about
        // 12, the wild part about 200.
        max_vol_to_width: Some(20.0),
        ..settings(FixedRule::Close)
    };
    let out = run(snapshot.clone(), &events, &gated).unwrap();
    assert!(!out.campaigns.is_empty(), "the calm part lets it in");
    // Nothing starts until the wild hours have left the day's window.
    assert!(
        out.campaigns.iter().all(|c| c.opened_time > T0 + 30 * HOUR),
        "{:?}",
        out.campaigns
            .iter()
            .map(|c| (c.opened_time - T0) / HOUR)
            .collect::<Vec<_>>()
    );

    // An absolute limit in ticks works the same way; one nothing meets
    // keeps the bot out throughout.
    let strict = Settings {
        max_daily_vol_ticks: Some(1.0),
        ..settings(FixedRule::Close)
    };
    assert!(run(snapshot, &events, &strict)
        .unwrap()
        .campaigns
        .is_empty());
}

#[test]
fn an_entry_too_small_for_its_gas_is_not_made() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    // A round trip costs 0.01 of the value token here; the capital is 1.
    let costly = Settings {
        gas: priced(),
        min_gas_multiple: Some(200.0),
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot.clone(), &events, &costly).unwrap();
    assert!(out.campaigns.is_empty());
    assert_eq!(out.summary.end_capital, out.summary.start_capital);
    let affordable = Settings {
        min_gas_multiple: Some(50.0),
        ..costly
    };
    assert!(!run(snapshot, &events, &affordable)
        .unwrap()
        .campaigns
        .is_empty());
}

#[test]
fn a_position_stranded_longer_than_the_longest_wait_is_closed() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let patient = run(snapshot.clone(), &events, &settings(FixedRule::Wait)).unwrap();
    assert_eq!(patient.campaigns[0].exit_reason, "round_trip_complete");

    let limited = Settings {
        max_seconds_beyond: Some(HOUR),
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &limited).unwrap();
    assert_eq!(out.campaigns[0].exit_reason, "patience_timeout");
    let closing = out
        .decisions
        .iter()
        .find(|d| d.action == "close")
        .expect("the close is recorded");
    assert!(closing.seconds_stranded >= HOUR);
    assert_eq!(closing.expected_wait, None);
    assert_conserved(&out);
}

#[test]
fn a_resting_position_steps_aside_when_the_day_turns_wild() {
    // A calm day and more crossing the range below the price every hour,
    // then wild swings far above it, where the range holds only the
    // value token. Trading starts after the first day, so every range has
    // a day of crossings behind it.
    let mut targets = Vec::new();
    for i in 0..30 {
        targets.push(if i % 2 == 0 { 5 } else { -25 });
    }
    for i in 0..30 {
        targets.push(if i % 2 == 0 { 300 } else { 1_100 });
    }
    let (snapshot, events) = history(&targets);
    let calm = Settings {
        // Moving away is not what this is about.
        max_gap: 100_000,
        lookbacks: vec![DAY, 2 * DAY],
        trade_from: T0 + 25 * HOUR,
        ..settings(FixedRule::Wait)
    };
    let stays = run(snapshot.clone(), &events, &calm).unwrap();
    assert!(stays
        .campaigns
        .iter()
        .all(|c| c.exit_reason != "stepped_aside"));

    let careful = Settings {
        exit_vol_to_width: Some(10.0),
        ..calm.clone()
    };
    let out = run(snapshot.clone(), &events, &careful).unwrap();
    let aside = out
        .campaigns
        .iter()
        .position(|c| c.exit_reason == "stepped_aside")
        .expect("a resting range steps aside once the day turns wild");
    assert!(out.campaigns[aside].closed_time > T0 + 30 * HOUR);
    assert_conserved(&out);
    // Alone, the exit rule lets the bot straight back in, to step aside
    // again an hour later.
    assert!(out.campaigns.len() > aside + 5);

    // With the entry gate at the same level it stays out while the day
    // is wild.
    let paired = Settings {
        max_vol_to_width: Some(10.0),
        ..careful
    };
    let out = run(snapshot, &events, &paired).unwrap();
    let aside = out
        .campaigns
        .iter()
        .position(|c| c.exit_reason == "stepped_aside")
        .expect("it steps aside");
    assert!(out.campaigns[aside].passes >= 2, "after round trips");
    assert_eq!(out.campaigns.len(), aside + 1, "and does not come back");
    assert_conserved(&out);
}

fn around(rule: FixedRule) -> Settings {
    Settings {
        shape: Shape::AroundPrice,
        ..settings(rule)
    }
}

/// Small moves around tick 5, never below 3.
const CHOPPY: [i32; 8] = [5, 6, 8, 4, 7, 3, 9, 5];

#[test]
fn an_entry_around_the_price_holds_both_tokens_and_earns_at_once() {
    let (snapshot, events) = history(&CHOPPY);
    let out = run(snapshot.clone(), &events, &around(FixedRule::Wait)).unwrap();
    let first = &out.campaigns[0];
    // Decided at tick 5: the range centred on it, filled in the next block.
    assert_eq!((first.tick_lower, first.tick_upper), (0, 20));
    assert_eq!(first.shape, "around_price");
    assert_eq!(first.opened_block, events[1].block);
    assert_eq!(first.exit_reason, "window_end");
    // Price never left the range: no pass, in range from the entry on.
    assert_eq!(first.passes, 0);
    assert!(out.series[1..].iter().all(|r| r.state == "in_range"));
    // At tick 5 in [0, 20) three quarters of the range is the other token,
    // swapped at the 0.05% fee. The range then takes the value token in
    // the same proportion as the other token it got, short by that fee:
    // about 0.05% of the quarter is left over.
    assert!((0.999_8..1.0).contains(&first.amount_in), "{first:?}");
    // Marked at the pool price after the swap fee, as a close would sell
    // the other token: about 0.0375% for the entry's swap, 0.0375% for the
    // one marked in.
    let marked = out.series[1].equity / out.series[1].hold;
    assert!((0.999_0..0.999_5).contains(&marked), "{marked}");
    // It earns from the first move; the one-sided range below the price,
    // which price never reached, earns nothing.
    assert!(first.fees > 0.0);
    let one_sided = run(snapshot, &events, &settings(FixedRule::Wait)).unwrap();
    assert_eq!(one_sided.summary.fees, 0.0);
    assert_conserved(&out);
}

#[test]
fn an_entry_around_the_price_pays_for_its_swaps() {
    let (snapshot, events) = history(&CHOPPY);
    let priced_around = Settings {
        gas: priced(),
        ..around(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &priced_around).unwrap();
    // Open and swap in; close and swap the other token back out.
    let gas = out.campaigns[0].gas;
    assert!((gas - 0.012).abs() < 1e-9, "{gas}");
    assert_conserved(&out);
}

#[test]
fn around_the_price_a_pass_runs_from_one_side_of_the_range_to_the_other() {
    let (snapshot, events) = history(&[5, 6, 30, 31, -10, -11, 30, 31]);
    let out = run(snapshot, &events, &around(FixedRule::Wait)).unwrap();
    let states: Vec<&str> = out.series.iter().map(|r| r.state.as_str()).collect();
    // Above [0, 20) the position is all token1, the value token; below it
    // all token0.
    assert_eq!(
        states,
        vec!["flat", "in_range", "resting", "resting", "beyond", "beyond", "resting", "resting"]
    );
    // Leaving the middle for the first time is half a pass; then down
    // through the range and up again are one each.
    let first = &out.campaigns[0];
    assert_eq!(first.passes, 2);
    assert_eq!(first.seconds_beyond, 2 * HOUR);
    assert_eq!(out.campaigns.len(), 1);
    assert_conserved(&out);
}

#[test]
fn a_position_price_has_left_is_recentred_with_one_swap() {
    let recentring = Settings {
        recenter_after: Some(0),
        gas: priced(),
        ..around(FixedRule::Wait)
    };
    // Up and out of [0, 20), where the position is all value token; then
    // down and out, where it is all the other token.
    for (path, target) in [
        ([5, 6, 60, 61, 62, 63], (50, 70)),
        ([5, 6, -40, -41, -42, -43], (-50, -30)),
    ] {
        let (snapshot, events) = history(&path);
        let out = run(snapshot, &events, &recentring).unwrap();
        assert_eq!(out.campaigns.len(), 1, "the campaign goes on");
        let first = &out.campaigns[0];
        assert_eq!(first.recentres, 1);
        assert_eq!(first.exit_reason, "window_end");
        let moves: Vec<_> = out
            .decisions
            .iter()
            .filter(|d| d.action == "recenter")
            .collect();
        assert_eq!(moves.len(), 1);
        assert_eq!(
            (moves[0].target_lower, moves[0].target_upper),
            (Some(target.0), Some(target.1))
        );
        assert_eq!(moves[0].seconds_stranded, 0);
        // Decided on the block that left the range, moved on the next one.
        let after: Vec<_> = out.series[3..].iter().collect();
        assert!(after.iter().all(|r| r.state == "in_range"), "{path:?}");
        assert!(after
            .iter()
            .all(|r| (r.tick_lower, r.tick_upper) == (Some(target.0), Some(target.1))));
        // In: open and swap. The move: close, open and one swap. Out:
        // close and swap.
        assert!((first.gas - 0.022).abs() < 1e-9, "{}", first.gas);
        assert_conserved(&out);
    }
}

#[test]
fn without_a_time_to_move_a_range_around_the_price_follows_the_one_sided_rules() {
    // Up and far out of [0, 20): resting in the value token more than a
    // width away, it is withdrawn, and the next entry is around the price.
    let (snapshot, events) = history(&[5, 6, 60, 61, 62, 63]);
    let out = run(snapshot, &events, &around(FixedRule::Wait)).unwrap();
    assert_eq!(out.campaigns[0].exit_reason, "repositioned");
    assert_eq!(out.campaigns[0].recentres, 0);
    assert_eq!(
        (out.campaigns[1].tick_lower, out.campaigns[1].tick_upper),
        (50, 70)
    );
    assert_conserved(&out);
}

#[test]
fn moving_to_the_range_around_the_price_needs_that_shape() {
    let (snapshot, events) = history(&[5]);
    let one_sided = Settings {
        recenter_after: Some(0),
        ..settings(FixedRule::Wait)
    };
    let error = run(snapshot, &events, &one_sided).unwrap_err().to_string();
    assert!(error.contains("entry.shape: around_price"), "{error}");
}

#[test]
fn an_entry_around_the_price_works_with_the_value_token_as_token0() {
    let (snapshot, events) = history(&[-5, -6, -8, -4, -7, -3, -9, -5]);
    let mirrored = Settings {
        value: Token::Zero,
        ..around(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &mirrored).unwrap();
    let first = &out.campaigns[0];
    // Tick -5 is halfway between two centred ranges; the higher one wins.
    assert_eq!((first.tick_lower, first.tick_upper), (-10, 10));
    assert!(out.series[1..].iter().all(|r| r.state == "in_range"));
    // At tick -5, a quarter of the way up [-10, 10), the value token is
    // three quarters of the range and a quarter is swapped. The range
    // takes the value token short by the swap fee on the other token:
    // 0.05% of three quarters is left over. About 0.0125% goes on the
    // swap, and as much on marking the other token in.
    assert!((0.999_5..0.999_7).contains(&first.amount_in), "{first:?}");
    let marked = out.series[1].equity / out.series[1].hold;
    assert!((0.999_6..0.999_9).contains(&marked), "{marked}");
    assert!(first.fees > 0.0);
    assert_conserved(&out);
}

#[test]
fn the_share_cap_holds_back_capital_before_the_swap() {
    let (snapshot, events) = history(&CHOPPY);
    let full = run(snapshot.clone(), &events, &around(FixedRule::Wait)).unwrap();
    // As for a one-sided entry, the capital buys about a tenth of a
    // percent of the range's liquidity; at a hundredth of a percent a
    // tenth goes in.
    let capped = Settings {
        max_share_of_in_range_liquidity: Some(0.000_1),
        ..around(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &capped).unwrap();
    assert_eq!(out.summary.capped_entries, 1);
    let first = &out.campaigns[0];
    assert!((0.099_9..0.100_1).contains(&first.amount_in), "{first:?}");
    // The rest stayed in the value token: the result on what went in is
    // that of the full entry, swap costs included.
    let (small, large) = (
        first.result / first.amount_in,
        full.campaigns[0].result / full.campaigns[0].amount_in,
    );
    assert!((small - large).abs() < 1e-5, "{small} {large}");
    assert_conserved(&out);
}

#[test]
fn a_campaign_open_as_long_as_allowed_is_closed() {
    let (snapshot, events) = history(&CHOPPY);
    let short = Settings {
        max_hold: Some(2 * HOUR),
        ..around(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &short).unwrap();
    let first = &out.campaigns[0];
    assert_eq!(first.exit_reason, "max_hold");
    // Decided two hours after it opened, closed in the next block.
    assert_eq!(first.closed_time - first.opened_time, 3 * HOUR);
    // And the bot goes back in at its next look.
    assert!(out.campaigns.len() >= 2);
    assert_conserved(&out);
}

#[test]
fn a_stop_closes_a_losing_campaign_back_to_the_value_token() {
    // Down through [-20, 0) and on to -50: the position is the other token,
    // marked about 0.4% under what went in, and price comes back later.
    let wait = there_and_back(FixedRule::Wait);
    assert_eq!(wait.campaigns[0].exit_reason, "round_trip_complete");
    let (snapshot, events) = history(&THERE_AND_BACK);
    for (stop, reason) in [
        (
            Settings {
                max_loss_pct: Some(0.2),
                ..settings(FixedRule::Wait)
            },
            "stop_loss",
        ),
        (
            Settings {
                max_drawdown_pct: Some(0.2),
                ..settings(FixedRule::Wait)
            },
            "trailing_stop",
        ),
    ] {
        let out = run(snapshot.clone(), &events, &stop).unwrap();
        let first = &out.campaigns[0];
        assert_eq!(first.exit_reason, reason);
        // Seen at -50, closed in the next block at -52: about the loss of
        // closing there.
        assert_eq!(first.closed_block, events[3].block);
        let loss = first.result / first.amount_in;
        assert!((-0.005..-0.003).contains(&loss), "{loss}");
        assert_conserved(&out);
    }
    // A stop the campaign never reaches changes nothing.
    let loose = Settings {
        max_loss_pct: Some(5.0),
        max_drawdown_pct: Some(5.0),
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &loose).unwrap();
    assert_eq!(out.campaigns, wait.campaigns);
}

#[test]
fn after_a_deep_excursion_a_campaign_leaves_as_price_comes_back() {
    // Down through [-20, 0) to -52, 32 ticks past its lower bound, back
    // into the range at -10, then up and through it.
    let path = [5, 6, -50, -52, -10, -9, 30, 31];
    let (snapshot, events) = history(&path);
    let plain = run(snapshot.clone(), &events, &settings(FixedRule::Wait)).unwrap();
    assert_ne!(plain.campaigns[0].exit_reason, "return_exit");

    let leaving = Settings {
        exit_on_return_ticks: Some(25),
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot.clone(), &events, &leaving).unwrap();
    let first = &out.campaigns[0];
    assert_eq!(first.exit_reason, "return_exit");
    // Back in range at -10, closed in the next block.
    assert_eq!(first.closed_block, events[5].block);
    assert_conserved(&out);

    // An excursion that never went that deep does not count.
    let deeper = Settings {
        exit_on_return_ticks: Some(40),
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &deeper).unwrap();
    assert_eq!(out.campaigns, plain.campaigns);
}

/// Six quiet hours around tick 5, then a jump to 60 and quiet again.
fn quiet_then_a_jump() -> (PoolSnapshot, Vec<TimedEvent>) {
    quiet_then_a_jump_to(60)
}

/// Six quiet hours around tick 5, then a jump to `tick` and quiet again.
fn quiet_then_a_jump_to(tick: i32) -> (PoolSnapshot, Vec<TimedEvent>) {
    let high = [tick, tick + 1];
    let targets: Vec<i32> = (0..12)
        .map(|i| if i < 6 { [5, 6][i % 2] } else { high[i % 2] })
        .collect();
    history(&targets)
}

#[test]
fn the_entry_signal_waits_for_a_fast_move() {
    let (snapshot, events) = quiet_then_a_jump();
    let anytime = run(snapshot.clone(), &events, &around(FixedRule::Wait)).unwrap();
    assert_eq!(anytime.campaigns[0].opened_block, events[1].block);

    // At least 50 ticks in four hours: the jump at hour 7 shows once its
    // ten-minute bucket has ended, at the look in hour 8.
    let signal = Settings {
        after_move_ticks: Some(50),
        move_window: 4 * HOUR,
        ..around(FixedRule::Wait)
    };
    let out = run(snapshot.clone(), &events, &signal).unwrap();
    let first = &out.campaigns[0];
    assert!(first.opened_time > T0 + 7 * HOUR, "{first:?}");
    // Around the price after the move.
    assert_eq!((first.tick_lower, first.tick_upper), (50, 70));

    // Here the volatile token is token1, priced in token0: a rising tick
    // is its dollar price falling.
    let down = Settings {
        move_direction: MoveDirection::Down,
        ..signal.clone()
    };
    assert_eq!(
        run(snapshot.clone(), &events, &down).unwrap().campaigns[0].opened_time,
        first.opened_time
    );
    let up = Settings {
        move_direction: MoveDirection::Up,
        ..signal.clone()
    };
    assert!(run(snapshot.clone(), &events, &up)
        .unwrap()
        .campaigns
        .is_empty());

    // A move larger than any seen keeps it out.
    let big = Settings {
        after_move_ticks: Some(100),
        ..signal
    };
    assert!(run(snapshot, &events, &big).unwrap().campaigns.is_empty());
}

#[test]
fn ranges_can_be_sized_by_the_days_volatility() {
    // A day and more of hourly swings of 30 ticks, trading from hour 25.
    let targets: Vec<i32> = (0..40).map(|i| if i % 2 == 0 { 5 } else { -25 }).collect();
    let (snapshot, events) = history(&targets);
    let base = Settings {
        lookbacks: vec![DAY, 2 * DAY],
        trade_from: T0 + 25 * HOUR,
        max_gap: 100_000,
        ..around(FixedRule::Wait)
    };
    let width = |out: &Output| out.campaigns[0].tick_upper - out.campaigns[0].tick_lower;
    let fixed = run(snapshot.clone(), &events, &base).unwrap();
    assert_eq!(width(&fixed), 20);
    // One 30-tick change every six ten-minute buckets: a standard deviation
    // of about 12 ticks a bucket, about 150 a day.
    let one = Settings {
        width_vol_multiple: Some(1.0),
        ..base.clone()
    };
    let half = Settings {
        width_vol_multiple: Some(0.5),
        ..base.clone()
    };
    let (one, half) = (
        run(snapshot.clone(), &events, &one).unwrap(),
        run(snapshot.clone(), &events, &half).unwrap(),
    );
    assert!((140..=170).contains(&width(&one)), "{}", width(&one));
    assert!((70..=90).contains(&width(&half)), "{}", width(&half));
    assert_eq!(width(&one) % 10, 0);
    assert_conserved(&one);

    // Before there is enough history the run's width is used.
    let early = Settings {
        width_vol_multiple: Some(1.0),
        trade_from: T0,
        ..base
    };
    assert_eq!(width(&run(snapshot, &events, &early).unwrap()), 20);
}

#[test]
fn exit_and_signal_settings_that_are_not_numbers_are_refused() {
    let (snapshot, events) = history(&[5]);
    let cases = [
        (
            Settings {
                max_loss_pct: Some(0.0),
                ..settings(FixedRule::Wait)
            },
            "exit.max_loss_pct",
        ),
        (
            Settings {
                max_drawdown_pct: Some(f64::NAN),
                ..settings(FixedRule::Wait)
            },
            "exit.max_drawdown_pct",
        ),
        (
            Settings {
                width_vol_multiple: Some(-1.0),
                ..settings(FixedRule::Wait)
            },
            "entry.width_vol_multiple",
        ),
        (
            Settings {
                after_move_ticks: Some(0),
                ..settings(FixedRule::Wait)
            },
            "entry.after_move_pct",
        ),
        (
            Settings {
                exit_on_return_ticks: Some(0),
                ..settings(FixedRule::Wait)
            },
            "exit.exit_on_return_pct",
        ),
    ];
    for (odd, key) in cases {
        let error = run(snapshot.clone(), &events, &odd)
            .unwrap_err()
            .to_string();
        assert!(error.contains(key), "{error}");
    }
}

fn span(open_hours: u64, close_hours: Option<u64>, lower: i32, upper: i32) -> FollowSpan {
    FollowSpan {
        open_time: T0 + open_hours * HOUR,
        close_time: close_hours.map(|h| T0 + h * HOUR),
        lower,
        upper,
    }
}

#[test]
fn a_followed_provider_is_copied_in_and_out() {
    let (snapshot, events) = history(&[5, 6, -10, -12, 30, 31, 32, 33]);
    let following = Settings {
        follow: Some(vec![
            // Around the price at hour 1, closed at hour 4.
            span(1, Some(4), -20, 20),
            // Opened while the first is still followed: too late to join
            // once the bot is free again.
            span(2, Some(7), -40, 0),
            // Around the price after the jump to 30, never closed.
            span(5, None, 20, 40),
        ]),
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &following).unwrap();
    assert_eq!(out.campaigns.len(), 2, "{:?}", out.campaigns);
    let (first, second) = (&out.campaigns[0], &out.campaigns[1]);
    assert_eq!((first.tick_lower, first.tick_upper), (-20, 20));
    assert_eq!(first.shape, "followed");
    // Seen at the end of hour 1, entered in the next block; the provider's
    // exit seen at hour 4, carried out in the next block.
    assert_eq!(first.opened_block, events[1].block);
    assert_eq!(first.exit_reason, "leader_exit");
    assert_eq!(first.closed_block, events[4].block);
    assert_eq!((second.tick_lower, second.tick_upper), (20, 40));
    assert_eq!(second.exit_reason, "window_end");
    // No patience decisions: the provider decides.
    assert!(out.decisions.is_empty());
    assert_conserved(&out);
}

#[test]
fn a_followed_range_on_either_side_of_the_price_is_entered_in_its_token() {
    let (snapshot, events) = history(&[5, 6, 7, 8]);
    let follow = |lower, upper| Settings {
        follow: Some(vec![span(1, Some(3), lower, upper)]),
        gas: priced(),
        ..settings(FixedRule::Wait)
    };
    // Below the price the range holds token1, the value token here: no
    // swap in. Above it, token0: everything is swapped in, and back out.
    let below = run(snapshot.clone(), &events, &follow(-40, -20)).unwrap();
    let above = run(snapshot, &events, &follow(40, 60)).unwrap();
    assert!(
        (below.campaigns[0].gas - 0.008).abs() < 1e-9,
        "{}",
        below.campaigns[0].gas
    );
    assert!(
        (above.campaigns[0].gas - 0.012).abs() < 1e-9,
        "{}",
        above.campaigns[0].gas
    );
    assert!(above.campaigns[0].amount_in > 0.99);
    // Two swaps at the 0.05% fee and nothing earned: about 0.1% lost.
    let loss = above.campaigns[0].result / above.campaigns[0].amount_in;
    assert!((-0.002..-0.0005).contains(&(loss + 0.012)), "{loss}");
    assert_conserved(&below);
    assert_conserved(&above);
}

/// When each campaign of a run opened, in hours after the start.
fn opened_hours(out: &Output) -> Vec<u64> {
    out.campaigns
        .iter()
        .map(|c| (c.opened_time - T0) / HOUR)
        .collect()
}

/// The tick falls by ten an hour for five hours and then settles: here the
/// volatile token is token1, priced in token0, so its price rose.
const A_RISE_THEN_QUIET: [i32; 14] = [100, 90, 80, 70, 60, 50, 51, 50, 51, 50, 51, 50, 51, 50];

#[test]
fn the_trend_gate_lets_a_campaign_start_only_in_its_long_timeframe() {
    let (snapshot, events) = history(&A_RISE_THEN_QUIET);
    let gated = |regime: Regime| {
        let settings = Settings {
            regime,
            ..around(FixedRule::Wait)
        };
        run(snapshot.clone(), &events, &settings).unwrap()
    };
    // No gate: in at the first look.
    assert_eq!(opened_hours(&gated(Regime::off()))[0], 2);

    // Up at least 25 ticks over three hours. The first look with three
    // hours of ten-minute buckets behind it is hour 5, which sees 100 to
    // 70; the position opens in the next block.
    let rising = Regime {
        trend_window: 3 * HOUR,
        trend_min_ticks: Some(25.0),
        ..Regime::off()
    };
    assert_eq!(opened_hours(&gated(rising))[0], 6);
    // It never rose 35 ticks in three hours.
    let steep = Regime {
        trend_min_ticks: Some(35.0),
        ..rising
    };
    assert!(gated(steep).campaigns.is_empty());
    // At most 10 ticks up: only once the rise is nearly out of the window,
    // at the look of hour 9.
    let calm = Regime {
        trend_window: 3 * HOUR,
        trend_max_ticks: Some(10.0),
        ..Regime::off()
    };
    assert_eq!(opened_hours(&gated(calm))[0], 10);

    // With token0 as the value token the volatile token is still token1,
    // and with token1 as the dollar the volatile one is token0: the same
    // ticks are then a falling price.
    let mirrored = |regime: Regime| {
        let settings = Settings {
            regime,
            dollar: Dollar::Value,
            ..around(FixedRule::Wait)
        };
        run(snapshot.clone(), &events, &settings).unwrap()
    };
    assert!(mirrored(rising).campaigns.is_empty());
    let falling = Regime {
        trend_window: 3 * HOUR,
        trend_max_ticks: Some(-25.0),
        ..Regime::off()
    };
    assert_eq!(opened_hours(&mirrored(falling))[0], 6);
    assert!(gated(falling).campaigns.is_empty());
}

#[test]
fn the_band_gate_asks_where_price_sits_between_its_low_and_its_high() {
    // The tick goes to 100, to 0, back to 20 and creeps up from there. The
    // volatile token's price falls as the tick rises.
    let targets = [100, 0, 20, 22, 24, 26, 28, 30, 32, 34];
    let (snapshot, events) = history(&targets);
    let gated = |band_min: Option<f64>, band_max: Option<f64>| {
        let settings = Settings {
            regime: Regime {
                band_window: 3 * HOUR,
                band_min,
                band_max,
                ..Regime::off()
            },
            ..around(FixedRule::Wait)
        };
        run(snapshot.clone(), &events, &settings).unwrap()
    };
    // The look of hour 5 is the first with the window behind it: the band
    // runs from tick 0 to 100 and the last close is 22, 0.78 of the way up
    // in price.
    assert_eq!(opened_hours(&gated(Some(0.7), None))[0], 6);
    // An hour later the high of 100 has left the window: price is at the
    // top tick of its band, the bottom of its price band, and stays there.
    assert_eq!(opened_hours(&gated(None, Some(0.3)))[0], 7);
    assert!(gated(Some(0.9), None).campaigns.is_empty());
}

#[test]
fn the_chop_gate_measures_how_straight_price_went() {
    // Five hours straight down the ticks, then back and forth.
    let targets = [10, 20, 30, 40, 50, 60, 50, 60, 50, 60, 50, 60, 50, 60];
    let (snapshot, events) = history(&targets);
    let gated = |min_efficiency: Option<f64>, max_efficiency: Option<f64>| {
        let settings = Settings {
            regime: Regime {
                chop_window: 4 * HOUR,
                min_efficiency,
                max_efficiency,
                ..Regime::off()
            },
            ..around(FixedRule::Wait)
        };
        run(snapshot.clone(), &events, &settings).unwrap()
    };
    // Four hours of ten-minute steps are behind the look of hour 6, and
    // they only went one way.
    assert_eq!(opened_hours(&gated(Some(0.9), None))[0], 7);
    // At hour 8 the window holds 30, 40, 50, 60 and back to 50: 20 ticks
    // made of 40 walked.
    assert_eq!(opened_hours(&gated(None, Some(0.6)))[0], 9);
}

#[test]
fn a_campaign_is_closed_when_the_trend_turns_against_it() {
    // Six quiet hours, then the tick jumps 35: the volatile token's price
    // fell that far.
    let (snapshot, events) = quiet_then_a_jump_to(40);
    let turning = Settings {
        regime: Regime {
            trend_window: 3 * HOUR,
            trend_min_ticks: Some(-20.0),
            exit_trend_min_ticks: Some(-20.0),
            ..Regime::off()
        },
        reposition: false,
        ..around(FixedRule::Wait)
    };
    let out = run(snapshot.clone(), &events, &turning).unwrap();
    let first = &out.campaigns[0];
    // In at the first look with three hours behind it.
    assert_eq!((first.opened_time - T0) / HOUR, 6);
    // The jump of hour 7 shows once its ten-minute bucket has ended, at
    // hour 8; the campaign is closed in the next block.
    assert_eq!(first.exit_reason, "trend_exit");
    assert_eq!((first.closed_time - T0) / HOUR, 9);
    // The same gate keeps it out while the fall is inside the window.
    assert!(opened_hours(&out)[1..].iter().all(|hour| *hour >= 12));
    assert_conserved(&out);

    // Without the exit it stays in.
    let staying = Settings {
        regime: Regime {
            exit_trend_min_ticks: None,
            ..turning.regime
        },
        ..turning.clone()
    };
    let out = run(snapshot.clone(), &events, &staying).unwrap();
    assert_ne!(out.campaigns[0].exit_reason, "trend_exit");

    // An exit on a rise does not fire on a fall.
    let other_way = Settings {
        regime: Regime {
            exit_trend_min_ticks: None,
            exit_trend_max_ticks: Some(20.0),
            ..turning.regime
        },
        ..turning
    };
    let out = run(snapshot, &events, &other_way).unwrap();
    assert_ne!(out.campaigns[0].exit_reason, "trend_exit");
}

#[test]
fn regime_settings_that_cannot_be_met_are_refused() {
    let (snapshot, events) = history(&CHOPPY);
    let refused = |regime: Regime| {
        let settings = Settings {
            regime,
            ..around(FixedRule::Wait)
        };
        match run(snapshot.clone(), &events, &settings) {
            Err(SimError::Settings(message)) => message,
            other => panic!("expected a refusal, got {other:?}"),
        }
    };
    let band = refused(Regime {
        band_min: Some(1.5),
        ..Regime::off()
    });
    assert!(band.contains("regime.band_min"), "{band}");
    let straight = refused(Regime {
        max_efficiency: Some(-0.1),
        ..Regime::off()
    });
    assert!(straight.contains("regime.max_efficiency"), "{straight}");
    let crossed = refused(Regime {
        trend_min_ticks: Some(10.0),
        trend_max_ticks: Some(-10.0),
        ..Regime::off()
    });
    assert!(crossed.contains("regime.trend_min_pct"), "{crossed}");
    let no_window = refused(Regime {
        chop_window: 0,
        max_efficiency: Some(0.2),
        ..Regime::off()
    });
    assert!(no_window.contains("regime.chop_window"), "{no_window}");
    // Windows of gates that are off are not looked at.
    let unused = Settings {
        regime: Regime {
            chop_window: 0,
            ..Regime::off()
        },
        ..around(FixedRule::Wait)
    };
    assert!(run(snapshot.clone(), &events, &unused).is_ok());
}

#[test]
fn the_longest_regime_window_counts_only_gates_that_are_set() {
    assert_eq!(Regime::off().longest_window(), 0);
    let trend = Regime {
        trend_window: 90 * DAY,
        exit_trend_max_ticks: Some(5.0),
        ..Regime::off()
    };
    assert_eq!(trend.longest_window(), 90 * DAY);
    let band = Regime {
        trend_window: 90 * DAY,
        band_window: 14 * DAY,
        band_max: Some(0.5),
        max_efficiency: Some(0.3),
        ..Regime::off()
    };
    assert_eq!(band.longest_window(), 14 * DAY);
}

// --- the random-entry twin ------------------------------------------------

#[test]
fn random_entries_are_fixed_by_the_seed_and_the_look() {
    let random = RandomEntry { seed: 7, rate: 0.1 };
    // The same look draws the same way every time.
    assert_eq!(random.allows(12_345), random.allows(12_345));
    // About one look in ten opens the gate.
    let opened = (0..100_000u64).filter(|&slot| random.allows(slot)).count();
    assert!((9_500..10_500).contains(&opened), "{opened}");
    // A rate of 1 always opens it.
    let always = RandomEntry { seed: 7, rate: 1.0 };
    assert!((0..1_000u64).all(|slot| always.allows(slot)));
    // Another seed draws otherwise.
    let other = RandomEntry { seed: 8, rate: 0.1 };
    let differ = (0..10_000u64)
        .filter(|&slot| random.allows(slot) != other.allows(slot))
        .count();
    assert!((1_400..2_200).contains(&differ), "{differ}");
}

#[test]
fn the_random_entry_twin_draws_only_when_a_campaign_starts() {
    let (history, all) = month();
    let base = all[0].clone();
    let with = |random_entry: Option<RandomEntry>| {
        let settings = Settings {
            random_entry,
            ..base.clone()
        };
        run(history.snapshot.state.clone(), &history.events, &settings).unwrap()
    };
    let plain = with(None);
    assert!(plain.campaigns.len() >= 2, "{}", plain.campaigns.len());

    // A gate that always opens changes nothing.
    assert_eq!(with(Some(RandomEntry { seed: 3, rate: 1.0 })), plain);

    // A rare gate starts campaigns later, and the same seed again gives the
    // same run.
    let rare = with(Some(RandomEntry {
        seed: 3,
        rate: 0.05,
    }));
    assert_eq!(
        with(Some(RandomEntry {
            seed: 3,
            rate: 0.05
        })),
        rare
    );
    assert!(rare.campaigns.len() <= plain.campaigns.len());
    if let (Some(first), Some(plain_first)) = (rare.campaigns.first(), plain.campaigns.first()) {
        assert!(first.opened_time >= plain_first.opened_time);
    }
    // Other seeds start them at other times.
    let opened =
        |out: &Output| -> Vec<u64> { out.campaigns.iter().map(|c| c.opened_time).collect() };
    let seeds: std::collections::BTreeSet<Vec<u64>> = (0..8)
        .map(|seed| opened(&with(Some(RandomEntry { seed, rate: 0.05 }))))
        .collect();
    assert!(seeds.len() > 1, "eight seeds opened at the same times");

    // Fed block by block, as paper mode is, it decides as the replay does.
    let settings = Settings {
        random_entry: Some(RandomEntry {
            seed: 3,
            rate: 0.05,
        }),
        ..base.clone()
    };
    let mut stream = Stream::start(history.snapshot.state.clone(), &settings).unwrap();
    feed(&mut stream, &history.events, settings.trade_to);
    assert_eq!(stream.finish().unwrap(), rare);
}

#[test]
fn a_random_entry_rate_outside_its_range_is_refused() {
    let (history, all) = month();
    for rate in [0.0, -0.1, 1.5, f64::NAN] {
        let settings = Settings {
            random_entry: Some(RandomEntry { seed: 1, rate }),
            ..all[0].clone()
        };
        let err = run(history.snapshot.state.clone(), &history.events, &settings).unwrap_err();
        assert!(err.to_string().contains("entry.random.rate"), "{err}");
    }
}

// --- the stream and the steps: the seam to the executor --------------------

use crate::engine::Stream;

/// The synthetic month of `a_simulated_month_runs_under_every_rule_and_adds_up`
/// with every patience rule, as settings and history.
fn month() -> (lpbot_data::synth::SynthHistory, Vec<Settings>) {
    let config = SynthConfig {
        days: 6,
        swaps_per_day: 240,
        ..Default::default()
    };
    let pool = lpbot_data::backfill::PoolRef {
        address: alloy_primitives::Address::repeat_byte(1),
        token0: alloy_primitives::Address::repeat_byte(2),
        token1: alloy_primitives::Address::repeat_byte(3),
    };
    let history = generate(&config, pool).unwrap();
    let base = Settings {
        decimals0: 6,
        capital: U256::from(5u128 * 10u128.pow(18)),
        trade_from: config.start.start() + 2 * 86_400,
        trade_to: config.start.start() + 6 * 86_400,
        lookbacks: vec![DAY, 2 * DAY],
        ..settings(FixedRule::Wait)
    };
    let all = [FixedRule::Wait, FixedRule::Flip, FixedRule::Close]
        .into_iter()
        .map(|rule| Settings {
            policy: Policy::Fixed(rule),
            ..base.clone()
        })
        .collect();
    (history, all)
}

/// The replay of the synthetic month with `settings`.
fn run_month(history: &lpbot_data::synth::SynthHistory, settings: &Settings) -> Output {
    run(history.snapshot.state.clone(), &history.events, settings).unwrap()
}

/// Feeds `events` to a stream, ending each block as a follower that knows
/// the block is complete would, and stopping where the replay stops.
fn feed(stream: &mut Stream<'_>, events: &[TimedEvent], trade_to: u64) {
    for (i, event) in events.iter().enumerate() {
        if event.time >= trade_to || stream.stopped() {
            break;
        }
        stream.push(event).unwrap();
        if events
            .get(i + 1)
            .is_none_or(|next| next.block != event.block)
        {
            stream.end_block().unwrap();
        }
    }
}

#[test]
fn a_stream_fed_block_by_block_decides_exactly_as_the_replay_does() {
    let (history, all) = month();
    // Whether an action is filled before or after its block's events, a
    // block ends the same way in a stream and in a replay.
    let both: Vec<Settings> = all
        .iter()
        .flat_map(|s| [Fill::BlockStart, Fill::BlockEnd].map(|fill| Settings { fill, ..s.clone() }))
        .collect();
    let fills_differ = both
        .chunks(2)
        .any(|pair| run_month(&history, &pair[0]) != run_month(&history, &pair[1]));
    assert!(fills_differ, "the two fills trade the month differently");
    for s in &both {
        let replay = run(history.snapshot.state.clone(), &history.events, s).unwrap();
        assert!(!replay.campaigns.is_empty() && !replay.steps.is_empty());

        // Every block ended as it completes.
        let mut stream = Stream::start(history.snapshot.state.clone(), s).unwrap();
        feed(&mut stream, &history.events, s.trade_to);
        assert_eq!(stream.finish().unwrap(), replay, "{:?}", s.policy);

        // Half the history, then a copy fed the rest: the original kept
        // only what was final, the copy went on, and both decide alike.
        let half = history.events.len() / 2;
        let cut = history.events[half].block;
        let split = history.events.partition_point(|e| e.block < cut);
        let mut base = Stream::start(history.snapshot.state.clone(), s).unwrap();
        feed(&mut base, &history.events[..split], s.trade_to);
        let mut head = base.clone();
        feed(&mut head, &history.events[split..], s.trade_to);
        assert_eq!(head.finish().unwrap(), replay, "{:?}", s.policy);
        feed(&mut base, &history.events[split..], s.trade_to);
        assert_eq!(base.finish().unwrap(), replay, "{:?}", s.policy);
    }
}

/// What a live run holds against the chain: the stream's pool is the
/// replica of the chain's events alone, whatever the engine traded on it.
#[test]
fn a_streams_pool_is_what_the_chains_events_alone_make_it() {
    let (history, all) = month();
    let s = &all[0];
    let mut stream = Stream::start(history.snapshot.state.clone(), s).unwrap();
    let mut replica = Pool::from_snapshot(history.snapshot.state.clone());
    assert_eq!(
        stream.pool_state(),
        (
            replica.sqrt_price_x96(),
            replica.tick(),
            replica.liquidity()
        )
    );
    let mut moved = false;
    for (i, event) in history.events.iter().enumerate() {
        if event.time >= s.trade_to {
            break;
        }
        stream.push(event).unwrap();
        let before = replica.sqrt_price_x96();
        replica
            .apply_event(&event.event, Replay::Tolerant, &mut ())
            .unwrap();
        moved |= replica.sqrt_price_x96() != before;
        if history
            .events
            .get(i + 1)
            .is_none_or(|next| next.block != event.block)
        {
            stream.end_block().unwrap();
        }
        assert_eq!(
            stream.pool_state(),
            (
                replica.sqrt_price_x96(),
                replica.tick(),
                replica.liquidity()
            ),
            "after the event at block {} log {}",
            event.block,
            event.log_index
        );
        assert_eq!(stream.last(), (event.time, event.block));
    }
    assert!(moved, "the price moved");
    assert!(
        !stream.steps().is_empty(),
        "the engine traded, and its trades left the replica as the chain's events make it"
    );
}

#[test]
fn a_stream_stops_where_the_replay_stops_for_an_agent() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    // One decision, then a look without one: the run stops there.
    let s = agent(vec![decision(T0, AgentAction::StayOut, 2 * HOUR)]);
    let replay = run(snapshot.clone(), &events, &s).unwrap();
    assert!(replay.pending.is_some());
    let mut stream = Stream::start(snapshot, &s).unwrap();
    for event in &events {
        stream.push(event).unwrap();
    }
    assert!(stream.stopped());
    assert_eq!(stream.finish().unwrap(), replay);
}

#[test]
fn every_change_to_the_position_is_recorded_as_a_step() {
    let (history, all) = month();
    for s in &all {
        let out = run(history.snapshot.state.clone(), &history.events, s).unwrap();
        let unit = 10f64.powi(i32::from(s.decimals1));
        let mut open: Option<(i32, i32, u128)> = None;
        for campaign in &out.campaigns {
            let steps: Vec<_> = out
                .steps
                .iter()
                .filter(|r| r.campaign == campaign.id)
                .collect();
            // A campaign starts with a mint of the value token alone, in
            // its own range, for what it put in.
            let first = steps.first().expect("a campaign has steps");
            assert_eq!(first.action, "open");
            assert_eq!(first.block, campaign.opened_block);
            let lpbot_core::Step::Mint {
                tick_lower,
                tick_upper,
                amount0,
                amount1,
                ..
            } = first.step
            else {
                panic!("a campaign opens with a mint: {first:?}");
            };
            assert_eq!(
                (tick_lower, tick_upper),
                (campaign.tick_lower, campaign.tick_upper)
            );
            let value = match s.value {
                Token::Zero => (amount0, amount1),
                Token::One => (amount1, amount0),
            };
            assert!(value.1.is_zero(), "one-sided: {first:?}");
            assert!((to_f64(value.0) / unit - campaign.amount_in).abs() < 1e-9);
            // Every burn takes out exactly what the mint before it put in,
            // and the last step is at the campaign's close.
            for record in &steps {
                assert!(record.block >= campaign.opened_block);
                assert!(record.block <= campaign.closed_block);
                match record.step {
                    lpbot_core::Step::Mint {
                        tick_lower,
                        tick_upper,
                        liquidity,
                        ..
                    } => {
                        assert!(open.is_none(), "one position at a time");
                        assert!(liquidity > 0);
                        open = Some((tick_lower, tick_upper, liquidity));
                    }
                    lpbot_core::Step::Burn {
                        tick_lower,
                        tick_upper,
                        liquidity,
                        ..
                    } => {
                        assert_eq!(open.take(), Some((tick_lower, tick_upper, liquidity)));
                    }
                    lpbot_core::Step::Swap { amount_in, .. } => {
                        assert!(!amount_in.is_zero());
                    }
                }
            }
            assert_eq!(steps.last().unwrap().block, campaign.closed_block);
        }
        assert!(open.is_none(), "every position is taken out by the end");
        // Steps are in chain order.
        assert!(out.steps.windows(2).all(|w| w[0].block <= w[1].block));
    }
}

// --- the campaign diagnostics (E6) ----------------------------------------

use lpbot_core::metrics::{tenor_days, ticks_to_log_price};
use lpbot_data::odds::TickBuckets;
use lpbot_data::zone_map::{zone_stats, PathPoint};
use lpbot_venues::uniswap_v3::full_math::mul_div;
use lpbot_venues::uniswap_v3::liquidity_amounts::get_amounts_for_liquidity;
use lpbot_venues::uniswap_v3::Q96;

/// The price signals and the price path as the engine has them when it
/// acts at the first event of `block`: every swap of the blocks before it.
fn seen_before(events: &[TimedEvent], block: u64, step: u64) -> (TickBuckets, Vec<PathPoint>) {
    let mut buckets = TickBuckets::new(step);
    let mut path = Vec::new();
    for event in events.iter().filter(|e| e.block < block) {
        if let PoolEvent::Swap(swap) = &event.event {
            buckets.push(event.time, swap.tick);
            path.push(PathPoint {
                time: event.time,
                tick: swap.tick,
                volume1: to_f64(swap.amount1.unsigned_abs()),
                liquidity: swap.liquidity as f64,
            });
        }
    }
    (buckets, path)
}

#[test]
fn every_campaign_on_a_simulated_history_carries_its_diagnostics() {
    let (history, all) = month();
    let events = &history.events;
    for s in &all {
        let out = run(history.snapshot.state.clone(), events, s).unwrap();
        assert!(!out.campaigns.is_empty());
        let fee = f64::from(history.snapshot.state.fee_pips) / 1e6;
        let longest = s.lookbacks.iter().copied().max().unwrap();
        let (mut vols, mut zone_ivs, mut lives) = (0, 0, 0);
        for c in &out.campaigns {
            // Price and swaps, fees and gas add up to the result.
            assert!(
                (c.price_result + c.fees - c.gas - c.result).abs() < 1e-12,
                "{c:?}"
            );
            match c.theta_share {
                Some(share) => {
                    assert!((0.0..=1.0).contains(&share), "{c:?}");
                    assert!((share - c.fees / (c.fees + c.price_result.abs())).abs() < 1e-12);
                }
                None => assert!(c.fees == 0.0 && c.price_result == 0.0, "{c:?}"),
            }
            assert!(c.delta_hedge_pnl.is_finite());

            // The volatility at entry is the one ranges are sized by, from
            // the same function on the same history, in log price.
            let (buckets, path) = seen_before(events, c.opened_block, s.signal_step);
            let entry = buckets
                .daily_vol_ticks(c.opened_time, s.vol_window)
                .map(ticks_to_log_price);
            assert_eq!(c.entry_vol_per_day, entry, "{c:?}");
            assert_eq!(
                c.tenor_days,
                entry.and_then(|vol| tenor_days(c.tick_upper - c.tick_lower, vol))
            );
            // The zone's fee-implied volatility as the zone map measures it,
            // over the longest lookback, at entry.
            let iv = zone_stats(
                &path,
                c.tick_lower,
                c.tick_upper,
                c.opened_time - longest,
                c.opened_time,
            )
            .implied_vol(fee);
            assert_eq!(c.entry_zone_iv, iv, "{c:?}");
            // The campaign's own volatility, over its life. One closed at the
            // window's end is closed after the last block's events.
            let closed = if c.exit_reason == "window_end" {
                c.closed_block + 1
            } else {
                c.closed_block
            };
            let (buckets, _) = seen_before(events, closed, s.signal_step);
            let life = buckets
                .realized_vol_ticks(c.closed_time, c.closed_time - c.opened_time, 2)
                .map(ticks_to_log_price);
            assert_eq!(c.campaign_vol_per_day, life, "{c:?}");

            vols += usize::from(c.entry_vol_per_day.is_some());
            zone_ivs += usize::from(c.entry_zone_iv.is_some());
            lives += usize::from(c.campaign_vol_per_day.is_some());
        }
        // Two days of history before trading: every entry has its
        // volatility, and ranges price sat in have a fee-implied one.
        assert_eq!(vols, out.campaigns.len(), "{:?}", s.policy);
        assert!(zone_ivs > 0 && lives > 0, "{:?}", s.policy);
        // The volatilities are of a few percent a day, as the pool is made,
        // and every tenor is a number of days.
        for c in &out.campaigns {
            for vol in [c.entry_vol_per_day, c.campaign_vol_per_day]
                .into_iter()
                .flatten()
            {
                assert!(vol > 0.0 && vol < 0.5, "{vol}");
            }
            assert!(c.tenor_days.is_some_and(|t| t.is_finite() && t > 0.0));
        }
    }
}

/// A one-sided campaign in the dollar token whose range price runs through
/// and past as ETH falls, in both token orders: the dollar as token0, where
/// ETH falling is the tick rising, and as token1, where it is the tick
/// falling.
fn falling_through(dollar_is_token0: bool) -> Output {
    let ticks: [i32; 8] = [5, 6, -4, -8, -12, -16, -30, -50];
    let path: Vec<i32> = if dollar_is_token0 {
        ticks.iter().map(|t| -t).collect()
    } else {
        ticks.to_vec()
    };
    let (snapshot, events) = history(&path);
    let s = Settings {
        value: if dollar_is_token0 {
            Token::Zero
        } else {
            Token::One
        },
        dollar: Dollar::Value,
        ..settings(FixedRule::Wait)
    };
    run(snapshot, &events, &s).unwrap()
}

#[test]
fn the_delta_hedge_of_a_dollar_range_below_the_price_gains_as_eth_falls() {
    for dollar_is_token0 in [true, false] {
        let out = falling_through(dollar_is_token0);
        assert_eq!(out.campaigns.len(), 1);
        let c = &out.campaigns[0];
        let range = if dollar_is_token0 { (0, 20) } else { (-20, 0) };
        assert_eq!((c.tick_lower, c.tick_upper), range);
        assert_eq!(c.exit_reason, "window_end");
        // The position bought ETH on the way down and lost on it...
        assert!(c.price_result < 0.0, "{c:?}");
        // ...and the short of the ETH it held gained, less than price took:
        // it was sized at each step's start, while the position kept buying.
        assert!(c.delta_hedge_pnl > 0.0, "{c:?}");
        assert!(c.delta_hedge_pnl < -c.price_result, "{c:?}");
        assert_conserved(&out);
    }
    // The two token orders are mirror images and give the same figures.
    let (a, b) = (falling_through(true), falling_through(false));
    let (a, b) = (&a.campaigns[0], &b.campaigns[0]);
    assert!((a.delta_hedge_pnl - b.delta_hedge_pnl).abs() < 1e-15);
    assert!((a.price_result - b.price_result).abs() < 1e-15);
}

#[test]
fn the_delta_hedge_shorts_the_exact_amount_held_at_each_signal_step() {
    // The dollar as token1: the position holds token0 (ETH) below the
    // price. Blocks are an hour apart, longer than the signal step, so the
    // short is sized again at every block end, on the tick its swap left.
    let out = falling_through(false);
    let c = &out.campaigns[0];
    let liquidity = out
        .steps
        .iter()
        .find_map(|r| match r.step {
            lpbot_core::Step::Mint { liquidity, .. } => Some(liquidity),
            _ => None,
        })
        .unwrap();
    let sqrt = |tick: i32| get_sqrt_ratio_at_tick(tick).unwrap();
    // Token0 is worth sqrtPrice² / 2^192 of token1, rounded down.
    let worth = |amount: U256, tick: i32| {
        mul_div(mul_div(amount, sqrt(tick), Q96).unwrap(), sqrt(tick), Q96).unwrap()
    };
    let held = |tick: i32| {
        get_amounts_for_liquidity(sqrt(tick), sqrt(-20), sqrt(0), liquidity)
            .unwrap()
            .0
    };
    // Opened at hour 2 on tick 5, holding no ETH; sized at the end of
    // hours 3 to 8, each short bought back at the next hour's end, and the
    // last at the close, on the same tick.
    let ticks = [-4, -8, -12, -16, -30, -50];
    let mut gained = U256::ZERO;
    for pair in ticks.windows(2) {
        let short = held(pair[0]);
        gained += worth(short, pair[0]) - worth(short, pair[1]);
    }
    let expected = to_f64(gained) / 1e18;
    assert!(expected > 0.0);
    assert_eq!(c.delta_hedge_pnl, expected);
}

#[test]
fn with_eth_as_the_value_token_the_hedge_shorts_the_dollars_held() {
    // ETH as the value token, the range above ETH's price: the position
    // sells ETH for dollars as ETH rises through it, and the hedge, a short
    // of those dollars, gains as ETH keeps rising. The dollar as token0
    // (ETH rising is the tick falling) and as token1 (the tick rising).
    for dollar_is_token0 in [true, false] {
        let ticks: [i32; 8] = [5, 6, -4, -8, -12, -16, -30, -50];
        let path: Vec<i32> = if dollar_is_token0 {
            ticks.to_vec()
        } else {
            ticks.iter().map(|t| -t).collect()
        };
        let (snapshot, events) = history(&path);
        let s = Settings {
            value: if dollar_is_token0 {
                Token::One
            } else {
                Token::Zero
            },
            dollar: Dollar::Other,
            ..settings(FixedRule::Wait)
        };
        let out = run(snapshot, &events, &s).unwrap();
        // ETH did rise in dollars.
        assert!(out.summary.hold_value_pct_usd > 0.0);
        let c = &out.campaigns[0];
        assert!(c.price_result < 0.0, "{c:?}");
        assert!(
            c.delta_hedge_pnl > 0.0 && c.delta_hedge_pnl < -c.price_result,
            "{c:?}"
        );
    }
}

#[test]
fn a_range_price_never_reaches_has_nothing_to_hedge() {
    // Price runs up away from the first range (-20, 0) and stays there.
    let (snapshot, events) = history(&[5, 6, 60, 61, 62, 63, 64, 65]);
    let still = Settings {
        reposition: false,
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &still).unwrap();
    let c = &out.campaigns[0];
    assert_eq!(c.delta_hedge_pnl, 0.0);
    assert_eq!(c.fees, 0.0);
    // At most the unit the pool rounds a mint up by; gas is free here.
    assert!(c.price_result.abs() < 1e-15, "{c:?}");
    assert_eq!(c.theta_share.unwrap_or(0.0), 0.0);
    // Without a day of history before it, no volatility and no tenor; with
    // the range never visited, no fee-implied volatility.
    assert_eq!(c.entry_vol_per_day, None);
    assert_eq!(c.tenor_days, None);
    assert_eq!(c.entry_zone_iv, None);
    // Over the campaign's six hours there are steps enough.
    assert!(c.campaign_vol_per_day.is_some());
}

/// Another pool of the test pair, with `fee` pips, `spacing` and `base`
/// liquidity between ticks -10,000 and 10,000, moved to each target tick in
/// the same blocks as [`history`] moves the run's pool, and then by
/// `extra` swaps as (block number, target tick).
fn route_pool(
    fee: u32,
    spacing: i32,
    base: u128,
    targets: &[i32],
    extra: &[(u64, i32)],
) -> Arc<RoutePool> {
    let mut pool = Pool::new(fee, spacing);
    pool.initialize(get_sqrt_ratio_at_tick(0).unwrap()).unwrap();
    pool.mint(-10_000, 10_000, base).unwrap();
    let snapshot = pool.snapshot();
    let huge = I256::try_from(10u128.pow(32)).unwrap();
    let mut moves: Vec<(u64, i32)> = targets
        .iter()
        .enumerate()
        .map(|(i, target)| (1_000 + 300 * (i as u64 + 1), *target))
        .collect();
    moves.extend_from_slice(extra);
    moves.sort_by_key(|(block, _)| *block);
    let mut events = Vec::new();
    for (i, (block, target)) in moves.into_iter().enumerate() {
        let limit = get_sqrt_ratio_at_tick(target).unwrap();
        let zero_for_one = limit < pool.sqrt_price_x96();
        let amounts = pool.swap(zero_for_one, huge, limit, &mut ()).unwrap();
        events.push(TimedEvent {
            block,
            time: T0 + (block - 1_000) * HOUR / 300,
            log_index: 100 + i as u32,
            event: PoolEvent::Swap(SwapEvent {
                amount0: amounts.amount0,
                amount1: amounts.amount1,
                sqrt_price_x96: pool.sqrt_price_x96(),
                liquidity: pool.liquidity(),
                tick: pool.tick(),
            }),
        });
    }
    Arc::new(RoutePool {
        name: format!("route {fee}"),
        snapshot,
        events,
    })
}

/// The stop on [`THERE_AND_BACK`]: the campaign is closed holding the other
/// token and swaps it back, with `routes` to swap through.
fn stopped_with(routes: Vec<Arc<RoutePool>>) -> Output {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let stop = Settings {
        max_loss_pct: Some(0.2),
        routes,
        ..settings(FixedRule::Wait)
    };
    run(snapshot, &events, &stop).unwrap()
}

/// What the swap that closed the first campaign got back.
fn closing_swap_out(out: &Output) -> U256 {
    out.steps
        .iter()
        .rev()
        .find_map(|record| match record.step {
            lpbot_core::Step::Swap { amount_out, .. } => Some(amount_out),
            _ => None,
        })
        .expect("the close swaps")
}

#[test]
fn a_swap_goes_through_whichever_pool_of_the_pair_gives_most() {
    let own = stopped_with(Vec::new());
    assert_eq!(own.campaigns[0].exit_reason, "stop_loss");
    // A deeper pool at a lower fee, priced as the run's pool is, gives more:
    // the close is cheaper and nothing else about the campaign changes.
    let deep = route_pool(100, 1, 10 * DEEP, &THERE_AND_BACK, &[]);
    let routed = stopped_with(vec![Arc::clone(&deep)]);
    assert!(closing_swap_out(&routed) > closing_swap_out(&own));
    assert!(routed.campaigns[0].result > own.campaigns[0].result);
    assert_eq!(
        routed.campaigns[0].closed_block,
        own.campaigns[0].closed_block
    );
    assert_eq!(routed.campaigns[0].fees, own.campaigns[0].fees);
    assert_conserved(&routed);
    // A thinner pool at a higher fee gives less: the run's own pool takes
    // the swap, exactly as without a route.
    let thin = route_pool(10_000, 200, DEEP / 10, &THERE_AND_BACK, &[]);
    let passed_over = stopped_with(vec![thin, Arc::clone(&deep)]);
    assert_eq!(closing_swap_out(&passed_over), closing_swap_out(&routed));
    let thin_only = stopped_with(vec![route_pool(
        10_000,
        200,
        DEEP / 10,
        &THERE_AND_BACK,
        &[],
    )]);
    assert_eq!(thin_only.summary, own.summary);
}

#[test]
fn a_route_is_quoted_as_it_stands_before_the_block_the_swap_lands_in() {
    let own = stopped_with(Vec::new());
    let closed = own.campaigns[0].closed_block;
    let deep = route_pool(100, 1, 10 * DEEP, &THERE_AND_BACK, &[]);
    // A swap in the route pool in the block the close lands in, after the
    // run's own events there, would have priced the other token far higher;
    // the close does not see it.
    let jumped = route_pool(100, 1, 10 * DEEP, &THERE_AND_BACK, &[(closed, 2_000)]);
    assert_eq!(
        closing_swap_out(&stopped_with(vec![jumped])),
        closing_swap_out(&stopped_with(vec![deep]))
    );
    // One a block earlier is seen.
    let earlier = route_pool(100, 1, 10 * DEEP, &THERE_AND_BACK, &[(closed - 1, 2_000)]);
    assert!(
        closing_swap_out(&stopped_with(vec![earlier]))
            > closing_swap_out(&stopped_with(vec![route_pool(
                100,
                1,
                10 * DEEP,
                &THERE_AND_BACK,
                &[]
            )]))
    );
}

#[test]
fn a_pool_without_a_dollar_is_counted_in_its_value_token_with_dollars_beside_it() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let counted = run(snapshot.clone(), &events, &settings(FixedRule::Wait)).unwrap();
    // The value token priced in dollars by another pool: $2,000 as trading
    // starts, $2,500 from the fifth hour.
    let reference = UsdReference {
        from: "reference".into(),
        points: vec![(T0 - HOUR, 2_000.0), (T0 + 5 * HOUR, 2_500.0)],
    };
    let neither = Settings {
        dollar: Dollar::Neither,
        usd_reference: Some(Arc::new(reference)),
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot.clone(), &events, &neither).unwrap();
    let s = &out.summary;
    // The result in the value token does not depend on the dollar.
    assert_eq!(s.result_pct, counted.summary.result_pct);
    assert_eq!(out.campaigns, counted.campaigns);
    assert!((s.start_usd - s.start_capital * 2_000.0).abs() < 1e-9);
    assert!((s.end_usd - s.end_capital * 2_500.0).abs() < 1e-9);
    assert!((s.hold_value_pct_usd - 25.0).abs() < 1e-9);
    for row in &out.series {
        let usd = if row.time >= T0 + 5 * HOUR {
            2_500.0
        } else {
            2_000.0
        };
        assert!((row.equity_usd - row.equity * usd).abs() < 1e-9);
    }
    // Without a reference price the dollar figures are empty.
    let unpriced = Settings {
        dollar: Dollar::Neither,
        ..settings(FixedRule::Wait)
    };
    let out = run(snapshot, &events, &unpriced).unwrap();
    assert!(out.summary.start_usd.is_nan() && out.summary.result_pct_usd.is_nan());
    assert_eq!(out.summary.result_pct, counted.summary.result_pct);
}

#[test]
fn without_a_dollar_prices_are_counted_in_the_value_token() {
    for value in [Token::Zero, Token::One] {
        assert_eq!(Dollar::Neither.numeraire(value), value);
        assert_eq!(Dollar::Value.numeraire(value), value);
        assert_eq!(Dollar::Other.numeraire(value), value.other());
    }
    let reference = UsdReference {
        from: String::new(),
        points: vec![(10, 1.0), (20, 2.0)],
    };
    assert_eq!(reference.at(0), Some(1.0));
    assert_eq!(reference.at(19), Some(1.0));
    assert_eq!(reference.at(20), Some(2.0));
    assert_eq!(
        UsdReference {
            from: String::new(),
            points: Vec::new()
        }
        .at(5),
        None
    );
}

// --- when an action is filled within its block (`sim.fill`) -----------------

/// The deep pool, and a swap to each target tick in its block, in the order
/// given: blocks 12 seconds apart, block 1,000 at `T0`. A block not named
/// has no event of the pool.
fn history_at(moves: &[(u64, i32)]) -> (PoolSnapshot, Vec<TimedEvent>) {
    let mut pool = Pool::new(500, 10);
    pool.initialize(get_sqrt_ratio_at_tick(0).unwrap()).unwrap();
    pool.mint(-10_000, 10_000, DEEP).unwrap();
    let snapshot = pool.snapshot();
    let huge = I256::try_from(10u128.pow(32)).unwrap();
    let mut events = Vec::new();
    for (log_index, (block, target)) in moves.iter().enumerate() {
        let limit = get_sqrt_ratio_at_tick(*target).unwrap();
        let zero_for_one = limit < pool.sqrt_price_x96();
        let amounts = pool.swap(zero_for_one, huge, limit, &mut ()).unwrap();
        events.push(TimedEvent {
            block: *block,
            time: T0 + (block - 1_000) * 12,
            log_index: log_index as u32,
            event: PoolEvent::Swap(SwapEvent {
                amount0: amounts.amount0,
                amount1: amounts.amount1,
                sqrt_price_x96: pool.sqrt_price_x96(),
                liquidity: pool.liquidity(),
                tick: pool.tick(),
            }),
        });
    }
    (snapshot, events)
}

/// A run that looks, decides and samples at every block.
fn every_block(fill: Fill) -> Settings {
    Settings {
        fill,
        check_every: 12,
        decide_every: 12,
        series_every: 12,
        ..settings(FixedRule::Wait)
    }
}

/// The pool price on `tick`, as the steps record it.
fn price_on(tick: i32) -> U256 {
    get_sqrt_ratio_at_tick(tick).unwrap()
}

/// The records of the first campaign's steps of one action.
fn steps_of<'a>(out: &'a Output, action: &str) -> Vec<&'a lpbot_core::StepRecord> {
    out.steps
        .iter()
        .filter(|record| record.campaign == 1 && record.action == action)
        .collect()
}

#[test]
fn a_stop_is_filled_at_its_decision_price_or_at_the_price_the_next_block_ends_at() {
    // In (-20, 0) from block 1,001. Block 1,002 leaves price at -50, about
    // 0.4% under what went in: the stop is decided there. The next block
    // gaps to -500.
    let (snapshot, events) = history_at(&[
        (1_000, 5),
        (1_001, 6),
        (1_002, -50),
        (1_003, -500),
        (1_004, -499),
    ]);
    let stop = |fill| Settings {
        max_loss_pct: Some(0.2),
        ..every_block(fill)
    };
    let start = run(snapshot.clone(), &events, &stop(Fill::BlockStart)).unwrap();
    let end = run(snapshot, &events, &stop(Fill::BlockEnd)).unwrap();
    for out in [&start, &end] {
        let first = &out.campaigns[0];
        assert_eq!(first.exit_reason, "stop_loss");
        assert_eq!((first.tick_lower, first.tick_upper), (-20, 0));
        // Decided at the end of block 1,002; it lands in the next block
        // either way.
        assert_eq!(first.closed_block, 1_003);
        assert_eq!(first.closed_time, T0 + 3 * 12);
        assert_conserved(out);
    }
    // Before that block's events the pool is as the decision saw it: the
    // fill is the decision's price, and the gap costs nothing.
    let closing = steps_of(&start, "close");
    assert!(closing.iter().all(|r| r.block == 1_003));
    assert!(closing.iter().all(|r| r.sqrt_price_x96 == price_on(-50)));
    let loss = start.campaigns[0].result / start.campaigns[0].amount_in;
    assert!((-0.005..-0.003).contains(&loss), "{loss}");
    // After them it is the price the block ended at: about 4.8% under the
    // range's middle at -10, and the swap's fee.
    let closing = steps_of(&end, "close");
    assert!(closing.iter().all(|r| r.block == 1_003));
    assert!(closing.iter().all(|r| r.sqrt_price_x96 == price_on(-500)));
    let loss = end.campaigns[0].result / end.campaigns[0].amount_in;
    assert!((-0.052..-0.045).contains(&loss), "{loss}");
    assert!(closing_swap_out(&end) < closing_swap_out(&start));
}

#[test]
fn a_fill_after_the_blocks_events_moves_with_the_latency_to_the_end_of_the_right_block() {
    // The stop is decided at the end of block 2,000. After it the pool has
    // events in blocks 2,001, 2,003, 2,012 (two of them) and 2,013, and none
    // in between.
    for (latency, lands_in, before, after) in [
        // Due in 2,001, which has an event.
        (1, 2_001, -50, -60),
        // Due in 2,002, which has none: the next block that has one.
        (2, 2_003, -60, -70),
        // Due in 2,012, eight empty blocks after 2,003: after both its swaps.
        (12, 2_012, -70, -100),
    ] {
        let (snapshot, events) = history_at(&[
            (1_000, 5),
            // The entry, decided at the end of block 1,000, lands here.
            (1_000 + latency, 6),
            (2_000, -50),
            (2_001, -60),
            (2_003, -70),
            (2_012, -90),
            (2_012, -100),
            (2_013, -110),
        ]);
        let stop = |fill| Settings {
            max_loss_pct: Some(0.2),
            latency_blocks: latency,
            ..every_block(fill)
        };
        let end = run(snapshot.clone(), &events, &stop(Fill::BlockEnd)).unwrap();
        let first = &end.campaigns[0];
        assert_eq!(first.exit_reason, "stop_loss", "latency {latency}");
        assert_eq!(first.opened_block, 1_000 + latency);
        assert_eq!(first.closed_block, lands_in, "latency {latency}");
        let closing = steps_of(&end, "close");
        assert!(!closing.is_empty());
        assert!(
            closing
                .iter()
                .all(|r| r.block == lands_in && r.sqrt_price_x96 == price_on(after)),
            "latency {latency}: {closing:?}"
        );
        assert_conserved(&end);

        // Filled before that block's events, the same block gives the
        // state the last block with an event left: the decision's own when
        // there was none in between, whatever the latency.
        let start = run(snapshot, &events, &stop(Fill::BlockStart)).unwrap();
        assert_eq!(start.campaigns[0].closed_block, lands_in);
        assert!(
            steps_of(&start, "close")
                .iter()
                .all(|r| r.block == lands_in && r.sqrt_price_x96 == price_on(before)),
            "latency {latency}"
        );
    }
}

#[test]
fn an_entry_filled_after_the_blocks_events_lands_behind_its_swaps() {
    // The entry into (-20, 0) is decided at the end of block 1,000. In the
    // block it lands in, price goes down through the range and back above.
    let (snapshot, events) = history_at(&[
        (1_000, 5),
        (1_001, -30),
        (1_001, 8),
        (1_002, 9),
        (1_003, 10),
    ]);
    let start = run(snapshot.clone(), &events, &every_block(Fill::BlockStart)).unwrap();
    let end = run(snapshot, &events, &every_block(Fill::BlockEnd)).unwrap();
    for (out, price) in [(&start, 5), (&end, 8)] {
        let first = &out.campaigns[0];
        assert_eq!((first.tick_lower, first.tick_upper), (-20, 0));
        assert_eq!(first.opened_block, 1_001);
        let mint = steps_of(out, "open");
        assert_eq!(mint.len(), 1);
        assert!(matches!(mint[0].step, lpbot_core::Step::Mint { .. }));
        assert_eq!(mint[0].block, 1_001);
        assert_eq!(mint[0].sqrt_price_x96, price_on(price));
        assert_conserved(out);
    }
    // In place before the block's swaps, the range is paid for both passes;
    // behind them it earns nothing, and nothing later reaches it.
    assert!(start.campaigns[0].fees > 0.0);
    assert_eq!(end.campaigns[0].fees, 0.0);
    // The block's own row shows the position as the fill left it.
    let row = |out: &Output| {
        out.series
            .iter()
            .find(|r| r.block == 1_001)
            .cloned()
            .unwrap()
    };
    assert_eq!(row(&end).state, "resting");
    assert_eq!(row(&end).fees, 0.0);
    assert!(row(&start).fees > 0.0);

    // A block that ends inside the range leaves a one-sided entry nothing
    // to open: behind its swaps the entry is not made, and the run looks
    // again from there. Before them it went in and the swap filled it.
    let (snapshot, events) = history_at(&[
        (1_000, 5),
        (1_001, -10),
        (1_002, -9),
        (1_003, -8),
        (1_004, -7),
    ]);
    let start = run(snapshot.clone(), &events, &every_block(Fill::BlockStart)).unwrap();
    assert_eq!(start.campaigns[0].opened_block, 1_001);
    assert_eq!(
        (start.campaigns[0].tick_lower, start.campaigns[0].tick_upper),
        (-20, 0)
    );
    let end = run(snapshot, &events, &every_block(Fill::BlockEnd)).unwrap();
    assert!(steps_of(&end, "open").iter().all(|r| r.block > 1_001));
    let first = &end.campaigns[0];
    // Looked again at the end of block 1,001, with price at -10: the range
    // below the price as it then is, filled a block later.
    assert_eq!(first.opened_block, 1_002);
    assert_eq!((first.tick_lower, first.tick_upper), (-30, -10));
}

#[test]
fn what_is_decided_on_the_state_a_fill_left_lands_in_a_later_block() {
    // Gas makes the campaign a loss the moment it opens, and the stop is
    // tighter than that: it is decided at the end of the very block the
    // entry was filled in, on the state the fill left.
    let (snapshot, events) = history_at(&[(1_000, 5), (1_001, 6), (1_002, 7), (1_003, 8)]);
    for fill in [Fill::BlockStart, Fill::BlockEnd] {
        let tight = Settings {
            max_loss_pct: Some(0.000_001),
            gas: GasModel {
                gas_price_gwei: 10.0,
                ..gas_units()
            },
            ..every_block(fill)
        };
        let out = run(snapshot.clone(), &events, &tight).unwrap();
        let first = &out.campaigns[0];
        assert_eq!(first.exit_reason, "stop_loss", "{fill:?}");
        assert_eq!(first.opened_block, 1_001, "{fill:?}");
        assert_eq!(first.closed_block, 1_002, "{fill:?}");
        // And the entry that follows the close is a block later again.
        assert_eq!(out.campaigns[1].opened_block, 1_003, "{fill:?}");
        assert_conserved(&out);
    }
}

#[test]
fn a_fill_after_the_blocks_events_pays_that_blocks_gas() {
    let (snapshot, events) = history_at(&[
        (1_000, 5),
        (1_001, 6),
        (1_002, -50),
        (1_003, -60),
        (1_004, -61),
    ]);
    let fees = rising_fees(&events);
    let at = |block: u64| {
        let (base, tip) = fees.at(block).unwrap();
        (base + tip) as f64 / 1e18
    };
    for fill in [Fill::BlockStart, Fill::BlockEnd] {
        let out = run(
            snapshot.clone(),
            &events,
            &Settings {
                // The open's gas is 0.6% of what went in; at -50 the
                // position is another 0.4% down.
                max_loss_pct: Some(0.8),
                gas: gas_units(),
                block_fees: Some(fees.clone()),
                ..every_block(fill)
            },
        )
        .unwrap();
        // Open in block 1,001; close and its swap in block 1,003.
        let c = &out.campaigns[0];
        assert_eq!(c.exit_reason, "stop_loss");
        assert_eq!((c.opened_block, c.closed_block), (1_001, 1_003));
        let expected = 500_000.0 * at(1_001) + 500_000.0 * at(1_003);
        assert!((c.gas - expected).abs() < 1e-12, "{fill:?}: {}", c.gas);
    }
}

#[test]
fn with_fills_after_the_blocks_events_a_route_is_quoted_after_them_too() {
    let stopped = |routes: Vec<Arc<RoutePool>>| {
        let (snapshot, events) = history(&THERE_AND_BACK);
        let stop = Settings {
            max_loss_pct: Some(0.2),
            fill: Fill::BlockEnd,
            routes,
            ..settings(FixedRule::Wait)
        };
        run(snapshot, &events, &stop).unwrap()
    };
    let own = stopped(Vec::new());
    let closed = own.campaigns[0].closed_block;
    let plain = || route_pool(100, 1, 10 * DEEP, &THERE_AND_BACK, &[]);
    assert_eq!(stopped(vec![plain()]).campaigns[0].closed_block, closed);
    // A swap in the route pool in the block the close lands in is seen: the
    // run's own pool is quoted after that block's events, so the others are.
    let same_block = route_pool(100, 1, 10 * DEEP, &THERE_AND_BACK, &[(closed, 2_000)]);
    assert!(
        closing_swap_out(&stopped(vec![same_block])) > closing_swap_out(&stopped(vec![plain()]))
    );
    // One a block later is not.
    let later = route_pool(100, 1, 10 * DEEP, &THERE_AND_BACK, &[(closed + 1, 2_000)]);
    assert_eq!(
        closing_swap_out(&stopped(vec![later])),
        closing_swap_out(&stopped(vec![plain()]))
    );
}

#[test]
fn a_fill_is_named_as_the_config_names_it() {
    for fill in [Fill::BlockStart, Fill::BlockEnd] {
        assert_eq!(Fill::from_name(fill.name()), Some(fill));
    }
    assert_eq!(Fill::default(), Fill::BlockStart);
    assert_eq!(Fill::from_name("next_block"), None);
}

// --- the gas cap on entries (`entry.max_gas_gwei`) --------------------------

/// The gas price of each block from 1,000 on: its base fee in gwei, and a
/// median tip of 1 gwei.
fn base_fees(gwei: &[u64]) -> Arc<BlockFees> {
    Arc::new(
        BlockFees::new(
            1_000,
            gwei.iter().map(|g| g * 1_000_000_000).collect(),
            vec![1_000_000_000; gwei.len()],
        )
        .unwrap(),
    )
}

/// A run at every block that pays each block's gas price, with a cap on
/// entries.
fn capped(cap: Option<f64>, fees: &Arc<BlockFees>) -> Settings {
    Settings {
        max_gas_gwei: cap,
        gas: gas_units(),
        block_fees: Some(Arc::clone(fees)),
        ..every_block(Fill::BlockStart)
    }
}

/// A swap in every block from 1,000, to each of `ticks` in turn.
fn block_by_block(ticks: &[i32]) -> (PoolSnapshot, Vec<TimedEvent>) {
    let moves: Vec<(u64, i32)> = ticks
        .iter()
        .enumerate()
        .map(|(i, tick)| (1_000 + i as u64, *tick))
        .collect();
    history_at(&moves)
}

#[test]
fn an_entry_waits_while_gas_is_over_the_cap_and_goes_in_at_the_next_look_under_it() {
    let (snapshot, events) = block_by_block(&[5, 6, 7, 8, 9, 10]);
    // With the tip: 51, 41 and 30 gwei, then 11.
    let fees = base_fees(&[50, 40, 29, 10, 10, 10]);
    let free = run(snapshot.clone(), &events, &capped(None, &fees)).unwrap();
    // Decided at the first look, whatever gas costs.
    assert_eq!(free.campaigns[0].opened_block, 1_001);

    // Over 30 gwei at the looks of blocks 1,000 and 1,001; at 30 exactly in
    // block 1,002, which is not over it: decided there, filled in the next.
    let out = run(snapshot.clone(), &events, &capped(Some(30.0), &fees)).unwrap();
    let first = &out.campaigns[0];
    assert_eq!(first.opened_block, 1_003);
    assert_eq!((first.tick_lower, first.tick_upper), (-20, 0));
    assert_eq!(out.campaigns.len(), 1);
    assert_conserved(&out);
    // A cap no block reaches changes nothing.
    assert_eq!(
        run(snapshot.clone(), &events, &capped(Some(51.0), &fees)).unwrap(),
        free
    );
    // One every block is over keeps the run out.
    let never = run(snapshot.clone(), &events, &capped(Some(10.5), &fees)).unwrap();
    assert!(never.campaigns.is_empty() && never.steps.is_empty());

    // The price held against the cap is the one the run is charged: the
    // base fee and the priority fee. At 40 gwei block 1,001 is over the cap
    // by its median tip, and under it with a tip of nothing.
    let with_tip = run(snapshot.clone(), &events, &capped(Some(40.0), &fees)).unwrap();
    assert_eq!(with_tip.campaigns[0].opened_block, 1_003);
    let no_tip = Settings {
        gas: GasModel {
            tip_gwei: Some(0.0),
            ..gas_units()
        },
        ..capped(Some(40.0), &fees)
    };
    let out = run(snapshot, &events, &no_tip).unwrap();
    assert_eq!(out.campaigns[0].opened_block, 1_002);
}

#[test]
fn closes_and_stops_are_never_held_by_the_gas_cap() {
    // In from block 1,001; at -50 in block 1,002 the stop is decided, with
    // gas at 101 gwei from there to block 1,005.
    let (snapshot, events) = block_by_block(&[5, 6, -50, -60, -61, -62, -63, -64]);
    let fees = base_fees(&[10, 10, 100, 100, 100, 100, 10, 10]);
    let stop = |cap| Settings {
        // The open's gas is 0.55% of what went in; the position at -50 is
        // another 0.4% down.
        max_loss_pct: Some(0.8),
        ..capped(cap, &fees)
    };
    let free = run(snapshot.clone(), &events, &stop(None)).unwrap();
    let held = run(snapshot.clone(), &events, &stop(Some(30.0))).unwrap();
    for out in [&free, &held] {
        let first = &out.campaigns[0];
        assert_eq!(first.exit_reason, "stop_loss");
        assert_eq!((first.opened_block, first.closed_block), (1_001, 1_003));
        assert_conserved(out);
    }
    // The stop cost the same with the cap as without it.
    assert_eq!(held.campaigns[0], free.campaigns[0]);
    // What the cap holds is the entry after it: without it at the look of
    // block 1,003, with it at the first look under the cap, in block 1,006.
    assert_eq!(free.campaigns[1].opened_block, 1_004);
    assert_eq!(held.campaigns[1].opened_block, 1_007);

    // A close the patience rule decides goes through as well, and so does
    // the loss limit's.
    let closing = Settings {
        policy: Policy::Fixed(FixedRule::Close),
        ..capped(Some(30.0), &fees)
    };
    let out = run(snapshot.clone(), &events, &closing).unwrap();
    assert_eq!(out.campaigns[0].exit_reason, "patience_close");
    assert_eq!(out.campaigns[0].closed_block, 1_003);
    let limited = Settings {
        loss_limit: LossLimit::new(0.8).unwrap(),
        ..capped(Some(30.0), &fees)
    };
    let out = run(snapshot, &events, &limited).unwrap();
    assert_eq!(out.campaigns[0].exit_reason, "loss_limit");
    assert_eq!(out.campaigns[0].closed_block, 1_003);
}

// --- the bound on an exit's gas (`exit.max_gas_pct`) ------------------------

/// The run of `closes_and_stops_are_never_held_by_the_gas_cap`, with a bound
/// on what an exit pays in gas: in from block 1,001 with about one value
/// token, where 500,000 gas (a close and its swap) costs 0.55% of what went
/// in at 11 gwei and 5.05% at 101.
fn bounded(bound: Option<f64>, fees: &Arc<BlockFees>) -> Settings {
    Settings {
        max_exit_gas_pct: bound,
        ..capped(None, fees)
    }
}

#[test]
fn an_exit_waits_while_its_gas_is_over_the_bound_and_goes_at_the_first_block_under_it() {
    // At -50 in block 1,002 the campaign is the other token, 0.4% under
    // what went in after the open's gas of 0.55%; gas is at 101 gwei from
    // there to block 1,005, and back at 11 from block 1,006.
    let (snapshot, events) = block_by_block(&[5, 6, -50, -60, -61, -62, -63, -64, -65]);
    let fees = base_fees(&[10, 10, 100, 100, 100, 100, 10, 10, 10]);
    let seconds = |blocks: u64| blocks * 12;
    for (rule, reason) in [
        (
            Settings {
                max_loss_pct: Some(0.8),
                ..bounded(None, &fees)
            },
            "stop_loss",
        ),
        (
            Settings {
                // From its best, the capital before the open's gas.
                max_drawdown_pct: Some(0.8),
                ..bounded(None, &fees)
            },
            "trailing_stop",
        ),
        (
            // Open one block when block 1,002 ends.
            Settings {
                max_hold: Some(seconds(1)),
                ..bounded(None, &fees)
            },
            "max_hold",
        ),
    ] {
        let with = |bound| Settings {
            max_exit_gas_pct: bound,
            ..rule.clone()
        };
        let free = run(snapshot.clone(), &events, &with(None)).unwrap();
        let first = &free.campaigns[0];
        assert_eq!(first.exit_reason, reason);
        assert_eq!((first.opened_block, first.closed_block), (1_001, 1_003));
        // The close and its swap at 101 gwei: 5.05% of what went in.
        let exit_gas_pct = 500_000.0 * 101e-9 / first.amount_in * 100.0;
        assert!((5.0..5.1).contains(&exit_gas_pct), "{exit_gas_pct}");

        // Held at the ends of blocks 1,002 to 1,005; decided at the end of
        // block 1,006, where the same exit costs 0.55%, and filled in 1,007.
        let held = run(snapshot.clone(), &events, &with(Some(2.0))).unwrap();
        let waited = &held.campaigns[0];
        assert_eq!(waited.exit_reason, reason, "{reason}");
        assert_eq!((waited.opened_block, waited.closed_block), (1_001, 1_007));
        assert_eq!(waited.amount_in, first.amount_in);
        // It paid the gas of block 1,007 for its exit, not that of 1,003.
        let saved = 500_000.0 * 90e-9;
        assert!(
            (first.gas - waited.gas - saved).abs() < 1e-9,
            "{reason}: {} against {}",
            first.gas,
            waited.gas
        );
        assert_conserved(&held);

        // A bound no exit's gas reaches changes nothing. One just over what
        // this exit costs lets it go as without a bound (the campaigns after
        // it put less in, so the same gas is a larger share of them); one
        // just under it holds it.
        assert!(
            run(snapshot.clone(), &events, &with(Some(6.0))).unwrap() == free,
            "{reason} at 6%"
        );
        let loose = run(
            snapshot.clone(),
            &events,
            &with(Some(exit_gas_pct * 1.000_1)),
        )
        .unwrap();
        assert!(loose.campaigns[0] == free.campaigns[0], "{reason}");
        let tight = run(
            snapshot.clone(),
            &events,
            &with(Some(exit_gas_pct * 0.999_9)),
        )
        .unwrap();
        assert_eq!(tight.campaigns[0].closed_block, 1_007, "{reason}");
    }
}

#[test]
fn a_held_exit_is_asked_again_at_each_block_and_dropped_when_its_rule_is_no_longer_met() {
    // The stop is met at the end of block 1,002 and held; price is back
    // over the range in block 1,004, so when gas is cheap again the campaign
    // is whole and the stop has nothing to do.
    let (snapshot, events) = block_by_block(&[5, 6, -50, -60, 5, 6, 7, 8, 9]);
    let fees = base_fees(&[10, 10, 100, 100, 100, 100, 10, 10, 10]);
    let stop = |bound| Settings {
        max_loss_pct: Some(0.8),
        ..bounded(bound, &fees)
    };
    let free = run(snapshot.clone(), &events, &stop(None)).unwrap();
    assert_eq!(free.campaigns[0].exit_reason, "stop_loss");
    assert_eq!(free.campaigns[0].closed_block, 1_003);

    let held = run(snapshot, &events, &stop(Some(2.0))).unwrap();
    let first = &held.campaigns[0];
    assert_ne!(first.exit_reason, "stop_loss");
    assert!(first.closed_block > 1_004, "{}", first.closed_block);
    // It came back with the fees of both passes and paid no exit at 101
    // gwei: better off than the stop that sold at -60.
    assert!(
        first.result > free.campaigns[0].result,
        "{} against {}",
        first.result,
        free.campaigns[0].result
    );
    assert_conserved(&held);
}

#[test]
fn the_bound_on_an_exits_gas_counts_the_swap_only_when_there_is_something_to_swap() {
    // Price stays over the range: the position is the value token it went
    // in with and has earned nothing, so ending it is a close and no swap,
    // 300,000 gas, 0.33% of what went in at 11 gwei. With the other token
    // to sell it would be 500,000 and 0.55%.
    let (snapshot, events) = block_by_block(&[5, 6, 7, 8, 9, 10]);
    let fees = base_fees(&[10; 6]);
    let hold = |bound| Settings {
        max_hold: Some(12),
        ..bounded(bound, &fees)
    };
    let free = run(snapshot.clone(), &events, &hold(None)).unwrap();
    assert_eq!(free.campaigns[0].exit_reason, "max_hold");
    assert_eq!(free.campaigns[0].closed_block, 1_003);
    // Between the two costs the close goes through.
    assert_eq!(
        run(snapshot.clone(), &events, &hold(Some(0.4))).unwrap(),
        free
    );
    // Under the close's own cost it is held at every block: the campaign is
    // still open when the history ends.
    let never = run(snapshot.clone(), &events, &hold(Some(0.3))).unwrap();
    assert_eq!(never.campaigns.len(), 1);
    assert_ne!(never.campaigns[0].exit_reason, "max_hold");

    // Down through the range the position is the other token: the same
    // bound of 0.4% now holds the exit, since its swap is counted.
    let (snapshot, events) = block_by_block(&[5, 6, -50, -60, -61, -62]);
    let free = run(snapshot.clone(), &events, &hold(None)).unwrap();
    assert_eq!(free.campaigns[0].closed_block, 1_003);
    let held = run(snapshot, &events, &hold(Some(0.4))).unwrap();
    assert_ne!(held.campaigns[0].exit_reason, "max_hold");
}

#[test]
fn the_bound_on_an_exits_gas_never_holds_the_loss_limit_or_a_patience_close() {
    let (snapshot, events) = block_by_block(&[5, 6, -50, -60, -61, -62, -63, -64]);
    let fees = base_fees(&[10, 10, 100, 100, 100, 100, 10, 10]);
    // The patience rule's close, decided at the end of block 1,002 with the
    // exit at 5.05% of what went in, against a bound of 2%.
    let closing = Settings {
        policy: Policy::Fixed(FixedRule::Close),
        ..bounded(Some(2.0), &fees)
    };
    let out = run(snapshot.clone(), &events, &closing).unwrap();
    assert_eq!(out.campaigns[0].exit_reason, "patience_close");
    assert_eq!(out.campaigns[0].closed_block, 1_003);
    // The loss limit, with a stop that is met and held beside it.
    let limited = Settings {
        loss_limit: LossLimit::new(0.8).unwrap(),
        max_loss_pct: Some(0.8),
        ..bounded(Some(2.0), &fees)
    };
    let out = run(snapshot.clone(), &events, &limited).unwrap();
    assert_eq!(out.campaigns[0].exit_reason, "loss_limit");
    assert_eq!(out.campaigns[0].closed_block, 1_003);
    assert!(out.summary.halted_by_loss_limit);

    // With a fixed gas price the bound is held against that price: ten
    // gwei, 0.5% of what went in for a close and its swap.
    let fixed = |bound| Settings {
        max_exit_gas_pct: bound,
        max_loss_pct: Some(0.8),
        gas: priced(),
        ..every_block(Fill::BlockStart)
    };
    let free = run(snapshot.clone(), &events, &fixed(None)).unwrap();
    assert_eq!(free.campaigns[0].exit_reason, "stop_loss");
    assert_eq!(
        run(snapshot.clone(), &events, &fixed(Some(0.6))).unwrap(),
        free
    );
    let never = run(snapshot.clone(), &events, &fixed(Some(0.4))).unwrap();
    assert_ne!(never.campaigns[0].exit_reason, "stop_loss");

    // A bound that is not a percentage above 0 is refused by name.
    for bound in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        match run(snapshot.clone(), &events, &fixed(Some(bound))) {
            Err(SimError::Settings(message)) => {
                assert!(message.contains("exit.max_gas_pct"), "{message}")
            }
            other => panic!("expected a refusal of {bound}, got {other:?}"),
        }
    }
}

#[test]
fn the_trace_shows_an_exit_held_for_its_gas_and_the_rule_that_asked() {
    let (snapshot, events) = block_by_block(&[5, 6, -50, -60, -61, -62, -63, -64, -65]);
    let fees = base_fees(&[10, 10, 100, 100, 100, 100, 10, 10, 10]);
    let stop = Settings {
        max_loss_pct: Some(0.8),
        ..bounded(Some(2.0), &fees)
    };
    let (out, trace) = run_traced(snapshot.clone(), &events, &stop).unwrap();
    assert_eq!(out, run(snapshot, &events, &stop).unwrap());
    // The entry, the blocks the stop was held at, then the stop.
    let held = spans(&trace)
        .into_iter()
        .find(|span| span.blocker.kind == BlockerKind::ExitGas)
        .expect("a span for the held exit");
    assert_eq!((held.first.block, held.last.block), (1_002, 1_005));
    assert_eq!(held.looks, 4);
    assert_eq!(held.blocker.rule, Some("stop_loss"));
    let gas = held.blocker.measure.unwrap();
    assert_eq!(
        (gas.what, gas.min, gas.max),
        (What::ExitGas, None, Some(2.0))
    );
    assert!((5.0..5.1).contains(&gas.value.unwrap()), "{gas:?}");
    let closed = actions(&trace)[1];
    assert_eq!((closed.action, closed.reason), ("close", Some("stop_loss")));
    assert_eq!(closed.decided.block, 1_006);
    assert_eq!(closed.filled.unwrap().block, 1_007);
    // The span sits between the entry and the close.
    let order: Vec<&str> = trace
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Action(action) if action.campaign == 1 => Some(action.action),
            Item::Blocked(span) if span.blocker.kind == BlockerKind::ExitGas => Some("held"),
            _ => None,
        })
        .collect();
    assert_eq!(order, ["open", "held", "close"]);
}

#[test]
fn an_agents_exit_and_a_followed_providers_are_not_held_by_the_bound_on_an_exits_gas() {
    let ticks: Vec<i32> = (5..22).collect();
    let (snapshot, events) = block_by_block(&ticks);
    // Gas at 101 gwei in blocks 1,003 to 1,008 and at 11 around them. Price
    // stays over each range, so an exit is a close alone: 3.05% of what
    // went in at 101 gwei, 0.33% at 11.
    let mut gwei = vec![10; ticks.len()];
    gwei[3..9].fill(100);
    let fees = base_fees(&gwei);
    let near = AgentAction::Enter {
        lower_pct: 0.1,
        upper_pct: 1.0,
    };
    // A hold limit of two blocks on the agent's campaign, opened in 1,001.
    let deciding = |bound, decisions: Vec<AgentDecision>| Settings {
        agent: Some(AgentPlan { decisions }),
        max_hold: Some(24),
        ..bounded(bound, &fees)
    };
    let enter = || vec![decision(T0, near, DAY)];
    let free = run(snapshot.clone(), &events, &deciding(None, enter())).unwrap();
    let first = &free.campaigns[0];
    assert_eq!(first.exit_reason, "max_hold");
    assert_eq!((first.opened_block, first.closed_block), (1_001, 1_004));
    // The campaign's own rule is held from the end of block 1,003 to that
    // of 1,008, and followed at the end of 1,009.
    let held = run(snapshot.clone(), &events, &deciding(Some(1.0), enter())).unwrap();
    assert_eq!(held.campaigns[0].exit_reason, "max_hold");
    assert_eq!(held.campaigns[0].closed_block, 1_010);
    // The agent's own exit, decided at its look in block 1,005 with the
    // rule still held, goes through.
    let leaving = vec![
        decision(T0, near, 60),
        decision(T0 + 60, AgentAction::Exit, DAY),
    ];
    let out = run(snapshot.clone(), &events, &deciding(Some(1.0), leaving)).unwrap();
    assert_eq!(out.campaigns[0].exit_reason, "agent_exit");
    assert_eq!(out.campaigns[0].closed_block, 1_006);

    // So does the exit of a followed provider, who closes in block 1,005.
    let following = |bound| Settings {
        follow: Some(vec![FollowSpan {
            open_time: T0,
            close_time: Some(T0 + 60),
            lower: -40,
            upper: -20,
        }]),
        follow_join_within: 36,
        max_hold: Some(24),
        ..bounded(bound, &fees)
    };
    let free = run(snapshot.clone(), &events, &following(None)).unwrap();
    assert_eq!(free.campaigns[0].exit_reason, "max_hold");
    assert_eq!(free.campaigns[0].closed_block, 1_004);
    let out = run(snapshot, &events, &following(Some(1.0))).unwrap();
    assert_eq!(out.campaigns[0].exit_reason, "leader_exit");
    assert_eq!(out.campaigns[0].closed_block, 1_006);
}

#[test]
fn with_a_fixed_gas_price_the_cap_is_held_against_that_price() {
    let (snapshot, events) = block_by_block(&[5, 6, 7, 8]);
    // Ten gwei on every block.
    let fixed = |cap| Settings {
        max_gas_gwei: cap,
        gas: priced(),
        ..every_block(Fill::BlockStart)
    };
    let free = run(snapshot.clone(), &events, &fixed(None)).unwrap();
    assert_eq!(free.campaigns[0].opened_block, 1_001);
    // At the cap or under it the run trades as without one; over it, never.
    for cap in [10.0, 25.0] {
        assert_eq!(
            run(snapshot.clone(), &events, &fixed(Some(cap))).unwrap(),
            free
        );
    }
    let never = run(snapshot.clone(), &events, &fixed(Some(9.99))).unwrap();
    assert!(never.campaigns.is_empty() && never.steps.is_empty());

    // A cap that is not a price above 0 is refused by name.
    for cap in [0.0, -5.0, f64::NAN, f64::INFINITY] {
        match run(snapshot.clone(), &events, &fixed(Some(cap))) {
            Err(SimError::Settings(message)) => {
                assert!(message.contains("entry.max_gas_gwei"), "{message}")
            }
            other => panic!("expected a refusal of {cap}, got {other:?}"),
        }
    }
}

#[test]
fn a_flip_and_a_move_to_the_range_around_the_price_wait_under_the_gas_cap() {
    // Stranded below (-20, 0) from block 1,002, with gas at 101 gwei there
    // and in the next block.
    let (snapshot, events) = block_by_block(&[5, 6, -50, -51, -52, -53, -54, -55]);
    let fees = base_fees(&[10, 10, 100, 100, 10, 10, 10, 10]);
    let flip = |cap| Settings {
        policy: Policy::Fixed(FixedRule::Flip),
        ..capped(cap, &fees)
    };
    let free = run(snapshot.clone(), &events, &flip(None)).unwrap();
    assert_eq!(
        (free.decisions[0].action.as_str(), free.decisions[0].block),
        ("flip", 1_002)
    );
    let held = run(snapshot, &events, &flip(Some(30.0))).unwrap();
    // The rule says flip; over the cap the position waits, and the row
    // says what it did. The first decision under the cap flips.
    let actions: Vec<(&str, u64)> = held
        .decisions
        .iter()
        .take(3)
        .map(|d| (d.action.as_str(), d.block))
        .collect();
    assert_eq!(actions, [("wait", 1_002), ("wait", 1_003), ("flip", 1_004)]);
    assert_eq!(held.campaigns[0].flips, 1);
    let flipped: Vec<u64> = steps_of(&held, "flip").iter().map(|r| r.block).collect();
    assert!(!flipped.is_empty() && flipped.iter().all(|block| *block == 1_005));
    assert_conserved(&held);

    // Around the price, out above its range from block 1,002: the move to
    // the range around the price waits the same way.
    let (snapshot, events) = block_by_block(&[5, 6, 60, 61, 62, 63, 64, 65]);
    let moving = |cap| Settings {
        shape: Shape::AroundPrice,
        recenter_after: Some(0),
        ..capped(cap, &fees)
    };
    let moves = |out: &Output| -> Vec<u64> {
        out.decisions
            .iter()
            .filter(|d| d.action == "recenter")
            .map(|d| d.block)
            .collect()
    };
    let free = run(snapshot.clone(), &events, &moving(None)).unwrap();
    assert_eq!(moves(&free), [1_002]);
    let held = run(snapshot, &events, &moving(Some(30.0))).unwrap();
    assert_eq!(moves(&held), [1_004]);
    assert_eq!(held.campaigns.len(), 1, "the campaign goes on");
    assert_eq!(held.campaigns[0].recentres, 1);
    assert_conserved(&held);
}

#[test]
fn an_agents_entry_and_its_move_are_not_made_over_the_gas_cap() {
    let ticks: Vec<i32> = (5..22).collect();
    let (snapshot, events) = block_by_block(&ticks);
    let near = AgentAction::Enter {
        lower_pct: 0.1,
        upper_pct: 1.0,
    };
    let far = AgentAction::Enter {
        lower_pct: 0.5,
        upper_pct: 1.5,
    };
    // A look every five blocks: enter, move, move.
    let plan = vec![
        decision(T0, near, 60),
        decision(T0 + 60, far, 60),
        decision(T0 + 120, far, DAY),
    ];
    let deciding = |cap, fees: &Arc<BlockFees>| Settings {
        agent: Some(AgentPlan {
            decisions: plan.clone(),
        }),
        ..capped(cap, fees)
    };
    // Gas at 101 gwei in block 1,005, the second look's.
    let mut gwei = vec![10; ticks.len()];
    gwei[5] = 100;
    let fees = base_fees(&gwei);
    let free = run(snapshot.clone(), &events, &deciding(None, &fees)).unwrap();
    assert_eq!(free.campaigns[0].exit_reason, "agent_move");
    assert_eq!(free.campaigns[0].closed_block, 1_006);

    // Over the cap the move is not made: the position stays where it is,
    // and the third look, under the cap, moves it.
    let held = run(snapshot.clone(), &events, &deciding(Some(30.0), &fees)).unwrap();
    assert_eq!(held.decisions.len(), 3, "every look's decision is recorded");
    let (first, second) = (&held.campaigns[0], &held.campaigns[1]);
    assert_eq!(first.opened_block, 1_001);
    assert_eq!(first.exit_reason, "agent_move");
    assert_eq!(first.closed_block, 1_011);
    assert_eq!(second.opened_block, 1_012);
    assert_ne!(
        (second.tick_lower, second.tick_upper),
        (first.tick_lower, first.tick_upper)
    );
    assert_conserved(&held);

    // And an entry at a look over the cap is not made at all.
    let mut gwei = vec![10; ticks.len()];
    gwei[0] = 100;
    let fees = base_fees(&gwei);
    let held = run(snapshot, &events, &deciding(Some(30.0), &fees)).unwrap();
    assert_eq!(held.decisions[0].action, "enter");
    assert_eq!(held.campaigns[0].opened_block, 1_006);
}

#[test]
fn a_followed_position_is_joined_once_gas_is_under_the_cap_while_it_still_can_be() {
    let (snapshot, events) = block_by_block(&[5, 6, 7, 8, 9, 10, 11, 12]);
    // The provider opens in block 1,000; it can be joined for three blocks.
    let following = |cap, fees: &Arc<BlockFees>| Settings {
        follow: Some(vec![FollowSpan {
            open_time: T0,
            close_time: None,
            lower: -40,
            upper: -20,
        }]),
        follow_join_within: 36,
        ..capped(cap, fees)
    };
    let late = base_fees(&[100, 100, 10, 10, 10, 10, 10, 10]);
    let free = run(snapshot.clone(), &events, &following(None, &late)).unwrap();
    assert_eq!(free.campaigns[0].opened_block, 1_001);
    // Over the cap in blocks 1,000 and 1,001; joined at the look of 1,002.
    let held = run(snapshot.clone(), &events, &following(Some(30.0), &late)).unwrap();
    assert_eq!(held.campaigns[0].opened_block, 1_003);
    assert_eq!(held.campaigns[0].shape, "followed");
    // Gas under the cap only once the time to join has passed: not joined.
    let too_late = base_fees(&[100, 100, 100, 100, 10, 10, 10, 10]);
    let out = run(snapshot, &events, &following(Some(30.0), &too_late)).unwrap();
    assert!(out.campaigns.is_empty());
}

// --- the trace (`lpbot explain`) --------------------------------------------

use crate::agent::ticks_to_pct;
use crate::engine::run_traced;
use crate::trace::{ActionTrace, BlockerKind, Item, Span, Trace, What};

/// A dip buyer on the test pool, with token1 the dollar it holds: dollars
/// below the price once token0 has fallen 400 ticks (4%) in four hours, out
/// after one round trip, then two hours' wait. Trading from hour 30.
fn dip_buyer() -> Settings {
    Settings {
        dollar: Dollar::Value,
        lookbacks: vec![6 * HOUR, DAY],
        after_move_ticks: Some(400),
        move_window: 4 * HOUR,
        move_direction: MoveDirection::Down,
        after_round_trips: Some(1),
        cooldown: Some(2 * HOUR),
        reposition: false,
        trade_from: T0 + 30 * HOUR,
        ..settings(FixedRule::Wait)
    }
}

/// Hour by hour: quiet around 1,000; a dip of 210 ticks at hours 34 and 35
/// that comes back; a fall to 520 at hour 41, on to 470 and back to 505,
/// through the range (480, 500) twice; then down through it to 450, back up
/// to 510 and quiet.
fn a_dip_and_a_fall() -> (PoolSnapshot, Vec<TimedEvent>) {
    let mut ticks: Vec<i32> = (1..=40)
        .map(|hour| if hour % 2 == 1 { 1_000 } else { 1_002 })
        .collect();
    ticks[33] = 792;
    ticks[34] = 790;
    ticks.extend([520, 521, 470, 505, 506, 450, 510, 511, 512, 513, 514]);
    history(&ticks)
}

fn spans(trace: &Trace) -> Vec<&Span> {
    trace.spans().collect()
}

fn actions(trace: &Trace) -> Vec<&ActionTrace> {
    trace.actions().collect()
}

#[test]
fn the_trace_names_what_stopped_each_look_and_then_the_entry() {
    let (snapshot, events) = a_dip_and_a_fall();
    let s = dip_buyer();
    let (out, trace) = run_traced(snapshot.clone(), &events, &s).unwrap();
    assert_eq!(out, run(snapshot, &events, &s).unwrap());
    assert_eq!(out.campaigns.len(), 1);
    let hour = |h: u64| T0 + h * HOUR;

    // In order: the move signal, no range, the entry, the exit, the
    // cooldown, the move signal again.
    let order: Vec<String> = trace
        .items
        .iter()
        .map(|item| match item {
            Item::Blocked(span) => format!("{}x{}", span.blocker.kind.name(), span.looks),
            Item::Action(action) => action.action.to_string(),
        })
        .collect();
    assert_eq!(
        order,
        [
            "movex12",
            "no_rangex2",
            "open",
            "close",
            "cooldownx2",
            "movex2"
        ]
    );

    // The move signal kept the run out from its first look, at hour 30, to
    // the look of hour 41, which could not yet see that hour's fall: twelve
    // looks in one span. The most price had fallen over four hours was the
    // dip's 210 ticks, first seen at hour 35; a fall of 400 is asked.
    let moved = spans(&trace)[0];
    assert_eq!(moved.blocker.kind, BlockerKind::Move);
    assert_eq!((moved.first.time, moved.last.time), (hour(30), hour(41)));
    assert_eq!(moved.first.block, events[29].block);
    let measure = moved.blocker.measure.unwrap();
    assert_eq!(measure.what, What::Move);
    assert_eq!(measure.window, Some(4 * HOUR));
    assert_eq!(
        (measure.min, measure.max),
        (None, Some(-ticks_to_pct(400.0)))
    );
    let (fall, when) = moved.low.unwrap();
    assert!((fall + ticks_to_pct(210.0)).abs() < 1e-9, "{fall}");
    assert!((fall + 2.12).abs() < 0.01, "about 2.1% of the 4% needed");
    assert_eq!(when, hour(35));
    // And the most it had risen, as the dip came back.
    let (rise, when) = moved.high.unwrap();
    assert!((rise - ticks_to_pct(210.0)).abs() < 1e-9, "{rise}");
    assert_eq!(when, hour(39));
    // The span's blocker is its last look's: nothing moved by hour 41.
    assert_eq!(measure.value, Some(0.0));

    // Then the fall shows, and there is no range to enter: at hours 42 and
    // 43 none of the ranges below the price was crossed within six hours.
    let none = spans(&trace)[1];
    assert_eq!(none.blocker.kind, BlockerKind::NoRange);
    assert_eq!((none.first.time, none.last.time), (hour(42), hour(43)));
    assert_eq!(none.first.tick, 521);
    assert!(!none.blocker.candidates.is_empty());
    for candidate in &none.blocker.candidates {
        assert!(!candidate.crossed_lately, "{candidate:?}");
        assert_eq!(candidate.passes_per_day_short, 0.0);
        assert!(candidate.enough_history);
        assert!(candidate.range.upper <= 470, "below the price at hour 43");
        // Token0's price rises with the tick: the lower tick is the lower
        // price.
        assert!(candidate.range.price_low < candidate.range.price_high);
        assert!((candidate.range.price_low - 1.0001f64.powi(candidate.range.lower)).abs() < 1e-12);
    }
    assert_eq!(none.blocker.measure.unwrap().value, Some(0.0));

    // At hour 44 price is back above (480, 500), crossed twice by then:
    // the entry is decided there and filled in the next block.
    let entry = actions(&trace)[0];
    assert_eq!(
        (entry.action, entry.campaign, entry.reason),
        ("open", 1, None)
    );
    assert_eq!(entry.decided.time, hour(44));
    assert_eq!(entry.decided.block, events[43].block);
    assert_eq!(entry.decided.tick, 505);
    let filled = entry.filled.unwrap();
    assert_eq!((filled.time, filled.block), (hour(45), events[44].block));
    // Filled before that block's events: on the decision's own price.
    assert_eq!(filled.price, entry.decided.price);
    assert!((filled.price - 1.0001f64.powi(505)).abs() < 1e-9);
    let range = entry.range.unwrap();
    assert_eq!((range.lower, range.upper), (480, 500));
    assert_eq!(entry.not_made, None);
    assert!(!entry.capped);
    assert_eq!(entry.swap_price, None, "one-sided: no swap");
    assert!((entry.put_in.unwrap() - out.campaigns[0].amount_in).abs() < 1e-12);
    assert_eq!(entry.free, Some(1.0));
    assert_eq!(entry.gas_gwei, Some(0.0));
    // What its gates read: the fall over four hours, from 1,000 to 470, and
    // the range's two passes over the last day.
    let read: Vec<What> = entry.why.iter().map(|m| m.what).collect();
    assert_eq!(read, [What::Move, What::Passes, What::Gas]);
    assert!((entry.why[0].value.unwrap() + ticks_to_pct(530.0)).abs() < 1e-9);
    assert!((entry.why[1].value.unwrap() - 2.0).abs() < 1e-9);
    assert_eq!(entry.why[1].window, Some(DAY));

    // Down through the range at hour 46 and back above it at hour 47: one
    // round trip, the one asked for. Decided there, carried out at hour 48.
    let exit = actions(&trace)[1];
    assert_eq!(
        (exit.action, exit.campaign, exit.reason),
        ("close", 1, Some("round_trip_exit"))
    );
    assert_eq!((exit.decided.time, exit.decided.tick), (hour(47), 510));
    assert_eq!(exit.filled.unwrap().time, hour(48));
    assert_eq!(exit.why.len(), 1);
    assert_eq!(exit.why[0].what, What::RoundTrips);
    assert_eq!((exit.why[0].value, exit.why[0].min), (Some(1.0), Some(1.0)));
    // The fee of the pass down came in token0 and is sold at the close: a
    // touch under the pool price, by the swap's own fee.
    let got = exit.swap_price.unwrap();
    let pool_price = exit.filled.unwrap().price;
    assert!(got < pool_price && got > pool_price * 0.999, "{got}");
    let ended = exit.ended.as_ref().unwrap();
    assert_eq!(ended.exit_reason, "round_trip_exit");
    assert_eq!(ended.opened_time, hour(45));
    assert_eq!(ended.result, out.campaigns[0].result);
    assert!(ended.result > 0.0 && ended.fees > 0.0);

    // Two looks held by the cooldown, then the move signal again.
    let cooling = spans(&trace)[2];
    assert_eq!(cooling.blocker.kind, BlockerKind::Cooldown);
    assert_eq!(
        (cooling.first.time, cooling.last.time),
        (hour(48), hour(49))
    );
    let since = cooling.blocker.measure.unwrap();
    assert_eq!(
        (since.what, since.value, since.min),
        (What::SinceClose, Some(HOUR as f64), Some(2.0 * HOUR as f64))
    );
    let again = spans(&trace)[3];
    assert_eq!(again.blocker.kind, BlockerKind::Move);
    assert_eq!((again.first.time, again.last.time), (hour(50), hour(51)));
}

#[test]
fn the_trace_gives_a_stop_its_loss_its_decision_price_and_the_price_it_got() {
    // The stop of `a_stop_is_filled_at_its_decision_price_or_at_the_price_
    // the_next_block_ends_at`, with token1 the dollar held: token0 falls.
    let (snapshot, events) = history_at(&[
        (1_000, 5),
        (1_001, 6),
        (1_002, -50),
        (1_003, -500),
        (1_004, -499),
    ]);
    let price = |tick: i32| 1.0001f64.powi(tick);
    for (fill, filled_on) in [(Fill::BlockStart, -50), (Fill::BlockEnd, -500)] {
        let stop = Settings {
            dollar: Dollar::Value,
            max_loss_pct: Some(0.2),
            ..every_block(fill)
        };
        let (out, trace) = run_traced(snapshot.clone(), &events, &stop).unwrap();
        assert_eq!(out, run(snapshot.clone(), &events, &stop).unwrap());
        let closed = actions(&trace)[1];
        assert_eq!((closed.action, closed.reason), ("close", Some("stop_loss")));
        // Decided at the end of block 1,002, with price at -50 and the
        // campaign about 0.4% under what went in, against a stop at 0.2%.
        assert_eq!((closed.decided.block, closed.decided.tick), (1_002, -50));
        assert!((closed.decided.price - price(-50)).abs() < 1e-12);
        let loss = closed.why[0];
        assert_eq!((loss.what, loss.max), (What::Loss, Some(0.2)));
        assert!((0.3..0.5).contains(&loss.value.unwrap()), "{loss:?}");
        // It landed in block 1,003, on the price before or after that
        // block's swap, and sold at that price less the swap's fee.
        let filled = closed.filled.unwrap();
        assert_eq!((filled.block, filled.tick), (1_003, filled_on));
        assert!((filled.price - price(filled_on)).abs() < 1e-12, "{fill:?}");
        let got = closed.swap_price.unwrap();
        assert!(
            got < filled.price && got > filled.price * 0.999,
            "{fill:?}: {got} against {}",
            filled.price
        );
        assert_eq!(closed.ended.as_ref().unwrap().exit_reason, "stop_loss");
        assert_eq!(
            closed.ended.as_ref().unwrap().result,
            out.campaigns[0].result
        );
    }
}

#[test]
fn an_entry_that_is_not_made_when_it_lands_counts_as_a_look_that_made_none() {
    // Every look schedules an entry, and every one is too small for its
    // gas when it lands: one span, not an action a look.
    let (snapshot, events) = history(&THERE_AND_BACK);
    let costly = Settings {
        gas: priced(),
        min_gas_multiple: Some(200.0),
        ..settings(FixedRule::Wait)
    };
    let (out, trace) = run_traced(snapshot.clone(), &events, &costly).unwrap();
    assert_eq!(out, run(snapshot.clone(), &events, &costly).unwrap());
    assert!(out.campaigns.is_empty());
    assert_eq!(trace.items.len(), 2);
    let small = spans(&trace)[0];
    assert_eq!(small.blocker.kind, BlockerKind::GasMultiple);
    // Decided at every hour from 1 to 7, each landing in the next block,
    // where the run looks again; the entry decided at the last block never
    // lands.
    assert_eq!(small.looks, 7);
    assert_eq!(
        (small.first.time, small.last.time),
        (T0 + HOUR, T0 + 7 * HOUR)
    );
    assert_eq!(small.blocker.landed.unwrap().time, T0 + 8 * HOUR);
    // It would have put in the capital less the open's gas, 0.995, and a
    // round trip's gas of 0.01 asks for 200 times that.
    let put_in = small.blocker.measure.unwrap();
    assert_eq!(put_in.what, What::PutIn);
    assert!((put_in.value.unwrap() - 0.995).abs() < 1e-6, "{put_in:?}");
    assert!((put_in.min.unwrap() - 2.0).abs() < 1e-9, "{put_in:?}");
    let waiting = actions(&trace)[0];
    assert_eq!((waiting.action, waiting.filled), ("open", None));
    assert_eq!(waiting.decided.time, T0 + 8 * HOUR);

    // Held by the gas cap instead, at the look itself: the same span, with
    // the gas price it met.
    let (snapshot, events) = block_by_block(&[5, 6, 7, 8, 9, 10]);
    let fees = base_fees(&[50, 40, 29, 10, 10, 10]);
    let held = capped(Some(30.0), &fees);
    let (out, trace) = run_traced(snapshot.clone(), &events, &held).unwrap();
    assert_eq!(out, run(snapshot, &events, &held).unwrap());
    let over = spans(&trace)[0];
    assert_eq!((over.blocker.kind, over.looks), (BlockerKind::GasCap, 2));
    assert_eq!((over.first.block, over.last.block), (1_000, 1_001));
    assert_eq!(over.high, Some((51.0, T0)));
    assert_eq!(over.low, Some((41.0, T0 + 12)));
    let gas = over.blocker.measure.unwrap();
    assert_eq!((gas.what, gas.max), (What::Gas, Some(30.0)));
    let entry = actions(&trace)[0];
    assert_eq!(
        (entry.decided.block, entry.filled.unwrap().block),
        (1_002, 1_003)
    );
    assert_eq!(entry.gas_gwei, Some(11.0));
    assert_eq!(entry.why.last().unwrap().value, Some(30.0));
}

#[test]
fn the_trace_says_when_the_share_cap_shrank_an_entry() {
    // The capital buys about a tenth of a percent of the range's liquidity;
    // at a cap of a hundredth of a percent a tenth of it goes in.
    let (snapshot, events) = history(&THERE_AND_BACK);
    let capped = Settings {
        max_share_of_in_range_liquidity: Some(0.000_1),
        ..settings(FixedRule::Wait)
    };
    let (out, trace) = run_traced(snapshot.clone(), &events, &capped).unwrap();
    assert_eq!(out, run(snapshot.clone(), &events, &capped).unwrap());
    let entry = actions(&trace)[0];
    assert!(entry.capped);
    assert!((0.099_9..0.100_1).contains(&entry.put_in.unwrap()));
    assert_eq!(entry.free, Some(1.0));

    // What is left of it is then too small for its gas: a round trip costs
    // 0.01, and twenty times that is asked.
    let too_small = Settings {
        gas: priced(),
        min_gas_multiple: Some(20.0),
        ..capped
    };
    let (out, trace) = run_traced(snapshot.clone(), &events, &too_small).unwrap();
    assert!(out.campaigns.is_empty());
    let small = spans(&trace)[0];
    assert_eq!(small.blocker.kind, BlockerKind::GasMultiple);
    assert!(small.blocker.capped);
    let put_in = small.blocker.measure.unwrap();
    assert!((0.09..0.11).contains(&put_in.value.unwrap()), "{put_in:?}");
    assert!((put_in.min.unwrap() - 0.2).abs() < 1e-9);
    // Without the cap the same entry is large enough.
    let whole = Settings {
        max_share_of_in_range_liquidity: None,
        ..too_small
    };
    let (out, trace) = run_traced(snapshot, &events, &whole).unwrap();
    assert!(!out.campaigns.is_empty());
    assert!(!actions(&trace)[0].capped);
}

#[test]
fn a_trace_changes_nothing_a_run_does() {
    // Every rule on the synthetic month, with both fills.
    let (history, all) = month();
    for s in &all {
        for fill in [Fill::BlockStart, Fill::BlockEnd] {
            let s = Settings {
                fill,
                gas: priced(),
                max_loss_pct: Some(2.0),
                cooldown: Some(HOUR),
                ..s.clone()
            };
            let plain = run_month(&history, &s);
            let (out, trace) =
                run_traced(history.snapshot.state.clone(), &history.events, &s).unwrap();
            assert_eq!(out, plain, "{:?} {fill:?}", s.policy);
            // And the trace holds every campaign's entry and its end.
            let opened = trace.actions().filter(|a| a.action == "open").count();
            assert_eq!(opened, plain.campaigns.len());
            let ended: Vec<&str> = trace
                .actions()
                .filter_map(|a| a.ended.as_ref())
                .map(|e| e.exit_reason.as_str())
                .collect();
            let reasons: Vec<&str> = plain
                .campaigns
                .iter()
                .map(|c| c.exit_reason.as_str())
                .collect();
            assert_eq!(ended, reasons);
            // In the order things happened.
            let times: Vec<u64> = trace.items.iter().map(|item| item.times().0).collect();
            assert!(times.windows(2).all(|w| w[0] <= w[1]), "{times:?}");

            // A stream that keeps one is the stream that does not.
            let mut stream = Stream::start(history.snapshot.state.clone(), &s)
                .unwrap()
                .traced();
            feed(&mut stream, &history.events, s.trade_to);
            let (streamed, stream_trace) = stream.finish_traced().unwrap();
            assert_eq!(streamed, plain);
            assert_eq!(stream_trace, trace);
        }
    }
}

/// The scenarios of the other tests: scored decisions, whose copies keep no
/// trace; the gates; an agent; a provider followed.
#[test]
fn a_trace_changes_nothing_whatever_decides_the_run() {
    let (snapshot, events) = history(&THERE_AND_BACK);
    let enter = AgentAction::Enter {
        lower_pct: 0.1,
        upper_pct: 1.0,
    };
    let mut cases = vec![
        scored(FixedRule::Flip, 3 * HOUR),
        scored(FixedRule::Close, 2 * HOUR),
        around(FixedRule::Wait),
        Settings {
            recenter_after: Some(0),
            ..around(FixedRule::Wait)
        },
        Settings {
            max_loss_pct: Some(0.2),
            ..settings(FixedRule::Wait)
        },
        Settings {
            loss_limit: LossLimit::new(0.2).unwrap(),
            ..settings(FixedRule::Wait)
        },
        Settings {
            max_seconds_beyond: Some(HOUR),
            max_vol_to_width: Some(20.0),
            ..settings(FixedRule::Wait)
        },
        Settings {
            random_entry: Some(RandomEntry { seed: 7, rate: 0.5 }),
            max_share_of_in_range_liquidity: Some(0.000_001),
            ..settings(FixedRule::Wait)
        },
        Settings {
            regime: Regime {
                trend_min_ticks: Some(-10.0),
                band_max: Some(0.9),
                max_efficiency: Some(0.9),
                trend_window: 2 * HOUR,
                chop_window: 2 * HOUR,
                band_window: 2 * HOUR,
                ..Regime::off()
            },
            ..settings(FixedRule::Wait)
        },
        agent(vec![
            decision(T0, enter, 2 * HOUR),
            decision(T0 + 3 * HOUR, AgentAction::Exit, 30 * DAY),
        ]),
        Settings {
            follow: Some(vec![span(1, Some(4), -20, 20)]),
            ..settings(FixedRule::Wait)
        },
    ];
    cases.push(Settings {
        place: Place::Nearest,
        exit_vol_to_width: Some(0.001),
        ..settings(FixedRule::Wait)
    });
    for s in &cases {
        let plain = run(snapshot.clone(), &events, s).unwrap();
        let (out, _) = run_traced(snapshot.clone(), &events, s).unwrap();
        assert_eq!(out, plain);
    }
}

#[test]
fn the_trace_names_the_gate_that_kept_the_run_out() {
    // The volatility gate, on the wild day.
    let (snapshot, events) = wild_then_calm();
    let gated = Settings {
        max_vol_to_width: Some(20.0),
        ..settings(FixedRule::Close)
    };
    let (_, trace) = run_traced(snapshot, &events, &gated).unwrap();
    let wild = spans(&trace)[0];
    assert_eq!(wild.blocker.kind, BlockerKind::Volatility);
    let vol = wild.blocker.measure.unwrap();
    // At most 20 widths of 20 ticks a day: about 4.1%.
    assert_eq!(vol.what, What::Volatility);
    assert!((vol.max.unwrap() - ticks_to_pct(400.0)).abs() < 1e-9);
    assert_eq!(vol.window, Some(DAY));
    // Over the limit at every look that could measure it.
    assert!(wild.low.unwrap().0 > vol.max.unwrap());

    // A trend gate that asks for a rise the history does not have, and a
    // random draw that lets no look through.
    let (snapshot, events) = history(&THERE_AND_BACK);
    let rising = Settings {
        regime: Regime {
            trend_min_ticks: Some(500.0),
            trend_window: 2 * HOUR,
            ..Regime::off()
        },
        ..settings(FixedRule::Wait)
    };
    let (out, trace) = run_traced(snapshot.clone(), &events, &rising).unwrap();
    assert!(out.campaigns.is_empty());
    assert_eq!(trace.items.len(), 1);
    let trend = spans(&trace)[0];
    assert_eq!((trend.blocker.kind, trend.looks), (BlockerKind::Trend, 8));
    let measure = trend.blocker.measure.unwrap();
    assert_eq!(
        (measure.what, measure.window),
        (What::Trend, Some(2 * HOUR))
    );
    assert!((measure.min.unwrap() - ticks_to_pct(500.0)).abs() < 1e-9);
    assert_eq!(measure.max, None);

    let unlucky = Settings {
        random_entry: Some(RandomEntry {
            seed: 1,
            rate: 1e-12,
        }),
        ..settings(FixedRule::Wait)
    };
    let (_, trace) = run_traced(snapshot, &events, &unlucky).unwrap();
    let draw = spans(&trace)[0];
    assert_eq!((draw.blocker.kind, draw.looks), (BlockerKind::Random, 8));
    assert_eq!(draw.blocker.measure.unwrap().value, Some(1e-12));
}

// --- the longest an exit waits for gas (`exit.max_gas_wait`) and the cap on
// --- an exit's gas price (`exit.max_gas_gwei`) -------------------------------

/// The stop of `an_exit_waits_while_its_gas_is_over_the_bound_...`, on a
/// history where gas stays at 101 gwei from block 1,002 on: with a bound
/// of 2% the stop is held to the end of the history.
fn dear_from_1002(ticks: &[i32]) -> (PoolSnapshot, Vec<TimedEvent>, Arc<BlockFees>) {
    let (snapshot, events) = block_by_block(ticks);
    let mut gwei = vec![100; ticks.len()];
    gwei[..2].fill(10);
    (snapshot, events, base_fees(&gwei))
}

#[test]
fn an_exit_held_for_its_gas_goes_once_it_has_waited_the_longest() {
    let (snapshot, events, fees) =
        dear_from_1002(&[5, 6, -50, -60, -61, -62, -63, -64, -65, -66, -67]);
    let stop = |bound, wait| Settings {
        max_loss_pct: Some(0.8),
        max_exit_gas_wait: wait,
        ..bounded(bound, &fees)
    };
    let free = run(snapshot.clone(), &events, &stop(None, None)).unwrap();
    assert_eq!(free.campaigns[0].exit_reason, "stop_loss");
    assert_eq!(free.campaigns[0].closed_block, 1_003);
    // With the bound and no longest wait the stop is never followed.
    let never = run(snapshot.clone(), &events, &stop(Some(2.0), None)).unwrap();
    assert_eq!(never.campaigns[0].exit_reason, "window_end");
    // Held at the ends of blocks 1,002 and 1,003; at the end of 1,004 it
    // has been held for 24 seconds, the longest it waits, and is followed
    // at 5.05% of what went in. Filled in block 1,005.
    let waited = run(snapshot.clone(), &events, &stop(Some(2.0), Some(24))).unwrap();
    let campaign = &waited.campaigns[0];
    assert_eq!(campaign.exit_reason, "stop_loss");
    assert_eq!(
        (campaign.opened_block, campaign.closed_block),
        (1_001, 1_005)
    );
    // It paid the same gas as the stop that did not wait: 101 gwei.
    assert!((campaign.gas - free.campaigns[0].gas).abs() < 1e-9);
    assert_conserved(&waited);
    // One block is 12 seconds: a wait of 12 lets it go a block sooner, and
    // one of 13 is not yet over there.
    for (wait, closed) in [(12, 1_004), (13, 1_005), (25, 1_006), (60, 1_008)] {
        let out = run(snapshot.clone(), &events, &stop(Some(2.0), Some(wait))).unwrap();
        assert_eq!(out.campaigns[0].closed_block, closed, "a wait of {wait}s");
    }
    // Without a bound, or with one no exit's gas reaches, the wait changes
    // nothing.
    assert_eq!(
        run(snapshot.clone(), &events, &stop(None, Some(24))).unwrap(),
        free
    );
    assert_eq!(
        run(snapshot.clone(), &events, &stop(Some(6.0), Some(24))).unwrap(),
        free
    );
    // A wait of nothing is refused by name.
    let refused = run(snapshot, &events, &stop(Some(2.0), Some(0))).unwrap_err();
    assert!(
        refused.to_string().contains("exit.max_gas_wait"),
        "{refused}"
    );
}

#[test]
fn the_time_gas_holds_a_campaigns_exits_adds_up_when_the_rule_stops_asking() {
    // The stop is met at the ends of blocks 1,002 and 1,003, not at 1,004,
    // where price is back over the range, and again from 1,005 on.
    let (snapshot, events, fees) =
        dear_from_1002(&[5, 6, -50, -60, 6, -50, -60, -61, -62, -63, -64, -65]);
    let stop = |wait| Settings {
        max_loss_pct: Some(0.8),
        max_exit_gas_wait: wait,
        ..bounded(Some(2.0), &fees)
    };
    // Held at the ends of 1,002 and 1,003: withheld for 24 seconds by the
    // end of 1,004, where no rule asks. A price going back and forth over
    // the stop does not start the count anew: with a wait of 24 seconds
    // the stop is followed the next time it asks, at the end of 1,005.
    for (wait, closed) in [
        (12, 1_004),
        (24, 1_006),
        (25, 1_007),
        (36, 1_007),
        (37, 1_008),
    ] {
        let out = run(snapshot.clone(), &events, &stop(Some(wait))).unwrap();
        let campaign = &out.campaigns[0];
        assert_eq!(campaign.exit_reason, "stop_loss", "a wait of {wait}s");
        assert_eq!(
            (campaign.opened_block, campaign.closed_block),
            (1_001, closed),
            "a wait of {wait}s"
        );
    }
    // A new campaign starts its own count. With a wait of 12 seconds the
    // first closes in block 1,004 and the next opens in 1,005: its stop is
    // held at the end of that block and followed at the end of 1,006.
    let out = run(snapshot.clone(), &events, &stop(Some(12))).unwrap();
    let next = &out.campaigns[1];
    assert_eq!(next.exit_reason, "stop_loss");
    assert_eq!((next.opened_block, next.closed_block), (1_005, 1_007));
    // Without a longest wait it is held to the end of the history.
    let never = run(snapshot, &events, &stop(None)).unwrap();
    assert_eq!(never.campaigns[0].exit_reason, "window_end");
}

#[test]
fn an_exit_due_in_a_block_over_the_cap_on_its_gas_price_is_put_off() {
    // Gas at 101 gwei in blocks 1,002 to 1,005 and at 11 from 1,006.
    let (snapshot, events) = block_by_block(&[5, 6, -50, -60, -61, -62, -63, -64, -65]);
    let fees = base_fees(&[10, 10, 100, 100, 100, 100, 10, 10, 10]);
    for fill in [Fill::BlockStart, Fill::BlockEnd] {
        let stop = |cap, wait| Settings {
            max_loss_pct: Some(0.8),
            max_exit_gas_gwei: cap,
            max_exit_gas_wait: wait,
            fill,
            ..bounded(None, &fees)
        };
        let free = run(snapshot.clone(), &events, &stop(None, None)).unwrap();
        let first = &free.campaigns[0];
        assert_eq!(first.exit_reason, "stop_loss");
        assert_eq!((first.opened_block, first.closed_block), (1_001, 1_003));

        // Decided at the end of block 1,002 and due in 1,003: put off in
        // blocks 1,003 to 1,005, and carried out in 1,006 at 11 gwei.
        let held = run(snapshot.clone(), &events, &stop(Some(50.0), None)).unwrap();
        let put_off = &held.campaigns[0];
        assert_eq!(put_off.exit_reason, "stop_loss", "{fill:?}");
        assert_eq!((put_off.opened_block, put_off.closed_block), (1_001, 1_006));
        assert_eq!(put_off.amount_in, first.amount_in);
        let saved = 500_000.0 * 90e-9;
        assert!(
            (first.gas - put_off.gas - saved).abs() < 1e-9,
            "{fill:?}: {} against {}",
            first.gas,
            put_off.gas
        );
        assert_conserved(&held);
        // Nothing else was decided meanwhile: the next campaign opens after it.
        assert!(held
            .campaigns
            .get(1)
            .is_none_or(|next| next.opened_block > 1_006));

        // A price exactly at the cap passes; a cap over every price changes
        // nothing.
        assert!(run(snapshot.clone(), &events, &stop(Some(101.0), None)).unwrap() == free);
        assert!(run(snapshot.clone(), &events, &stop(Some(500.0), None)).unwrap() == free);
        // A cap under every price holds exits and no entry: the campaign
        // opens as before and is never closed by its stop.
        let never = run(snapshot.clone(), &events, &stop(Some(5.0), None)).unwrap();
        assert_eq!(never.campaigns[0].opened_block, 1_001, "{fill:?}");
        assert_eq!(never.campaigns[0].exit_reason, "window_end", "{fill:?}");

        // With a longest wait of 24 seconds: put off in blocks 1,003 and
        // 1,004, and carried out in 1,005 at 101 gwei.
        let waited = run(snapshot.clone(), &events, &stop(Some(50.0), Some(24))).unwrap();
        let campaign = &waited.campaigns[0];
        assert_eq!(campaign.exit_reason, "stop_loss", "{fill:?}");
        assert_eq!(campaign.closed_block, 1_005, "{fill:?}");
        assert!((campaign.gas - first.gas).abs() < 1e-9, "{fill:?}");
        assert_conserved(&waited);
    }

    // Unlike the bound, the cap holds the loss limit's exit as it holds
    // every other, as the live trader's does.
    let limited = Settings {
        loss_limit: LossLimit::new(0.8).unwrap(),
        max_exit_gas_gwei: Some(50.0),
        ..bounded(None, &fees)
    };
    let out = run(snapshot.clone(), &events, &limited).unwrap();
    assert_eq!(out.campaigns[0].exit_reason, "loss_limit");
    assert_eq!(out.campaigns[0].closed_block, 1_006);
    assert!(out.summary.halted_by_loss_limit);

    // A cap that is not a number of gwei above 0 is refused by name.
    for cap in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let refused = run(
            snapshot.clone(),
            &events,
            &Settings {
                max_exit_gas_gwei: Some(cap),
                ..bounded(None, &fees)
            },
        )
        .unwrap_err();
        assert!(
            refused.to_string().contains("exit.max_gas_gwei"),
            "{cap}: {refused}"
        );
    }
}

#[test]
fn an_exit_that_waited_the_longest_under_the_bound_is_not_put_off_by_the_cap() {
    let (snapshot, events, fees) =
        dear_from_1002(&[5, 6, -50, -60, -61, -62, -63, -64, -65, -66, -67]);
    let stop = |bound, cap| Settings {
        max_loss_pct: Some(0.8),
        max_exit_gas_gwei: cap,
        max_exit_gas_wait: Some(24),
        ..bounded(bound, &fees)
    };
    // The bound alone: followed at the end of block 1,004, filled in 1,005.
    let bound = run(snapshot.clone(), &events, &stop(Some(2.0), None)).unwrap();
    assert_eq!(bound.campaigns[0].closed_block, 1_005);
    // With the cap beside it the exit lands there all the same: it has
    // waited the longest once, and does not wait a second time.
    let both = run(snapshot.clone(), &events, &stop(Some(2.0), Some(50.0))).unwrap();
    assert_eq!(both, bound);
    // The cap alone waits from the block the exit is due in: decided at
    // the end of block 1,002, put off in 1,003 and 1,004, landed in 1,005.
    let cap = run(snapshot, &events, &stop(None, Some(50.0))).unwrap();
    assert_eq!(cap.campaigns[0].closed_block, 1_005);
}

/// The loss limit's close takes the place of whatever is waiting. Where
/// that is an exit waiting for gas, the wait is not counted anew: the
/// position has been waiting to get out since the first exit was due.
#[test]
fn the_loss_limits_exit_goes_on_from_the_wait_of_the_exit_it_replaces() {
    // The stop is asked for at the end of block 1,002; the fall at block
    // 1,005 takes the run through its loss limit. Gas is 101 gwei from
    // block 1,002 to the end.
    let (snapshot, events, fees) =
        dear_from_1002(&[5, 6, -50, -51, -52, -300, -301, -302, -303, -304, -305]);
    for fill in [Fill::BlockStart, Fill::BlockEnd] {
        let stop = |limit: f64| Settings {
            max_loss_pct: Some(0.8),
            loss_limit: LossLimit::new(limit).unwrap(),
            max_exit_gas_gwei: Some(50.0),
            max_exit_gas_wait: Some(36),
            fill,
            ..bounded(None, &fees)
        };
        // The stop alone: put off in blocks 1,003 to 1,005, 36 seconds
        // after it was first due it goes, in block 1,006.
        let alone = run(snapshot.clone(), &events, &stop(50.0)).unwrap();
        assert_eq!(alone.campaigns[0].exit_reason, "stop_loss", "{fill:?}");
        assert_eq!(alone.campaigns[0].closed_block, 1_006, "{fill:?}");
        assert!(!alone.summary.halted_by_loss_limit);
        // The loss limit's close replaces it at the end of block 1,005 and
        // lands in the same block 1,006, not 36 seconds after its own.
        let replaced = run(snapshot.clone(), &events, &stop(2.0)).unwrap();
        assert!(replaced.summary.halted_by_loss_limit, "{fill:?}");
        assert_eq!(replaced.campaigns[0].exit_reason, "loss_limit", "{fill:?}");
        assert_eq!(replaced.campaigns[0].closed_block, 1_006, "{fill:?}");
        assert_conserved(&replaced);
    }

    // The same for an exit that went because it had waited the longest
    // under the bound: with two blocks between deciding and landing, the
    // loss limit's close replaces it before it lands, and the cap on the
    // gas price does not put that close off either. The entry lands in
    // block 1,002, gas is 101 gwei from block 1,003, the stop is asked for
    // at the end of 1,003 and price falls through the loss limit in 1,006.
    let (snapshot, events) =
        block_by_block(&[5, 6, 7, -50, -51, -52, -300, -301, -302, -303, -304]);
    let fees = base_fees(&[10, 10, 10, 100, 100, 100, 100, 100, 100, 100, 100]);
    let both = |limit: f64| Settings {
        max_loss_pct: Some(0.8),
        loss_limit: LossLimit::new(limit).unwrap(),
        max_exit_gas_gwei: Some(50.0),
        max_exit_gas_wait: Some(24),
        latency_blocks: 2,
        ..bounded(Some(2.0), &fees)
    };
    // Held at the ends of 1,003 and 1,004, followed at the end of 1,005,
    // landing in 1,007.
    let alone = run(snapshot.clone(), &events, &both(50.0)).unwrap();
    assert_eq!(alone.campaigns[0].opened_block, 1_002);
    assert_eq!(alone.campaigns[0].exit_reason, "stop_loss");
    assert_eq!(alone.campaigns[0].closed_block, 1_007);
    // The loss limit at the end of 1,006: its close lands in 1,008.
    let replaced = run(snapshot, &events, &both(2.5)).unwrap();
    assert_eq!(replaced.campaigns[0].exit_reason, "loss_limit");
    assert_eq!(replaced.campaigns[0].closed_block, 1_008);
}

#[test]
fn the_trace_shows_an_exit_put_off_and_one_that_went_because_it_had_waited() {
    let (snapshot, events) = block_by_block(&[5, 6, -50, -60, -61, -62, -63, -64, -65]);
    let fees = base_fees(&[10, 10, 100, 100, 100, 100, 10, 10, 10]);
    // The cap: put off in blocks 1,003 to 1,005.
    let capped = Settings {
        max_loss_pct: Some(0.8),
        max_exit_gas_gwei: Some(50.0),
        ..bounded(None, &fees)
    };
    let (out, trace) = run_traced(snapshot.clone(), &events, &capped).unwrap();
    assert_eq!(out, run(snapshot.clone(), &events, &capped).unwrap());
    let put_off = spans(&trace)
        .into_iter()
        .find(|span| span.blocker.kind == BlockerKind::ExitGasCap)
        .expect("a span for the exit put off");
    assert_eq!((put_off.first.block, put_off.last.block), (1_003, 1_005));
    assert_eq!(put_off.looks, 3);
    assert_eq!(put_off.blocker.rule, Some("stop_loss"));
    let gas = put_off.blocker.measure.unwrap();
    assert_eq!(
        (gas.what, gas.value, gas.max),
        (What::Gas, Some(101.0), Some(50.0))
    );
    let closed = actions(&trace)[1];
    assert_eq!((closed.action, closed.reason), ("close", Some("stop_loss")));
    assert_eq!(closed.decided.block, 1_002);
    assert_eq!(closed.filled.unwrap().block, 1_006);
    // It did not wait the longest: nothing says it did.
    assert!(closed.why.iter().all(|m| m.what != What::ExitWait));

    // The same with a longest wait of 24 seconds: it lands in block 1,005,
    // and the close says how long it had waited.
    let waiting = Settings {
        max_exit_gas_wait: Some(24),
        ..capped.clone()
    };
    let (_, trace) = run_traced(snapshot.clone(), &events, &waiting).unwrap();
    let closed = actions(&trace)[1];
    assert_eq!(closed.filled.unwrap().block, 1_005);
    let waited = closed
        .why
        .iter()
        .find(|m| m.what == What::ExitWait)
        .expect("how long it waited");
    assert_eq!((waited.value, waited.min), (Some(24.0), Some(24.0)));

    // Under the bound: held at the ends of blocks 1,002 and 1,003, followed
    // at the end of 1,004 after 24 seconds.
    let bounded_wait = Settings {
        max_loss_pct: Some(0.8),
        max_exit_gas_wait: Some(24),
        ..bounded(Some(2.0), &fees)
    };
    let (out, trace) = run_traced(snapshot.clone(), &events, &bounded_wait).unwrap();
    assert_eq!(out, run(snapshot, &events, &bounded_wait).unwrap());
    let held = spans(&trace)
        .into_iter()
        .find(|span| span.blocker.kind == BlockerKind::ExitGas)
        .expect("a span for the held exit");
    assert_eq!(
        (held.first.block, held.last.block, held.looks),
        (1_002, 1_003, 2)
    );
    let closed = actions(&trace)[1];
    assert_eq!(closed.decided.block, 1_004);
    assert_eq!(closed.filled.unwrap().block, 1_005);
    let waited = closed
        .why
        .iter()
        .find(|m| m.what == What::ExitWait)
        .expect("how long it waited");
    assert_eq!((waited.value, waited.min), (Some(24.0), Some(24.0)));
    // The stop's own measurement is still the first thing it says.
    assert_eq!(closed.why[0].what, What::Loss);
}
