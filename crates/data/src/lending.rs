//! What a lending market paid on a token: its supply index, sampled at
//! blocks about a day apart, as the market's own contract reports it.
//!
//! The index is what one unit supplied when the reserve opened has grown
//! to, in ray (27 decimals). The growth between two times is what lending
//! the token paid between them, before gas. Nothing here decides an
//! amount: it is read by the scorecard, which counts what lending the idle
//! capital of a run would have added (`docs/DESIGN.md`, "Lending the idle
//! capital").
//!
//! ```text
//! <root>/lending/chain=<chain>/venue=<venue>/token=<symbol>.parquet
//! ```
//!
//! One file a token, rewritten whole when samples are added: the block,
//! its time, and the index as a decimal number, which does not fit 64 bits.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use alloy_primitives::{address, Address};
use arrow_array::{Array, ArrayRef, RecordBatch, StringArray, UInt64Array};
use arrow_schema::{DataType, Field, Schema};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::arrow::ArrowWriter;
use parquet::basic::Compression;
use parquet::file::properties::WriterProperties;

use crate::store::write_durably;

/// One, in ray: the index of a reserve that has paid nothing yet.
pub const RAY: u128 = 1_000_000_000_000_000_000_000_000_000;

/// Blocks between two samples: about a day. Samples are taken at the
/// multiples of it, so two fetches agree on which blocks they read.
pub const STEP: u64 = 7_200;

/// For how long past its newest sample an index is carried on, at the pace
/// of its last step, in seconds: a run that ends today is read against an
/// index stored last night.
pub const CARRY: u64 = 3 * 86_400;

/// A lending market the index is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Venue {
    /// As it is written on the command line and in the store: `aave_v3`.
    pub name: &'static str,
    /// As it is written in a report: `Aave v3`.
    pub title: &'static str,
    /// The contract that answers `getReserveNormalizedIncome(asset)`.
    pub pool: Address,
}

/// The markets known on `chain`.
pub fn venues(chain: &str) -> &'static [Venue] {
    const ETHEREUM: &[Venue] = &[
        Venue {
            name: "aave_v3",
            title: "Aave v3",
            pool: address!("87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2"),
        },
        Venue {
            name: "aave_v2",
            title: "Aave v2",
            pool: address!("7d2768dE32b0b80b7a3454c06BdAc94A69DDc7A9"),
        },
    ];
    match chain {
        "ethereum" => ETHEREUM,
        _ => &[],
    }
}

/// The market called `name` on `chain`, or what there is to choose from.
pub fn venue(chain: &str, name: &str) -> Result<Venue, LendingError> {
    venues(chain)
        .iter()
        .copied()
        .find(|venue| venue.name == name)
        .ok_or_else(|| LendingError::NoVenue {
            chain: chain.to_string(),
            name: name.to_string(),
            known: venues(chain)
                .iter()
                .map(|venue| venue.name)
                .collect::<Vec<_>>()
                .join(", "),
        })
}

/// The calldata of `getReserveNormalizedIncome(asset)`, which Aave v2 and
/// v3 both answer with the reserve's supply index now, in ray.
pub fn index_call(token: Address) -> Vec<u8> {
    let mut data = vec![0xd1, 0x5e, 0x00, 0x53];
    data.extend_from_slice(&[0u8; 12]);
    data.extend_from_slice(token.as_slice());
    data
}

/// The index in a reply to `index_call`. `None` for a reply that is not
/// one number, for one too large to be an index, and for one below one:
/// a market answers zero for a token it does not list.
pub fn parse_index(reply: &[u8]) -> Option<u128> {
    if reply.len() != 32 || reply[..16].iter().any(|byte| *byte != 0) {
        return None;
    }
    let mut low = [0u8; 16];
    low.copy_from_slice(&reply[16..]);
    Some(u128::from_be_bytes(low)).filter(|index| *index >= RAY)
}

#[derive(Debug, thiserror::Error)]
pub enum LendingError {
    #[error("no lending market `{name}` is known on {chain}; known: {known}")]
    NoVenue {
        chain: String,
        name: String,
        known: String,
    },
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(
        "{path} cannot be read: {reason}. Delete it and run `lpbot lending-history --from \
         <YYYY-MM-DD>` to read it from the node again"
    )]
    Unreadable { path: PathBuf, reason: String },
    #[error("the lending index cannot be stored in {path}: {reason}")]
    Unwritable { path: PathBuf, reason: String },
    #[error("these are not the samples of one lending index: {0}")]
    Samples(String),
}

/// The index after one block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub block: u64,
    /// The block's time.
    pub time: u64,
    /// In ray.
    pub index: u128,
}

/// A token's supply index on one market over time.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LendingIndex {
    samples: Vec<Sample>,
}

impl LendingIndex {
    /// The samples in block order. Refuses samples that cannot be one
    /// index: blocks or times out of order, an index below one, or one
    /// that falls, which a supply index never does.
    pub fn new(samples: Vec<Sample>) -> Result<Self, LendingError> {
        for pair in samples.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if b.block <= a.block {
                return Err(LendingError::Samples(format!(
                    "block {} comes after block {}",
                    b.block, a.block
                )));
            }
            if b.time < a.time {
                return Err(LendingError::Samples(format!(
                    "block {} is earlier in time than block {}",
                    b.block, a.block
                )));
            }
            if b.index < a.index {
                return Err(LendingError::Samples(format!(
                    "the index falls from block {} to block {}",
                    a.block, b.block
                )));
            }
        }
        if let Some(low) = samples.iter().find(|sample| sample.index < RAY) {
            return Err(LendingError::Samples(format!(
                "the index is below one at block {}",
                low.block
            )));
        }
        Ok(Self { samples })
    }

    pub fn samples(&self) -> &[Sample] {
        &self.samples
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn first(&self) -> Option<Sample> {
        self.samples.first().copied()
    }

    pub fn last(&self) -> Option<Sample> {
        self.samples.last().copied()
    }

    /// The times the index can be read at: from its first sample to
    /// `CARRY` past its newest. With one sample alone, that sample's time.
    pub fn span(&self) -> Option<(u64, u64)> {
        let (first, last) = (self.first()?, self.last()?);
        let carry = if self.samples.len() > 1 { CARRY } else { 0 };
        Some((first.time, last.time.saturating_add(carry)))
    }

    /// These samples and then `more`, which must come after them.
    pub fn extended(&self, more: &[Sample]) -> Result<Self, LendingError> {
        let mut samples = self.samples.clone();
        samples.extend_from_slice(more);
        Self::new(samples)
    }

    /// The index at `time`, as a multiple of one: on the line between the
    /// two samples around it, and past the newest on the line through the
    /// last two. `None` outside `span`.
    pub fn at(&self, time: u64) -> Option<f64> {
        let (from, to) = self.span()?;
        if time < from || time > to {
            return None;
        }
        let after = self.samples.partition_point(|sample| sample.time <= time);
        let (a, b) = match after {
            // `time` is at or after the first sample, so `after` is not 0.
            0 => return None,
            n if n == self.samples.len() => {
                if n == 1 {
                    return Some(ratio(self.samples[0].index));
                }
                (self.samples[n - 2], self.samples[n - 1])
            }
            n => (self.samples[n - 1], self.samples[n]),
        };
        if b.time == a.time {
            return Some(ratio(b.index));
        }
        // The step is exact; only its share and the sum are decimals.
        let step = (b.index - a.index) as f64 / RAY as f64;
        let share = (time as f64 - a.time as f64) / (b.time - a.time) as f64;
        Some(ratio(a.index) + step * share)
    }

    /// What one unit lent at `from` has grown to at `to`. `None` when
    /// either time is outside `span` or `to` is before `from`.
    pub fn growth(&self, from: u64, to: u64) -> Option<f64> {
        if to < from {
            return None;
        }
        Some(self.at(to)? / self.at(from)?)
    }
}

fn ratio(index: u128) -> f64 {
    index as f64 / RAY as f64
}

/// The lending indexes stored under one root.
pub struct LendingStore {
    root: PathBuf,
}

impl LendingStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn path(&self, chain: &str, venue: &str, token: &str) -> PathBuf {
        self.root
            .join("lending")
            .join(format!("chain={chain}"))
            .join(format!("venue={venue}"))
            .join(format!("token={token}.parquet"))
    }

    /// The stored index of `token` on `venue`, or `None` when none is.
    pub fn read(
        &self,
        chain: &str,
        venue: &str,
        token: &str,
    ) -> Result<Option<LendingIndex>, LendingError> {
        let path = self.path(chain, venue, token);
        if !path.is_file() {
            return Ok(None);
        }
        read_index(&path).map(Some)
    }

    /// Stores the index of `token` on `venue` in place of what was there.
    pub fn write(
        &self,
        chain: &str,
        venue: &str,
        token: &str,
        index: &LendingIndex,
    ) -> Result<(), LendingError> {
        write_index(&self.path(chain, venue, token), index)
    }
}

fn schema() -> Arc<Schema> {
    Arc::new(Schema::new(vec![
        Field::new("block", DataType::UInt64, false),
        Field::new("time", DataType::UInt64, false),
        Field::new("index", DataType::Utf8, false),
    ]))
}

fn write_index(path: &Path, index: &LendingIndex) -> Result<(), LendingError> {
    let unwritable = |reason: String| LendingError::Unwritable {
        path: path.to_path_buf(),
        reason,
    };
    let samples = index.samples();
    let columns: Vec<ArrayRef> = vec![
        Arc::new(UInt64Array::from_iter_values(
            samples.iter().map(|sample| sample.block),
        )),
        Arc::new(UInt64Array::from_iter_values(
            samples.iter().map(|sample| sample.time),
        )),
        Arc::new(StringArray::from_iter_values(
            samples.iter().map(|sample| sample.index.to_string()),
        )),
    ];
    let batch = RecordBatch::try_new(schema(), columns).map_err(|e| unwritable(e.to_string()))?;
    let properties = WriterProperties::builder()
        .set_compression(Compression::SNAPPY)
        .build();
    let mut bytes = Vec::new();
    let mut writer = ArrowWriter::try_new(&mut bytes, schema(), Some(properties))
        .map_err(|e| unwritable(e.to_string()))?;
    writer
        .write(&batch)
        .map_err(|e| unwritable(e.to_string()))?;
    writer.close().map_err(|e| unwritable(e.to_string()))?;
    write_durably(path, &bytes).map_err(|source| LendingError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn read_index(path: &Path) -> Result<LendingIndex, LendingError> {
    let bad = |reason: String| LendingError::Unreadable {
        path: path.to_path_buf(),
        reason,
    };
    let file = File::open(path).map_err(|source| LendingError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let reader = ParquetRecordBatchReaderBuilder::try_new(file)
        .map_err(|e| bad(e.to_string()))?
        .build()
        .map_err(|e| bad(e.to_string()))?;
    let mut samples = Vec::new();
    for batch in reader {
        let batch = batch.map_err(|e| bad(e.to_string()))?;
        let numbers = |name: &str| {
            batch
                .column_by_name(name)
                .and_then(|c| c.as_any().downcast_ref::<UInt64Array>())
                .ok_or_else(|| bad(format!("column `{name}` is missing or not a number")))
        };
        let (blocks, times) = (numbers("block")?, numbers("time")?);
        let indexes = batch
            .column_by_name("index")
            .and_then(|c| c.as_any().downcast_ref::<StringArray>())
            .ok_or_else(|| bad("column `index` is missing or not text".to_string()))?;
        for row in 0..batch.num_rows() {
            let index = indexes.value(row).parse::<u128>().map_err(|_| {
                bad(format!(
                    "the index at block {} is `{}`, not a number",
                    blocks.value(row),
                    indexes.value(row)
                ))
            })?;
            samples.push(Sample {
                block: blocks.value(row),
                time: times.value(row),
                index,
            });
        }
    }
    LendingIndex::new(samples).map_err(|e| bad(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400;

    fn sample(block: u64, time: u64, percent_over_one: f64) -> Sample {
        Sample {
            block,
            time,
            index: RAY + (percent_over_one * 1e25) as u128,
        }
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-12
    }

    fn temp(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lpbot-lending-{label}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_index_between_two_samples_is_on_the_line_between_them() {
        let index = LendingIndex::new(vec![
            sample(7_200, 0, 0.0),
            sample(14_400, DAY, 1.0),
            sample(21_600, 2 * DAY, 4.0),
        ])
        .unwrap();
        assert!(near(index.at(0).unwrap(), 1.0));
        assert!(near(index.at(DAY / 2).unwrap(), 1.005));
        assert!(near(index.at(DAY).unwrap(), 1.01));
        assert!(near(index.at(DAY + DAY / 4).unwrap(), 1.0175));
        assert!(near(index.at(2 * DAY).unwrap(), 1.04));
    }

    #[test]
    fn growth_is_what_one_unit_lent_became() {
        let index = LendingIndex::new(vec![
            sample(7_200, 0, 0.0),
            sample(14_400, DAY, 1.0),
            sample(21_600, 2 * DAY, 4.0),
        ])
        .unwrap();
        assert!(near(index.growth(0, 2 * DAY).unwrap(), 1.04));
        assert!(near(index.growth(DAY, 2 * DAY).unwrap(), 1.04 / 1.01));
        assert!(near(index.growth(DAY, DAY).unwrap(), 1.0));
        assert_eq!(index.growth(DAY, 0), None, "backwards in time");
    }

    #[test]
    fn past_its_newest_sample_the_index_is_carried_on_at_its_last_pace_for_a_while() {
        let index = LendingIndex::new(vec![
            sample(7_200, 0, 0.0),
            sample(14_400, DAY, 1.0),
            sample(21_600, 2 * DAY, 2.0),
        ])
        .unwrap();
        assert_eq!(index.span(), Some((0, 2 * DAY + CARRY)));
        assert!(near(index.at(3 * DAY).unwrap(), 1.03));
        assert!(near(index.at(2 * DAY + CARRY).unwrap(), 1.05));
        assert_eq!(index.at(2 * DAY + CARRY + 1), None, "too far ahead");
    }

    #[test]
    fn before_its_first_sample_the_index_is_not_known() {
        let index =
            LendingIndex::new(vec![sample(7_200, DAY, 0.0), sample(14_400, 2 * DAY, 1.0)]).unwrap();
        assert_eq!(index.at(DAY - 1), None);
        assert_eq!(index.growth(0, 2 * DAY), None);
        assert_eq!(LendingIndex::default().at(DAY), None);
        assert_eq!(LendingIndex::default().span(), None);
    }

    #[test]
    fn one_sample_alone_is_known_at_its_own_time_only() {
        let index = LendingIndex::new(vec![sample(7_200, DAY, 3.0)]).unwrap();
        assert_eq!(index.span(), Some((DAY, DAY)));
        assert!(near(index.at(DAY).unwrap(), 1.03));
        assert_eq!(index.at(DAY + 1), None);
    }

    #[test]
    fn samples_that_cannot_be_one_index_are_refused() {
        let wrong = |samples: Vec<Sample>| LendingIndex::new(samples).unwrap_err().to_string();
        assert!(wrong(vec![sample(14_400, 0, 0.0), sample(7_200, DAY, 1.0)])
            .contains("block 7200 comes after block 14400"));
        assert!(wrong(vec![sample(7_200, DAY, 0.0), sample(14_400, 0, 1.0)])
            .contains("earlier in time"));
        assert!(wrong(vec![sample(7_200, 0, 2.0), sample(14_400, DAY, 1.0)])
            .contains("the index falls"));
        let low = Sample {
            block: 7_200,
            time: 0,
            index: RAY - 1,
        };
        assert!(wrong(vec![low]).contains("below one at block 7200"));
    }

    #[test]
    fn an_index_is_extended_with_the_samples_after_it() {
        let index = LendingIndex::new(vec![sample(7_200, 0, 0.0)]).unwrap();
        let longer = index.extended(&[sample(14_400, DAY, 1.0)]).unwrap();
        assert_eq!(longer.len(), 2);
        assert_eq!(longer.last().unwrap().block, 14_400);
        assert!(index.extended(&[sample(7_200, DAY, 1.0)]).is_err());
    }

    #[test]
    fn the_call_names_the_token_and_the_reply_is_read_as_an_index() {
        let usdc = address!("A0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
        let call = index_call(usdc);
        assert_eq!(call.len(), 36);
        assert_eq!(&call[..4], &[0xd1, 0x5e, 0x00, 0x53]);
        assert_eq!(&call[16..], usdc.as_slice());

        let mut reply = [0u8; 32];
        reply[16..].copy_from_slice(&(RAY + 5).to_be_bytes());
        assert_eq!(parse_index(&reply), Some(RAY + 5));
        assert_eq!(parse_index(&[0u8; 32]), None, "a token the market lacks");
        assert_eq!(parse_index(&reply[..31]), None, "not one number");
        reply[0] = 1;
        assert_eq!(parse_index(&reply), None, "too large to be an index");
        assert_eq!(parse_index(&[]), None, "no contract at that block");
    }

    #[test]
    fn a_venue_is_found_by_name_and_a_wrong_name_says_what_there_is() {
        assert_eq!(venue("ethereum", "aave_v3").unwrap().title, "Aave v3");
        assert_eq!(venue("ethereum", "aave_v2").unwrap().title, "Aave v2");
        let error = venue("ethereum", "aave").unwrap_err().to_string();
        assert!(error.contains("known: aave_v3, aave_v2"), "{error}");
        assert!(venues("elsewhere").is_empty());
    }

    #[test]
    fn a_stored_index_reads_back_to_the_last_unit() {
        let root = temp("round-trip");
        let store = LendingStore::new(&root);
        assert!(store.read("ethereum", "aave_v3", "USDC").unwrap().is_none());
        let large = Sample {
            block: 21_600,
            time: 2 * DAY,
            index: 1_234_567_890_123_456_789_012_345_678,
        };
        let index = LendingIndex::new(vec![sample(7_200, 0, 0.0), sample(14_400, DAY, 1.0), large])
            .unwrap();
        store.write("ethereum", "aave_v3", "USDC", &index).unwrap();
        assert!(store
            .path("ethereum", "aave_v3", "USDC")
            .ends_with("lending/chain=ethereum/venue=aave_v3/token=USDC.parquet"));
        assert_eq!(
            store.read("ethereum", "aave_v3", "USDC").unwrap(),
            Some(index.clone())
        );
        // A second write replaces the first.
        let longer = index
            .extended(&[Sample {
                block: 28_800,
                time: 3 * DAY,
                index: 1_300_000_000_000_000_000_000_000_000,
            }])
            .unwrap();
        store.write("ethereum", "aave_v3", "USDC", &longer).unwrap();
        assert_eq!(
            store
                .read("ethereum", "aave_v3", "USDC")
                .unwrap()
                .unwrap()
                .len(),
            4
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_that_is_not_an_index_says_what_to_run() {
        let root = temp("damaged");
        let store = LendingStore::new(&root);
        let path = store.path("ethereum", "aave_v3", "USDC");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"not parquet").unwrap();
        let error = store
            .read("ethereum", "aave_v3", "USDC")
            .unwrap_err()
            .to_string();
        assert!(error.contains("lpbot lending-history"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
