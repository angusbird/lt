// SPDX-License-Identifier: MIT OR Apache-2.0
//! Times a run, keeps the time, and says from the runs before how long the next will take.
//!
//! The estimate. A run is filed under its kind, where one is named (`ci`, `test`, `deploy`),
//! and under its call, word by word: the command as typed, with numbers, hashes and paths
//! made alike, so the same command on another input or commit is one call, and `make
//! test-unit` and `make test-e2e` hang from one `make` branch. Each node of that tree keeps its
//! newest 20 runs' minutes (and minutes per unit) and answers their weighted median, the newest
//! counting most, its range their 10th and 90th percentiles (a median holds where an
//! average follows a two-humped history from hump to hump); with fewer than three runs, its
//! exponential moving average (the newest run a quarter of it) and how far runs fall from it.
//! An estimate is read from the deepest node the call reaches, drawn toward the nodes above it
//! the fewer runs it holds: a call seen once leans on its family, one seen often stands on
//! itself, and a call never run is its family's median with its family's spread. Estimates are
//! not corrected for how the ones before fell (it made every made-up record worse). `--units`
//! is how many of its unit a run holds (files, seeds, days), so runs of different sizes inform
//! one another. Failed runs teach it nothing.
//!
//! Machines. Each run is kept with the machine it ran on, named by what the machine is (its
//! model, cores and memory) or by `LINEAR_TIME_MACHINE`. Every machine has a tree of its own;
//! where this one has never run a call, another machine's estimate is used, scaled by how the
//! two stand on the calls both have run (a family's own ratio where both have run its calls,
//! drawn toward the general one the fewer runs it rests on), and the estimate says so.
//!
//! Kept. A run is one JSON line appended in one write to `runs-<machine>-<year>-<month>.jsonl`
//! in the data directory's `runs/`: any number of runs, sessions and agents write at once
//! without a lock, none waits, and a killed process holds nothing up. A file a machine, so
//! copies of the record merged from several machines never meet in one file. A file of runs
//! is rewritten in one case only: when the log is over its caps and its oldest months are
//! summarised (`log`). What is kept of a command is redacted first (`log::redact`). A run's start goes to `starts-<machine>-<month>.jsonl` as it begins, so a
//! run in progress can be seen. The tree is kept in `model.json` only to save making it again:
//! it is used while the runs' files have the sizes and modification times it was made from, and
//! otherwise made anew and put in place by a rename.
//!
//! Timing never stands in a command's way: whatever fails here, the command runs and exits as
//! it would alone, and the signals that stop `lt run` (a timeout's, a session's kill) are
//! passed to the command: away from a terminal's foreground, to its own process group whole,
//! which is swept once it has ended.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::clock::Clock;
use crate::config::Config;
use crate::error::Result;
use crate::fsutil::append_line;
use crate::name::{Name, of};

pub mod background;
pub mod doctor;
pub mod gone;
pub mod log;
pub mod model;
mod scope;
pub use scope::{Pick, Scope, cmd_model_build, cmd_model_drop, cmd_model_status};
mod call;
mod commands;
mod estimate;
mod run;
#[cfg(test)]
mod tests;
mod tree;
use call::{NUMBER, SHORTSTAT};
pub use call::{background_history, path_marks, signature, tidy_paths};
pub use commands::{
    cmd_add, cmd_backtest, cmd_estimate, cmd_log_compact, cmd_log_status, cmd_rebuild, cmd_run,
    cmd_stats, kind_ok,
};
pub use estimate::{Plan, Speech, basis_words};
pub(crate) use run::loadavg;
use run::machine_spec;
#[cfg(feature = "held")]
pub(crate) use run::sweep;
pub use run::{run_bare, run_bare_with};
pub use tree::Node;
use tree::{expect, median, paths_of, round1, round2, speed};
pub(crate) use tree::{machine_ratio, round3, taken, tree_estimate};

const ALPHA: f64 = 0.25; // a moving average's newest share
const SHRINK: f64 = 2.0; // the runs a node needs to count half against what is above it
const LINE_CAP: usize = 1000; // bytes: a kept line stays well under what any system writes whole
const MODEL_FORMAT: u32 = 2;

#[derive(Serialize, Deserialize, Default, Debug)]
pub struct Model {
    #[serde(default)]
    pub(crate) format: u32,
    /// Each of the record's files the model was made from, with its size and modification time
    /// (`<bytes>:<nanoseconds>`): a file changed in any way the system sees makes it again.
    #[serde(default)]
    sizes: BTreeMap<String, String>,
    #[serde(default)]
    m: BTreeMap<String, Node>,
}

impl Model {
    fn tree(&mut self, machine: &str) -> &mut Node {
        self.m.entry(machine.to_string()).or_default()
    }
}

/// A kept line: a finished run, or (with `event` "start") one begun.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Run {
    pub id: Option<String>,
    pub event: Option<String>,
    pub kind: Option<String>,
    pub sig: Option<String>,
    pub minutes: Option<f64>,
    pub exit: Option<i32>,
    pub estimated: Option<f64>,
    pub units: Option<f64>,
    pub t0: Option<f64>,
    pub t1: Option<f64>,
    pub machine: Option<String>,
    pub pid: Option<i64>,
    /// A group line's: the process group lt gave the run's command.
    #[serde(default)]
    pub pgid: Option<i64>,
    /// A start's: when lt's process started (`fsutil::process_started`), so a pid taken again
    /// by another process is not read as the run still going. A group line's: when the
    /// command, the group's leader, started. Absent on an older lt's lines.
    #[serde(default)]
    pub pid_start: Option<u64>,
    #[serde(default)]
    pub pgid_start: Option<u64>,
    pub host: Option<String>,
    pub cwd: Option<String>,
    pub commit: Option<String>,
    /// A summary's: the successful runs it stands for, the failed, their spread, minutes per unit
    /// and over how many runs that was read.
    pub count: Option<u32>,
    pub failed: Option<u32>,
    pub spread: Option<f64>,
    pub per: Option<f64>,
    pub per_n: Option<u32>,
    /// What was known before it started (`[timer.log] features`), for the model.
    pub family: Option<String>,
    pub numbers: Option<Vec<f64>>,
    pub cores: Option<f64>,
    pub memory_gb: Option<f64>,
    pub load1: Option<f64>,
    pub in_flight: Option<f64>,
    pub since_last_min: Option<f64>,
    pub last_failed: Option<bool>,
    pub changed_lines: Option<f64>,
    pub changed_files: Option<f64>,
    pub dirty: Option<f64>,
    pub build_age_min: Option<f64>,
    pub build_dir: Option<bool>,
    /// The processor's minutes it used, its children's together.
    pub cpu_minutes: Option<f64>,
    /// Where it waited its turn (a start's and a run's): its queue's class, its
    /// group and tier, and the minutes it waited. Absent where it never queued.
    #[serde(default)]
    pub class: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub wait_minutes: Option<f64>,
    /// Run at the background's priority (absent: not; never written false).
    #[serde(default)]
    pub background: Option<bool>,
    #[serde(skip)]
    pub dead: bool,
}

impl Run {
    /// The history it belongs to: its machine's, or where it ran at the background's priority,
    /// that machine's background runs' (`MACHINE (background)`), which the tree keeps apart and
    /// relates to the usual runs as it relates two machines (by the calls both have run).
    pub fn history(&self) -> String {
        let m = self.machine.clone().unwrap_or_else(|| "unknown".into());
        if self.background == Some(true) {
            background_history(&m)
        } else {
            m
        }
    }

    /// A summary of many runs, not a run.
    pub fn is_summary(&self) -> bool {
        self.event.as_deref() == Some("summary")
    }

    /// Its family: the kind it was named, else its call's first words.
    pub fn family_key(&self) -> String {
        if let Some(k) = self.named_kind() {
            return format!("kind {k}");
        }
        if let Some(f) = &self.family {
            return f.clone();
        }
        self.sig
            .as_deref()
            .unwrap_or_default()
            .split(' ')
            .filter(|w| !w.starts_with('-'))
            .take(3)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The kind it was given by name, not the call standing in for one.
    pub fn named_kind(&self) -> Option<&str> {
        match (&self.kind, &self.sig) {
            (Some(k), Some(s)) if k == s => None,
            (Some(k), _) => Some(k),
            _ => None,
        }
    }
}

/// An estimate: minutes, a span, how many runs it rests on and how it was read.
#[derive(Clone, Debug, Serialize)]
pub struct Estimate {
    pub minutes: f64,
    pub low: f64,
    pub high: f64,
    pub runs: u32,
    pub basis: String,
    /// Which rung of the ladder answered: neighbours, cluster or tree.
    pub rung: &'static str,
    /// What `--explain` prints: the cluster, the neighbours and why each is near.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explain: Option<Value>,
    #[serde(skip)]
    pub now: f64,
    #[serde(skip)]
    pub ends: f64,
    /// Where the answer is not from runs of what was asked (a kind's own runs, or a call's
    /// alone), what it is from, so it is never shown as its own. Null where it is its own.
    /// `borrowing` in `--json`, the one key it has there, on a ticket and in a window's plan.
    #[serde(rename = "borrowing")]
    pub borrowed: Option<Borrowed>,
}

/// What a borrowed estimate rests on. A kind asked about with no runs of its own is answered by
/// its call: by the call's own runs under other kinds (`call`), or by a family the call is in,
/// its first words (`family`); a call asked about alone is borrowed where a family answers it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Borrowed {
    /// `call` or `family`.
    pub from: String,
    /// The call's words, or the family's.
    pub words: String,
    /// How many runs it rests on.
    pub runs: u32,
    /// How many calls those runs are of (1 for `call`).
    pub calls: u32,
    /// The one call, where they are all of one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    /// The kind asked about, where one was: whose own runs it is not.
    #[serde(skip)]
    pub asked: Option<String>,
    /// The history (a machine's usual or background runs) whose tree answered: the runs it
    /// rests on are that history's alone.
    #[serde(skip)]
    pub history: String,
    /// Another history that holds runs of the kind asked about, where one does: its own are
    /// there, not here.
    #[serde(skip)]
    pub own_on: Option<String>,
}

/// One run a borrowed estimate rests on, as `--explain` names it.
#[derive(Clone, Debug, Serialize)]
pub struct RestsOn {
    pub call: String,
    pub kind: Option<String>,
    pub t1: f64,
    pub minutes: f64,
}

impl Borrowed {
    /// Whose own runs it is not, as a line says it: `none of `K`'s own` or `none of this
    /// call's own`.
    pub fn not_whose(&self) -> String {
        match (&self.asked, &self.own_on) {
            (Some(k), Some(on)) => format!("none of `{k}`'s own here: its own are on {on}"),
            (Some(k), None) => format!("none of `{k}`'s own"),
            (None, _) => "none of this call's own".to_string(),
        }
    }

    /// Too little to plan by: a family whose runs are all of one call, which is not this run's.
    /// The very call under other kinds is the best there is short of the kind's own, and is
    /// taken; a family of one call is another command that shares a first word.
    pub fn too_thin_to_plan_by(&self) -> bool {
        self.from == "family" && self.calls == 1
    }

    /// What `lt queue` and the stamps say it is borrowed from.
    pub fn from_words(&self) -> String {
        match self.from.as_str() {
            "call" => format!("the call `{}` under other kinds", self.words),
            _ => format!("the family `{}`", self.words),
        }
    }
}

/// Why a run left without its command running (a `left` line's `why`), and its exit.
pub struct Leave {
    pub why: &'static str,
    pub code: i32,
    /// What failed, where something did.
    pub error: Option<String>,
}

impl Leave {
    /// Left unrun to be started again (`until`, say): exit 75, try again later.
    pub fn again(why: &'static str) -> Leave {
        Leave {
            why,
            code: crate::queue::GAVE_UP,
            error: None,
        }
    }
}

/// A held run's starter's last word before its command starts, given the estimate it starts
/// with (minutes; None where there is none): why it must not, or nothing.
pub type LastWord = Box<dyn FnMut(Option<&Estimate>) -> Option<Leave>>;

/// A held run's starter's word on why its ticket was taken out of the queue, where its run says.
pub type TakenOut = Box<dyn FnMut() -> Option<&'static str>>;

/// What a held run's starter is told of its command's process group: its number, and when its
/// leader started.
pub type Told = Box<dyn FnMut(i32, Option<u64>)>;

/// What a held run's starter asks of its run (`lt run --held-run N`), beside its lines' fields.
#[derive(Default)]
pub struct Starter {
    /// The environment its command runs with, over lt's own: each name with its value, or None
    /// to unset it.
    pub env: Vec<(String, Option<String>)>,
    /// Asked once its turn has come, just before the command starts: why it must not (it leaves
    /// unrun, with a `left` line), or nothing.
    pub before: Option<LastWord>,
    /// Told the command's process group (and when its leader started) once it has one.
    pub group: Option<Told>,
    /// Why the run left without its command running, once it has.
    pub left: Option<Leave>,
    /// Asked where its waiting ticket was taken out of the queue: why, where the held run says
    /// (`cancelled`, `stopped`); else it is a `leave`.
    pub taken_out: Option<TakenOut>,
}

pub struct Timer {
    pub config: Config,
    pub clock: Clock,
    pub dir: PathBuf,
    /// Where the start lines of runs in flight are kept (`Config::starts_dir`).
    pub starts_dir: PathBuf,
    machine: Option<String>,
    spec: Option<Value>,
    model: Option<Model>,
    /// The models read, by scope (None: that scope has none).
    knns: BTreeMap<String, Option<crate::timer::model::Knn>>,
    records: Option<Vec<Run>>,
    /// What the next run asks of the queue (`lt run`'s flags over a shim's keys).
    pub queue_ask: crate::queue::Ask,
    /// Whether the next run asks for the background's priority (`lt run --background` over a
    /// shim's `background`); None leaves it to its queue's class.
    pub background_ask: Option<bool>,
    /// Whether what is estimated now is a background run: its history is its own.
    pub background: bool,
    /// Read a summarised month's runs from its archive, where one is kept (`--archived`).
    pub archived: bool,
    /// Whether an estimate made here may keep the model it made in the cache (`lt await`, which
    /// writes nothing, says no).
    pub keep_model: bool,
    /// What the next run's start and run lines keep of the held run it is (`held`, `window`,
    /// `held_minutes`, `for`), where it is one (`lt run --held-run N`).
    pub held: serde_json::Map<String, serde_json::Value>,
    /// What a held run's starter asks of the next run, and what came of it.
    pub starter: Starter,
    /// What the next run asks of its class's `defer`.
    pub defer: crate::queue::DeferAsk,
}

/// What a reference in a placeholder names.
#[derive(Clone, Debug, PartialEq)]
pub enum Ref {
    Kind(String),
    Call(String),
}

impl Timer {
    pub fn new(config: Config) -> Result<Timer> {
        let clock = config.clock()?;
        Ok(Timer {
            dir: config.runs_dir(),
            starts_dir: config.starts_dir(),
            config,
            clock,
            machine: None,
            spec: None,
            model: None,
            knns: BTreeMap::new(),
            records: None,
            queue_ask: crate::queue::Ask::default(),
            background_ask: None,
            held: serde_json::Map::new(),
            starter: Starter::default(),
            defer: crate::queue::DeferAsk::default(),
            background: false,
            archived: false,
            keep_model: true,
        })
    }

    // ------------------------------------------------------------------ the record

    /// The record's files (`runs`, in the project) or the start lines' (`starts`, in the
    /// user's state).
    fn segments(&self, prefix: &str) -> Vec<PathBuf> {
        crate::timer::log::segments(self.dir_of(prefix), prefix)
            .into_iter()
            .map(|g| g.path)
            .collect()
    }

    fn read(&self, paths: &[PathBuf]) -> Vec<Run> {
        let bound = self.config.log.keep_bytes.saturating_mul(2);
        Self::read_from(paths, self.archived.then_some((self.dir.as_path(), bound)))
    }

    /// The runs in these files; with the record's directory given (`--archived`), a month kept
    /// whole in its archive is read from it, in place of its summary.
    /// The bound on what one archive may inflate to comes with the directory.
    pub(crate) fn read_from(paths: &[PathBuf], archived_in: Option<(&Path, u64)>) -> Vec<Run> {
        Self::read_shaped(
            paths,
            archived_in,
            &[
                crate::timer::log::Shape::Run,
                crate::timer::log::Shape::Summary,
            ],
        )
    }

    /// The lines of these files whose shape is one of `wanted` (`log::shape`), as runs; any
    /// other is passed over.
    fn read_shaped(
        paths: &[PathBuf],
        archived_in: Option<(&Path, u64)>,
        wanted: &[crate::timer::log::Shape],
    ) -> Vec<Run> {
        let mut out = vec![];
        for p in paths {
            let whole = archived_in
                .and_then(|(dir, bound)| crate::timer::log::archived_text(dir, p, bound));
            let Some(text) = whole.or_else(|| std::fs::read_to_string(p).ok()) else {
                continue;
            };
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                // A line being written this instant fails to parse; the next reading has it whole.
                // A line is what its shape says, and only a run's shape is read as a run.
                if let Ok(v) = serde_json::from_str::<Value>(line)
                    && wanted.contains(&crate::timer::log::shape(&v))
                    && let Ok(r) = serde_json::from_value::<Run>(v)
                {
                    out.push(r);
                }
            }
        }
        out
    }

    /// The finished runs an estimate may rest on: the newest months back to about `history` runs.
    pub fn records(&mut self) -> &[Run] {
        if self.records.is_none() {
            let mut paths = vec![];
            let mut lines = 0u64;
            for p in self.segments("runs").into_iter().rev() {
                lines += std::fs::metadata(&p).map_or(0, |m| m.len()) / 300;
                paths.insert(0, p);
                if lines >= self.config.history as u64 {
                    break;
                }
            }
            self.records = Some(self.read(&paths));
        }
        self.records.as_deref().unwrap_or_default()
    }

    /// Every finished run there has been, for a backtest.
    pub fn history(&self) -> Vec<Run> {
        self.read(&self.segments("runs"))
    }

    /// The start lines of the last few months: runs begun, whether or not they have ended.
    pub fn starts(&self) -> Vec<Run> {
        self.start_lines(crate::timer::log::Shape::Start)
    }

    /// The ids of runs begun and over without being kept (under `min_seconds`), from the start
    /// lines.
    fn ended_unkept(&self) -> BTreeSet<String> {
        self.start_lines(crate::timer::log::Shape::End)
            .into_iter()
            .filter_map(|r| r.id)
            .collect()
    }

    /// The process group each run's command was given, by the run's id.
    pub fn groups(&self) -> BTreeMap<String, (i64, Option<u64>)> {
        self.start_lines(crate::timer::log::Shape::Group)
            .into_iter()
            .filter_map(|r| Some((r.id?, (r.pgid?, r.pgid_start))))
            .collect()
    }

    fn start_lines(&self, shape: crate::timer::log::Shape) -> Vec<Run> {
        let segs = self.segments("starts");
        let from = segs.len().saturating_sub(4);
        Self::read_shaped(&segs[from..], None, &[shape])
    }

    /// One line, in one write, at the end of this month's file. A line over the cap loses the
    /// command's last words first, then its least needed fields.
    pub fn append(&mut self, rec: &Value, prefix: &str) -> Result<()> {
        let mut rec = rec.clone();
        let mut line = rec.to_string();
        while line.len() >= LINE_CAP
            && let Some(argv) = rec.get_mut("argv").and_then(Value::as_array_mut)
            && argv.len() > 1
        {
            argv.pop();
            line = rec.to_string();
        }
        for key in ["argv", "numbers", "note", "family"] {
            if line.len() < LINE_CAP {
                break;
            }
            if let Some(obj) = rec.as_object_mut() {
                obj.remove(key);
            }
            line = rec.to_string();
        }
        if prefix == "starts" {
            crate::state::ensure(&self.config.root)?;
        }
        let machine = self.machine();
        // The month's file, named by the machine: a `Name` (`Rule::Machine`), so directly in
        // the record's directory.
        let file = format!("{prefix}-{machine}-{}.jsonl", self.clock.month());
        let path = Name::<of::Machine>::checked(&file)?.path_in(self.dir_of(prefix));
        append_line(&path, &line)
    }

    /// Where a kind of line is kept: the record's runs in the project; the start lines of
    /// runs in flight, never committed, in the user's state.
    fn dir_of(&self, prefix: &str) -> &Path {
        if prefix == "starts" {
            &self.starts_dir
        } else {
            &self.dir
        }
    }
}
