//! Typed view of a resolved run configuration.
//!
//! Only the parts the code already relies on are typed. Everything else is
//! carried through untouched in `extra`, so the YAML can grow ahead of the
//! code without breaking parsing.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_yaml::Value;
use thiserror::Error;

/// How a run is executed. `paper` is simulation mode: live data, virtual positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Backtest,
    Paper,
    Live,
}

/// How much the bot does without asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Autonomy {
    /// Everything is automatic.
    Auto,
    /// Any flip or close chosen by the patience decision needs approval.
    #[default]
    Approve,
}

/// Backtest window, as ISO dates (`YYYY-MM-DD`). `to: open` leaves it open
/// at the end: the run goes as far as the stored history does, which a
/// forward run in the agent mode brings up to the chain's head look by look.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub from: String,
    pub to: String,
}

/// The `to` of a window that is open at the end.
pub const OPEN_END: &str = "open";

impl Window {
    /// Whether the window is open at the end (`to: open`).
    pub fn is_open(&self) -> bool {
        self.to == OPEN_END
    }
}

/// Inputs given per run. Capital and the loss limit have no default.
/// Capital is given once: in dollars (`capital_usd`), or in whole value
/// tokens (`capital`), which a pool without a dollar stable, such as
/// WBTC/WETH, is counted in.
///
/// Unlike the rest of the config, an unknown key here is refused: a
/// misspelt `autonomy` would otherwise leave the run on its default.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunInputs {
    /// What the run may deploy, in dollars, converted into the value token
    /// once, at the price as trading starts.
    #[serde(default)]
    pub capital_usd: Option<f64>,
    /// What the run may deploy, in whole value tokens (2 for two WETH).
    #[serde(default)]
    pub capital: Option<f64>,
    /// Most the run may lose, in percent, counted in the value token.
    #[serde(default)]
    pub loss_limit_pct: Option<f64>,
    #[serde(default)]
    pub autonomy: Autonomy,
}

impl RunInputs {
    /// The keys a `run` block accepts.
    pub const KEYS: [&'static str; 4] = ["capital_usd", "capital", "loss_limit_pct", "autonomy"];
}

/// Minimums a pool must clear before it is ranked, in dollars.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FloorsConfig {
    /// Average daily volume.
    pub volume_usd_per_day: f64,
    /// Value within 1% of the price.
    pub in_range_liquidity_usd: f64,
}

/// Tokens the bot may hold. A pool qualifies only if both its tokens are listed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Universe {
    pub tokens: Vec<String>,
    /// Tokens counted as one dollar when valuing volume and liquidity.
    #[serde(default)]
    pub usd_stables: Vec<String>,
    #[serde(default)]
    pub floors: Option<FloorsConfig>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Universe {
    pub fn allows_pair(&self, token0: &str, token1: &str) -> bool {
        token0 != token1 && self.contains(token0) && self.contains(token1)
    }

    pub fn contains(&self, token: &str) -> bool {
        self.tokens.iter().any(|t| t == token)
    }
}

/// What to do when price is beyond the range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PatienceMode {
    /// Compare waiting, flipping and closing at each decision.
    #[default]
    Adaptive,
    /// Fixed rule: always wait.
    Wait,
    /// Fixed rule: always flip.
    Flip,
    /// Fixed rule: always close.
    Close,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PatienceConfig {
    #[serde(default)]
    pub mode: PatienceMode,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrategyConfig {
    pub id: String,
    pub kind: String,
    /// Token the strategy enters and exits in, and counts results in.
    pub value_token: String,
    #[serde(default)]
    pub patience: PatienceConfig,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// How to reach one chain's nodes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcConfig {
    /// Your own node. Every read that feeds a decision goes here.
    pub local: String,
    /// Anything else, such as the public endpoints live mode will
    /// cross-check against; nothing reads them yet.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// A token the bot may hold on a chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenConfig {
    pub address: String,
    pub decimals: u8,
}

/// One chain: how to reach it and where its contracts are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChainConfig {
    /// Expected chain id of the endpoints; a mismatch stops the command.
    #[serde(default)]
    pub chain_id: Option<u64>,
    pub rpc: RpcConfig,
    #[serde(default)]
    pub uniswap_v3_factory: Option<String>,
    /// Token symbol to address and decimals.
    #[serde(default)]
    pub tokens: BTreeMap<String, TokenConfig>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// A fully resolved run configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub mode: Mode,
    #[serde(default)]
    pub window: Option<Window>,
    #[serde(default)]
    pub run: RunInputs,
    #[serde(default)]
    pub chains: BTreeMap<String, ChainConfig>,
    pub universe: Universe,
    pub strategies: Vec<StrategyConfig>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Error)]
pub enum ConfigError {
    #[error(
        "run.capital_usd (in dollars) or run.capital (in whole value tokens) is required and must \
         be greater than zero; the run refuses to start without it"
    )]
    MissingCapital,
    #[error("run.capital_usd and run.capital are both given; give the capital once, in dollars or in the value token")]
    CapitalTwice,
    #[error("run.loss_limit_pct is required and must be between 0 and 100; the run refuses to start without it")]
    MissingLossLimit,
    #[error("a backtest needs a window with `from` and `to` dates")]
    BacktestNeedsWindow,
    #[error(
        "window dates must be YYYY-MM-DD with `from` before `to`, or `to: open` for a window open \
         at the end (got from={from}, to={to})"
    )]
    BadWindow { from: String, to: String },
    #[error("universe.tokens is empty")]
    EmptyUniverse,
    #[error("no strategy is configured")]
    NoStrategy,
    #[error("strategy `{strategy}` uses value token `{token}`, which is not in universe.tokens")]
    ValueTokenNotInUniverse { strategy: String, token: String },
    #[error("chain `{chain}` has no address for universe token `{token}`")]
    TokenWithoutAddress { chain: String, token: String },
}

impl Config {
    /// Checks everything that must hold before a run may start.
    /// Returns every problem found, not just the first.
    pub fn validate(&self) -> Result<(), Vec<ConfigError>> {
        let mut errors = Vec::new();

        let given = |c: Option<f64>| c.is_some_and(|c| c.is_finite() && c > 0.0);
        match (self.run.capital_usd, self.run.capital) {
            (Some(_), Some(_)) => errors.push(ConfigError::CapitalTwice),
            (usd, value) if given(usd) || given(value) => {}
            _ => errors.push(ConfigError::MissingCapital),
        }
        match self.run.loss_limit_pct {
            Some(l) if l.is_finite() && l > 0.0 && l <= 100.0 => {}
            _ => errors.push(ConfigError::MissingLossLimit),
        }

        match &self.window {
            None if self.mode == Mode::Backtest => errors.push(ConfigError::BacktestNeedsWindow),
            Some(w)
                if !(is_iso_date(&w.from)
                    && (w.is_open() || (is_iso_date(&w.to) && w.from < w.to))) =>
            {
                errors.push(ConfigError::BadWindow {
                    from: w.from.clone(),
                    to: w.to.clone(),
                });
            }
            _ => {}
        }

        if self.universe.tokens.is_empty() {
            errors.push(ConfigError::EmptyUniverse);
        }
        if self.strategies.is_empty() {
            errors.push(ConfigError::NoStrategy);
        }
        for s in &self.strategies {
            if !self.universe.contains(&s.value_token) {
                errors.push(ConfigError::ValueTokenNotInUniverse {
                    strategy: s.id.clone(),
                    token: s.value_token.clone(),
                });
            }
        }

        for (name, chain) in &self.chains {
            for token in &self.universe.tokens {
                if !chain.tokens.is_empty() && !chain.tokens.contains_key(token) {
                    errors.push(ConfigError::TokenWithoutAddress {
                        chain: name.clone(),
                        token: token.clone(),
                    });
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// A `YYYY-MM-DD` date that exists in the Gregorian calendar.
fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    if !(digits(0..4) && digits(5..7) && digits(8..10)) {
        return false;
    }
    let year: u32 = s[0..4].parse().unwrap_or(0);
    let month: u32 = s[5..7].parse().unwrap_or(0);
    let day: u32 = s[8..10].parse().unwrap_or(0);
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days_in_month).contains(&day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Config {
        serde_yaml::from_str(
            r#"
mode: backtest
window: { from: 2026-05-01, to: 2026-10-31 }
run: { capital_usd: 10000, loss_limit_pct: 5, autonomy: auto }
universe: { tokens: [WETH, WBTC, USDC, USDT] }
strategies:
  - { id: s1, kind: zone_round_trip, value_token: WETH }
risk: { max_actions_per_day: 12 }
"#,
        )
        .unwrap()
    }

    #[test]
    fn a_complete_config_is_valid_and_keeps_unknown_sections() {
        let c = base();
        assert_eq!(c.validate(), Ok(()));
        assert!(c.extra.contains_key("risk"));
        assert_eq!(c.strategies[0].patience.mode, PatienceMode::Adaptive);
    }

    #[test]
    fn capital_and_loss_limit_have_no_default() {
        let mut c = base();
        c.run.capital_usd = None;
        c.run.loss_limit_pct = None;
        let errors = c.validate().unwrap_err();
        assert!(errors.contains(&ConfigError::MissingCapital));
        assert!(errors.contains(&ConfigError::MissingLossLimit));
    }

    #[test]
    fn capital_is_given_once_in_dollars_or_in_the_value_token() {
        let mut c = base();
        c.run.capital_usd = None;
        c.run.capital = Some(2.0);
        assert_eq!(c.validate(), Ok(()));
        c.run.capital_usd = Some(10_000.0);
        assert_eq!(c.validate(), Err(vec![ConfigError::CapitalTwice]));
        c.run.capital_usd = None;
        c.run.capital = Some(0.0);
        assert_eq!(c.validate(), Err(vec![ConfigError::MissingCapital]));
        assert!(ConfigError::MissingCapital
            .to_string()
            .contains("run.capital "));
    }

    #[test]
    fn value_token_must_be_in_the_universe() {
        let mut c = base();
        c.strategies[0].value_token = "cbBTC".into();
        let errors = c.validate().unwrap_err();
        assert_eq!(
            errors,
            vec![ConfigError::ValueTokenNotInUniverse {
                strategy: "s1".into(),
                token: "cbBTC".into()
            }]
        );
    }

    #[test]
    fn backtest_needs_a_sane_window() {
        let mut c = base();
        c.window = None;
        assert!(c
            .validate()
            .unwrap_err()
            .contains(&ConfigError::BacktestNeedsWindow));

        c.window = Some(Window {
            from: "2026-10-31".into(),
            to: "2026-05-01".into(),
        });
        assert!(matches!(
            c.validate().unwrap_err()[0],
            ConfigError::BadWindow { .. }
        ));

        // Open at the end: the start must still be a date.
        c.window = Some(Window {
            from: "2026-11-24".into(),
            to: OPEN_END.into(),
        });
        assert!(c.window.as_ref().unwrap().is_open());
        assert!(c.validate().is_ok());
        c.window = Some(Window {
            from: "today".into(),
            to: OPEN_END.into(),
        });
        assert!(matches!(
            c.validate().unwrap_err()[0],
            ConfigError::BadWindow { .. }
        ));
        c.window = Some(Window {
            from: "2026-11-24".into(),
            to: "later".into(),
        });
        assert!(!c.window.as_ref().unwrap().is_open());
        assert!(c.validate().is_err());
    }

    #[test]
    fn every_universe_token_needs_an_address_on_a_chain_that_lists_tokens() {
        let mut c = base();
        c.chains = serde_yaml::from_str(
            r#"
ethereum:
  chain_id: 1
  rpc: { local: "http://127.0.0.1:8545", public: ["https://example.org"] }
  uniswap_v3_factory: "0x1F98431c8aD98523631AE4a59f267346ea31F984"
  tokens:
    WETH: { address: "0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2", decimals: 18 }
    USDC: { address: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", decimals: 6 }
    USDT: { address: "0xdAC17F958D2ee523a2206206994597C13D831ec7", decimals: 6 }
"#,
        )
        .unwrap();
        assert_eq!(c.chains["ethereum"].chain_id, Some(1));
        assert_eq!(c.chains["ethereum"].tokens["USDC"].decimals, 6);
        // A setting the code does not read yet is carried along.
        assert!(c.chains["ethereum"].rpc.extra.contains_key("public"));
        assert_eq!(
            c.validate().unwrap_err(),
            vec![ConfigError::TokenWithoutAddress {
                chain: "ethereum".into(),
                token: "WBTC".into()
            }]
        );
    }

    #[test]
    fn a_misspelt_run_input_is_refused_with_the_accepted_ones() {
        let text = r#"
mode: backtest
window: { from: 2026-05-01, to: 2026-10-31 }
run: { capital_usd: 10000, loss_limit_pct: 5, autonmy: auto }
universe: { tokens: [WETH] }
strategies: []
"#;
        let error = serde_yaml::from_str::<Config>(text)
            .unwrap_err()
            .to_string();
        for wanted in ["autonmy", "capital_usd", "loss_limit_pct", "autonomy"] {
            assert!(error.contains(wanted), "{wanted}: {error}");
        }
        // The names the check accepts are the fields there are.
        let fields = serde_yaml::to_value(RunInputs::default()).unwrap();
        let fields: Vec<&str> = fields
            .as_mapping()
            .unwrap()
            .keys()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(fields, RunInputs::KEYS);
    }

    #[test]
    fn window_dates_must_exist_in_the_calendar() {
        for good in [
            "2026-02-28",
            "2024-02-29",
            "2000-02-29",
            "2026-04-30",
            "2026-12-31",
        ] {
            assert!(is_iso_date(good), "{good}");
        }
        for bad in [
            "2026-02-31",
            "2026-02-29",
            "2100-02-29",
            "2026-04-31",
            "2026-13-01",
            "2026-00-10",
            "2026-01-00",
            "2026-1-01",
            "20260101",
        ] {
            assert!(!is_iso_date(bad), "{bad}");
        }
        let mut c = base();
        c.window = Some(Window {
            from: "2026-02-01".into(),
            to: "2026-02-31".into(),
        });
        assert!(matches!(
            c.validate().unwrap_err()[0],
            ConfigError::BadWindow { .. }
        ));
    }

    #[test]
    fn universe_allows_only_listed_pairs() {
        let u = base().universe;
        assert!(u.allows_pair("WETH", "USDC"));
        assert!(u.allows_pair("WBTC", "WETH"));
        assert!(!u.allows_pair("WETH", "cbBTC"));
        assert!(!u.allows_pair("WETH", "WETH"));
    }
}
