// SPDX-License-Identifier: MIT OR Apache-2.0
//! The configuration file's shapes as TOML reads them (each `*T`), their defaults, and the parsers of a size and a duration.

use serde::Deserialize;

use super::{Index, Log, ModelConf, STALE_MINUTES, STOP_GRACE};

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct FileT {
    /// This file is the project's: the walk up stops here.
    #[allow(dead_code)] // read by the walk, from the raw table
    pub(super) root: bool,
    pub(super) time: TimeT,
    pub(super) data: DataT,
    pub(super) timer: TimerT,
    pub(super) issues: IssuesT,
    pub(super) trackers: std::collections::BTreeMap<String, TrackerT>,
    pub(super) queue: QueueT,
    pub(super) queues: std::collections::BTreeMap<String, QueueT>,
    #[serde(rename = "await")]
    pub(super) await_: AwaitT,
}

/// `[await]`: how long `lt await` sleeps at most, and how far past a run's estimate.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct AwaitT {
    pub(super) max: Option<String>,
    pub(super) past: Option<String>,
}

/// `[queue]`: runs that wait their turn (`crate::queue`).
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct QueueT {
    pub(super) enabled: bool,
    pub(super) poll: Option<String>,
    pub(super) max_wait: Option<String>,
    pub(super) then: Option<crate::queue::Then>,
    pub(super) say: Option<String>,
    pub(super) dir: Option<String>,
    pub(super) age_step: Option<String>,
    pub(super) group: Option<String>,
    pub(super) classes: std::collections::BTreeMap<String, ClassT>,
    pub(super) groups: std::collections::BTreeMap<String, GroupT>,
    pub(super) windows: std::collections::BTreeMap<String, WindowT>,
    pub(super) held: HeldT,
}

/// `[queue.windows.NAME]`: the hours runs held for later are started in (`queue::window`).
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct WindowT {
    pub(super) from: Option<String>,
    pub(super) until: Option<String>,
    pub(super) end_by: Option<String>,
    pub(super) days: Option<Vec<String>>,
    pub(super) at_once: Option<u32>,
    pub(super) keep_awake: Option<bool>,
}

/// `[queue.held]`: runs held for later, as a whole.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct HeldT {
    pub(super) enabled: Option<bool>,
    pub(super) env: Option<Vec<String>>,
    pub(super) max_retries: Option<i64>,
    pub(super) notes: Option<String>,
    pub(super) notes_headings: Option<Vec<String>>,
    pub(super) notes_template: Option<String>,
    pub(super) on_end: Option<Vec<String>>,
}

impl HeldT {
    /// Whether any key of it is set (a named queue sets none).
    pub(super) fn is_set(&self) -> bool {
        self.enabled.is_some()
            || self.env.is_some()
            || self.max_retries.is_some()
            || self.notes.is_some()
            || self.notes_headings.is_some()
            || self.notes_template.is_some()
            || self.on_end.is_some()
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct GroupT {
    pub(super) exempt: bool,
    pub(super) tiers: Vec<TierT>,
    pub(super) class: Option<String>,
    pub(super) exclusive: Option<bool>,
    pub(super) max_wait: Option<String>,
    pub(super) then: Option<crate::queue::Then>,
    pub(super) uses_queue: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct TierT {
    pub(super) priority: i32,
    pub(super) when: TierWhenT,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct TierWhenT {
    pub(super) expected_under: Option<String>,
    pub(super) expected_over: Option<String>,
    pub(super) load_under: Option<f64>,
    pub(super) load_over: Option<f64>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct ClassT {
    pub(super) when: WhenT,
    pub(super) kinds: Vec<String>,
    pub(super) calls: Vec<String>,
    pub(super) at_once: Option<u32>,
    pub(super) load_under: Option<f64>,
    pub(super) free_disk: Option<DiskT>,
    pub(super) beside: Option<std::collections::BTreeMap<String, BesideT>>,
    pub(super) max_wait: Option<String>,
    pub(super) then: Option<crate::queue::Then>,
    pub(super) policy: Option<String>,
    pub(super) max_slowdown: Option<f64>,
    pub(super) background: Option<bool>,
    pub(super) defer: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct WhenT {
    pub(super) expected_over: Option<String>,
    pub(super) expected_under: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DiskT {
    pub(super) path: String,
    pub(super) at_least: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct BesideT {
    pub(super) env: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct IssuesT {
    pub(super) default: Option<String>,
    pub(super) requests: RequestsT,
    pub(super) archive: ArchiveT,
}

/// `[issues.archive]` and `[trackers.NAME.archive]`: every key optional, the tracker's laid
/// over the baseline key by key, the baseline over what is built in.
#[derive(Deserialize, Default, Clone)]
#[serde(deny_unknown_fields, default)]
pub(super) struct ArchiveT {
    pub(super) enabled: Option<bool>,
    pub(super) min_items: Option<usize>,
    pub(super) closed_after: Option<String>,
    pub(super) open_after: Option<String>,
    pub(super) keep_labels: Option<Vec<String>>,
    pub(super) keep_milestones: Option<Vec<String>>,
    pub(super) keep_items: Option<Vec<String>>,
    pub(super) every: Option<String>,
    pub(super) group: Option<String>,
    pub(super) level: Option<u32>,
    pub(super) search: Option<bool>,
}

/// `[issues.requests]` and `[trackers.NAME.requests]`: every key optional, the tracker's laid
/// over the baseline, the baseline over what is built in.
#[derive(Deserialize, Default, Clone)]
#[serde(deny_unknown_fields, default)]
pub(super) struct RequestsT {
    pub(super) batch: Option<u32>,
    pub(super) at_once: Option<u32>,
    pub(super) min_interval: Option<String>,
    pub(super) retry: RetryT,
    pub(super) on_limit: Option<String>,
    pub(super) max_wait: Option<String>,
    pub(super) writes: Option<String>,
    pub(super) stamp_at: Option<String>,
    pub(super) flush: Option<String>,
    pub(super) pending: Option<String>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(deny_unknown_fields, default)]
pub(super) struct RetryT {
    pub(super) times: Option<u32>,
    pub(super) first: Option<String>,
    pub(super) factor: Option<f64>,
    pub(super) at_most: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct TimeT {
    pub(super) zone: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(super) struct DataT {
    pub(super) dir: String,
}

impl Default for DataT {
    fn default() -> Self {
        DataT {
            dir: ".linear-time".into(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(super) struct TimerT {
    pub(super) min_seconds: f64,
    pub(super) stop_grace: f64,
    pub(super) history: usize,
    pub(super) log: LogT,
    pub(super) model: ModelT,
}

impl Default for TimerT {
    fn default() -> Self {
        TimerT {
            min_seconds: 12.0,
            stop_grace: STOP_GRACE,
            history: 5000,
            log: LogT::default(),
            model: ModelT::default(),
        }
    }
}

/// A size (`"256 MB"`) or a span (`"36 months"`) as written, or a bare number.
#[derive(Deserialize, Clone)]
#[serde(untagged)]
pub(super) enum Amount {
    Number(u64),
    Text(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(super) struct LogT {
    pub(super) features: Vec<String>,
    pub(super) tree_budget_ms: u64,
    pub(super) argv: usize,
    pub(super) redact: std::collections::BTreeMap<String, String>,
    pub(super) build_dirs: Vec<String>,
    pub(super) keep_runs: u64,
    pub(super) keep_bytes: Amount,
    pub(super) keep_for: Amount,
    pub(super) over: String,
}

impl Default for LogT {
    fn default() -> Self {
        let d = Log::default();
        LogT {
            features: d.features.iter().map(|f| f.word().to_string()).collect(),
            tree_budget_ms: d.tree_budget_ms,
            argv: d.argv,
            redact: std::collections::BTreeMap::new(),
            build_dirs: vec![],
            keep_runs: d.keep_runs,
            keep_bytes: Amount::Text("256 MB".into()),
            keep_for: Amount::Text("36 months".into()),
            over: d.over.word().into(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(super) struct ModelT {
    #[serde(rename = "use")]
    pub(super) use_: String,
    pub(super) switch_margin: f64,
    pub(super) switch_min_runs: u32,
    pub(super) switch_back_margin: f64,
    pub(super) switch_confidence: f64,
    pub(super) k: usize,
    pub(super) clusters: Amount,
    pub(super) max_clusters: usize,
    pub(super) exemplars: usize,
    pub(super) max_bytes: Amount,
    pub(super) half_life: Amount,
    pub(super) min_runs: usize,
    pub(super) rebuild_after_runs: usize,
    pub(super) rebuild_after: Amount,
    pub(super) rebuild_budget_ms: u64,
    pub(super) range: [f64; 2],
    pub(super) scope: bool,
    pub(super) share: String,
}

impl Default for ModelT {
    fn default() -> Self {
        let d = ModelConf::default();
        ModelT {
            use_: d.use_.word().into(),
            switch_margin: d.switch_margin,
            switch_min_runs: d.switch_min_runs,
            switch_back_margin: d.switch_back_margin,
            switch_confidence: d.switch_confidence,
            k: d.k,
            clusters: Amount::Text("auto".into()),
            max_clusters: d.max_clusters,
            exemplars: d.exemplars,
            max_bytes: Amount::Text("8 MB".into()),
            half_life: Amount::Text("90 days".into()),
            min_runs: d.min_runs,
            rebuild_after_runs: d.rebuild_after_runs,
            rebuild_after: Amount::Text("7 days".into()),
            rebuild_budget_ms: d.rebuild_budget_ms,
            range: d.range,
            scope: false,
            share: "none".into(),
        }
    }
}

/// A size: a number of bytes, or a number and a unit (B, KB, MB, GB; powers of 1024).
pub fn parse_bytes(text: &str) -> Option<u64> {
    let t = text.trim();
    let split = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(t.len());
    let n: f64 = t[..split].parse().ok()?;
    let unit = t[split..].trim().to_ascii_uppercase();
    let k = match unit.as_str() {
        "" | "B" => 1u64,
        "KB" | "K" | "KIB" => 1 << 10,
        "MB" | "M" | "MIB" => 1 << 20,
        "GB" | "G" | "GIB" => 1 << 30,
        _ => return None,
    };
    (n >= 0.0).then_some((n * k as f64) as u64)
}

/// A span in days: a number and a unit (seconds, minutes, hours, days, weeks, months, years).
pub fn parse_days(text: &str) -> Option<f64> {
    let mut words = text.split_whitespace();
    let n: f64 = words.next()?.parse().ok()?;
    let unit = words.next()?;
    if words.next().is_some() || n < 0.0 {
        return None;
    }
    if matches!(unit, "ms" | "millisecond" | "milliseconds") {
        return Some(n / 86_400_000.0);
    }
    let days = match unit.trim_end_matches('s') {
        "" | "sec" | "second" => 1.0 / 86_400.0,
        "minute" | "min" => 1.0 / 1440.0,
        "hour" | "h" => 1.0 / 24.0,
        "day" | "d" => 1.0,
        "week" => 7.0,
        "month" => 30.44,
        "year" => 365.25,
        _ => return None,
    };
    Some(n * days)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(super) struct TrackerT {
    pub(super) kind: Option<String>,
    pub(super) repo: Option<String>,
    pub(super) dir: Option<String>,
    pub(super) author: Option<String>,
    pub(super) read_only: bool,
    pub(super) pages: Option<String>,
    pub(super) stale_minutes: f64,
    pub(super) mark: Option<String>,
    pub(super) refuse: std::collections::BTreeMap<String, String>,
    pub(super) views: std::collections::BTreeMap<String, String>,
    pub(super) index: IndexT,
    pub(super) requests: RequestsT,
    pub(super) archive: ArchiveT,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(super) struct IndexT {
    pub(super) level: String,
    pub(super) bodies: String,
    pub(super) chunk: u64,
    pub(super) text: Vec<String>,
    pub(super) query_timeout: String,
    pub(super) query_memory: String,
}

impl Default for IndexT {
    fn default() -> Self {
        let d = Index::default();
        IndexT {
            level: d.level.word().into(),
            bodies: d.bodies.word().into(),
            chunk: d.chunk,
            text: d.text,
            query_timeout: format!("{} s", d.query_timeout_ms / 1000),
            query_memory: format!("{} MB", d.query_memory >> 20),
        }
    }
}

impl Default for TrackerT {
    fn default() -> Self {
        TrackerT {
            kind: None,
            repo: None,
            dir: None,
            author: None,
            read_only: false,
            pages: None,
            stale_minutes: STALE_MINUTES,
            mark: None,
            refuse: std::collections::BTreeMap::new(),
            views: std::collections::BTreeMap::new(),
            index: IndexT::default(),
            requests: RequestsT::default(),
            archive: ArchiveT::default(),
        }
    }
}
