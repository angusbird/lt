// SPDX-License-Identifier: MIT OR Apache-2.0
//! The timer's configuration: the record's log, the model and its features.

use std::path::{Path, PathBuf};

use regex::Regex;

use super::{Amount, LogT, ModelT, expand_home, parse_bytes, parse_days};
use crate::bail;
use crate::error::{Error, Result};

/// The built-in `[timer] stop_grace`, seconds.
pub const STOP_GRACE: f64 = 5.0;

/// Which method answers an estimate (`[timer.model] use`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// The gate decides for each family of calls, by the `switch_*` keys.
    Auto,
    /// The neighbours wherever they can answer.
    Neighbours,
    /// The prefix tree alone, as before there was a model.
    Tree,
}

impl Use {
    pub fn word(self) -> &'static str {
        match self {
            Use::Auto => "auto",
            Use::Neighbours => "neighbours",
            Use::Tree => "tree",
        }
    }
}

/// The model of estimates (`[timer.model]`).
#[derive(Clone, Debug)]
pub struct ModelConf {
    pub use_: Use,
    pub switch_margin: f64,
    pub switch_min_runs: u32,
    pub switch_back_margin: f64,
    /// The sign test's level: how unlikely the neighbours' wins must be from a predictor no
    /// better than the tree (one-sided; 0.5 asks only for more wins than losses).
    pub switch_confidence: f64,
    pub k: usize,
    /// A number of clusters fixed, or None: found by splitting.
    pub clusters: Option<usize>,
    pub max_clusters: usize,
    pub exemplars: usize,
    pub max_bytes: u64,
    pub half_life_days: f64,
    pub min_runs: usize,
    pub rebuild_after_runs: usize,
    pub rebuild_after_days: f64,
    pub rebuild_budget_ms: u64,
    pub range: [f64; 2],
    /// This level wants a model of its own: a directory's for its subtree, the user's for
    /// every project shared with them. (A project always has one.)
    pub scope: bool,
    /// The project's runs are read by the user's model (once allowed).
    pub share_user: bool,
}

impl Default for ModelConf {
    fn default() -> Self {
        ModelConf {
            use_: Use::Auto,
            switch_margin: 0.20,
            switch_min_runs: 40,
            switch_back_margin: 0.0,
            switch_confidence: 0.01,
            k: 9,
            clusters: None,
            max_clusters: 256,
            exemplars: 32,
            max_bytes: 8 << 20,
            half_life_days: 90.0,
            min_runs: 40,
            rebuild_after_runs: 200,
            rebuild_after_days: 7.0,
            rebuild_budget_ms: 1500,
            range: [0.1, 0.9],
            scope: false,
            share_user: false,
        }
    }
}

/// What is known before a run starts, by the provider that reads it (`[timer.log] features`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Feature {
    /// The numbers in the command, and its words kept (`argv`).
    Call,
    /// The machine's cores and memory.
    Machine,
    /// The load at the start, and the hour.
    Load,
    /// How many timed runs are in flight.
    InFlight,
    /// Minutes since the last run of this call here, and whether it failed.
    SinceLast,
    /// The working tree: files and lines changed since the last run of this call, files not
    /// committed, and the build directories' age.
    Tree,
}

impl Feature {
    pub const ALL: [Feature; 6] = [
        Feature::Call,
        Feature::Machine,
        Feature::Load,
        Feature::InFlight,
        Feature::SinceLast,
        Feature::Tree,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Feature::Call => "call",
            Feature::Machine => "machine",
            Feature::Load => "load",
            Feature::InFlight => "in_flight",
            Feature::SinceLast => "since_last",
            Feature::Tree => "tree",
        }
    }
}

/// What becomes of the oldest runs when the log is over a cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    /// A month's runs become one line per call, with the newest few kept whole.
    Summarise,
    /// A month's runs are dropped.
    Drop,
    /// A month's runs are summarised, and kept whole beside, compressed
    /// (`runs/archive/<machine>-<month>.jsonl.gz`), read only by `--archived`.
    Archive,
}

impl Over {
    pub fn word(self) -> &'static str {
        match self {
            Over::Summarise => "summarise",
            Over::Drop => "drop",
            Over::Archive => "archive",
        }
    }
}

/// The record of runs: what is kept of each, and how large it may grow (`[timer.log]`).
#[derive(Clone, Debug)]
pub struct Log {
    pub features: Vec<Feature>,
    /// A provider slower than this, in milliseconds, is cut short and its values left absent.
    pub tree_budget_ms: u64,
    /// Words of the command kept.
    pub argv: usize,
    /// Patterns whose matching words are kept as `<NAME>`, by name (sorted by it).
    pub redact: Vec<(String, Regex)>,
    /// Build directories, whose presence and age are a feature (none by default).
    pub build_dirs: Vec<PathBuf>,
    pub keep_runs: u64,
    pub keep_bytes: u64,
    /// In days.
    pub keep_for_days: f64,
    pub over: Over,
}

impl Default for Log {
    fn default() -> Self {
        Log {
            features: Feature::ALL.to_vec(),
            tree_budget_ms: 50,
            argv: 40,
            redact: vec![],
            build_dirs: vec![],
            keep_runs: 200_000,
            keep_bytes: 256 << 20,
            keep_for_days: 36.0 * 30.44,
            over: Over::Summarise,
        }
    }
}

impl Log {
    pub fn has(&self, f: Feature) -> bool {
        self.features.contains(&f)
    }
}

pub(super) fn log_of(t: &LogT, at: &str, root: &Path) -> Result<Log> {
    let mut features = vec![];
    for w in &t.features {
        let Some(f) = Feature::ALL.iter().find(|f| f.word() == w) else {
            let words: Vec<&str> = Feature::ALL.iter().map(|f| f.word()).collect();
            bail!(
                "{at}: [timer.log] features: no feature {w:?} (there are {})",
                words.join(", ")
            );
        };
        if !features.contains(f) {
            features.push(*f);
        }
    }
    features.sort();
    let redact = t
        .redact
        .iter()
        .map(|(name, rx)| {
            let ok = !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if !ok {
                bail!("{at}: [timer.log.redact] {name:?}: a name is letters, digits, _ and -");
            }
            let rx = Regex::new(rx).map_err(|e| {
                Error(format!(
                    "{at}: [timer.log.redact] {name}: {rx:?} is not a regular expression ({e})"
                ))
            })?;
            Ok((name.clone(), rx))
        })
        .collect::<Result<Vec<_>>>()?;
    let keep_bytes = match &t.keep_bytes {
        Amount::Number(n) => Some(*n),
        Amount::Text(s) => parse_bytes(s),
    }
    .ok_or_else(|| {
        Error(format!(
            "{at}: [timer.log] keep_bytes is a size, as \"256 MB\" (B, KB, MB, GB)"
        ))
    })?;
    let keep_for_days = match &t.keep_for {
        Amount::Number(n) => Some(*n as f64),
        Amount::Text(s) => parse_days(s),
    }
    .ok_or_else(|| {
        Error(format!(
            "{at}: [timer.log] keep_for is a span, as \"36 months\" (days, weeks, months, years)"
        ))
    })?;
    let over = match t.over.as_str() {
        "summarise" | "summarize" => Over::Summarise,
        "drop" => Over::Drop,
        "archive" => Over::Archive,
        other => {
            bail!("{at}: [timer.log] over is \"summarise\", \"drop\" or \"archive\", not {other:?}")
        }
    };
    let build_dirs = t
        .build_dirs
        .iter()
        .map(|d| {
            let p = expand_home(d);
            if p.is_absolute() { p } else { root.join(p) }
        })
        .collect();
    Ok(Log {
        features,
        tree_budget_ms: t.tree_budget_ms,
        argv: t.argv,
        redact,
        build_dirs,
        keep_runs: t.keep_runs,
        keep_bytes,
        keep_for_days,
        over,
    })
}

pub(super) fn model_of(t: &ModelT, at: &str) -> Result<ModelConf> {
    let use_ = match t.use_.as_str() {
        "auto" => Use::Auto,
        "neighbours" | "neighbors" => Use::Neighbours,
        "tree" => Use::Tree,
        other => {
            bail!("{at}: [timer.model] use is \"auto\", \"neighbours\" or \"tree\", not {other:?}")
        }
    };
    let clusters = match &t.clusters {
        Amount::Text(s) if s == "auto" => None,
        Amount::Number(n) if *n >= 1 => Some(*n as usize),
        _ => bail!("{at}: [timer.model] clusters is \"auto\" or a number of 1 or more"),
    };
    let max_bytes = match &t.max_bytes {
        Amount::Number(n) => Some(*n),
        Amount::Text(s) => parse_bytes(s),
    }
    .ok_or_else(|| {
        Error(format!(
            "{at}: [timer.model] max_bytes is a size, as \"8 MB\""
        ))
    })?;
    let days = |a: &Amount, key: &str| {
        match a {
            Amount::Number(n) => Some(*n as f64),
            Amount::Text(s) => parse_days(s),
        }
        .ok_or_else(|| {
            Error(format!(
                "{at}: [timer.model] {key} is a span, as \"7 days\""
            ))
        })
    };
    let half_life_days = days(&t.half_life, "half_life")?;
    let rebuild_after_days = days(&t.rebuild_after, "rebuild_after")?;
    let [lo, hi] = t.range;
    if !(0.0..hi).contains(&lo) || hi > 1.0 {
        bail!("{at}: [timer.model] range is two shares, the lower first, as [0.1, 0.9]");
    }
    for (key, v) in [
        ("switch_margin", t.switch_margin),
        ("switch_back_margin", t.switch_back_margin),
    ] {
        if !(0.0..1.0).contains(&v) {
            bail!("{at}: [timer.model] {key} is a share from 0 up to 1, not {v}");
        }
    }
    if !(t.switch_confidence > 0.0 && t.switch_confidence <= 0.5) {
        bail!(
            "{at}: [timer.model] switch_confidence is a chance above 0 and up to 0.5 (0.01 by default), not {}",
            t.switch_confidence
        );
    }
    if t.k == 0 || t.exemplars == 0 || t.max_clusters == 0 {
        bail!("{at}: [timer.model] k, exemplars and max_clusters are 1 or more");
    }
    if half_life_days <= 0.0 {
        bail!("{at}: [timer.model] half_life is longer than nothing");
    }
    let share_user = match t.share.as_str() {
        "none" => false,
        "user" => true,
        other => bail!("{at}: [timer.model] share is \"none\" or \"user\", not {other:?}"),
    };
    Ok(ModelConf {
        scope: t.scope,
        share_user,
        use_,
        switch_margin: t.switch_margin,
        switch_min_runs: t.switch_min_runs,
        switch_back_margin: t.switch_back_margin,
        switch_confidence: t.switch_confidence,
        k: t.k,
        clusters,
        max_clusters: t.max_clusters,
        exemplars: t.exemplars,
        max_bytes,
        half_life_days,
        min_runs: t.min_runs,
        rebuild_after_runs: t.rebuild_after_runs,
        rebuild_after_days,
        rebuild_budget_ms: t.rebuild_budget_ms,
        range: t.range,
    })
}
