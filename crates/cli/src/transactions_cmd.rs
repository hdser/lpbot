//! `lpbot load-transactions`: the executor's journal as rows of the
//! `transactions` table (`lpbot_sim::plan_tables`), one an action.
//!
//! The journal says what was decided and sent; the chain says what it
//! cost. The gas of each transaction that landed is read from its receipt
//! on the node when one is given, so the journal's format stays as it is.

use std::path::Path;

use alloy_primitives::{B256, U256};
use anyhow::{Context, Result};
use lpbot_core::steps::Step;
use lpbot_exec::journal::Entry;
use lpbot_sim::plan_tables::TransactionRow;
use serde_json::{json, Value};

/// What a transaction's receipt says it cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Receipt {
    pub gas_used: u64,
    pub effective_gas_price: u128,
}

/// Where receipts are read from.
pub trait Receipts {
    fn receipt(&self, hash: B256) -> Result<Option<Receipt>>;
}

/// Receipts from a node.
pub struct NodeReceipts<'a> {
    pub client: &'a lpbot_chain::RpcClient,
}

fn quantity(value: &Value, what: &str) -> Result<u128> {
    let text = value
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("{what}: expected a hex quantity, got {value}"))?;
    u128::from_str_radix(text.trim_start_matches("0x"), 16)
        .map_err(|e| anyhow::anyhow!("{what}: {text}: {e}"))
}

impl Receipts for NodeReceipts<'_> {
    fn receipt(&self, hash: B256) -> Result<Option<Receipt>> {
        let v = self
            .client
            .call("eth_getTransactionReceipt", json!([hash]))?;
        if v.is_null() {
            return Ok(None);
        }
        Ok(Some(Receipt {
            gas_used: quantity(&v["gasUsed"], "gasUsed")? as u64,
            effective_gas_price: quantity(&v["effectiveGasPrice"], "effectiveGasPrice")?,
        }))
    }
}

fn add(sum: &mut Option<U256>, amount: U256) {
    *sum = Some(sum.unwrap_or_default() + amount);
}

fn text(amount: Option<U256>) -> Option<String> {
    amount.map(|a| a.to_string())
}

/// The journal's actions as rows, in the order the engine decided them,
/// and every run the journal names. Entries of an action with no intent
/// before them are left out.
pub fn rows(
    entries: &[Entry],
    experiment: &str,
    journal: &str,
    receipts: Option<&dyn Receipts>,
) -> Result<(Vec<TransactionRow>, Vec<String>)> {
    let mut rows: Vec<TransactionRow> = Vec::new();
    let mut runs: Vec<String> = Vec::new();
    for entry in entries {
        if let Entry::Intent {
            id,
            run,
            campaign,
            action,
            steps,
        } = entry
        {
            if !runs.contains(run) {
                runs.push(run.clone());
            }
            if rows.iter().any(|r| r.id == *id && r.run_id == *run) {
                continue;
            }
            let (mut put0, mut put1, mut out0, mut out1, mut fee0, mut fee1) =
                (None, None, None, None, None, None);
            let mut swap = (None, None, None);
            let mut names = Vec::new();
            for record in steps {
                match &record.step {
                    Step::Mint {
                        amount0, amount1, ..
                    } => {
                        names.push("mint");
                        add(&mut put0, *amount0);
                        add(&mut put1, *amount1);
                    }
                    Step::Burn {
                        amount0,
                        amount1,
                        fees0,
                        fees1,
                        ..
                    } => {
                        names.push("burn");
                        add(&mut out0, *amount0);
                        add(&mut out1, *amount1);
                        add(&mut fee0, *fees0);
                        add(&mut fee1, *fees1);
                    }
                    Step::Swap {
                        zero_for_one,
                        amount_in,
                        amount_out,
                    } => {
                        names.push("swap");
                        swap = (
                            Some(*zero_for_one),
                            Some(amount_in.to_string()),
                            Some(amount_out.to_string()),
                        );
                    }
                }
            }
            let first = steps.first();
            rows.push(TransactionRow {
                run_id: run.clone(),
                experiment: experiment.to_string(),
                id: id.clone(),
                campaign: i64::from(*campaign),
                action: action.clone(),
                steps: names.join(", "),
                decided_block: first.map(|s| s.block as i64),
                decided_time: first.map(|s| s.time as i64),
                state: "intent".into(),
                put_in0: text(put0),
                put_in1: text(put1),
                taken_out0: text(out0),
                taken_out1: text(out1),
                fees0: text(fee0),
                fees1: text(fee1),
                swap_zero_for_one: swap.0,
                swap_in: swap.1,
                swap_out: swap.2,
                journal: journal.to_string(),
                ..TransactionRow::default()
            });
            continue;
        }
        // Every other entry belongs to the newest action of its id.
        let Some(row) = rows.iter_mut().rev().find(|r| r.id == entry.id()) else {
            continue;
        };
        match entry {
            Entry::Intent { .. } => unreachable!("handled above"),
            Entry::Planned { to, .. } => {
                row.state = "planned".into();
                row.target = Some(to.clone());
            }
            Entry::Simulated { ok, note, .. } => {
                row.state = "simulated".into();
                if !*ok || !note.is_empty() {
                    row.note = Some(note.clone());
                }
            }
            Entry::Sent { nonce, hash, .. } => {
                row.state = "sent".into();
                row.nonce = Some(*nonce as i64);
                row.hash = Some(format!("{hash:#x}"));
                row.sends += 1;
            }
            Entry::Confirmed {
                hash,
                block,
                success,
                ..
            } => {
                row.state = if *success { "confirmed" } else { "reverted" }.into();
                row.hash = Some(format!("{hash:#x}"));
                row.block = Some(*block as i64);
                row.success = Some(*success);
                if let Some(receipts) = receipts {
                    let read = receipts
                        .receipt(*hash)
                        .with_context(|| format!("reading the receipt of {hash:#x}"))?;
                    if let Some(receipt) = read {
                        row.gas_used = Some(receipt.gas_used as i64);
                        row.effective_gas_price_wei = Some(receipt.effective_gas_price.to_string());
                        row.gas_eth = Some(
                            receipt.gas_used as f64 * receipt.effective_gas_price as f64 / 1e18,
                        );
                    }
                }
            }
            Entry::Reconciled {
                token_id,
                liquidity,
                note,
                ..
            } => {
                row.state = "reconciled".into();
                row.token_id = token_id.map(|t| t.to_string());
                row.liquidity = Some(liquidity.to_string());
                if !note.is_empty() {
                    row.note = Some(note.clone());
                }
            }
            Entry::Abandoned { reason, .. } => {
                row.state = "abandoned".into();
                row.note = Some(reason.clone());
            }
            // An exit still to do: its last try and why it failed. A later
            // entry of the action (its read-back) says when it is done.
            Entry::PutOff {
                attempt,
                reason,
                gas_since,
                ..
            } => {
                row.state = "put_off".into();
                // Since when gas has held it, when it has: what a longest
                // wait for gas (`lpbot live --exit-gas-wait`) counts from.
                let held = gas_since.map_or(String::new(), |since| {
                    format!(
                        " (gas first put it off at {})",
                        crate::explain_cmd::utc(since)
                    )
                });
                row.note = Some(format!("try {attempt}: {reason}{held}"));
            }
        }
    }
    Ok((rows, runs))
}

/// The experiment a journal belongs to: the name of the folder it is in,
/// `data/live/<experiment>/journal.jsonl`.
pub fn experiment_of(journal: &Path) -> Option<String> {
    journal.parent()?.file_name()?.to_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lpbot_core::StepRecord;
    use std::cell::Cell;

    fn record(step: Step) -> StepRecord {
        StepRecord {
            block: 100,
            time: 1_795_900_000,
            campaign: 1,
            action: "enter".into(),
            sqrt_price_x96: U256::from(1u8) << 96,
            step,
        }
    }

    struct Fixed(Cell<usize>);

    impl Receipts for Fixed {
        fn receipt(&self, _: B256) -> Result<Option<Receipt>> {
            self.0.set(self.0.get() + 1);
            Ok(Some(Receipt {
                gas_used: 400_000,
                effective_gas_price: 2_000_000_000,
            }))
        }
    }

    #[test]
    fn each_action_is_one_row_that_ends_where_the_journal_got() {
        let entries = vec![
            Entry::Intent {
                id: "100-1-enter".into(),
                run: "run-a".into(),
                campaign: 1,
                action: "enter".into(),
                steps: vec![
                    record(Step::Swap {
                        zero_for_one: false,
                        amount_in: U256::from(5u8),
                        amount_out: U256::from(7u8),
                    }),
                    record(Step::Mint {
                        tick_lower: -60,
                        tick_upper: 60,
                        liquidity: 9,
                        amount0: U256::from(10u8),
                        amount1: U256::from(20u8),
                    }),
                ],
            },
            Entry::Planned {
                id: "100-1-enter".into(),
                to: "0xroles".into(),
                calldata_sha256: "ab".into(),
            },
            Entry::Simulated {
                id: "100-1-enter".into(),
                ok: true,
                note: String::new(),
            },
            Entry::Sent {
                id: "100-1-enter".into(),
                nonce: 4,
                hash: B256::repeat_byte(1),
                max_fee_per_gas: 1,
                max_priority_fee_per_gas: 1,
            },
            Entry::Sent {
                id: "100-1-enter".into(),
                nonce: 4,
                hash: B256::repeat_byte(2),
                max_fee_per_gas: 2,
                max_priority_fee_per_gas: 2,
            },
            Entry::Confirmed {
                id: "100-1-enter".into(),
                hash: B256::repeat_byte(2),
                block: 102,
                success: true,
            },
            Entry::Reconciled {
                id: "100-1-enter".into(),
                token_id: Some(U256::from(77u8)),
                liquidity: 9,
                note: String::new(),
            },
            Entry::Intent {
                id: "200-1-close".into(),
                run: "run-a".into(),
                campaign: 1,
                action: "close".into(),
                steps: vec![record(Step::Burn {
                    tick_lower: -60,
                    tick_upper: 60,
                    liquidity: 9,
                    amount0: U256::from(11u8),
                    amount1: U256::from(19u8),
                    fees0: U256::from(1u8),
                    fees1: U256::from(2u8),
                })],
            },
            Entry::Abandoned {
                id: "200-1-close".into(),
                reason: "refused: the pause flag is set".into(),
            },
            // An entry of an action the journal holds no intent for.
            Entry::Abandoned {
                id: "elsewhere".into(),
                reason: "x".into(),
            },
        ];
        let receipts = Fixed(Cell::new(0));
        let (rows, runs) = rows(
            &entries,
            "exp",
            "data/live/exp/journal.jsonl",
            Some(&receipts),
        )
        .unwrap();
        assert_eq!(runs, vec!["run-a"]);
        assert_eq!(rows.len(), 2);
        assert_eq!(receipts.0.get(), 1, "one receipt read: the one that landed");

        let enter = &rows[0];
        assert_eq!(enter.state, "reconciled");
        assert_eq!(enter.steps, "swap, mint");
        assert_eq!(enter.sends, 2, "a replacement");
        assert_eq!(enter.nonce, Some(4));
        assert_eq!(enter.hash, Some(format!("{:#x}", B256::repeat_byte(2))));
        assert_eq!(enter.block, Some(102));
        assert_eq!(enter.success, Some(true));
        assert_eq!(enter.gas_used, Some(400_000));
        assert_eq!(enter.effective_gas_price_wei.as_deref(), Some("2000000000"));
        assert!((enter.gas_eth.unwrap() - 0.0008).abs() < 1e-12);
        assert_eq!(enter.put_in0.as_deref(), Some("10"));
        assert_eq!(enter.put_in1.as_deref(), Some("20"));
        assert_eq!(enter.swap_zero_for_one, Some(false));
        assert_eq!(enter.swap_in.as_deref(), Some("5"));
        assert_eq!(enter.token_id.as_deref(), Some("77"));
        assert_eq!(enter.target.as_deref(), Some("0xroles"));
        assert_eq!(enter.decided_block, Some(100));
        assert_eq!(enter.experiment, "exp");

        let close = &rows[1];
        assert_eq!(close.state, "abandoned");
        assert_eq!(
            close.note.as_deref(),
            Some("refused: the pause flag is set")
        );
        assert_eq!(close.taken_out0.as_deref(), Some("11"));
        assert_eq!(close.fees1.as_deref(), Some("2"));
        assert_eq!(close.sends, 0);
        assert_eq!(close.gas_used, None);
    }

    #[test]
    fn a_reverted_transaction_says_so_and_no_node_means_no_gas() {
        let entries = vec![
            Entry::Intent {
                id: "1-1-enter".into(),
                run: "r".into(),
                campaign: 1,
                action: "enter".into(),
                steps: Vec::new(),
            },
            Entry::Confirmed {
                id: "1-1-enter".into(),
                hash: B256::repeat_byte(3),
                block: 5,
                success: false,
            },
        ];
        let (rows, _) = rows(&entries, "e", "j", None).unwrap();
        assert_eq!(rows[0].state, "reverted");
        assert_eq!(rows[0].success, Some(false));
        assert_eq!(rows[0].gas_used, None);
        assert_eq!(rows[0].steps, "");
        assert_eq!(rows[0].decided_block, None);
    }

    /// An exit that was put off shows as that, with its last try and why,
    /// until its read-back says it is done.
    #[test]
    fn an_exit_put_off_shows_its_last_try_until_it_is_done() {
        let put_off = |attempt: u32, reason: &str| Entry::PutOff {
            id: "200-1-close".into(),
            attempt,
            reason: reason.into(),
            gas_since: None,
        };
        let mut entries = vec![
            Entry::Intent {
                id: "200-1-close".into(),
                run: "r".into(),
                campaign: 1,
                action: "close".into(),
                steps: Vec::new(),
            },
            put_off(1, "the transaction would fail"),
            put_off(2, "the pool is far from the pair's other pool"),
        ];
        let (rows, _) = rows(&entries, "e", "j", None).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, "put_off");
        assert_eq!(
            rows[0].note.as_deref(),
            Some("try 2: the pool is far from the pair's other pool")
        );
        // One that gas has put off says since when.
        entries.push(Entry::PutOff {
            id: "200-1-close".into(),
            attempt: 3,
            reason: "gas is over the cap".into(),
            gas_since: Some(1_700_000_000),
        });
        let (rows, _) = super::rows(&entries, "e", "j", None).unwrap();
        assert_eq!(
            rows[0].note.as_deref(),
            Some("try 3: gas is over the cap (gas first put it off at 2023-11-14T22:13:20Z)")
        );
        entries.push(Entry::Reconciled {
            id: "200-1-close".into(),
            token_id: None,
            liquidity: 0,
            note: "as planned".into(),
        });
        let (rows, _) = super::rows(&entries, "e", "j", None).unwrap();
        assert_eq!(rows[0].state, "reconciled");
        assert_eq!(rows[0].note.as_deref(), Some("as planned"));
    }

    #[test]
    fn the_experiment_is_the_journals_folder() {
        assert_eq!(
            experiment_of(Path::new("data/live/forward-regime-usdc/journal.jsonl")).as_deref(),
            Some("forward-regime-usdc")
        );
        assert_eq!(experiment_of(Path::new("journal.jsonl")), None);
    }
}
