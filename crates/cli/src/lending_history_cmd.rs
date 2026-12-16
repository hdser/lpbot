//! `lpbot lending-history`: what a lending market paid on each token of
//! the universe, read from the node and stored (`lpbot_data::lending`).
//!
//! The market's own contract is asked for each token's supply index after
//! one block in every 7,200, about one a day. A token carries on from its
//! newest stored sample, so a daily run asks a handful of questions. The
//! index is read by `lpbot select scorecard --lend`, never by a run.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use alloy_primitives::Address;
use anyhow::{anyhow, bail, Context, Result};
use lpbot_chain::RpcClient;
use lpbot_data::lending::{
    index_call, parse_index, LendingIndex, LendingStore, Sample, Venue, STEP,
};

/// Blocks asked about in one request, and the pause after it, unless told
/// otherwise. A node answers the calls of one request side by side: fifty
/// at a time with no pause took the owner's machine from a load of 1 to 4
/// for as long as a first fetch of four years ran (16 December 2026).
pub const BLOCKS_A_REQUEST: usize = 10;
pub const PAUSE_MS: u64 = 250;

/// Where the index comes from.
pub trait IndexSource {
    /// The times of `blocks`, in the order asked.
    fn times(&self, blocks: &[u64]) -> Result<Vec<u64>>;
    /// The supply index of `token` on the market at `pool` after each of
    /// `blocks`, in ray. `None` where the market does not answer or does
    /// not list the token yet.
    fn indexes(&self, pool: Address, token: Address, blocks: &[u64]) -> Result<Vec<Option<u128>>>;
}

/// The node, asked a few blocks at a time with a pause after each request,
/// so a first fetch of years does not load the machine the node runs on.
pub struct Paced<'a> {
    pub client: &'a RpcClient,
    /// Blocks asked about in one request.
    pub blocks: usize,
    /// The pause after a request.
    pub pause: Duration,
}

impl Paced<'_> {
    fn rest(&self) {
        if !self.pause.is_zero() {
            std::thread::sleep(self.pause);
        }
    }
}

impl IndexSource for Paced<'_> {
    fn times(&self, blocks: &[u64]) -> Result<Vec<u64>> {
        let mut times = Vec::with_capacity(blocks.len());
        for group in blocks.chunks(self.blocks.max(1)) {
            times.extend(self.client.block_times(group)?);
            self.rest();
        }
        Ok(times)
    }

    fn indexes(&self, pool: Address, token: Address, blocks: &[u64]) -> Result<Vec<Option<u128>>> {
        let mut indexes = Vec::with_capacity(blocks.len());
        for group in blocks.chunks(self.blocks.max(1)) {
            let calls: Vec<(Address, Vec<u8>, u64)> = group
                .iter()
                .map(|block| (pool, index_call(token), *block))
                .collect();
            // A call that reverts is a market not deployed or a token not
            // listed at that block; a request that fails is an error.
            indexes.extend(
                self.client
                    .eth_call_each_at(&calls, calls.len())?
                    .into_iter()
                    .map(|reply| reply.ok().and_then(|bytes| parse_index(&bytes))),
            );
            self.rest();
        }
        Ok(indexes)
    }
}

/// What a fetch did for one token.
#[derive(Debug, Clone, PartialEq)]
pub struct Fetched {
    pub token: String,
    /// Blocks asked about.
    pub asked: usize,
    /// Samples added to the store.
    pub added: usize,
    /// The stored index after the fetch; `None` when the market has never
    /// answered for the token.
    pub index: Option<LendingIndex>,
}

/// The first multiple of `STEP` at or after `block`.
fn on_grid(block: u64) -> u64 {
    block.div_ceil(STEP) * STEP
}

/// The tokens of `tokens` whose index on `venue` is stored: what a run
/// given neither a token nor a first day carries on, as the nightly job
/// runs it. A token not fetched yet is not started by it. An error when
/// none is stored.
pub fn stored_tokens(
    store: &LendingStore,
    chain: &str,
    venue: &Venue,
    tokens: &[(String, Address)],
) -> Result<Vec<(String, Address)>> {
    let mut stored = Vec::new();
    for (symbol, address) in tokens {
        if store.read(chain, venue.name, symbol)?.is_some() {
            stored.push((symbol.clone(), *address));
        }
    }
    if stored.is_empty() {
        bail!(
            "no index on {} is stored yet, so there is nothing to carry on from: give --from \
             <YYYY-MM-DD> for the first run",
            venue.name
        );
    }
    Ok(stored)
}

/// Stores the index of each of `tokens` on `venue` up to block `to`: a
/// token with samples stored carries on after its newest; one without
/// starts at `from`, and needs it. Blocks the market does not answer for
/// before its first answer are left out; one after it is an error.
pub fn run(
    source: &impl IndexSource,
    store: &LendingStore,
    chain: &str,
    venue: &Venue,
    tokens: &[(String, Address)],
    from: Option<u64>,
    to: u64,
) -> Result<Vec<Fetched>> {
    let mut stored: Vec<LendingIndex> = Vec::with_capacity(tokens.len());
    let mut wanted: Vec<Vec<u64>> = Vec::with_capacity(tokens.len());
    for (symbol, _) in tokens {
        let index = store.read(chain, venue.name, symbol)?.unwrap_or_default();
        let first = match (index.last(), from) {
            (Some(newest), _) => newest.block + STEP,
            (None, Some(from)) => from,
            (None, None) => bail!(
                "no index of {symbol} on {} is stored yet, so there is nothing to carry on \
                 from: give --from <YYYY-MM-DD> for the first run",
                venue.name
            ),
        };
        wanted.push((on_grid(first)..=to).step_by(STEP as usize).collect());
        stored.push(index);
    }
    let every: Vec<u64> = wanted
        .iter()
        .flatten()
        .copied()
        .collect::<BTreeSet<u64>>()
        .into_iter()
        .collect();
    let times: BTreeMap<u64, u64> = if every.is_empty() {
        BTreeMap::new()
    } else {
        let times = source
            .times(&every)
            .with_context(|| format!("reading the times of {} block(s)", every.len()))?;
        if times.len() != every.len() {
            bail!(
                "asked for the times of {} block(s), the node answered {}",
                every.len(),
                times.len()
            );
        }
        every.iter().copied().zip(times).collect()
    };
    let mut done = Vec::with_capacity(tokens.len());
    for (((symbol, address), index), blocks) in tokens.iter().zip(stored).zip(wanted) {
        let mut fresh: Vec<Sample> = Vec::new();
        if !blocks.is_empty() {
            let answers = source
                .indexes(venue.pool, *address, &blocks)
                .with_context(|| format!("reading the index of {symbol} on {}", venue.name))?;
            if answers.len() != blocks.len() {
                bail!(
                    "asked for the index of {symbol} after {} block(s), the node answered {}",
                    blocks.len(),
                    answers.len()
                );
            }
            let mut answered = index.last().map(|sample| sample.block);
            for (block, answer) in blocks.iter().zip(answers) {
                match (answer, answered) {
                    (Some(value), _) => {
                        let time = *times
                            .get(block)
                            .ok_or_else(|| anyhow!("the time of block {block} was not read"))?;
                        fresh.push(Sample {
                            block: *block,
                            time,
                            index: value,
                        });
                        answered = Some(*block);
                    }
                    // Before the market listed the token.
                    (None, None) => {}
                    (None, Some(before)) => bail!(
                        "{} answered for {symbol} after block {before} and not after block \
                         {block}: the node may lack that block's state; nothing was stored for \
                         {symbol}",
                        venue.name
                    ),
                }
            }
        }
        let index = index.extended(&fresh).with_context(|| {
            format!(
                "the index of {symbol} on {} as the node gave it",
                venue.name
            )
        })?;
        if !fresh.is_empty() {
            store.write(chain, venue.name, symbol, &index)?;
        }
        done.push(Fetched {
            token: symbol.clone(),
            asked: blocks.len(),
            added: fresh.len(),
            index: (!index.is_empty()).then_some(index),
        });
    }
    Ok(done)
}

/// One line a token: what is stored now and what it paid a year.
pub fn render(venue: &Venue, done: &[Fetched]) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    for fetched in done {
        let Some((first, last)) = fetched
            .index
            .as_ref()
            .and_then(|index| index.first().zip(index.last()))
        else {
            let _ = writeln!(
                text,
                "  {}: {} never answered for it in the {} block(s) asked; nothing stored",
                fetched.token, venue.title, fetched.asked
            );
            continue;
        };
        let day = |time: u64| lpbot_data::day::Day::of_time(time).to_string();
        let years = (last.time - first.time) as f64 / (365.25 * 86_400.0);
        let growth = last.index as f64 / first.index as f64;
        let yearly = if years > 0.0 {
            format!(
                ", {:+.2}% in all, {:.2}% a year",
                100.0 * (growth - 1.0),
                100.0 * (growth.powf(1.0 / years) - 1.0)
            )
        } else {
            String::new()
        };
        let _ = writeln!(
            text,
            "  {}: {} sample(s) added, {} stored, {} to {}{yearly}",
            fetched.token,
            fetched.added,
            fetched.index.as_ref().map_or(0, LendingIndex::len),
            day(first.time),
            day(last.time)
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::path::PathBuf;

    use alloy_primitives::address;
    use lpbot_data::lending::RAY;

    const USDC: Address = address!("A0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
    const USDT: Address = address!("dAC17F958D2ee523a2206206994597C13D831ec7");

    fn venue() -> Venue {
        lpbot_data::lending::venue("ethereum", "aave_v3").unwrap()
    }

    fn temp(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lpbot-lending-cmd-{label}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// A market that lists USDC from block 14,400 and USDT from 28,800,
    /// and whose index grows a millionth a block listed. Block `b` is at
    /// time `12 b`.
    struct Fake {
        asked: RefCell<Vec<(Address, Vec<u64>)>>,
        /// A block whose state the node lacks.
        missing: Option<u64>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                asked: RefCell::new(Vec::new()),
                missing: None,
            }
        }

        fn listed(token: Address) -> u64 {
            if token == USDC {
                14_400
            } else {
                28_800
            }
        }
    }

    impl IndexSource for Fake {
        fn times(&self, blocks: &[u64]) -> Result<Vec<u64>> {
            Ok(blocks.iter().map(|block| block * 12).collect())
        }

        fn indexes(
            &self,
            pool: Address,
            token: Address,
            blocks: &[u64],
        ) -> Result<Vec<Option<u128>>> {
            assert_eq!(pool, venue().pool);
            self.asked.borrow_mut().push((token, blocks.to_vec()));
            let listed = Self::listed(token);
            Ok(blocks
                .iter()
                .map(|block| {
                    (*block >= listed && Some(*block) != self.missing)
                        .then(|| RAY + u128::from(block - listed) * (RAY / 1_000_000))
                })
                .collect())
        }
    }

    fn tokens() -> Vec<(String, Address)> {
        vec![("USDC".to_string(), USDC), ("USDT".to_string(), USDT)]
    }

    #[test]
    fn a_first_run_stores_each_token_from_the_block_the_market_lists_it() {
        let root = temp("first");
        let store = LendingStore::new(&root);
        let source = Fake::new();
        let done = run(
            &source,
            &store,
            "ethereum",
            &venue(),
            &tokens(),
            Some(100),
            40_000,
        )
        .unwrap();
        // Blocks 7,200 to 36,000 on the grid: five asked for each token.
        assert_eq!(done[0].asked, 5);
        assert_eq!(done[0].added, 4, "USDC from 14,400");
        assert_eq!(done[1].added, 2, "USDT from 28,800");
        let usdc = store.read("ethereum", "aave_v3", "USDC").unwrap().unwrap();
        assert_eq!(
            usdc.samples().iter().map(|s| s.block).collect::<Vec<_>>(),
            vec![14_400, 21_600, 28_800, 36_000]
        );
        assert_eq!(usdc.first().unwrap().time, 14_400 * 12);
        assert_eq!(usdc.first().unwrap().index, RAY);
        assert_eq!(usdc.last().unwrap().index, RAY + 21_600 * (RAY / 1_000_000));
        let usdt = store.read("ethereum", "aave_v3", "USDT").unwrap().unwrap();
        assert_eq!(usdt.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_later_run_carries_on_after_the_newest_sample_and_asks_only_for_the_rest() {
        let root = temp("carry-on");
        let store = LendingStore::new(&root);
        run(
            &Fake::new(),
            &store,
            "ethereum",
            &venue(),
            &tokens(),
            Some(100),
            40_000,
        )
        .unwrap();
        let source = Fake::new();
        // No --from: each token carries on from what it has.
        let done = run(
            &source,
            &store,
            "ethereum",
            &venue(),
            &tokens(),
            None,
            51_000,
        )
        .unwrap();
        assert_eq!(done[0].asked, 2);
        assert_eq!(done[0].added, 2);
        assert_eq!(
            source.asked.borrow()[0],
            (USDC, vec![43_200, 50_400]),
            "after block 36,000"
        );
        assert_eq!(done[0].index.as_ref().unwrap().len(), 6);
        // And a run with nothing new asks nothing and stores nothing.
        let quiet = Fake::new();
        let done = run(
            &quiet,
            &store,
            "ethereum",
            &venue(),
            &tokens(),
            None,
            51_000,
        )
        .unwrap();
        assert_eq!((done[0].asked, done[0].added), (0, 0));
        assert_eq!(done[0].index.as_ref().unwrap().len(), 6);
        assert!(quiet.asked.borrow().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_token_with_nothing_stored_needs_a_first_day() {
        let root = temp("no-from");
        let store = LendingStore::new(&root);
        let error = run(
            &Fake::new(),
            &store,
            "ethereum",
            &venue(),
            &tokens(),
            None,
            40_000,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("give --from <YYYY-MM-DD>"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_block_without_an_answer_after_the_first_one_stores_nothing() {
        let root = temp("gap");
        let store = LendingStore::new(&root);
        let mut source = Fake::new();
        source.missing = Some(28_800);
        let usdc = vec![("USDC".to_string(), USDC)];
        let error = run(
            &source,
            &store,
            "ethereum",
            &venue(),
            &usdc,
            Some(100),
            40_000,
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("after block 21600 and not after block 28800"),
            "{error}"
        );
        assert!(store.read("ethereum", "aave_v3", "USDC").unwrap().is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_token_the_market_never_lists_is_reported_and_not_stored() {
        let root = temp("unlisted");
        let store = LendingStore::new(&root);
        let done = run(
            &Fake::new(),
            &store,
            "ethereum",
            &venue(),
            &tokens(),
            Some(100),
            20_000,
        )
        .unwrap();
        assert_eq!(done[1].added, 0);
        assert!(done[1].index.is_none());
        assert!(store.read("ethereum", "aave_v3", "USDT").unwrap().is_none());
        let text = render(&venue(), &done);
        assert!(text.contains("USDC: 1 sample(s) added, 1 stored"), "{text}");
        assert!(
            text.contains("USDT: Aave v3 never answered for it"),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_summary_says_what_the_index_paid_a_year() {
        let root = temp("summary");
        let store = LendingStore::new(&root);
        // 2,628,000 blocks of 12 seconds are a year; the fake pays a
        // millionth a block, so 2.628 in a year on one.
        let to = 14_400 + 2_628_000;
        let usdc = vec![("USDC".to_string(), USDC)];
        let done = run(
            &Fake::new(),
            &store,
            "ethereum",
            &venue(),
            &usdc,
            Some(14_400),
            to,
        )
        .unwrap();
        let text = render(&venue(), &done);
        assert!(
            text.contains("USDC: 366 sample(s) added, 366 stored"),
            "{text}"
        );
        assert!(text.contains("+262.80% in all"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn without_a_first_day_only_the_stored_tokens_are_carried_on() {
        let root = temp("stored");
        let store = LendingStore::new(&root);
        let both = vec![("USDC".to_string(), USDC), ("USDT".to_string(), USDT)];
        // Nothing stored: there is nothing to carry on.
        let error = stored_tokens(&store, "ethereum", &venue(), &both)
            .unwrap_err()
            .to_string();
        assert!(error.contains("give --from <YYYY-MM-DD>"), "{error}");
        // USDC stored: a run without a first day is for USDC alone, and
        // does not start USDT.
        run(
            &Fake::new(),
            &store,
            "ethereum",
            &venue(),
            &both[..1],
            Some(14_400),
            43_200,
        )
        .unwrap();
        let stored = stored_tokens(&store, "ethereum", &venue(), &both).unwrap();
        assert_eq!(stored, both[..1]);
        let done = run(
            &Fake::new(),
            &store,
            "ethereum",
            &venue(),
            &stored,
            None,
            57_600,
        )
        .unwrap();
        assert_eq!((done.len(), done[0].added), (1, 2));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_grid_is_the_multiples_of_the_step() {
        assert_eq!(on_grid(0), 0);
        assert_eq!(on_grid(1), STEP);
        assert_eq!(on_grid(STEP), STEP);
        assert_eq!(on_grid(STEP + 1), 2 * STEP);
    }
}
