// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs that wait their turn: several agents on one machine start builds and test runs without
//! knowing of each other, and two heavy runs at once take longer than one after the other.
//! A run may wait, by a flag (`lt run --queue`), by a shim's `queue` key, or by the classes of
//! `[queue]` in the configuration (by expected time, kind or call), each class with how many
//! may run at once, a load to wait under, free disk, and what it may run beside.
//!
//! **No daemon.** Each waiter writes a ticket, a small JSON file in the queue's directory (the
//! user's state by default: one queue for every project of the user's on this machine), and
//! looks every `poll`; it holds nothing while it waits. When its class has room and nothing
//! ahead of it or running excludes it, it takes the directory's lock for the instant of
//! deciding (so two waiters cannot both go), marks its ticket running, and runs; the ticket
//! goes when the run ends. A ticket whose process is gone is passed over and cleared by
//! whoever looks next, so a killed waiter or run holds nothing. If the queue cannot be read
//! or written, the run starts at once and says so: a queue must never be why work did not
//! happen.
//!
//! A run not started through `lt` (or with its queue off) is seen only as the machine's load.
//! A run inside a timed run (`LINEAR_TIME_DEPTH` above 0) never waits: it would wait on its
//! own parent.
//!
//! The decision is [`decide`], a function of the tickets alone, so it is tested and its
//! properties proved without processes or clocks.

pub mod doctor;

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::name::{Name, of};

mod auto;
#[cfg(test)]
mod auto_tests;
mod commands;
mod decide;
pub mod on_end;
#[cfg(test)]
mod props;
#[cfg(test)]
mod tests;
mod tickets;
mod turn;
pub mod window;
pub use auto::{
    Auto, AutoKind, FIT_MIN_RUNS, FIT_MIN_SPREAD, LoadFit, Sample, auto, auto_line, fit_load,
};
pub use commands::{Leaving, cmd_leave, cmd_status, seconds};
use decide::beside_env;
pub use decide::{
    Rule, background_load, class_and_rule, class_of, decide, may_run_beside, slots_of,
};
pub use tickets::{dir_of, free_bytes, load_a_core, real_now, tickets};
use tickets::{machine, ticket_path, write_ticket};
pub use turn::{
    DEFERRED, GAVE_UP, Outcome, Prep, Prepared, Request, TAKEN_OUT, Turn, Would, describe,
    expected_start, expected_start_of, prepare, prepare_in, turn, turn_prepared, would,
};

/// What happens when a waiter has waited `max_wait`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Then {
    /// Run anyway: a queue must never be why work did not happen.
    #[default]
    Run,
    /// Do not run; exit with status 75 (try again later).
    Fail,
}

/// What a waiter says on standard error.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Say {
    None,
    /// Only when it starts.
    Start,
    /// On queueing, when what is expected changes, and on starting.
    #[default]
    Changes,
    /// As `Changes`, and at least every so many seconds.
    Every(f64),
}

/// One class of runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Class {
    pub name: String,
    /// A run expected to take more than this many minutes is of the class.
    pub expected_over: Option<f64>,
    /// A run expected to take less than this many minutes is of the class.
    pub expected_under: Option<f64>,
    /// Kinds of the class, by name.
    pub kinds: Vec<String>,
    /// Calls of the class: a call is of it where its words begin with one of these.
    pub calls: Vec<String>,
    /// How many of the class may run at once (None: any number).
    pub at_once: Option<u32>,
    /// It waits while the machine's load per core is at or above this.
    pub load_under: Option<f64>,
    /// It waits while this path's file system has less free than so many bytes.
    pub free_disk: Option<(PathBuf, u64)>,
    /// Where given, it runs beside these classes alone, with these variables set.
    pub beside: Option<BTreeMap<String, BTreeMap<String, String>>>,
    pub max_wait: Option<f64>,
    pub then: Option<Then>,
    /// `policy = "auto"`: where the class is full or may not run beside what runs, start
    /// anyway when the record says it pays (`auto`).
    pub auto: bool,
    /// With `auto`: how much a run already going may be slowed, a share of its estimate.
    pub max_slowdown: Option<f64>,
    /// Its runs go at the background's priority (`background = true`), unless the run's flag
    /// or its shim says otherwise.
    pub background: bool,
    /// `defer = "WINDOW"`: a run of the class started outside that window is held for it, not
    /// run (`[queue]`'s classes alone).
    pub defer: Option<String>,
}

/// What a run asks of its class's `defer`.
#[derive(Clone, Debug, Default)]
pub struct DeferAsk {
    /// Why its class's `defer` is not applied to it, where it is not: `--now`, the shim's
    /// `defer = false`, a held run's own start.
    pub off: Option<&'static str>,
    /// What it is for, where it is held (`lt run --for`).
    pub for_: Option<String>,
    /// The shim it was called through, where it was (None: `lt run`).
    pub shim: Option<String>,
}

/// Said of a run whose class's `defer` is not applied for `--now`.
pub const OFF_NOW: &str = "--now";
/// Said of a run whose class's `defer` is not applied for its shim's `defer = false`.
pub const OFF_SHIM: &str = "the shim's defer = false";
/// Said of a held run's own start, whose class's `defer` is never applied.
pub const OFF_HELD: &str = "a held run's own start";

/// How much `auto` lets a run already going be slowed, where the class says nothing.
pub const DEFAULT_MAX_SLOWDOWN: f64 = 0.25;

/// `[queue]` (the default queue, named "") or `[queues.NAME]`, as the configuration says it.
#[derive(Clone, Debug, PartialEq)]
pub struct QueueConf {
    /// None for `[queue]`, the default queue; else its name (it names the queue's directory).
    pub name: Option<Name<of::Config>>,
    /// The group of a run that names none, by the flag, its shim or `LINEAR_TIME_GROUP`
    /// (`[queue]` alone).
    pub group: Option<String>,
    /// Runs are classed (and waited) by the classes below with nothing typed.
    pub enabled: bool,
    /// The classes a project's file not allowed sets, held back until `lt allow`, with that
    /// file: a run asking for one by name is told so.
    pub held_classes: BTreeMap<String, std::path::PathBuf>,
    /// Seconds between looks.
    pub poll: f64,
    /// Seconds a waiter waits at most.
    pub max_wait: f64,
    pub then: Then,
    pub say: Say,
    /// The queue's directory (None: the user's state).
    pub dir: Option<PathBuf>,
    /// Seconds a ticket waits for its priority to rise by one, so a low tier is never
    /// starved: past (the highest priority above it + 1) steps, nothing that came after it
    /// goes first.
    pub age_step: f64,
    pub classes: BTreeMap<String, Class>,
    pub groups: BTreeMap<String, Group>,
}

/// A group of runs (a shim's `group`, or `lt run --group`), and how its runs queue.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    pub name: String,
    /// Never queued: no ticket, seen by others only as load.
    pub exempt: bool,
    /// The first tier whose conditions hold gives a run its priority; none: 0.
    pub tiers: Vec<Tier>,
    /// The keys a shim may set, for the group's runs.
    pub ask: Ask,
    /// A queue of its own (`[queues.NAME]`): its runs wait on each other alone.
    pub uses_queue: Option<String>,
}

/// Every queue: `[queue]` and each `[queues.NAME]`. Groups are `[queue]`'s.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Queues {
    pub default: QueueConf,
    pub named: BTreeMap<String, QueueConf>,
    /// `[queue.windows.NAME]`: when runs held for later are started.
    pub windows: BTreeMap<String, window::Window>,
    /// `[queue.held] enabled = false`: no run is held, and no window read.
    pub held_off: bool,
    /// `[queue.held] env`: the variables a held run keeps, as they were when it was held.
    pub held_env: Vec<String>,
    /// What is said of classes held back until `lt allow` (`levels::classes_held`), where any are.
    pub classes_held: Option<String>,
    /// `[queue.held] max_retries`: how many times an ended run may be held again.
    pub held_max_retries: u32,
    /// `[queue.held] notes`: whether a hold takes notes, and must.
    pub held_notes: NotesAsked,
    /// `[queue.held] notes_headings`: the headings a hold's notes must hold, each with text.
    pub held_notes_headings: Vec<String>,
    /// `[queue.held] notes_template`: a file inside the project, relative to its root.
    pub held_notes_template: Option<String>,
    /// `[queue.held] on_end`: the program and its words, run after each held run's attempt ends.
    pub held_on_end: Option<Vec<String>>,
}

/// `[queue.held] notes`: whether `lt queue hold` takes `--notes`, and must.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotesAsked {
    /// `--notes` refused.
    None,
    #[default]
    Optional,
    Required,
}

/// The group a run is in: the flag's or its shim's, else `LINEAR_TIME_GROUP`, else the
/// configuration's `[queue] group`.
pub fn group_of(qs: &Queues, asked: Option<&str>) -> Option<String> {
    group_and_source(qs, asked).map(|(g, _)| g)
}

/// Where a run's group came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupFrom {
    /// `--group`, or its shim's `group`.
    Asked,
    /// `LINEAR_TIME_GROUP`.
    Environment,
    /// `[queue] group`.
    Configuration,
}

/// The group a run is in, and where that came from.
pub fn group_and_source(qs: &Queues, asked: Option<&str>) -> Option<(String, GroupFrom)> {
    asked
        .map(|g| (g.to_string(), GroupFrom::Asked))
        .or_else(|| crate::own_var("LINEAR_TIME_GROUP").map(|g| (g, GroupFrom::Environment)))
        .or_else(|| {
            qs.default
                .group
                .clone()
                .map(|g| (g, GroupFrom::Configuration))
        })
}

/// A tier of priority, and the conditions on the run and the machine that give it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tier {
    pub priority: i32,
    pub expected_under: Option<f64>,
    pub expected_over: Option<f64>,
    pub load_under: Option<f64>,
    pub load_over: Option<f64>,
}

impl Tier {
    /// Whether it holds for a run expected to take `expected` minutes at this load per core;
    /// with the reason, in words.
    pub fn holds(&self, expected: Option<f64>, load: Option<f64>) -> Option<String> {
        let mut why = vec![];
        let check = |v: Option<f64>,
                     limit: Option<f64>,
                     under: bool,
                     what: &str,
                     why: &mut Vec<String>|
         -> bool {
            match (limit, v) {
                (None, _) => true,
                (Some(_), None) => false,
                (Some(l), Some(v)) => {
                    let ok = if under { v < l } else { v > l };
                    if ok {
                        why.push(format!(
                            "{what} {} {l}",
                            if under { "under" } else { "over" }
                        ));
                    }
                    ok
                }
            }
        };
        let ok = check(
            expected,
            self.expected_under,
            true,
            "expected (min)",
            &mut why,
        ) && check(
            expected,
            self.expected_over,
            false,
            "expected (min)",
            &mut why,
        ) && check(load, self.load_under, true, "load per core", &mut why)
            && check(load, self.load_over, false, "load per core", &mut why);
        ok.then(|| {
            if why.is_empty() {
                "otherwise".into()
            } else {
                why.join(", ")
            }
        })
    }
}

impl Default for QueueConf {
    fn default() -> Self {
        QueueConf {
            name: None,
            group: None,
            enabled: false,
            held_classes: BTreeMap::new(),
            poll: 5.0,
            max_wait: 2.0 * 3600.0,
            then: Then::Run,
            say: Say::Changes,
            dir: None,
            age_step: 600.0,
            classes: BTreeMap::new(),
            groups: BTreeMap::new(),
        }
    }
}

/// Which class a run asks for: by the flag, then the shim, then the configuration's classes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sel {
    /// Whatever class matches (`--queue`, `queue = true`); none matching: `default`.
    Match,
    /// This class (`--queue=NAME`, `queue = "NAME"`).
    Class(String),
    /// Whatever class matches, decided by `auto` (`--queue=auto`, `queue = "auto"`).
    Auto,
    /// Never queued (`queue = false`).
    Off,
}

/// What one run asks of the queue: the flag's over the shim's over its group's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    pub sel: Option<Sel>,
    pub exclusive: Option<bool>,
    pub max_wait: Option<f64>,
    pub then: Option<Then>,
    /// A shim's own priority (its group's tiers give one otherwise).
    pub priority: Option<i32>,
    pub group: Option<String>,
}

impl Ask {
    /// This ask, with what it leaves unsaid taken from `under` (a flag's over a shim's).
    #[must_use]
    pub fn over(self, under: &Ask) -> Ask {
        Ask {
            sel: self.sel.or_else(|| under.sel.clone()),
            exclusive: self.exclusive.or(under.exclusive),
            max_wait: self.max_wait.or(under.max_wait),
            then: self.then.or(under.then),
            priority: self.priority.or(under.priority),
            group: self.group.or_else(|| under.group.clone()),
        }
    }
}

/// A waiter or a run, as its file in the queue's directory says it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ticket {
    /// Its file's name: the order of arrival, then the process.
    pub id: String,
    pub pid: u32,
    pub host: String,
    pub class: String,
    /// What it runs: its kind, or its call.
    pub label: String,
    /// Its estimate, in minutes.
    #[serde(default)]
    pub expected: Option<f64>,
    /// When it came, and when it started, as seconds since the epoch.
    pub came: f64,
    #[serde(default)]
    pub started: Option<f64>,
    #[serde(default)]
    pub exclusive: bool,
    /// Its priority, as its tier (or shim) gave it, before aging.
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub group: Option<String>,
    /// Which tier gave the priority, and why.
    #[serde(default)]
    pub tier: String,
    /// When it came, by the system's clock (seconds since the epoch), for aging.
    #[serde(default)]
    pub arrived: f64,
    #[serde(default)]
    pub cwd: String,
    /// How its time bears on load, from its own project's record (the queue spans projects,
    /// so each run carries its own); where none, why.
    #[serde(default)]
    pub fit: Option<LoadFit>,
    #[serde(default)]
    pub fit_note: String,
    /// Decided by `auto`.
    #[serde(default)]
    pub auto: bool,
    /// The waiter's parent (the shell or agent that started it), which `lt queue leave`
    /// matches by default, and its session.
    #[serde(default)]
    pub parent: u32,
    #[serde(default)]
    pub session: i64,
    /// The user it runs as, so `lt queue leave --group` takes out this user's alone.
    #[serde(default)]
    pub uid: u32,
    /// When its process started, as the system keeps it (`fsutil::process_started`): a pid
    /// used again by another process is not taken for this one. 0 where not known.
    #[serde(default)]
    pub pid_start: u64,
    /// The process group its command was given, and when the command (the group's leader)
    /// started, kept once it has started: a run whose lt is gone while its
    /// command's processes still run holds its class until they end (`Ticket::left`).
    #[serde(default)]
    pub pgid: Option<i64>,
    #[serde(default)]
    pub pgid_start: Option<u64>,
    /// It runs at the background's priority: the waiters behind it are given its background
    /// history's estimate, and the load it makes is not held against a usual run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    /// The load per core it makes, from its own record (its call's processor minutes per minute,
    /// over the machine's cores): what of the load a usual run does not wait on where this is
    /// a background run, which yields to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_share: Option<f64>,
    /// The id of the run it is (as its start line and the record keep it), so `lt await` finds
    /// a run while it waits; absent on an older lt's ticket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// The real root of the checkout it was started from, so `lt await` finds this checkout's
    /// waiting runs by kind; absent on an older lt's ticket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// What its estimate (`expected`) is borrowed from, where it is not from runs of its own
    /// kind or call (the family `cargo`, say): `borrowing`, the object `lt estimate --json`
    /// gives; absent where it is its own, and on an older lt's ticket.
    #[serde(default, rename = "borrowing", skip_serializing_if = "Option::is_none")]
    pub borrowed: Option<crate::timer::Borrowed>,
}

impl Ticket {
    /// Whether its process is alive: the same number, and where its start was kept, the same
    /// start (so a dead run's pid taken by another process frees its class).
    fn alive(&self) -> bool {
        fsutil::pid_alive(i64::from(self.pid))
            && (self.pid_start == 0 || fsutil::process_started(self.pid) == Some(self.pid_start))
    }

    /// The process group a run left behind: where its lt is gone from this machine and
    /// processes of its command still run, their group. Such a ticket still
    /// holds its class, since what is left may hold what the class guards (a build's lock).
    pub fn left(&self) -> Option<i64> {
        let g = self.pgid?;
        (self.running()
            && self.host == fsutil::hostname()
            && !self.alive()
            && fsutil::group_lives(g, self.pgid_start))
        .then_some(g)
    }

    /// What to do of a run left behind, in one line: end what is left, or let it run without
    /// holding the class.
    pub fn left_line(&self, g: i64) -> String {
        format!(
            "its lt (pid {}) is gone and processes of its command still run (process group {g}): kill -TERM -{g} to end them, or lt queue leave --pid {} to let them run without holding {}",
            self.pid, self.pid, self.class
        )
    }

    /// Its priority now: its own, risen by one for each `age_step` it has waited.
    pub fn aged(&self, now: f64, age_step: f64) -> i64 {
        let steps = if age_step > 0.0 && !self.running() {
            ((now - self.arrived).max(0.0) / age_step).floor() as i64
        } else {
            0
        };
        i64::from(self.priority) + steps
    }

    /// Its place in line: aged priority first, then arrival (the id begins with it).
    fn place(&self, now: f64, age_step: f64) -> (i64, &str) {
        (-self.aged(now, age_step), self.id.as_str())
    }

    pub fn running(&self) -> bool {
        self.started.is_some()
    }
}

/// Why a waiter waits.
#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    /// Its class is full: these of it are running.
    Full(Vec<String>),
    /// These, ahead of it, go first.
    Behind(Vec<String>),
    /// These are running, and it may not run beside them.
    NotBeside(Vec<String>),
    /// The machine's load per core, and the class's limit.
    Load(f64, f64),
    /// The free bytes, and the class's need, at this path.
    Disk(u64, u64, PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    /// Start now, with these variables set.
    Go(Vec<(String, String)>),
    Wait(Vec<Why>),
}

/// The machine as a waiter finds it, and the time by which tickets age.
#[derive(Clone, Debug, Default)]
pub struct Machine {
    /// Now, by the system's clock, and the queue's `age_step`, both in seconds.
    pub now: f64,
    pub age_step: f64,
    /// Load per core (one minute), where it can be read.
    pub load: Option<f64>,
    /// Free bytes at each path a class names.
    pub free: BTreeMap<PathBuf, u64>,
}
