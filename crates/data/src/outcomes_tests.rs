//! The recorder on scripted histories whose amounts come from the pool
//! math itself.

use alloy_primitives::U256;
use lpbot_venues::uniswap_v3::pool::fees_earned;

use super::*;
use crate::manager::manager_root;
use crate::positions::tests::{key, owner, pool_address, Script};
use crate::positions::MANAGER;
use crate::store::testing::TempDir;
use crate::store::{EventStore, StoredLog};

fn time_of(block: u64) -> u64 {
    1_700_000_000 + block * 12
}

/// The pool as it was before a script's first block.
fn snapshot() -> StoredSnapshot {
    StoredSnapshot {
        pool: pool_address(),
        token0: Address::repeat_byte(0x0A),
        token1: Address::repeat_byte(0x0B),
        block: 100,
        day: Day::of_time(time_of(101)),
        state: Script::replica().snapshot(),
    }
}

fn no_dollars(_: &LiveState, _: Address) -> Option<(f64, f64)> {
    None
}

/// The chain's answer when nothing was held before the history.
fn nothing_held(wanted: &[Wanted]) -> Result<Vec<Seed>, ChainError> {
    Ok(wanted
        .iter()
        .map(|w| match w {
            Wanted::Pool { key, .. } => Seed::Pool {
                key: *key,
                liquidity: 0,
                last_inside: Default::default(),
                owed: (0, 0),
            },
            Wanted::Nft { token, .. } => Seed::Nft {
                token: *token,
                state: None,
            },
        })
        .collect())
}

/// A state and a recorder at a snapshot, fed a script's logs.
struct Run {
    state: LiveState,
    recorder: Recorder,
}

impl Run {
    /// `exact`: the chain is there to ask about positions first met.
    fn at(snapshot: &StoredSnapshot, exact: bool) -> Self {
        let snapshots = [snapshot.clone()];
        let mut state = LiveState::from_snapshots(&snapshots, 0);
        state.record_from = u64::MAX;
        state.set_record(true);
        Self {
            state,
            recorder: Recorder::new(&snapshots, exact),
        }
    }

    fn feed(&mut self, logs: &[ChainLog], seeds: Option<SeedReader<'_>>) {
        follow_logs(
            &mut self.state,
            &mut self.recorder,
            logs,
            seeds,
            &no_dollars,
        )
        .unwrap();
        let (anomalies, _) = self.state.book.take_anomalies();
        assert!(anomalies.is_empty() || seeds.is_none(), "{anomalies:?}");
    }

    /// The outcomes of a whole script: the closed ones, then what is left.
    fn all(script: &Script) -> Vec<Outcome> {
        let mut run = Run::at(&snapshot(), true);
        run.feed(&script.logs, Some(&nothing_held));
        let mut outcomes = run.recorder.take_done();
        outcomes.extend(run.recorder.finish(&run.state, &no_dollars));
        outcomes
    }
}

fn of(outcomes: &[Outcome], id: PositionId) -> Vec<&Outcome> {
    outcomes.iter().filter(|o| o.id == id).collect()
}

fn sum(a: (U256, U256), b: (U256, U256)) -> (U256, U256) {
    (a.0 + b.0, a.1 + b.1)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

const E15: u64 = 1_000_000_000_000_000;
const E17: u128 = 100_000_000_000_000_000;

#[test]
fn amounts_are_counted_in_either_token_at_the_price_given() {
    // 2 of token0 and 300 of token1 at 100 token1 a token0.
    let worth = Worth::of((2.0, 300.0), 100.0, Some((50.0, 0.5)));
    assert_eq!(worth.token0, 5.0);
    assert_eq!(worth.token1, 500.0);
    assert_eq!(worth.usd, Some(250.0));
    // The other way round: the same amounts with the tokens swapped.
    let swapped = Worth::of((300.0, 2.0), 0.01, Some((0.5, 50.0)));
    assert_eq!(swapped.token0, 500.0);
    assert_eq!(swapped.token1, 5.0);
    assert_eq!(swapped.usd, Some(250.0));

    // A sum loses its dollars once a part has none.
    let mut total = Worth::default();
    total.add(worth);
    assert_eq!(total.usd, Some(250.0));
    total.add(Worth::of((1.0, 0.0), 100.0, None));
    assert_eq!(total.token1, 600.0);
    assert_eq!(total.usd, None);
}

#[test]
fn a_position_closed_inside_the_history_is_written_with_what_it_did() {
    let mut s = Script::new();
    let (base, lp) = (owner(0xB0), owner(0xA1));
    s.tx(); // 101
    s.mint(base, -600, 600, 10 * E17);
    s.tx(); // 102
    let deposited = s.mint(lp, -120, 120, 5 * E17);
    let at_mint = s.chain.fee_growth_inside(-120, 120);
    s.tx(); // 103
    s.swap(true, E15);
    assert!((-120..120).contains(&s.chain.tick()));
    s.tx(); // 104: the price leaves the range below
    s.swap(true, 20 * E15);
    assert!(s.chain.tick() < -120 && s.chain.tick() > -600);
    s.skip_to(200);
    s.tx(); // 200: and comes back
    s.swap(false, 15 * E15);
    assert!((-120..120).contains(&s.chain.tick()));
    s.skip_to(300);
    s.tx(); // 300: taken out and paid in one transaction
    let at_burn = s.chain.fee_growth_inside(-120, 120);
    let principal = s.burn(lp, -120, 120, 5 * E17);
    let fees = (
        fees_earned(at_burn.0, at_mint.0, 5 * E17),
        fees_earned(at_burn.1, at_mint.1, 5 * E17),
    );
    assert!(!fees.0.is_zero() && !fees.1.is_zero());
    s.collect(lp, -120, 120, sum(principal, fees));
    let price_at_close = raw_price(&s.chain);

    let outcomes = Run::all(&s);
    let mine = of(&outcomes, PositionId::Pool(key(lp, -120, 120)));
    assert_eq!(mine.len(), 1);
    let o = mine[0];
    assert_eq!(o.end, End::Closed);
    assert!(o.whole, "minted into a range nobody held");
    assert_eq!(o.owner, lp);
    assert_eq!(o.range, key(lp, -120, 120).range);
    let first = o.first.unwrap();
    assert_eq!((first.at.block, first.tick, first.price), (102, 0, 1.0));
    let last = o.last.unwrap();
    assert_eq!(last.at.block, 300);
    assert_eq!(last.tick, s.chain.tick());
    assert_eq!(last.price, price_at_close);
    assert_eq!(o.changed.block, 300);

    assert_eq!(o.deposited, pair(deposited));
    assert_eq!(o.withdrawn, pair(principal));
    assert_eq!(o.collected, pair(sum(principal, fees)));
    assert_eq!(o.fees, pair(fees));
    assert_eq!(o.left, (0.0, 0.0));
    assert_eq!((o.deposits, o.withdrawals, o.collects), (1, 1, 1));

    // In at the price of block 102, which is one; out at block 300's.
    assert!(close(o.put_in.token1, o.deposited.0 + o.deposited.1));
    assert!(close(o.put_in.token0, o.deposited.0 + o.deposited.1));
    assert!(close(
        o.taken_out.token1,
        o.collected.0 * price_at_close + o.collected.1
    ));
    assert!(close(
        o.taken_out.token0,
        o.collected.0 + o.collected.1 / price_at_close
    ));
    assert_eq!(o.put_in.usd, None, "no dollar prices were given");

    // Against holding the deposit, at the closing price; and what came
    // out over what went in, in each token.
    let held = o.deposited.0 * price_at_close + o.deposited.1;
    let against = o.against_holding().unwrap();
    assert!(close(against, o.taken_out.token1 / held - 1.0));
    assert!(against.abs() < 0.01, "fees and a round trip: {against}");
    let (in0, in1) = o.returns().unwrap();
    assert!(close(in1, o.taken_out.token1 / o.put_in.token1 - 1.0));
    assert!(close(in0, o.taken_out.token0 / o.put_in.token0 - 1.0));
    // The price ended lower: token0 is worth less, so the same result
    // reads better counted in token0 than in token1.
    assert!(price_at_close < 1.0 && in0 > in1);

    // Held from block 102 to 300; in range until 104 and again from 200.
    assert_eq!(o.seconds_held, (300 - 102) * 12);
    assert_eq!(o.seconds_in_range, ((104 - 102) + (300 - 200)) * 12);
    assert_eq!(o.tick_before, [None; 3], "the history is minutes old");
    assert_eq!(o.hourly_swing, None);
}

#[test]
fn an_nft_is_written_under_its_token_with_its_last_holder() {
    let mut s = Script::new();
    s.tx();
    s.mint(owner(0xB0), -600, 600, 10 * E17);
    s.mint_nft(9, owner(0x99), -60, 60, 3 * E17); // 102
    s.tx();
    s.swap(true, E15);
    s.tx();
    s.swap(false, 2 * E15);
    s.tx();
    s.transfer(owner(0x99), owner(0x98), 9);
    s.tx(); // 106
    let principal = s.burn(MANAGER, -60, 60, 3 * E17);
    s.decrease(9, 3 * E17, principal);

    // What the pool owes the manager for the range is all this NFT's.
    let mut run = Run::at(&snapshot(), true);
    run.feed(&s.logs, Some(&nothing_held));
    let owed = run
        .state
        .book
        .view(&PositionId::Nft(9))
        .unwrap()
        .ledger
        .owed;
    assert!(owed.0 > principal.0 && owed.1 > principal.1, "fees too");
    assert!(run.recorder.take_done().is_empty(), "not paid yet");

    let mut rest = s.clone();
    rest.logs.clear();
    rest.collect(MANAGER, -60, 60, owed);
    rest.manager_collect(9, owed);
    run.feed(&rest.logs, Some(&nothing_held));
    let done = run.recorder.take_done();
    assert_eq!(done.len(), 1, "the manager's own position is not written");
    let o = &done[0];
    assert_eq!(o.id, PositionId::Nft(9));
    assert_eq!(o.end, End::Closed);
    assert!(o.whole);
    assert_eq!(o.owner, owner(0x98));
    assert_eq!(o.first.unwrap().at.block, 102);
    assert_eq!(o.last.unwrap().at.block, 106);
    assert_eq!(o.collected, pair(owed));
    assert_eq!(o.withdrawn, pair(principal));
    assert!(close(o.collected.0, o.withdrawn.0 + o.fees.0));
    assert!(close(o.collected.1, o.withdrawn.1 + o.fees.1));
    assert_eq!(o.seconds_held, (106 - 102) * 12);
    assert_eq!(o.seconds_in_range, o.seconds_held);
    assert_eq!(run.recorder.following(), 1, "the base position");
}

#[test]
fn in_and_out_within_one_block_is_an_outcome_of_its_own_each_time() {
    let mut s = Script::new();
    let (base, quick) = (owner(0xB0), owner(0xC1));
    s.tx();
    s.mint(base, -600, 600, 10 * E17);
    // One round in block 102, two in block 103.
    let mut rounds = Vec::new();
    for (block, times) in [(102u64, 1), (103, 2)] {
        s.tx();
        assert_eq!(s.block, block);
        for _ in 0..times {
            let deposited = s.mint(quick, -60, 60, 20 * E17);
            let at_mint = s.chain.fee_growth_inside(-60, 60);
            s.swap(true, E15);
            let at_burn = s.chain.fee_growth_inside(-60, 60);
            let principal = s.burn(quick, -60, 60, 20 * E17);
            let fees = (
                fees_earned(at_burn.0, at_mint.0, 20 * E17),
                fees_earned(at_burn.1, at_mint.1, 20 * E17),
            );
            assert!(!fees.0.is_zero(), "the swap paid in token0");
            s.collect(quick, -60, 60, sum(principal, fees));
            rounds.push((block, deposited, sum(principal, fees), fees));
        }
    }

    let outcomes = Run::all(&s);
    let quick_ones = of(&outcomes, PositionId::Pool(key(quick, -60, 60)));
    assert_eq!(quick_ones.len(), 3);
    for (o, (block, deposited, paid, fees)) in quick_ones.iter().zip(&rounds) {
        assert_eq!(o.end, End::Closed);
        assert!(o.whole);
        assert_eq!(o.first.unwrap().at.block, *block);
        assert_eq!(o.last.unwrap().at.block, *block);
        assert_eq!((o.seconds_held, o.seconds_in_range), (0, 0));
        assert_eq!(o.deposited, pair(*deposited));
        assert_eq!(o.collected, pair(*paid));
        assert_eq!(o.fees, pair(*fees));
        assert_eq!((o.deposits, o.withdrawals, o.collects), (1, 1, 1));
    }
}

#[test]
fn what_is_still_in_the_pool_at_the_end_is_written_with_what_it_holds() {
    let mut s = Script::new();
    let (base, lp) = (owner(0xB0), owner(0xA1));
    s.tx(); // 101
    s.mint(base, -600, 600, 10 * E17);
    let base_at_mint = s.chain.fee_growth_inside(-600, 600);
    s.tx(); // 102
    s.mint(lp, -120, 120, 5 * E17);
    let at_mint = s.chain.fee_growth_inside(-120, 120);
    s.tx(); // 103
    s.swap(true, 3 * E15);
    s.tx(); // 104: taken out, not collected
    let at_burn = s.chain.fee_growth_inside(-120, 120);
    let principal = s.burn(lp, -120, 120, 5 * E17);
    let fees = (
        fees_earned(at_burn.0, at_mint.0, 5 * E17),
        fees_earned(at_burn.1, at_mint.1, 5 * E17),
    );

    let outcomes = Run::all(&s);
    assert_eq!(outcomes.len(), 2);
    let price = raw_price(&s.chain);

    let o = of(&outcomes, PositionId::Pool(key(lp, -120, 120)))[0];
    assert_eq!(o.end, End::Uncollected);
    assert!(o.whole);
    assert_eq!(o.last.unwrap().at.block, 104);
    assert_eq!(o.left, pair(sum(principal, fees)));
    assert_eq!(o.collected, (0.0, 0.0));
    assert!(close(o.taken_out.token1, o.left.0 * price + o.left.1));
    assert_eq!(o.seconds_held, (104 - 102) * 12);

    let b = of(&outcomes, PositionId::Pool(key(base, -600, 600)))[0];
    assert_eq!(b.end, End::Open);
    assert_eq!(b.last.unwrap().at.block, 104, "the end of the history");
    assert_eq!(b.seconds_held, (104 - 101) * 12);
    assert_eq!(b.seconds_in_range, b.seconds_held);
    // Its liquidity at the last price, and the fees the pool has not
    // credited yet.
    let base_now = s.chain.fee_growth_inside(-600, 600);
    let pending = (
        fees_earned(base_now.0, base_at_mint.0, 10 * E17),
        fees_earned(base_now.1, base_at_mint.1, 10 * E17),
    );
    assert!(!pending.0.is_zero());
    assert_eq!(b.fees, pair(pending));
    let held = amounts(10.0 * E17 as f64, -600, 600, price.sqrt());
    assert!(close(b.left.0, held.0 + f(pending.0)));
    assert!(close(b.left.1, held.1 + f(pending.1)));
    assert!(close(b.taken_out.token1, b.left.0 * price + b.left.1));
    assert!(
        b.taken_out.token1 > b.put_in.token1 * 0.99 && b.taken_out.token1 < b.put_in.token1 * 1.01,
        "about what went in"
    );
}

#[test]
fn only_a_position_seen_to_start_from_nothing_counts_as_whole() {
    let mut s = Script::new();
    let (base, old, new) = (owner(0xB0), owner(0xA1), owner(0xA2));
    // Before the history: the base position and an older one.
    s.tx();
    s.mint(base, -600, 600, 10 * E17);
    s.tx();
    s.mint(old, -120, 120, 3 * E17);
    let old_inside = s.chain.fee_growth_inside(-120, 120);
    let start = StoredSnapshot {
        block: s.block,
        state: s.chain.snapshot(),
        ..snapshot()
    };
    s.logs.clear();

    // The history: the older one leaves; a new one comes and goes in a
    // range the base position already holds; an NFT is minted and taken
    // out.
    s.tx();
    let principal = s.burn(old, -120, 120, 3 * E17);
    s.collect(old, -120, 120, principal);
    s.tx();
    s.mint(new, -600, 600, E17);
    s.tx();
    let principal = s.burn(new, -600, 600, E17);
    s.collect(new, -600, 600, principal);
    s.mint_nft(11, owner(0x11), -60, 60, E17);
    s.tx();
    let principal = s.burn(MANAGER, -60, 60, E17);
    s.decrease(11, E17, principal);
    s.collect(MANAGER, -60, 60, principal);
    s.manager_collect(11, principal);

    let ids = [
        PositionId::Pool(key(old, -120, 120)),
        PositionId::Pool(key(new, -600, 600)),
        PositionId::Nft(11),
    ];
    let whole = |outcomes: &[Outcome]| -> Vec<bool> {
        ids.iter()
            .map(|id| {
                let found = of(outcomes, *id);
                assert_eq!(found.len(), 1, "{id:?}");
                assert_eq!(found[0].end, End::Closed);
                found[0].whole
            })
            .collect()
    };

    // With the chain to ask: the older one held liquidity, the new one
    // nothing.
    let chain = |wanted: &[Wanted]| -> Result<Vec<Seed>, ChainError> {
        Ok(wanted
            .iter()
            .map(|w| match w {
                Wanted::Pool { key: k, .. } if *k == key(old, -120, 120) => Seed::Pool {
                    key: *k,
                    liquidity: 3 * E17,
                    last_inside: old_inside,
                    owed: (0, 0),
                },
                other => nothing_held(std::slice::from_ref(other)).unwrap().remove(0),
            })
            .collect())
    };
    let mut run = Run::at(&start, true);
    run.feed(&s.logs, Some(&chain));
    assert_eq!(whole(&run.recorder.take_done()), [false, true, true]);

    // Without it, a position first met in a range others hold cannot be
    // told from an older one; an NFT minted in the history can.
    let mut run = Run::at(&start, false);
    run.feed(&s.logs, None);
    assert_eq!(whole(&run.recorder.take_done()), [false, false, true]);
}

#[test]
fn a_position_used_again_is_whole_only_when_it_is_known_to_have_been_emptied() {
    let mut s = Script::new();
    let (base, old) = (owner(0xB0), owner(0xA1));
    s.tx();
    s.mint(base, -600, 600, 10 * E17);
    s.tx();
    s.mint(old, -120, 120, 3 * E17);
    let old_inside = s.chain.fee_growth_inside(-120, 120);
    let start = StoredSnapshot {
        block: s.block,
        state: s.chain.snapshot(),
        ..snapshot()
    };
    s.logs.clear();
    // The older position takes out a third, twice, then the rest, and
    // comes back.
    for part in [E17, E17, E17] {
        s.tx();
        let principal = s.burn(old, -120, 120, part);
        s.collect(old, -120, 120, principal);
    }
    s.tx();
    s.mint(old, -120, 120, 3 * E17);
    let id = PositionId::Pool(key(old, -120, 120));

    // With the chain to ask, the book knows it held three parts: it is
    // emptied once, by the third burn, and what comes after is new.
    let chain = |wanted: &[Wanted]| -> Result<Vec<Seed>, ChainError> {
        Ok(wanted
            .iter()
            .map(|w| match w {
                Wanted::Pool { key: k, .. } if *k == key(old, -120, 120) => Seed::Pool {
                    key: *k,
                    liquidity: 3 * E17,
                    last_inside: old_inside,
                    owed: (0, 0),
                },
                other => nothing_held(std::slice::from_ref(other)).unwrap().remove(0),
            })
            .collect())
    };
    let mut run = Run::at(&start, true);
    run.feed(&s.logs, Some(&chain));
    let done = run.recorder.take_done();
    assert_eq!(done.len(), 1);
    assert!(!done[0].whole, "it was there before the history");
    assert_eq!(
        done[0].first.unwrap().at.block,
        s.block - 3,
        "where the book first saw it holding something"
    );
    assert_eq!(done[0].last.unwrap().at.block, s.block - 1);
    assert_eq!(done[0].withdrawals, 3);
    assert_eq!(done[0].deposited, (0.0, 0.0), "it only took out");
    assert_eq!(done[0].against_holding(), None);
    assert_eq!(done[0].returns(), None);
    let rest = run.recorder.finish(&run.state, &no_dollars);
    let again = of(&rest, id)[0];
    assert!(again.whole, "emptied, it started again from nothing");
    assert_eq!((again.end, again.deposits), (End::Open, 1));

    // Without it, the book takes each burn for the last: the position
    // looks emptied three times. None of it counts as whole.
    let mut run = Run::at(&start, false);
    run.feed(&s.logs, None);
    let done = run.recorder.take_done();
    assert_eq!(done.len(), 3);
    assert!(done.iter().all(|o| !o.whole && o.first.is_none()));
    let rest = run.recorder.finish(&run.state, &no_dollars);
    assert!(!of(&rest, id)[0].whole);
}

#[test]
fn where_the_price_had_been_is_noted_at_the_opening() {
    let mut s = Script::new();
    let (base, lp) = (owner(0xB0), owner(0xA1));
    s.tx(); // 101, in the history's first hour
    s.mint(base, -6_000, 6_000, 100 * E17);
    // An hour is 300 blocks; the second hour starts at block 234. A swap
    // at the start of each of the next 60 hours, down and up in turn. The
    // position opens in the block of hour 54's swap: a day, to the
    // block, after hour 30's.
    let mut ticks = Vec::new();
    let mut opened = 0;
    for hour in 0..60u64 {
        s.skip_to(234 + hour * 300);
        s.tx();
        s.swap(hour % 2 == 0, (20 + hour) * E15);
        ticks.push(s.chain.tick());
        if hour == 54 {
            s.mint(lp, -120, 120, E17);
            opened = s.block;
        }
    }
    assert!(ticks.windows(2).all(|w| w[0] != w[1]));
    assert_eq!(time_of(opened) - time_of(234 + 30 * 300), 86_400);
    let outcomes = Run::all(&s);

    let o = of(&outcomes, PositionId::Pool(key(lp, -120, 120)))[0];
    assert_eq!(o.first.unwrap().at.block, opened);
    assert_eq!(
        o.tick_before,
        [Some(ticks[30]), None, None],
        "a day back it reaches; a week and a month it does not"
    );
    let changes: Vec<f64> = std::iter::once(0)
        .chain(ticks[..=54].iter().copied())
        .collect::<Vec<i32>>()
        .windows(2)
        .map(|w| f64::from(w[1] - w[0]))
        .collect();
    let mean = changes.iter().sum::<f64>() / changes.len() as f64;
    let swing =
        (changes.iter().map(|c| (c - mean).powi(2)).sum::<f64>() / changes.len() as f64).sqrt();
    assert!(swing > 0.0);
    assert!(
        close(o.hourly_swing.unwrap(), swing),
        "{:?} {swing}",
        o.hourly_swing
    );

    let b = of(&outcomes, PositionId::Pool(key(base, -6_000, 6_000)))[0];
    assert_eq!(b.tick_before, [None; 3]);
    assert_eq!(b.hourly_swing, None);
}

fn stored(logs: &[ChainLog]) -> Vec<StoredLog> {
    logs.iter()
        .map(|l| StoredLog {
            block_number: l.block,
            block_time: l.time,
            log_index: l.log_index,
            tx_hash: l.tx_hash,
            topics: l.topics.clone(),
            data: l.data.clone(),
        })
        .collect()
}

#[test]
fn the_stored_history_replays_day_by_day_into_outcomes() {
    let mut s = Script::new();
    s.tx();
    s.mint(owner(0xB0), -600, 600, 10 * E17);
    s.mint_nft(7, owner(0x77), -120, 120, 4 * E17); // 102
    s.tx();
    s.swap(true, E15);
    // The next day the NFT is taken out and paid.
    s.skip_to(600);
    s.tx();
    let principal = s.burn(MANAGER, -120, 120, 4 * E17);
    s.decrease(7, 4 * E17, principal);
    let mut probe = Run::at(&snapshot(), true);
    probe.feed(&s.logs, Some(&nothing_held));
    let owed = probe
        .state
        .book
        .view(&PositionId::Nft(7))
        .unwrap()
        .ledger
        .owed;
    s.collect(MANAGER, -120, 120, owed);
    s.manager_collect(7, owed);

    let (first, second) = (Day::of_time(time_of(101)), Day::of_time(time_of(600)));
    assert_eq!(second, first.next());
    let dir = TempDir::new("outcomes-replay");
    let pools = EventStore::new(dir.path());
    let manager = EventStore::new(manager_root(dir.path()));
    for day in [first, second] {
        let (of_manager, of_pool): (Vec<ChainLog>, Vec<ChainLog>) = s
            .logs
            .iter()
            .filter(|l| Day::of_time(l.time) == day)
            .cloned()
            .partition(|l| l.address == MANAGER);
        pools
            .write_day("ethereum", pool_address(), day, &stored(&of_pool), true)
            .unwrap();
        manager
            .write_day("ethereum", MANAGER, day, &stored(&of_manager), true)
            .unwrap();
    }

    // Two dollars a unit of token0, one a unit of token1.
    let dollars = |_: &LiveState, _: Address| Some((2.0, 1.0));
    let mut days = Vec::new();
    let (state, rest) = replay_outcomes(
        dir.path(),
        "ethereum",
        &[snapshot()],
        second,
        Some(&nothing_held),
        &dollars,
        |day, state, closed| {
            days.push((day, state.at.block, closed));
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(state.at.block, 600);
    assert_eq!(state.pools[&pool_address()].pool, s.chain);
    assert_eq!(days.len(), 2);
    assert_eq!((days[0].0, days[0].1), (first, 103));
    assert!(days[0].2.is_empty(), "nothing closed on the first day");
    assert_eq!(days[1].0, second);
    let closed = &days[1].2;
    assert_eq!(closed.len(), 1);
    let o = &closed[0];
    assert_eq!(o.id, PositionId::Nft(7));
    assert!(o.whole);
    assert_eq!(o.seconds_held, (600 - 102) * 12);
    assert_eq!(
        o.put_in.usd,
        Some(2.0 * o.deposited.0 + o.deposited.1),
        "one deposit at the dollar prices given"
    );
    assert_eq!(o.taken_out.usd, Some(2.0 * o.collected.0 + o.collected.1));

    assert_eq!(rest.len(), 1, "the base position is still there");
    assert_eq!(rest[0].end, End::Open);
    assert!(rest[0].taken_out.usd.is_some());

    // A day that is not stored stops the replay.
    let missing = replay_outcomes(
        dir.path(),
        "ethereum",
        &[snapshot()],
        second.next(),
        None,
        &no_dollars,
        |_, _, _| Ok(()),
    );
    assert!(matches!(missing, Err(LiveError::Store(_))));
}
