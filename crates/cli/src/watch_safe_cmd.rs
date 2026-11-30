//! `lpbot watch-safe`: the Safe watched from the local node, block by block
//! (`lpbot_exec::monitor`). Every alert is printed, appended to
//! `logs/safe-alerts.jsonl` (the record) and, when `TELEGRAM_BOT_TOKEN` and
//! `TELEGRAM_CHAT_ID` are set, sent to the owner's Telegram chat
//! ([`crate::telegram`]), straight from here rather than through Grafana:
//! the one alert that cannot wait for a dashboard to be up. A message that
//! cannot be sent is tried again at the next step. Two narrow queries a
//! step: the four tokens' and the position manager's transfers and
//! approvals from the Safe, and every event of the Safe and its roles
//! modifier.

use std::io::Write as _;
use std::path::Path;

use alloy_primitives::{keccak256, Address, B256};
use anyhow::{anyhow, Result};
use lpbot_exec::monitor::{classify, Alert, Allowed, Log, Severity};
use serde_json::{json, Value};

use crate::telegram::{Outbox, Telegram};

fn quantity(value: &Value) -> Result<u64> {
    let text = value
        .as_str()
        .ok_or_else(|| anyhow!("expected a hex quantity, got {value}"))?;
    Ok(u64::from_str_radix(text.trim_start_matches("0x"), 16)?)
}

fn parse_logs(value: &Value) -> Result<Vec<Log>> {
    let items = value
        .as_array()
        .ok_or_else(|| anyhow!("eth_getLogs answered {value}"))?;
    items
        .iter()
        .map(|item| {
            let topics = item["topics"]
                .as_array()
                .ok_or_else(|| anyhow!("a log without topics"))?
                .iter()
                .map(|t| {
                    t.as_str()
                        .unwrap_or_default()
                        .parse::<B256>()
                        .map_err(|e| anyhow!("topic: {e}"))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(Log {
                address: item["address"]
                    .as_str()
                    .unwrap_or_default()
                    .parse()
                    .map_err(|e| anyhow!("log address: {e}"))?,
                topics,
                data: hex::decode(
                    item["data"]
                        .as_str()
                        .unwrap_or("0x")
                        .trim_start_matches("0x"),
                )?,
                block: quantity(&item["blockNumber"])?,
                transaction: item["transactionHash"]
                    .as_str()
                    .unwrap_or_default()
                    .parse()
                    .map_err(|e| anyhow!("transaction hash: {e}"))?,
            })
        })
        .collect()
}

fn word(a: Address) -> String {
    format!("0x{:0>64}", hex::encode(a.as_slice()))
}

/// The logs of blocks `from..=to` that can show value leaving the Safe or
/// its permissions changing.
pub fn read_logs(
    client: &lpbot_chain::RpcClient,
    allowed: &Allowed,
    from: u64,
    to: u64,
) -> Result<Vec<Log>> {
    let range = |extra: Value| {
        let mut filter = json!({
            "fromBlock": format!("0x{from:x}"),
            "toBlock": format!("0x{to:x}"),
        });
        for (k, v) in extra.as_object().expect("an object") {
            filter[k] = v.clone();
        }
        filter
    };
    let transfer = format!("{}", keccak256("Transfer(address,address,uint256)"));
    let approval = format!("{}", keccak256("Approval(address,address,uint256)"));
    let mut watched: Vec<Address> = allowed.tokens.clone();
    watched.push(allowed.position_manager);
    let from_safe = client.call(
        "eth_getLogs",
        json!([range(json!({
            "address": watched,
            "topics": [[transfer, approval], word(allowed.safe)],
        }))]),
    )?;
    let own = client.call(
        "eth_getLogs",
        json!([range(json!({"address": [allowed.safe, allowed.roles]}))]),
    )?;
    let mut logs = parse_logs(&from_safe)?;
    logs.extend(parse_logs(&own)?);
    logs.sort_by_key(|l| l.block);
    Ok(logs)
}

/// Appends alerts to the alerts file, one JSON line each.
pub fn record(alerts: &[Alert], path: &Path) -> Result<()> {
    if alerts.is_empty() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    for a in alerts {
        writeln!(
            file,
            "{}",
            json!({
                "severity": match a.severity { Severity::Critical => "critical", Severity::Warning => "warning" },
                "block": a.block,
                "transaction": a.transaction.to_string(),
                "what": a.what,
            })
        )?;
    }
    file.sync_all()?;
    Ok(())
}

/// The Telegram message for an alert: what happened and what to do.
pub fn message(alert: &Alert, allowed: &Allowed) -> String {
    let (head, todo) = match alert.severity {
        Severity::Critical => (
            "CRITICAL: value may be leaving the Safe",
            "Remove the keeper's role in the roles modifier now (one transaction from the Safe's \
             owners), then look at the transaction.",
        ),
        Severity::Warning => (
            "Warning: the custody's configuration changed",
            "Check that the owners made this change; if not, act as for a critical alert.",
        ),
    };
    format!(
        "lpbot watch-safe. {head}\n{}\nSafe {:#x}, block {}, transaction {}\n{todo}",
        alert.what, allowed.safe, alert.block, alert.transaction
    )
}

/// Watches from `from` (or the head) until stopped, or for `steps` steps.
#[allow(clippy::too_many_arguments)]
pub fn watch(
    client: &lpbot_chain::RpcClient,
    allowed: &Allowed,
    from: Option<u64>,
    every: std::time::Duration,
    steps: Option<u32>,
    alerts_path: &Path,
    telegram: Option<&Telegram>,
) -> Result<()> {
    let head = || -> Result<u64> { quantity(&client.call("eth_blockNumber", json!([]))?) };
    let mut next = match from {
        Some(block) => block,
        None => head()?,
    };
    println!(
        "watching Safe {:#x} and roles modifier {:#x} from block {next}; alerts go to {}{}",
        allowed.safe,
        allowed.roles,
        alerts_path.display(),
        if telegram.is_some() {
            " and to Telegram"
        } else {
            " only: TELEGRAM_BOT_TOKEN and TELEGRAM_CHAT_ID are not set"
        }
    );
    let mut outbox = Outbox::default();
    let mut done = 0u32;
    loop {
        let to = head()?;
        if to >= next {
            // At most 2,000 blocks a query, as the backfill reads.
            let mut from = next;
            while from <= to {
                let end = (from + 1_999).min(to);
                let alerts = classify(&read_logs(client, allowed, from, end)?, allowed);
                for a in &alerts {
                    println!(
                        "{} block {} tx {}: {}",
                        match a.severity {
                            Severity::Critical => "CRITICAL",
                            Severity::Warning => "warning",
                        },
                        a.block,
                        a.transaction,
                        a.what
                    );
                }
                record(&alerts, alerts_path)?;
                for a in &alerts {
                    outbox.push(message(a, allowed));
                }
                from = end + 1;
            }
            next = to + 1;
        }
        if let (_, Some(e)) = outbox.flush(telegram) {
            eprintln!(
                "telegram: {} alert(s) not sent yet, tried again at the next step: {e}",
                outbox.len()
            );
        }
        done += 1;
        if steps.is_some_and(|s| done >= s) {
            return Ok(());
        }
        std::thread::sleep(every);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_read_back_from_the_nodes_answer_and_alerts_are_recorded() {
        let safe = Address::repeat_byte(0x5a);
        let answer = json!([{
            "address": "0xa0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0",
            "topics": [
                format!("{}", keccak256("Transfer(address,address,uint256)")),
                word(safe),
                word(Address::repeat_byte(0xee)),
            ],
            "data": format!("0x{:0>64}", "64"),
            "blockNumber": "0x10",
            "transactionHash": format!("0x{}", "11".repeat(32)),
        }]);
        let logs = parse_logs(&answer).unwrap();
        assert_eq!(logs[0].block, 16);
        let allowed = Allowed {
            safe,
            roles: Address::repeat_byte(0x70),
            position_manager: Address::repeat_byte(0xc3),
            spenders: Vec::new(),
            recipients: Vec::new(),
            tokens: vec![Address::repeat_byte(0xa0)],
        };
        let alerts = classify(&logs, &allowed);
        assert_eq!(alerts.len(), 1);
        assert!(
            alerts[0].what.contains("100 of token"),
            "{}",
            alerts[0].what
        );
        let path = std::env::temp_dir().join(format!("lpbot-alerts-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        record(&alerts, &path).unwrap();
        record(&[], &path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains("\"critical\""));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_step_records_each_alert_and_sends_it_to_telegram() {
        use lpbot_chain::testing::MockNode;
        let safe = Address::repeat_byte(0x5a);
        let usdc = Address::repeat_byte(0xa0);
        let thief = Address::repeat_byte(0xee);
        let log = json!({
            "address": format!("{usdc:#x}"),
            "topics": [
                format!("{}", keccak256("Transfer(address,address,uint256)")),
                word(safe),
                word(thief),
            ],
            "data": format!("0x{:0>64}", "64"),
            "blockNumber": "0x10",
            "transactionHash": format!("0x{}", "11".repeat(32)),
        });
        // The node: the head at 16, and the transfer in the first query
        // only (the second asks for the Safe's own events).
        let node = MockNode::start(move |method, params| match method {
            "eth_blockNumber" => Ok(json!("0x10")),
            "eth_getLogs" if params[0].get("topics").is_some() => Ok(json!([log.clone()])),
            "eth_getLogs" => Ok(json!([])),
            other => Err((-32601, format!("no {other}"))),
        });
        let client = lpbot_chain::RpcClient::new(node.url());
        let api = crate::telegram::tests::MockApi::start(Vec::new());
        let telegram = Telegram::new(&api.url, "123:SECRET", "-42");
        let allowed = Allowed {
            safe,
            roles: Address::repeat_byte(0x70),
            position_manager: Address::repeat_byte(0xc3),
            spenders: Vec::new(),
            recipients: Vec::new(),
            tokens: vec![usdc],
        };
        let path =
            std::env::temp_dir().join(format!("lpbot-alerts-tg-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        watch(
            &client,
            &allowed,
            Some(16),
            std::time::Duration::from_millis(1),
            Some(1),
            &path,
            Some(&telegram),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 1);
        let requests = api.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let text = requests[0].1["text"].as_str().unwrap();
        assert!(text.contains("CRITICAL"), "{text}");
        assert!(text.contains("Remove the keeper's role"), "{text}");
        assert!(text.contains("100 of token"), "{text}");
        std::fs::remove_file(path).unwrap();
    }
}
