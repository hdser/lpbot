//! The rows in both token orders, the table, and the command over a small
//! stored history, offline.

use alloy_primitives::{B256, I256, U256};
use lpbot_data::fee_check::collect_topic;
use lpbot_data::manager::manager_root;
use lpbot_data::outcomes::{End, Mark, Worth};
use lpbot_data::positions::{PoolKey, Range, Stamp, MANAGER};
use lpbot_data::snapshot::{SnapshotStore, StoredSnapshot};
use lpbot_data::store::{EventStore, StoredLog};
use lpbot_sim::tables::read_table;
use lpbot_venues::uniswap_v3::events::{encode_log, topics, PoolEvent};
use lpbot_venues::uniswap_v3::pool::{fees_earned, Pool, SwapEvent};
use lpbot_venues::uniswap_v3::tick_math::{get_sqrt_ratio_at_tick, MIN_SQRT_RATIO};

use super::*;

fn config() -> Config {
    crate::chain_cmd::load_base_config(Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../config/mainnet.yml"
    )))
    .unwrap()
}

fn token(symbol: &str) -> Address {
    let (_, tokens) = crate::chain_cmd::chain_addresses(&config(), "ethereum").unwrap();
    tokens[symbol].0
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

fn label(name: &str) -> PoolLabel {
    PoolLabel {
        pool: "0xpool".into(),
        name: name.into(),
        price_unit: String::new(),
    }
}

/// A position that put in `deposited` at raw price `price` and took the
/// same out at the same price, with nothing else filled in.
fn outcome(deposited: (f64, f64), price: f64) -> Outcome {
    let mark = |block: u64| Mark {
        at: Stamp {
            block,
            time: 1_700_000_000 + block * 12,
        },
        tick: 0,
        price,
    };
    Outcome {
        id: PositionId::Nft(5),
        range: Range {
            pool: Address::repeat_byte(1),
            tick_lower: -600,
            tick_upper: 600,
        },
        owner: Address::repeat_byte(7),
        end: End::Closed,
        whole: true,
        first: Some(mark(10)),
        last: Some(mark(20)),
        changed: mark(20).at,
        deposited,
        withdrawn: deposited,
        collected: deposited,
        fees: (0.0, 0.0),
        left: (0.0, 0.0),
        put_in: Worth::of(deposited, price, None),
        taken_out: Worth::of(deposited, price, None),
        deposits: 1,
        withdrawals: 1,
        collects: 1,
        seconds_held: 120,
        seconds_in_range: 60,
        tick_before: [Some(-3), None, None],
        hourly_swing: Some(4.0),
    }
}

#[test]
fn rows_are_in_whole_tokens_whichever_token_comes_first() {
    // USDC/WETH: the dollar is token0. 2,000 USDC and 1 WETH at $2,000.
    let usdc_weth = Quote {
        symbol0: "USDC".into(),
        symbol1: "WETH".into(),
        decimals0: 6,
        decimals1: 18,
        dollar: Some(DollarSide::Zero),
        reference: None,
    };
    let raw = 0.0005 * 1e12; // WETH wei per USDC unit
    let row = outcome_row(
        &label("USDC/WETH 0.05"),
        &usdc_weth,
        500,
        &outcome((2_000e6, 1e18), raw),
    );
    assert_eq!(row.dollar_token, Some(0));
    assert!(close(row.deposited.0, 2_000.0) && close(row.deposited.1, 1.0));
    assert!(close(row.opened_price.unwrap(), 0.0005), "WETH per USDC");
    assert!(close(row.put_in.0, 4_000.0), "all as USDC");
    assert!(close(row.put_in.1, 2.0), "all as WETH");
    assert_eq!((row.kind, row.token_id), ("nft", Some(5)));
    assert_eq!(row.ended, "closed");

    // WETH/USDT: the dollar is token1. The same position the other way
    // round.
    let weth_usdt = Quote {
        symbol0: "WETH".into(),
        symbol1: "USDT".into(),
        decimals0: 18,
        decimals1: 6,
        dollar: Some(DollarSide::One),
        reference: None,
    };
    let raw = 2_000.0 / 1e12; // USDT units per WETH wei
    let mut other = outcome((1e18, 2_000e6), raw);
    other.id = PositionId::Pool(PoolKey {
        owner: other.owner,
        range: other.range,
    });
    let row = outcome_row(&label("WETH/USDT 0.3"), &weth_usdt, 3_000, &other);
    assert_eq!(row.dollar_token, Some(1));
    assert!(close(row.deposited.0, 1.0) && close(row.deposited.1, 2_000.0));
    assert!(close(row.opened_price.unwrap(), 2_000.0), "USDT per WETH");
    assert!(close(row.put_in.0, 2.0), "all as WETH");
    assert!(close(row.put_in.1, 4_000.0), "all as USDT");
    assert_eq!((row.kind, row.token_id), ("pool", None));
    // Out what went in, at the same price: level with holding, in either
    // token.
    assert!(close(row.against_holding.unwrap(), 0.0));
    assert!(close(row.return_token0.unwrap(), 0.0));
    assert!(close(row.return_token1.unwrap(), 0.0));
}

#[test]
fn the_table_has_a_row_a_position_and_reads_back() {
    let quote = Quote {
        symbol0: "WETH".into(),
        symbol1: "USDT".into(),
        decimals0: 18,
        decimals1: 6,
        dollar: Some(DollarSide::One),
        reference: None,
    };
    let mut open = outcome((1e18, 0.0), 2e-9);
    open.end = End::Open;
    open.first = None;
    open.hourly_swing = Some(f64::NAN);
    let rows: Vec<OutcomeRow> = [outcome((1e18, 2_000e6), 2e-9), open]
        .iter()
        .map(|o| outcome_row(&label("WETH/USDT 0.3"), &quote, 3_000, o))
        .collect();
    let table = outcomes_table(&rows);
    assert_eq!(table.name, TABLE);
    assert_eq!(table.rows(), 2);
    let mut names: Vec<&str> = table.columns.iter().map(|(n, _)| n.as_str()).collect();
    let count = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), count, "no column twice");

    let dir = std::env::temp_dir().join(format!("lpbot-outcomes-table-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = write_table(&dir, "2026-11", &table).unwrap();
    assert_eq!(path, dir.join(TABLE).join("2026-11.parquet"));
    let back = read_table(&path).unwrap();
    assert_eq!(back, table);
    assert_eq!(
        back.column("opened_block"),
        Some(&Column::Int(vec![Some(10), None]))
    );
    assert_eq!(
        back.column("ended"),
        Some(&Column::Text(vec![
            Some("closed".into()),
            Some("open".into())
        ]))
    );
    assert_eq!(
        back.column("hourly_swing_ticks"),
        Some(&Column::Float(vec![Some(4.0), None])),
        "a figure that is not a number is left empty"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn signed(value: i32) -> B256 {
    B256::from(
        I256::try_from(value)
            .unwrap()
            .into_raw()
            .to_be_bytes::<32>(),
    )
}

fn words(values: &[U256]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes::<32>()).collect()
}

/// A stored history of one USDC/WETH pool over two days: a wide position
/// that stays, and one around the price that earns from a swap and is
/// taken out the next day.
struct History {
    lake: PathBuf,
    pool: Address,
    days: [Day; 2],
    /// What the position around the price put in and was paid, in
    /// smallest units.
    deposited: (U256, U256),
    paid: (U256, U256),
}

fn history(name: &str) -> History {
    let lake = std::env::temp_dir().join(format!("lpbot-outcomes-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&lake);
    let pool = Address::repeat_byte(0x51);
    let days = [
        Day::from_ymd(2026, 11, 30).unwrap(),
        Day::from_ymd(2026, 12, 1).unwrap(),
    ];
    // ETH at $2,000: 5e8 wei per USDC unit.
    let tick = ((5e8f64).ln() / 1.0001f64.ln()).round() as i32;
    let near = tick.div_euclid(10) * 10;
    let mut chain = Pool::new(500, 10);
    chain
        .initialize(get_sqrt_ratio_at_tick(tick).unwrap())
        .unwrap();
    SnapshotStore::new(&lake)
        .write(
            "ethereum",
            &StoredSnapshot {
                pool,
                token0: token("USDC"),
                token1: token("WETH"),
                block: 1,
                day: days[0],
                state: chain.snapshot(),
            },
        )
        .unwrap();

    let (base, lp) = (Address::repeat_byte(0xB0), Address::repeat_byte(0xA1));
    let mut logs: Vec<StoredLog> = Vec::new();
    let mut push = |day: Day, block: u64, topics: Vec<B256>, data: Vec<u8>| {
        let log_index = logs.iter().filter(|l| l.block_number == block).count() as u32;
        logs.push(StoredLog {
            block_number: block,
            block_time: day.start() + block * 12,
            log_index,
            tx_hash: B256::from(U256::from(block).to_be_bytes::<32>()),
            topics,
            data,
        });
    };
    let mint_topics = |who: Address, lower: i32, upper: i32| {
        vec![
            topics::mint(),
            who.into_word(),
            signed(lower),
            signed(upper),
        ]
    };

    let wide = (near - 5_000, near + 5_000);
    let liquidity = 10u128.pow(16);
    let (a0, a1) = chain.mint(wide.0, wide.1, liquidity).unwrap();
    push(
        days[0],
        2,
        mint_topics(base, wide.0, wide.1),
        words(&[U256::ZERO, U256::from(liquidity), a0, a1]),
    );
    let range = (near - 200, near + 200);
    let deposited = chain.mint(range.0, range.1, liquidity).unwrap();
    let at_mint = chain.fee_growth_inside(range.0, range.1);
    push(
        days[0],
        3,
        mint_topics(lp, range.0, range.1),
        words(&[U256::ZERO, U256::from(liquidity), deposited.0, deposited.1]),
    );

    // The next day: 500 USDC are sold into the pool, then the position is
    // taken out and paid in one transaction.
    let amounts = chain
        .swap(
            true,
            I256::try_from(500_000_000u64).unwrap(),
            MIN_SQRT_RATIO + U256::from(1u8),
            &mut (),
        )
        .unwrap();
    let (swap_topics, swap_data) = encode_log(&PoolEvent::Swap(SwapEvent {
        amount0: amounts.amount0,
        amount1: amounts.amount1,
        sqrt_price_x96: chain.sqrt_price_x96(),
        liquidity: chain.liquidity(),
        tick: chain.tick(),
    }));
    push(days[1], 4, swap_topics, swap_data);
    let at_burn = chain.fee_growth_inside(range.0, range.1);
    let principal = chain.burn(range.0, range.1, liquidity).unwrap();
    let fees = (
        fees_earned(at_burn.0, at_mint.0, liquidity),
        fees_earned(at_burn.1, at_mint.1, liquidity),
    );
    assert!(!fees.0.is_zero(), "the swap paid a fee in USDC");
    let paid = (principal.0 + fees.0, principal.1 + fees.1);
    push(
        days[1],
        5,
        vec![
            topics::burn(),
            lp.into_word(),
            signed(range.0),
            signed(range.1),
        ],
        words(&[U256::from(liquidity), principal.0, principal.1]),
    );
    push(
        days[1],
        5,
        vec![
            collect_topic(),
            lp.into_word(),
            signed(range.0),
            signed(range.1),
        ],
        words(&[U256::ZERO, paid.0, paid.1]),
    );

    let events = EventStore::new(&lake);
    let manager = EventStore::new(manager_root(&lake));
    for day in days {
        let of_day: Vec<StoredLog> = logs
            .iter()
            .filter(|l| Day::of_time(l.block_time) == day)
            .cloned()
            .collect();
        events
            .write_day("ethereum", pool, day, &of_day, true)
            .unwrap();
        manager
            .write_day("ethereum", MANAGER, day, &[], true)
            .unwrap();
    }
    History {
        lake,
        pool,
        days,
        deposited,
        paid,
    }
}

fn float(table: &Table, column: &str, row: usize) -> f64 {
    match table.column(column) {
        Some(Column::Float(values)) => values[row].unwrap(),
        other => panic!("{column}: {other:?}"),
    }
}

#[test]
fn the_command_writes_a_file_a_month_and_one_for_what_is_left() {
    let h = history("run");
    let out = h.lake.join("out");
    let args = |to: Option<Day>| OutcomesArgs {
        lake: &h.lake,
        out: &out,
        pools: &[],
        from: None,
        to,
        threads: 1,
    };
    let summary = run(&config(), "ethereum", None, &args(None)).unwrap();
    assert_eq!(
        (summary.first, summary.last),
        (Some(h.days[0]), Some(h.days[1]))
    );
    assert_eq!(
        summary.pools["USDC/WETH 0.05"],
        Counts {
            closed_whole: 1,
            open: 1,
            ..Counts::default()
        }
    );
    assert_eq!(summary.anomalies, 0);
    let dir = out.join(TABLE);
    assert_eq!(
        summary.files,
        vec![dir.join("2026-12.parquet"), dir.join("open.parquet")],
        "emptied in December; nothing was in November"
    );
    let text = render(&summary, &out);
    assert!(text.contains("USDC/WETH 0.05"), "{text}");
    assert!(text.contains("2 file(s)"), "{text}");

    let closed = read_table(&dir.join("2026-12.parquet")).unwrap();
    assert_eq!(closed.rows(), 1);
    assert_eq!(
        closed.column("pool"),
        Some(&Column::Text(vec![Some(format!("{:#x}", h.pool))]))
    );
    assert_eq!(
        closed.column("whole"),
        Some(&Column::Flag(vec![Some(true)]))
    );
    let whole =
        |x: U256, decimals: i32| x.to_string().parse::<f64>().unwrap() / 10f64.powi(decimals);
    assert!(close(
        float(&closed, "deposited0", 0),
        whole(h.deposited.0, 6)
    ));
    assert!(close(
        float(&closed, "deposited1", 0),
        whole(h.deposited.1, 18)
    ));
    assert!(close(float(&closed, "collected0", 0), whole(h.paid.0, 6)));
    assert!(close(float(&closed, "collected1", 0), whole(h.paid.1, 18)));
    assert!(float(&closed, "fees0", 0) > 0.0);
    // USDC is the dollar: what went in, all as USDC, is its dollars.
    assert!(close(
        float(&closed, "in_usd", 0),
        float(&closed, "in_token0", 0)
    ));
    assert!(close(
        float(&closed, "out_usd", 0),
        float(&closed, "out_token0", 0)
    ));
    // Against holding: what it was paid over what it put in, both at the
    // closing price. The swap was small: its fee and the price it moved
    // nearly cancel.
    let price = float(&closed, "closed_price", 0);
    let paid = float(&closed, "collected0", 0) * price + float(&closed, "collected1", 0);
    let held = float(&closed, "deposited0", 0) * price + float(&closed, "deposited1", 0);
    let against = float(&closed, "against_holding", 0);
    assert!(close(against, paid / held - 1.0), "{against}");
    assert!(against.abs() < 1e-4, "{against}");

    let left = read_table(&dir.join("open.parquet")).unwrap();
    assert_eq!(left.rows(), 1);
    assert_eq!(
        left.column("ended"),
        Some(&Column::Text(vec![Some("open".into())]))
    );
    assert!(float(&left, "left0", 0) > 0.0 && float(&left, "left1", 0) > 0.0);

    // Up to the first day only: both are still there, and the month file
    // of the run before is gone.
    let summary = run(&config(), "ethereum", None, &args(Some(h.days[0]))).unwrap();
    assert_eq!(summary.files, vec![dir.join("open.parquet")]);
    assert_eq!(summary.total().open, 2);
    assert!(!dir.join("2026-12.parquet").exists());
    assert_eq!(read_table(&dir.join("open.parquet")).unwrap().rows(), 2);

    let _ = std::fs::remove_dir_all(&h.lake);
}

#[test]
fn offline_it_names_the_manager_days_it_misses() {
    let h = history("missing");
    std::fs::remove_dir_all(
        manager_root(&h.lake)
            .join("events/chain=ethereum")
            .join(format!("pool={MANAGER:#x}"))
            .join(format!("day={}", h.days[1])),
    )
    .unwrap();
    let out = h.lake.join("out");
    let error = run(
        &config(),
        "ethereum",
        None,
        &OutcomesArgs {
            lake: &h.lake,
            out: &out,
            pools: &[],
            from: None,
            to: None,
            threads: 1,
        },
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("position manager's logs are not stored from 2026-12-01"),
        "{error}"
    );
    assert!(error.contains("--offline"), "{error}");
    assert!(!out.join(TABLE).exists(), "nothing was written");
    let _ = std::fs::remove_dir_all(&h.lake);
}
