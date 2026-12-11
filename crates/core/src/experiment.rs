//! Experiment files.
//!
//! An experiment is one YAML file that points at a shared base config and
//! states only what it changes. An optional `sweep` block expands into one
//! run per combination. Every run carries its fully resolved config and a
//! hash of it, so the same file, data and code version give the same result.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use serde_yaml::{Mapping, Value};
use sha2::{Digest, Sha256};

use crate::config::{Autonomy, Config, Mode, RunInputs};

/// The experiment file as written by the user.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentFile {
    /// Name of the experiment; becomes the prefix of every run id.
    pub experiment: String,
    /// Path of the shared base config.
    pub base: PathBuf,
    #[serde(default)]
    pub mode: Option<Mode>,
    #[serde(default)]
    pub window: Option<Value>,
    /// Run inputs; merged over the base config's `run` block.
    #[serde(default)]
    pub run: Option<Mapping>,
    /// Id of the strategy in the base config this experiment runs.
    pub strategy: String,
    /// Dotted setting path (relative to the strategy) to the values to try.
    #[serde(default)]
    pub sweep: BTreeMap<String, Vec<Value>>,
    /// Settings of the base config outside the strategies, by dotted path,
    /// such as `sim.series_every` or `costs.gas`, set for every run.
    #[serde(default)]
    pub set: BTreeMap<String, Value>,
}

/// Run inputs given on the command line. They win over the files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunOverrides {
    pub capital_usd: Option<f64>,
    pub loss_limit_pct: Option<f64>,
    pub autonomy: Option<Autonomy>,
}

/// One concrete run of an experiment.
#[derive(Debug, Clone)]
pub struct ResolvedRun {
    pub run_id: String,
    pub experiment: String,
    /// Position of this run inside the experiment's sweep, from zero.
    pub index: usize,
    /// The swept settings of this run, as `path -> value`. Empty without a sweep.
    pub sweep_point: BTreeMap<String, String>,
    pub config: Config,
    /// The resolved config exactly as hashed.
    pub config_yaml: String,
    /// SHA-256 of `config_yaml`, hex encoded.
    pub config_hash: String,
}

/// Loads an experiment file and its base config and expands it into runs.
pub fn resolve_experiment(path: &Path, overrides: &RunOverrides) -> Result<Vec<ResolvedRun>> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read experiment file {}", path.display()))?;
    let exp: ExperimentFile = serde_yaml::from_str(&text)
        .with_context(|| format!("invalid experiment file {}", path.display()))?;

    let base_path = find_base(path, &exp.base)?;
    let base_text = std::fs::read_to_string(&base_path)
        .with_context(|| format!("cannot read base config {}", base_path.display()))?;
    let base: Value = serde_yaml::from_str(&base_text)
        .with_context(|| format!("invalid base config {}", base_path.display()))?;

    resolve(&exp, base, overrides)
}

/// Expands an already parsed experiment over an already parsed base config.
pub fn resolve(
    exp: &ExperimentFile,
    mut base: Value,
    overrides: &RunOverrides,
) -> Result<Vec<ResolvedRun>> {
    if exp.experiment.trim().is_empty() {
        bail!("experiment name is empty");
    }
    if !base.is_mapping() {
        bail!("base config must be a YAML mapping");
    }

    if let Some(run) = base.get("run").and_then(Value::as_mapping) {
        check_run_keys(run, "the base config")?;
    }
    if let Some(mode) = exp.mode {
        set_path(&mut base, "mode", serde_yaml::to_value(mode)?)?;
    }
    if let Some(window) = &exp.window {
        set_path(&mut base, "window", window.clone())?;
    }
    if let Some(run) = &exp.run {
        check_run_keys(run, "the experiment file")?;
        for (k, v) in run {
            let key = k
                .as_str()
                .ok_or_else(|| anyhow!("run keys must be strings"))?;
            set_path(&mut base, &format!("run.{key}"), v.clone())?;
        }
    }
    if let Some(c) = overrides.capital_usd {
        set_path(&mut base, "run.capital_usd", serde_yaml::to_value(c)?)?;
    }
    if let Some(l) = overrides.loss_limit_pct {
        set_path(&mut base, "run.loss_limit_pct", serde_yaml::to_value(l)?)?;
    }
    if let Some(a) = overrides.autonomy {
        set_path(&mut base, "run.autonomy", serde_yaml::to_value(a)?)?;
    }

    for (path, value) in &exp.set {
        let top = path.split('.').next().unwrap_or_default();
        if ["run", "mode", "window", "strategies"].contains(&top) || path.trim().is_empty() {
            bail!(
                "`set: {path}` cannot be set this way; `run`, `mode` and `window` have their own \
                 blocks in the experiment file, and strategy settings go under `sweep`"
            );
        }
        check_base_path(&base, path)?;
        set_path(&mut base, path, value.clone())
            .with_context(|| format!("cannot apply `set: {path}`"))?;
    }

    // Approval cannot be simulated on history, so backtests always run as auto.
    if base.get("mode").and_then(Value::as_str) == Some("backtest") {
        set_path(&mut base, "run.autonomy", Value::String("auto".into()))?;
    }

    select_strategy(&mut base, &exp.strategy)?;
    if let Some(strategy) = base
        .get("strategies")
        .and_then(Value::as_sequence)
        .and_then(|s| s.first())
    {
        for (path, values) in &exp.sweep {
            match check_optional(path, values) {
                Some(checked) => checked?,
                None => check_sweep_path(strategy, &exp.strategy, path)?,
            }
        }
    }

    let points = sweep_points(&exp.sweep)?;
    let mut runs = Vec::with_capacity(points.len());
    for (index, point) in points.into_iter().enumerate() {
        let mut value = base.clone();
        {
            let strategy = value
                .get_mut("strategies")
                .and_then(Value::as_sequence_mut)
                .and_then(|s| s.first_mut())
                .ok_or_else(|| anyhow!("strategy disappeared during resolution"))?;
            for (path, v) in &point {
                set_path(strategy, path, v.clone())
                    .with_context(|| format!("cannot apply sweep setting `{path}`"))?;
            }
        }

        let config_yaml = serde_yaml::to_string(&value)?;
        let config_hash = hex::encode(Sha256::digest(config_yaml.as_bytes()));
        let config: Config = serde_yaml::from_value(value).with_context(|| {
            format!("run {index} of `{}` is not a valid config", exp.experiment)
        })?;
        if let Err(errors) = config.validate() {
            let list: Vec<String> = errors.iter().map(|e| format!("  - {e}")).collect();
            bail!(
                "run {index} of `{}` cannot start:\n{}",
                exp.experiment,
                list.join("\n")
            );
        }

        let sweep_point = point
            .iter()
            .map(|(k, v)| Ok((k.clone(), display_value(v)?)))
            .collect::<Result<BTreeMap<_, _>>>()?;

        runs.push(ResolvedRun {
            run_id: format!("{}-{:03}-{}", exp.experiment, index, &config_hash[..8]),
            experiment: exp.experiment.clone(),
            index,
            sweep_point,
            config,
            config_yaml,
            config_hash,
        });
    }
    Ok(runs)
}

fn find_base(experiment_path: &Path, base: &Path) -> Result<PathBuf> {
    if base.is_absolute() {
        return Ok(base.to_path_buf());
    }
    let exp_dir = experiment_path.parent().unwrap_or(Path::new("."));
    let mut candidates = vec![base.to_path_buf(), exp_dir.join(base)];
    if let Some(parent) = exp_dir.parent() {
        candidates.push(parent.join(base));
    }
    candidates
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .ok_or_else(|| {
            anyhow!(
                "base config `{}` not found (looked relative to the working directory, the experiment file, and its parent)",
                base.display()
            )
        })
}

/// Keeps only the strategy with the given id.
fn select_strategy(base: &mut Value, id: &str) -> Result<()> {
    let strategies = base
        .get_mut("strategies")
        .and_then(Value::as_sequence_mut)
        .ok_or_else(|| anyhow!("base config has no `strategies` list"))?;
    let known: Vec<String> = strategies
        .iter()
        .filter_map(|s| s.get("id").and_then(Value::as_str).map(String::from))
        .collect();
    strategies.retain(|s| s.get("id").and_then(Value::as_str) == Some(id));
    match strategies.len() {
        1 => Ok(()),
        0 => bail!(
            "strategy `{id}` is not in the base config (known: {})",
            known.join(", ")
        ),
        _ => bail!("strategy id `{id}` appears more than once in the base config"),
    }
}

/// Refuses a `run` key that is not a run input. The rest of the config is
/// parsed tolerantly; a misspelt run input would silently fall back to its
/// default.
fn check_run_keys(run: &Mapping, source: &str) -> Result<()> {
    for key in run.keys() {
        let name = key
            .as_str()
            .ok_or_else(|| anyhow!("run keys must be strings"))?;
        if !RunInputs::KEYS.contains(&name) {
            bail!(
                "`run.{name}` in {source} is not a run input; the run inputs are {}. \
                 Check its spelling",
                RunInputs::KEYS.join(", ")
            );
        }
    }
    Ok(())
}

/// Refuses a `set` path whose top-level block the base config lacks: a
/// misspelt block would be set where nothing reads it.
fn check_base_path(base: &Value, dotted: &str) -> Result<()> {
    let top = dotted.split('.').next().unwrap_or_default();
    if base.get(top).is_none() {
        let known: Vec<&str> = base
            .as_mapping()
            .map(|m| m.keys().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        bail!(
            "`set: {dotted}`: the base config has no `{top}` block; it has {}",
            known.join(", ")
        );
    }
    Ok(())
}

/// Settings the code reads with a default when they are left out, so the
/// base config leaves them out, and a sweep may set them all the same. Kept
/// out of the base config so that a run which does not set them resolves,
/// and so hashes, exactly as it did before they existed: a run's identity is
/// its resolved settings, and a forward run must keep it (the Codex runner
/// refuses to decide one whose resolved settings changed, which happened on
/// 28 November 2026 when these were added to the base config). Each is a
/// path and, for a group of settings, the keys a swept group may hold.
pub const OPTIONAL_SETTINGS: &[(&str, &[&str])] = &[
    (
        "regime",
        &[
            "trend_window",
            "trend_min_pct",
            "trend_max_pct",
            "chop_window",
            "min_efficiency",
            "max_efficiency",
            "band_window",
            "band_min",
            "band_max",
        ],
    ),
    ("entry.place", &[]),
    ("entry.random", &["seed", "rate"]),
    ("entry.max_gas_gwei", &[]),
    ("entry.min_gap_ticks", &[]),
    ("exit.max_gas_pct", &[]),
    ("exit.max_gas_gwei", &[]),
    ("exit.max_gas_wait", &[]),
    ("exit.trend_min_pct", &[]),
    ("exit.trend_max_pct", &[]),
    ("agent.mandate", &[]),
    ("agent.frame", &[]),
    ("patience.conditioning", &[]),
    ("patience.min_samples", &[]),
    ("patience.score_horizon", &[]),
];

/// Whether `dotted` is an optional setting, or one key of an optional group;
/// for a whole group, its swept values must be groups of its known keys.
fn check_optional(dotted: &str, values: &[Value]) -> Option<Result<()>> {
    for (path, keys) in OPTIONAL_SETTINGS {
        if dotted == *path {
            if keys.is_empty() {
                return Some(Ok(()));
            }
            for value in values {
                if value.is_null() {
                    continue;
                }
                let Some(map) = value.as_mapping() else {
                    return Some(Err(anyhow!(
                        "sweep setting `{dotted}` is a group of settings; give each value as \
                         {{key: value}} with keys among {}",
                        keys.join(", ")
                    )));
                };
                for key in map.keys() {
                    let key = key.as_str().unwrap_or_default();
                    if !keys.contains(&key) {
                        let nearest = nearest(key, keys);
                        return Some(Err(anyhow!(
                            "sweep setting `{dotted}` has no `{key}`{}; its settings are {}",
                            if nearest.is_empty() {
                                String::new()
                            } else {
                                format!(" (nearest: {})", nearest.join(", "))
                            },
                            keys.join(", ")
                        )));
                    }
                }
            }
            return Some(Ok(()));
        }
        if let Some(key) = dotted
            .strip_prefix(path)
            .and_then(|rest| rest.strip_prefix('.'))
        {
            if keys.contains(&key) {
                return Some(Ok(()));
            }
            if !keys.is_empty() {
                return Some(Err(anyhow!(
                    "sweep setting `{dotted}`: `{path}` has no `{key}`; its settings are {}",
                    keys.join(", ")
                )));
            }
        }
    }
    None
}

/// Refuses a sweep path the strategy does not have. Setting it would add a
/// new key that nothing reads, and every run of the sweep would run the
/// same settings under different labels.
fn check_sweep_path(strategy: &Value, id: &str, dotted: &str) -> Result<()> {
    let parts: Vec<&str> = dotted.split('.').collect();
    if parts.iter().any(|p| p.is_empty()) {
        bail!("sweep setting `{dotted}` is not a valid setting path");
    }
    let mut current = strategy;
    for (depth, part) in parts.iter().enumerate() {
        let level = if depth == 0 {
            format!("strategy `{id}`")
        } else {
            format!("`{}` in strategy `{id}`", parts[..depth].join("."))
        };
        let Some(settings) = current.as_mapping() else {
            bail!(
                "sweep setting `{dotted}` is not in the base config: {level} is a single value, \
                 not a group of settings, so it has no `{part}`"
            );
        };
        match settings.get(*part) {
            Some(next) => current = next,
            None => {
                let keys: Vec<&str> = settings.keys().filter_map(Value::as_str).collect();
                let nearest = nearest(part, &keys);
                let has = if nearest.is_empty() {
                    String::new()
                } else {
                    format!(" (nearest: {})", nearest.join(", "))
                };
                bail!(
                    "sweep setting `{dotted}` is not in the base config: {level} has no \
                     `{part}`{has}. Check its spelling; if the setting is new, add it to the \
                     strategy in the base config first"
                );
            }
        }
    }
    Ok(())
}

/// Up to three of `keys`, the closest to `word` first.
fn nearest<'a>(word: &str, keys: &[&'a str]) -> Vec<&'a str> {
    let mut scored: Vec<(usize, &str)> =
        keys.iter().map(|k| (edit_distance(word, k), *k)).collect();
    scored.sort();
    scored.into_iter().take(3).map(|(_, key)| key).collect()
}

/// Levenshtein distance: the fewest single-letter edits from `a` to `b`.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (above + 1)
                .min(row[j] + 1)
                .min(diagonal + usize::from(ca != *cb));
            diagonal = above;
        }
    }
    row[b.len()]
}

/// Cartesian product of the sweep, in key order.
fn sweep_points(sweep: &BTreeMap<String, Vec<Value>>) -> Result<Vec<BTreeMap<String, Value>>> {
    let mut points = vec![BTreeMap::new()];
    for (key, values) in sweep {
        if values.is_empty() {
            bail!("sweep setting `{key}` has no values");
        }
        let mut next = Vec::with_capacity(points.len() * values.len());
        for point in &points {
            for v in values {
                let mut p = point.clone();
                p.insert(key.clone(), v.clone());
                next.push(p);
            }
        }
        points = next;
    }
    Ok(points)
}

/// Sets `a.b.c` inside a YAML mapping, creating missing levels.
fn set_path(root: &mut Value, dotted: &str, new: Value) -> Result<()> {
    let parts: Vec<&str> = dotted.split('.').collect();
    if parts.iter().any(|p| p.is_empty()) {
        bail!("`{dotted}` is not a valid setting path");
    }
    let mut cur = root;
    for part in &parts[..parts.len() - 1] {
        cur = child_mapping(cur, dotted)?
            .entry(Value::String((*part).to_string()))
            .or_insert(Value::Null);
    }
    child_mapping(cur, dotted)?.insert(Value::String(parts[parts.len() - 1].to_string()), new);
    Ok(())
}

fn child_mapping<'a>(value: &'a mut Value, dotted: &str) -> Result<&'a mut Mapping> {
    if value.is_null() {
        *value = Value::Mapping(Mapping::new());
    }
    value
        .as_mapping_mut()
        .ok_or_else(|| anyhow!("`{dotted}` passes through a setting that is not a mapping"))
}

/// A swept value as one line: a list as `[a, b]`.
fn display_value(v: &Value) -> Result<String> {
    match v {
        Value::Sequence(items) => {
            let items: Vec<String> = items.iter().map(display_value).collect::<Result<_>>()?;
            Ok(format!("[{}]", items.join(", ")))
        }
        // A swept group of settings, such as one agent of a panel, on one line.
        Value::Mapping(map) => {
            let items: Vec<String> = map
                .iter()
                .map(|(k, v)| Ok(format!("{}: {}", display_value(k)?, display_value(v)?)))
                .collect::<Result<_>>()?;
            Ok(format!("{{{}}}", items.join(", ")))
        }
        _ => Ok(serde_yaml::to_string(v)?.trim().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_runs(name: &str) -> Vec<ResolvedRun> {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        resolve_experiment(
            &repo.join("experiments").join(name),
            &RunOverrides::default(),
        )
        .unwrap()
    }

    /// The forward runs live on the node keep their identity whatever is
    /// added to the code: the Codex runner refuses to decide a run whose
    /// resolved settings changed, and a Claude panel's results are kept by
    /// run id. A change here is a decision to restart those runs, not a
    /// test to update.
    #[test]
    fn the_live_forward_runs_keep_their_identity() {
        let codex = repo_runs("agent-codex-panel-forward.yml");
        assert_eq!(
            codex[0].config_hash,
            "9244dc0d430e86ee228ba7f1523e1c8abfc9d7e266b4647f7bf9982773f4f742",
            "solo"
        );
        assert_eq!(
            codex[1].config_hash,
            "05854153a50049cf0eba94d3a4cdf86b373030726e19a32df1901417426693a5",
            "reader"
        );
        let claude: Vec<String> = repo_runs("agent-panel-forward.yml")
            .into_iter()
            .map(|r| r.run_id)
            .collect();
        assert_eq!(
            claude,
            [
                "agent-panel-forward-000-ee379e87",
                "agent-panel-forward-001-efb9a7b4"
            ]
        );
        // Band farming's paper runs (R18), from 2 December 2026: their
        // journals and tables are kept by run id.
        let ids =
            |file: &str| -> Vec<String> { repo_runs(file).into_iter().map(|r| r.run_id).collect() };
        assert_eq!(
            ids("forward-band-usdc.yml"),
            [
                "forward-band-usdc-000-3f5504a4",
                "forward-band-usdc-001-c630cdbb",
                "forward-band-usdc-002-05c1476e",
                "forward-band-usdc-003-eb4a0baf",
                "forward-band-usdc-004-6c1eb423",
                "forward-band-usdc-005-9548a80e",
                "forward-band-usdc-006-1878eeb8",
                "forward-band-usdc-007-356cd15f"
            ]
        );
        assert_eq!(
            ids("forward-band-usdt.yml"),
            [
                "forward-band-usdt-000-a8d14bf1",
                "forward-band-usdt-001-c9348c82",
                "forward-band-usdt-002-eb1b64d8",
                "forward-band-usdt-003-ea6df8f2",
                "forward-band-usdt-004-5654aa7d",
                "forward-band-usdt-005-4a1c26d6",
                "forward-band-usdt-006-66a4af06",
                "forward-band-usdt-007-23321724"
            ]
        );
        // The dip buyer's paper runs (R1), from 2 December 2026.
        assert_eq!(
            ids("forward-dip-usdc.yml"),
            [
                "forward-dip-usdc-000-452c8c1e",
                "forward-dip-usdc-001-0d46b28e",
                "forward-dip-usdc-002-c2b6d5aa",
                "forward-dip-usdc-003-4c154b30",
                "forward-dip-usdc-004-53cb068b",
                "forward-dip-usdc-005-f32ba524",
                "forward-dip-usdc-006-a1092af0",
                "forward-dip-usdc-007-afe06f1c"
            ]
        );
        assert_eq!(
            ids("forward-dip-usdt.yml"),
            [
                "forward-dip-usdt-000-7c10dc50",
                "forward-dip-usdt-001-0c8922a3",
                "forward-dip-usdt-002-9a327e5c",
                "forward-dip-usdt-003-acf65527",
                "forward-dip-usdt-004-b842bacd",
                "forward-dip-usdt-005-7d845d64",
                "forward-dip-usdt-006-e547e155",
                "forward-dip-usdt-007-fc039cb4"
            ]
        );
    }

    #[test]
    fn optional_settings_may_be_swept_though_the_base_config_leaves_them_out() {
        // The regime family sweeps whole groups of them.
        let runs = repo_runs("forward-regime-usdc.yml");
        assert_eq!(runs.len(), 14);
        assert!(runs[1].config_yaml.contains("trend_min_pct: 10"));
        // Each key of a group, or the group whole with known keys.
        assert!(check_optional("regime.trend_min_pct", &[]).unwrap().is_ok());
        assert!(check_optional("exit.trend_max_pct", &[]).unwrap().is_ok());
        assert!(check_optional("agent.mandate", &[]).unwrap().is_ok());
        for path in [
            "patience.conditioning",
            "patience.min_samples",
            "patience.score_horizon",
        ] {
            assert!(check_optional(path, &[]).unwrap().is_ok(), "{path}");
        }
        let group: Value = serde_yaml::from_str("{trend_window: 30d, band_min: 0.5}").unwrap();
        assert!(check_optional("regime", &[group, Value::Null])
            .unwrap()
            .is_ok());
        // A misspelt key is refused with what it may have meant.
        let typo: Value = serde_yaml::from_str("{trend_min_pc: 10}").unwrap();
        let refused = check_optional("regime", &[typo])
            .unwrap()
            .unwrap_err()
            .to_string();
        assert!(refused.contains("nearest: trend_min_pct"), "{refused}");
        assert!(check_optional("regime.trend_min_pc", &[]).unwrap().is_err());
        assert!(check_optional("regime", &[Value::from(3)])
            .unwrap()
            .is_err());
        // Anything else is checked against the base config as before.
        assert!(check_optional("entry.width_ticks", &[]).is_none());
    }

    /// `entry.max_gas_gwei` and `sim.fill` were added on 8 December 2026
    /// with frozen forward runs live: the base config documents them as
    /// comments only, and an experiment that wants them sets them.
    #[test]
    fn the_gas_cap_and_the_fill_are_set_by_an_experiment_and_stay_out_of_the_base_config() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let text = std::fs::read_to_string(repo.join("config/mainnet.yml")).unwrap();
        let base: Value = serde_yaml::from_str(&text).unwrap();
        assert!(base["sim"].get("fill").is_none());
        for strategy in base["strategies"].as_sequence().unwrap() {
            assert!(strategy["entry"].get("max_gas_gwei").is_none());
            // The distance of an entry from the price, added the same day.
            assert!(strategy["entry"].get("min_gap_ticks").is_none());
        }
        assert!(check_optional("entry.min_gap_ticks", &[]).unwrap().is_ok());
        // The bound on an exit's gas, added on 9 December 2026.
        for strategy in base["strategies"].as_sequence().unwrap() {
            assert!(strategy
                .get("exit")
                .is_none_or(|exit| exit.get("max_gas_pct").is_none()));
        }
        assert!(check_optional("exit.max_gas_pct", &[]).unwrap().is_ok());
        // The cap on an exit's gas price and the longest an exit waits for
        // gas, added on 11 December 2026.
        for strategy in base["strategies"].as_sequence().unwrap() {
            assert!(strategy.get("exit").is_none_or(|exit| {
                exit.get("max_gas_gwei").is_none() && exit.get("max_gas_wait").is_none()
            }));
        }
        assert!(check_optional("exit.max_gas_gwei", &[]).unwrap().is_ok());
        assert!(check_optional("exit.max_gas_wait", &[]).unwrap().is_ok());

        // The cap is a strategy setting, swept though the base leaves it out.
        assert!(check_optional("entry.max_gas_gwei", &[]).unwrap().is_ok());
        let capped = EXPERIMENT.replace(
            "  patience.mode: [adaptive, wait, flip, close]",
            "  entry.max_gas_gwei: [30]",
        );
        let plain = EXPERIMENT.replace("  patience.mode: [adaptive, wait, flip, close]\n", "");
        let with_cap = runs(&capped, &RunOverrides::default()).unwrap();
        let without = runs(&plain, &RunOverrides::default()).unwrap();
        assert_eq!((with_cap.len(), without.len()), (4, 4));
        for (capped, plain) in with_cap.iter().zip(&without) {
            assert!(capped.config_yaml.contains("max_gas_gwei: 30"));
            assert!(!plain.config_yaml.contains("max_gas_gwei"));
            assert_ne!(capped.config_hash, plain.config_hash);
        }

        // The fill is a setting outside the strategy, set for every run.
        let exp = |text: &str| -> Vec<ResolvedRun> {
            let exp: ExperimentFile = serde_yaml::from_str(text).unwrap();
            let base = format!("{BASE}sim: {{ latency_blocks: 1 }}\n");
            resolve(
                &exp,
                serde_yaml::from_str(&base).unwrap(),
                &RunOverrides::default(),
            )
            .unwrap()
        };
        let filled = exp(&format!("{EXPERIMENT}set:\n  sim.fill: block_end\n"));
        let sim = filled[0].config.extra.get("sim").unwrap();
        assert_eq!(sim.get("fill"), Some(&Value::String("block_end".into())));
        assert_ne!(filled[0].config_hash, exp(EXPERIMENT)[0].config_hash);
    }
    use crate::config::PatienceMode;

    const BASE: &str = r#"
mode: paper
run: { autonomy: approve }
universe: { tokens: [WETH, WBTC, USDC, USDT] }
strategies:
  - id: eth-zone-roundtrip
    kind: zone_round_trip
    value_token: WETH
    entry: { shapes: [one_sided], width_ticks: { min: 10, max: 80 } }
    patience: { mode: adaptive, decide_every: 1h }
  - id: other
    kind: wide_static
    value_token: USDC
"#;

    const EXPERIMENT: &str = r#"
experiment: width-and-patience-eth
base: config/mainnet.yml
mode: backtest
window: { from: 2026-05-01, to: 2026-10-31 }
run: { capital_usd: 10000, loss_limit_pct: 5 }
strategy: eth-zone-roundtrip
sweep:
  entry.width_ticks: [10, 20, 40, 80]
  patience.mode: [adaptive, wait, flip, close]
"#;

    fn runs(experiment: &str, overrides: &RunOverrides) -> Result<Vec<ResolvedRun>> {
        let exp: ExperimentFile = serde_yaml::from_str(experiment)?;
        resolve(&exp, serde_yaml::from_str(BASE)?, overrides)
    }

    #[test]
    fn a_sweep_expands_into_one_run_per_combination() {
        let runs = runs(EXPERIMENT, &RunOverrides::default()).unwrap();
        assert_eq!(runs.len(), 16);

        let first = &runs[0];
        assert_eq!(first.sweep_point["entry.width_ticks"], "10");
        assert_eq!(first.sweep_point["patience.mode"], "adaptive");
        assert_eq!(first.config.strategies.len(), 1);
        assert_eq!(first.config.strategies[0].id, "eth-zone-roundtrip");

        let last = &runs[15];
        assert_eq!(last.sweep_point["entry.width_ticks"], "80");
        assert_eq!(last.config.strategies[0].patience.mode, PatienceMode::Close);
        // Settings that were not swept survive from the base config.
        assert!(last.config.strategies[0]
            .patience
            .extra
            .contains_key("decide_every"));
    }

    #[test]
    fn run_ids_are_unique_and_reproducible() {
        let a = runs(EXPERIMENT, &RunOverrides::default()).unwrap();
        let b = runs(EXPERIMENT, &RunOverrides::default()).unwrap();
        let ids: std::collections::BTreeSet<_> = a.iter().map(|r| r.run_id.clone()).collect();
        assert_eq!(ids.len(), a.len());
        for (x, y) in a.iter().zip(&b) {
            assert_eq!(x.run_id, y.run_id);
            assert_eq!(x.config_hash, y.config_hash);
        }
    }

    #[test]
    fn an_experiment_sets_base_settings_outside_the_strategy() {
        let with_sim = |experiment: &str| -> Result<Vec<ResolvedRun>> {
            let exp: ExperimentFile = serde_yaml::from_str(experiment)?;
            let base = format!("{BASE}sim: {{ series_every: 1h }}\n");
            resolve(&exp, serde_yaml::from_str(&base)?, &RunOverrides::default())
        };
        let with = format!("{EXPERIMENT}set:\n  sim.series_every: 5m\n");
        let set = with_sim(&with).unwrap();
        let sim = set[0].config.extra.get("sim").unwrap();
        assert_eq!(sim.get("series_every"), Some(&Value::String("5m".into())));
        // The setting is part of the config, so of the run id.
        let plain = with_sim(EXPERIMENT).unwrap();
        assert_ne!(set[0].config_hash, plain[0].config_hash);

        for bad in [
            "run.capital_usd: 5",
            "window.from: 2026-01-01",
            "simm.series_every: 5m",
        ] {
            let wrong = format!("{EXPERIMENT}set:\n  {bad}\n");
            assert!(with_sim(&wrong).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_swept_list_reads_as_one_line() {
        let list: Value = serde_yaml::from_str("[1h, [2, 3]]").unwrap();
        assert_eq!(display_value(&list).unwrap(), "[1h, [2, 3]]");
        assert_eq!(display_value(&Value::from(5)).unwrap(), "5");
    }

    #[test]
    fn backtests_always_run_as_auto() {
        let runs = runs(EXPERIMENT, &RunOverrides::default()).unwrap();
        assert!(runs.iter().all(|r| r.config.run.autonomy == Autonomy::Auto));
    }

    #[test]
    fn a_run_without_a_loss_limit_refuses_to_start() {
        let without = EXPERIMENT.replace(
            "run: { capital_usd: 10000, loss_limit_pct: 5 }",
            "run: { capital_usd: 10000 }",
        );
        let err = runs(&without, &RunOverrides::default()).unwrap_err();
        assert!(format!("{err:#}").contains("loss_limit_pct"), "{err:#}");

        // The command line can supply it instead.
        let overrides = RunOverrides {
            loss_limit_pct: Some(3.0),
            ..Default::default()
        };
        let ok = runs(&without, &overrides).unwrap();
        assert_eq!(ok[0].config.run.loss_limit_pct, Some(3.0));
    }

    #[test]
    fn an_experiment_without_a_sweep_is_a_single_run() {
        let single = EXPERIMENT.split("sweep:").next().unwrap();
        let runs = runs(single, &RunOverrides::default()).unwrap();
        assert_eq!(runs.len(), 1);
        assert!(runs[0].sweep_point.is_empty());
    }

    #[test]
    fn an_unknown_strategy_is_an_error_that_names_the_known_ones() {
        let wrong = EXPERIMENT.replace("strategy: eth-zone-roundtrip", "strategy: nope");
        let err = runs(&wrong, &RunOverrides::default()).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("nope") && msg.contains("eth-zone-roundtrip"),
            "{msg}"
        );
    }

    #[test]
    fn a_sweep_over_a_setting_the_strategy_does_not_have_is_refused() {
        let typo = EXPERIMENT.replace("entry.width_ticks:", "entry.width_tick:");
        let msg = format!("{:#}", runs(&typo, &RunOverrides::default()).unwrap_err());
        for wanted in [
            "entry.width_tick",
            "width_ticks",
            "eth-zone-roundtrip",
            "base config",
        ] {
            assert!(msg.contains(wanted), "{wanted}: {msg}");
        }

        // A misspelt first level names what the strategy has.
        let top = EXPERIMENT.replace("patience.mode:", "patiense.mode:");
        let msg = format!("{:#}", runs(&top, &RunOverrides::default()).unwrap_err());
        assert!(
            msg.contains("patiense.mode") && msg.contains("patience"),
            "{msg}"
        );

        // A path through a setting that holds a value, not settings.
        let through = EXPERIMENT.replace("patience.mode:", "patience.mode.fast:");
        let msg = format!(
            "{:#}",
            runs(&through, &RunOverrides::default()).unwrap_err()
        );
        assert!(msg.contains("patience.mode.fast"), "{msg}");

        // A setting that is there may change its shape: a search space
        // swept as single numbers.
        assert_eq!(
            runs(EXPERIMENT, &RunOverrides::default()).unwrap().len(),
            16
        );
    }

    #[test]
    fn a_misspelt_run_input_is_refused() {
        let typo = EXPERIMENT.replace("loss_limit_pct: 5 }", "loss_limit_pct: 5, autonmy: auto }");
        let msg = format!("{:#}", runs(&typo, &RunOverrides::default()).unwrap_err());
        for wanted in ["autonmy", "capital_usd", "loss_limit_pct", "autonomy"] {
            assert!(msg.contains(wanted), "{wanted}: {msg}");
        }
        // In the base config too.
        let exp: ExperimentFile = serde_yaml::from_str(EXPERIMENT).unwrap();
        let base = BASE.replace("run: { autonomy: approve }", "run: { autonomi: approve }");
        let msg = format!(
            "{:#}",
            resolve(
                &exp,
                serde_yaml::from_str(&base).unwrap(),
                &RunOverrides::default()
            )
            .unwrap_err()
        );
        assert!(
            msg.contains("autonomi") && msg.contains("autonomy"),
            "{msg}"
        );
    }

    #[test]
    fn the_shipped_experiments_resolve() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for (file, count) in [
            ("experiments/width-and-patience-eth.yml", 16),
            ("experiments/demo-patience.yml", 12),
            ("experiments/conditioned-odds-eth.yml", 6),
            ("experiments/scored-rules-eth.yml", 6),
        ] {
            let runs = resolve_experiment(&repo.join(file), &RunOverrides::default()).unwrap();
            assert_eq!(runs.len(), count, "{file}");
        }
    }

    #[test]
    fn unknown_experiment_keys_are_rejected() {
        let typo = EXPERIMENT.replace("sweep:", "sweeep:");
        assert!(serde_yaml::from_str::<ExperimentFile>(&typo).is_err());
    }

    #[test]
    fn a_swept_group_of_settings_reads_on_one_line() {
        let v: Value =
            serde_yaml::from_str("{ name: b, peers: [a, c], decisions: data/agent/p/b.jsonl }")
                .unwrap();
        assert_eq!(
            display_value(&v).unwrap(),
            "{name: b, peers: [a, c], decisions: data/agent/p/b.jsonl}"
        );
    }
}
