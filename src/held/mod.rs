// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs held for later: a run nothing waits on (a long suite, a build from nothing) handed over
//! with what it is for and who asked, to be started inside a window (`[queue.windows.NAME]`).
//!
//! **A held run is a directory,** in the user's state for the checkout (`state.rs`), never in
//! the project: `held/<N>/` with `run.json` (what to run and why, written once, by rename) and
//! `events.jsonl` (each change of its state with its time and who made it, appended without a
//! lock as the record is). Its state is the fold of its events, so a writer stopped between
//! two lines leaves a state the next reader reads whole. A directory whose `run.json` is not
//! there yet (being written, or its writer stopped) is named and passed over.
//!
//! **A later lt's runs are left alone.** A `run.json` of a later version than [`VERSION`], or a run
//! with an event this lt does not know (a later lt's `started`, say), is listed and shown, and
//! never planned, cancelled or stamped by this one: it cannot know what the later version means.
//!
//! **Its number is taken without a lock:** the next after the highest there, by making its
//! directory, which the system makes for one caller alone; the one refused tries the next.
//! A held run of another checkout is never seen: the state is this checkout's, its identity
//! checked as the configuration is read.
//!
//! **What it runs with** is what was kept when it was held, since whatever starts it later (a
//! login item's process, a person's shell) has an environment of its own: `PATH` as it was,
//! `LINEAR_TIME_CONFIG` where it was set, the group, and the variables `[queue.held] env`
//! names, each as it was or as unset ([`env_for`]). Their values are on disk as they were, so
//! each run's directory and `run.json` are the user's alone (0700, 0600).

pub mod awake;
pub mod commands;
pub mod defer;
pub mod doctor;
pub mod drain;
pub mod hook;
pub mod marks;
pub mod notes;
pub mod plan;
#[cfg(test)]
mod tests;
pub mod wait;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsutil;
use crate::name::{Name, of};

/// The version of `run.json`'s format this lt writes: a later one adds to it under a higher
/// number.
pub const VERSION: u32 = 1;

/// What to run, and why: `run.json`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Held {
    /// Its format's version ([`VERSION`]).
    pub version: u32,
    pub id: u64,
    /// Its kind; None for a run deferred with none (`lt run -- CMD`), kept in its command's family.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub argv: Vec<String>,
    /// Where it runs, relative to the project's root (`.`: the root).
    pub dir: String,
    pub window: String,
    #[serde(rename = "for")]
    pub for_: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// When it was held (seconds since the epoch).
    pub added: f64,
    pub host: String,
    /// `PATH` when it was held (None: it was unset).
    #[serde(default)]
    pub path: Option<String>,
    /// `LINEAR_TIME_CONFIG` when it was held, where it was set: which configuration it reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
    /// Each variable `[queue.held] env` named, as it was (None: unset).
    #[serde(default)]
    pub env: BTreeMap<String, Option<String>>,
    /// The SHA-256 of its notes, where it was held with some (`notes.md` beside).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes_sha: Option<String>,
    /// How many of its unit it holds, where a deferred run was given them (`--units`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<f64>,
    /// Its note, where a deferred run was given one (`--note`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The class a deferred run named (`--queue=CLASS`, its shim's or its group's): it starts in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// Where it was held by its class's `defer` in place of running: which, and from what.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred: Option<Deferred>,
}

/// A run held by its class's `defer`: the class, and what it was started from (`lt run`, or
/// `the shim NAME`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Deferred {
    pub class: String,
    pub from: String,
    /// The id the run had when its class deferred it, so `lt await ID` finds where it went;
    /// absent on a deferral of an lt before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

impl Held {
    /// Its kind, or "no kind" where it has none.
    pub fn kind_words(&self) -> &str {
        self.kind.as_deref().unwrap_or("no kind")
    }
}

/// The environment a held run runs with, over the one that starts it: each name with its value,
/// or None to unset it. `PATH` as it was held with the checkout's shims directory first (once,
/// whether or not it was there); the group and the configuration as held, unset where they were
/// not; `LINEAR_TIME_DEPTH` never carried (a held run is no run's child); each named variable as
/// it was, unset where it was unset, whatever the starter's environment has.
pub fn env_for(run: &Held, shims: Option<&Path>) -> Vec<(String, Option<String>)> {
    let mut out = vec![];
    let mut path: Vec<String> = vec![];
    if let Some(s) = shims {
        path.push(s.display().to_string());
    }
    for d in run.path.as_deref().unwrap_or("").split(':') {
        if !d.is_empty() && !path.iter().any(|p| p == d) {
            path.push(d.to_string());
        }
    }
    out.push(("PATH".to_string(), Some(path.join(":"))));
    out.push(("LINEAR_TIME_GROUP".to_string(), run.group.clone()));
    out.push(("LINEAR_TIME_CONFIG".to_string(), run.config.clone()));
    out.push(("LINEAR_TIME_DEPTH".to_string(), None));
    for (k, v) in &run.env {
        out.push((k.clone(), v.clone()));
    }
    out
}

/// The reasons of a `left` that keep a run held: it did not run, and may at its window's next
/// opening (its turn came past `until`, or `until` passed while it was held; taken out of the
/// queue, or given up waiting there; its start failed before its command). The others
/// (`outside`, `gone`) end it: it can never run where it was held.
pub const AGAIN: &[&str] = &["until", "leave", "gave-up", "failed"];

/// One change of a held run's state: `events.jsonl`'s line.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Event {
    pub event: String,
    pub t: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// What else the event says (`running`'s `pid` and `estimated`; `group`'s `pgid` and `pgid_start`;
    /// `ended`'s `exit`, `minutes` and `lost`; `left`'s `why`, `opening` and `error`), kept
    /// whole so a reader passes nothing over.
    #[serde(default, flatten)]
    pub more: serde_json::Map<String, serde_json::Value>,
}

/// Where a held run stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Waiting for its window.
    Held,
    /// Taken out before it ran.
    Cancelled,
    /// Started: its `lt run` is going (or died, which a drain finds by its claim).
    Running,
    /// Ran to its end, or was ended as lost.
    Ended,
    /// Stopped while it ran.
    Stopped,
    /// Left without running, for a reason that ends it (`outside`, `gone`: not in [`AGAIN`]).
    Left,
    /// A later lt's run set aside by a person (`cancel --force`): done, as far as this lt goes.
    SetAside,
    /// Its last event is one this lt does not know (a later lt's): left alone.
    Unknown(String),
    /// Written by a later lt, in this version of `run.json`'s format: left alone.
    Later(u32),
}

impl State {
    /// As a person reads it.
    pub fn word(&self) -> String {
        match self {
            State::Held => "held".into(),
            State::Cancelled => "cancelled".into(),
            State::Running => "running".into(),
            State::Ended => "ended".into(),
            State::Stopped => "stopped".into(),
            State::Left => "left".into(),
            State::SetAside => "set aside".into(),
            State::Unknown(e) => e.clone(),
            State::Later(version) => format!("held by a later lt (version {version})"),
        }
    }

    /// Whether this lt leaves it alone: a later lt's, which it cannot read whole.
    pub fn left_alone(&self) -> bool {
        matches!(self, State::Unknown(_) | State::Later(_))
    }

    /// Whether it is still to be done, or may be: held, going, or a later lt's (which this lt
    /// cannot tell to be done). What binds a checkout to the configuration it was held under.
    pub fn still_held(&self) -> bool {
        matches!(
            self,
            State::Held | State::Running | State::Unknown(_) | State::Later(_)
        )
    }

    /// Why this lt leaves it alone, after its tag: `#2: started (...): this lt leaves it alone`.
    pub fn alone_words(&self) -> String {
        match self {
            State::Unknown(e) => {
                format!("{e} (an event this lt does not know): this lt leaves it alone")
            }
            other => format!("{}: this lt leaves it alone", other.word()),
        }
    }
}

/// In JSON, its word: `held`, `cancelled`, `running`, `ended`, `stopped`, `left`, `set aside`,
/// `later`, or an unknown event's own.
impl Serialize for State {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            State::Later(_) => s.serialize_str("later"),
            other => s.serialize_str(&other.word()),
        }
    }
}

/// A held run as read: what it is and what has happened to it. Not serialisable, so it is
/// never printed whole: what is printed of it is redacted, and of the environment it keeps
/// the names alone (`commands::shown_json`).
#[derive(Clone, Debug)]
pub struct Entry {
    pub run: Held,
    pub state: State,
    pub events: Vec<Event>,
}

impl Entry {
    /// `#N`, as it is written wherever a kind could stand.
    pub fn tag(&self) -> String {
        format!("#{}", self.run.id)
    }

    /// When it was last held: its newest `held` or `retried` (a retry holds it anew), else when
    /// it was added.
    pub fn held_since(&self) -> f64 {
        self.events
            .iter()
            .rev()
            .find(|e| e.event == "held" || e.event == "retried")
            .map_or(self.run.added, |e| e.t)
    }
}

/// The lines an attempt's starter, or a `cancel --running` of it, writes: each carries the
/// attempt's number, and one of an earlier attempt is history (see [`state_of`]).
const OF_AN_ATTEMPT: &[&str] = &["running", "group", "ended", "stopped", "left"];

/// The attempt a line belongs to (`attempt`), where it says one.
pub fn attempt_of(e: &Event) -> Option<u64> {
    e.more.get("attempt").and_then(serde_json::Value::as_u64)
}

/// Whether a `left` keeps the run held (its reason is in [`AGAIN`]).
fn left_again(e: &Event) -> bool {
    e.event == "left"
        && e.more
            .get("why")
            .and_then(|w| w.as_str())
            .is_some_and(|w| AGAIN.contains(&w))
}

/// The history's lines still in force, in order: every line but those a later line has made
/// history, so that every reader judges a line by the attempt it is of and what came after it.
/// Dropped:
/// - a `cancelled` with a `running` after it: an earlier lt's starter, which reads no cancel of
///   a run being started, started the command all the same (`cancel` says so, and names
///   `--running`);
/// - a `stopped` of an attempt with that attempt's `running` after it (the same: the stop is
///   then written again as a stop of a running run), or with that attempt's `ended` before it
///   (the run ended by itself as the stop was being written);
/// - a `left` written just after a `cancelled`, or after a `stopped` of its attempt: an earlier
///   lt's starter leaving the queue as it was taken out (it reads the run as held again; the
///   cancel or the stop is written again after it, which is also dropped here as a repeat);
/// - a `cancelled` or a `stopped` that repeats the line in force just before it.
///
/// A line with no attempt's number is of the current attempt.
pub fn in_force(events: &[Event]) -> Vec<&Event> {
    let mut out: Vec<&Event> = vec![];
    for (i, e) in events.iter().enumerate() {
        let k = attempt_of(e);
        let same = |x: &Event| k.is_none() || attempt_of(x).is_none() || attempt_of(x) == k;
        let later = &events[i + 1..];
        // The line in force just before, the process group's lines passed over.
        let before = out.iter().rev().find(|x| x.event != "group").copied();
        let keep = match e.event.as_str() {
            "cancelled" => {
                !later.iter().any(|x| x.event == "running")
                    && before.is_none_or(|b| b.event != "cancelled")
            }
            "stopped" => {
                !(later.iter().any(|x| x.event == "running" && same(x))
                    || k.is_some() && out.iter().any(|x| x.event == "ended" && attempt_of(x) == k))
                    && before.is_none_or(|b| b.event != "stopped")
            }
            "left" => {
                before.is_none_or(|b| b.event != "cancelled" && !(b.event == "stopped" && same(b)))
            }
            _ => true,
        };
        if keep {
            out.push(e);
        }
    }
    out
}

/// The state's events in force ([`in_force`]) folded: the last wins. An event this lt does not
/// know (a later one's) makes it [`State::Unknown`], so this lt leaves the run alone. `stopped` (written by `cancel
/// --running` before it signals) stays over the `ended` its starter writes after; `retried` holds it again;
/// `left` with a reason in [`AGAIN`] keeps it held; `group` (its command's process group, after
/// `running`) changes nothing.
///
/// **Each start is an attempt** (its claim's number, from 1), and the state is its latest
/// attempt's: a line an attempt writes (`running`, `group`, `ended`, `stopped`, `left`) whose number is below the latest
/// `running`'s, or at or below one a `retried` or a `left` that holds the run again has closed,
/// is history, however late it lands (a stopped starter's `ended` after a retry). A line with no
/// number (written before attempts were numbered) counts as current. A `stopped` after its own
/// attempt's `ended` is history too: the run had ended before the stop was written (a cancel
/// racing the run's own end).
pub fn state_of(events: &[Event]) -> State {
    let mut s = State::Held;
    let (mut latest, mut closed) = (0, 0);
    let mut ended: Option<u64> = None;
    for e in in_force(events) {
        let k = attempt_of(e);
        if let Some(k) = k
            && OF_AN_ATTEMPT.contains(&e.event.as_str())
        {
            if e.event == "running" {
                latest = latest.max(k);
            }
            if k < latest || k <= closed || (e.event == "stopped" && ended == Some(k)) {
                continue;
            }
            if e.event == "ended" {
                ended = Some(k);
            }
        }
        s = match e.event.as_str() {
            "held" | "retried" => State::Held,
            "cancelled" => State::Cancelled,
            "running" => State::Running,
            // Its exit, kept: a run stopped by a person stays stopped.
            "ended" if s == State::Stopped => State::Stopped,
            "ended" => State::Ended,
            "stopped" => State::Stopped,
            // A start that leaves after a cancel or a stop of it (one that failed, say) does
            // not make the run held again.
            "left" if matches!(s, State::Cancelled | State::Stopped) => s,
            "left" if left_again(e) => State::Held,
            "group" => s,
            "left" => State::Left,
            "set-aside" => State::SetAside,
            other => State::Unknown(other.to_string()),
        };
        if (e.event == "retried" || left_again(e))
            && let Some(k) = k
        {
            closed = closed.max(k);
        }
    }
    s
}

/// The latest attempt's `running`: its place in the history and its number (None: a line
/// written before attempts were numbered). None where no attempt has started.
fn latest_running(events: &[Event]) -> Option<(usize, Option<u64>)> {
    let mut out: Option<(usize, Option<u64>)> = None;
    for (i, e) in events.iter().enumerate() {
        if e.event == "running" && out.is_none_or(|(_, k)| attempt_of(e) >= k) {
            out = Some((i, attempt_of(e)));
        }
    }
    out
}

/// The lines in force ([`in_force`]) the attempt `k` wrote (its starter's, and a stop's of
/// it), in order; every line an attempt writes where `k` is None (a claim made before attempts
/// were numbered).
pub fn attempt_lines(events: &[Event], k: Option<u64>) -> Vec<&Event> {
    in_force(events)
        .into_iter()
        .filter(|e| OF_AN_ATTEMPT.contains(&e.event.as_str()))
        .filter(|e| k.is_none() || attempt_of(e) == k)
        .collect()
}

/// The number of the latest attempt started, where it has one.
pub fn current_attempt(events: &[Event]) -> Option<u64> {
    latest_running(events).and_then(|(_, k)| k)
}

/// Whether the latest attempt's own `ended` is in the history: its starter's word that its
/// command is over.
pub fn current_ended(events: &[Event]) -> bool {
    latest_running(events).is_some_and(|(i, k)| {
        events[i..]
            .iter()
            .any(|e| e.event == "ended" && attempt_of(e) == k)
    })
}

/// The process group the latest attempt's command ran in, as its starter recorded it: the
/// newest `group` line after that attempt's `running`, of the same attempt; its id and its
/// leader's start where recorded. None where the attempt recorded none (a start by hand in a
/// terminal's foreground has no group of its own), whatever an earlier attempt recorded.
pub fn current_group(events: &[Event]) -> Option<(i64, Option<u64>)> {
    let (i, k) = latest_running(events)?;
    events[i..]
        .iter()
        .rev()
        .find(|e| e.event == "group" && attempt_of(e) == k)
        .and_then(|g| {
            let pgid = g.more.get("pgid").and_then(serde_json::Value::as_i64)?;
            Some((
                pgid,
                g.more.get("pgid_start").and_then(serde_json::Value::as_u64),
            ))
        })
}

/// Whether a recorded group is provably the run's and still there: its leader's start recorded
/// (a line without it is never taken for the run's), and the group living with that leader, or
/// with its leader gone and others of it left (an id in use as a group's is never given to a
/// new process).
pub fn group_provable(group: Option<(i64, Option<u64>)>) -> Option<i64> {
    match group {
        Some((g, Some(g0))) if g > 1 && fsutil::group_lives(g, Some(g0)) => Some(g),
        _ => None,
    }
}

/// The name of the unit `lt queue drain --print-unit` prints: launchd's label, and systemd's
/// service's name without `.service`.
pub const UNIT_LABEL: &str = "linear-time.drain-wait";
pub const UNIT_SERVICE: &str = "linear-time-drain-wait";
/// launchd's agent, under the home; systemd's user service, under `$XDG_CONFIG_HOME`.
const LAUNCHD_AT: &str = "Library/LaunchAgents/linear-time.drain-wait.plist";
const SYSTEMD_AT: &str = "systemd/user/linear-time-drain-wait.service";

/// Where launchd's agent (`launchd`) or systemd's user service is installed.
pub fn unit_place(launchd: bool) -> Option<PathBuf> {
    if launchd {
        crate::fsutil::home().map(|h| h.join(LAUNCHD_AT))
    } else {
        crate::fsutil::xdg("XDG_CONFIG_HOME", ".config").map(|c| c.join(SYSTEMD_AT))
    }
}

/// Beside the waiter's lock, the waiter that holds it: its pid and when it started, so doctor
/// asks whether it lives without taking the lock.
pub fn wait_pid() -> Option<PathBuf> {
    crate::fsutil::xdg("XDG_STATE_HOME", ".local/state")
        .map(|d| d.join("linear-time/drain-wait.pid"))
}

/// The user's lock of `lt queue drain --wait`, one a user: `$XDG_STATE_HOME/linear-time/drain-wait.lock`.
pub fn wait_lock() -> Option<PathBuf> {
    crate::fsutil::xdg("XDG_STATE_HOME", ".local/state")
        .map(|d| d.join("linear-time/drain-wait.lock"))
}

/// The log of `lt queue drain --wait` and the drains it starts, which a unit of lt's appends
/// to: `$XDG_STATE_HOME/linear-time/drain-wait.log`; the waiter keeps it bounded.
pub fn wait_log() -> Option<PathBuf> {
    crate::fsutil::xdg("XDG_STATE_HOME", ".local/state")
        .map(|d| d.join("linear-time/drain-wait.log"))
}

/// The held runs' directory in the checkout's state.
pub fn dir_in(state_dir: &Path) -> PathBuf {
    state_dir.join("held")
}

/// A held run's id from what a person or a placeholder gives: `3` or `#3`.
pub fn id_of(text: &str) -> Result<u64> {
    let t = text.trim();
    let digits = t.strip_prefix('#').unwrap_or(t);
    Name::<of::Held>::checked(digits)
        .ok()
        .and_then(|n| n.as_str().parse().ok())
        .ok_or_else(|| {
            Error(format!(
                "{t:?} is no held run's id: a number, as `lt queue held` shows it (#3)"
            ))
        })
}

pub(super) fn run_dir(held: &Path, id: u64) -> Result<PathBuf> {
    Ok(Name::<of::Held>::checked(&id.to_string())?.path_in(held))
}

/// Hold a run: its number taken, its `run.json` written, its first event appended. The
/// number is the run's own (`run.id` is set here).
pub fn add(state_dir: &Path, mut run: Held, by: Option<&str>, notes: Option<&str>) -> Result<Held> {
    let held = dir_in(state_dir);
    let mut id = numbers(&held).into_iter().max().unwrap_or(0) + 1;
    // Another writer may take the same number meanwhile: the one refused takes the next.
    while !fsutil::make_dir_new(&run_dir(&held, id)?)? {
        id += 1;
    }
    run.id = id;
    let dir = run_dir(&held, id)?;
    let text = serde_json::to_vec_pretty(&run).map_err(|e| Error(e.to_string()))?;
    // Its notes first, so a run.json that names them is never without them.
    if let Some(n) = notes {
        fsutil::write_by_rename_mode(&dir.join("notes.md"), n.as_bytes(), 0o600)?;
    }
    // The user's alone: it may hold values of the variables it keeps.
    fsutil::write_by_rename_mode(&dir.join("run.json"), &text, 0o600)?;
    event(state_dir, id, "held", run.added, by)?;
    Ok(run)
}

/// An event appended to a held run's history.
pub fn event(state_dir: &Path, id: u64, what: &str, t: f64, by: Option<&str>) -> Result<()> {
    event_with(state_dir, id, what, t, by, serde_json::Map::new())
}

/// An event appended to a held run's history, with what else it says.
pub fn event_with(
    state_dir: &Path,
    id: u64,
    what: &str,
    t: f64,
    by: Option<&str>,
    more: serde_json::Map<String, serde_json::Value>,
) -> Result<()> {
    let e = Event {
        event: what.to_string(),
        t,
        by: by.map(String::from),
        more,
    };
    let line = serde_json::to_string(&e).map_err(|e| Error(e.to_string()))?;
    fsutil::append_line(
        &run_dir(&dir_in(state_dir), id)?.join("events.jsonl"),
        &line,
    )
}

/// The numbers of every directory there, whole or not (a number being written is taken).
fn numbers(held: &Path) -> Vec<u64> {
    let Ok(rd) = std::fs::read_dir(held) else {
        return vec![];
    };
    rd.flatten()
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .filter_map(|n| Name::<of::Held>::checked(&n).ok())
        .filter_map(|n| n.as_str().parse().ok())
        .collect()
}

/// The file beside the runs that says under which configuration they are held.
const UNDER: &str = "config.json";

/// `held/config.json`: the value of `LINEAR_TIME_CONFIG` the checkout's held runs were held
/// under, as an absolute path (None: unset). Whatever starts them reads the checkout's windows through it, never
/// through a run's own `config`.
#[derive(Serialize, Deserialize)]
struct Under {
    version: u32,
    config: Option<String>,
}

/// The configuration this checkout's held runs were held under, where it is recorded: Some(None)
/// for `LINEAR_TIME_CONFIG` unset.
pub fn held_under(state_dir: &Path) -> Option<Option<String>> {
    let text = std::fs::read_to_string(dir_in(state_dir).join(UNDER)).ok()?;
    serde_json::from_str::<Under>(&text).ok().map(|u| u.config)
}

/// The held runs' lock (`held/.lock`), taken for a step that must see every other whole: a
/// hold's two steps, which configuration and then the run (so of two holders under two
/// configurations exactly one holds, and the record is never replaced while a run held under
/// it is being made); a starter's claim with its reading of the state, and a `cancel` (so one
/// always sees the other); a claim set aside. The system lets it go when its holder exits or
/// dies.
pub fn lock(state_dir: &Path) -> Result<fsutil::Lock> {
    let wait = std::time::Duration::from_secs(30);
    fsutil::Lock::take(&dir_in(state_dir).join(".lock"), wait)?.ok_or_else(|| {
        Error(
            "another lt has held this checkout's held runs (held/.lock) for 30 s and still does: try again"
                .into(),
        )
    })
}

/// `LINEAR_TIME_CONFIG` as a record of it says it.
fn says(c: Option<&str>) -> String {
    c.map_or_else(
        || "LINEAR_TIME_CONFIG unset".to_string(),
        |v| format!("LINEAR_TIME_CONFIG={v}"),
    )
}

/// `LINEAR_TIME_CONFIG` as the record keeps it: an absolute path, made from the working
/// directory (`~/` expanded, not resolved through links); None where it is unset or empty.
pub fn config_here() -> Option<String> {
    crate::levels::named_config().map(|p| p.display().to_string())
}

/// Where a held run would run, now.
pub enum RunDir {
    /// Its directory, links followed, under the root's own resolved path: what is used, as it
    /// is, with nothing read again between the check and the use.
    At(PathBuf),
    /// It leads out of the checkout now (a link a pull made, say).
    Outside,
    /// It is gone, or is no directory.
    Gone,
}

/// A held run's directory as it is now: kept relative to the root when it was held, resolved
/// with links followed, and judged against the root's own resolved path.
pub fn run_dir_of(root: &Path, run: &Held) -> Result<RunDir> {
    let dir = crate::name::InsideDir::checked(&run.dir)
        .map_err(|e| Error(format!("#{}: {e}: not run", run.id)))?;
    let real_root = std::fs::canonicalize(root).map_err(|e| crate::error::io(root, &e))?;
    Ok(match std::fs::canonicalize(dir.path_in(root)) {
        Ok(r) if !r.starts_with(&real_root) => RunDir::Outside,
        Ok(r) if r.is_dir() => RunDir::At(r),
        _ => RunDir::Gone,
    })
}

/// The project's file (its own, or a directory's) not allowed that sets or changes the window
/// `name`, where one does: a drain starts no run by it (a rule by use: a window only makes runs
/// wait, until a drain starts them by it). None where the window comes from the user's own
/// levels, what is built in, and files allowed alone. A change held back by the allow rule
/// counts as well: the file is named, and the drain waits for it to be allowed or mended.
pub fn window_not_allowed(c: &crate::config::Config, name: &str) -> Option<PathBuf> {
    use crate::levels::{Kind, Origin};
    let at = format!("queue.windows.{name}");
    let below = format!("{at}.");
    let mine = |k: &str| k == at || k.starts_with(&below);
    let not_allowed = |p: &Path| {
        c.levels
            .files
            .iter()
            .any(|f| f.path == p && f.kind != Kind::User && !f.trusted)
    };
    c.levels
        .origins
        .iter()
        .filter(|(k, _)| mine(k))
        .find_map(|(_, o)| match o {
            Origin::File { path, .. } if not_allowed(path) => Some(path.clone()),
            _ => None,
        })
        .or_else(|| {
            c.levels
                .held
                .iter()
                .find(|h| mine(&h.key) && not_allowed(&h.path))
                .map(|h| h.path.clone())
        })
}

/// What is said of a window a drain will refuse: the file, and what lets it go.
pub fn not_allowed_words(window: &str, file: &Path) -> String {
    format!(
        "the window {window} is set or changed by {}, which is not allowed: a drain starts no run by it; read it, then `lt allow` (its runs stay held meanwhile)",
        file.display()
    )
}

/// A drain under `config` refused where runs are still held under another: the windows of the
/// configuration they were held under start them, and no other's.
pub fn drain_under(state_dir: &Path, config: Option<&str>) -> Result<()> {
    started_under(state_dir, config, "this drain is", "drain them")
}

/// A start of a held run (`lt run --held-run N`, by hand or by a drain) under `config` refused
/// where runs are still held under another, as a drain is: it would read another
/// configuration, and trust its file as named.
pub fn start_under(state_dir: &Path, config: Option<&str>) -> Result<()> {
    started_under(state_dir, config, "this start is", "start them")
}

fn started_under(state_dir: &Path, config: Option<&str>, this: &str, what: &str) -> Result<()> {
    if still_held(state_dir) > 0
        && let Some(was) = held_under(state_dir)
        && was.as_deref() != config
    {
        return Err(Error(format!(
            "this checkout's runs were held under {}, and {this} under {}: {what} under the same",
            says(was.as_deref()),
            says(config)
        )));
    }
    Ok(())
}

/// A hold under `config` (`LINEAR_TIME_CONFIG`'s value, None: unset) checked against the one
/// the checkout's runs still held were held under, and refused where it is another; recorded
/// where none is still held, so one held after the rest have gone sets it anew. Called under
/// [`lock`], with the run added before it is let go.
pub fn hold_under(state_dir: &Path, config: Option<&str>) -> Result<()> {
    if still_held(state_dir) > 0
        && let Some(was) = held_under(state_dir)
    {
        if was.as_deref() != config {
            return Err(Error(format!(
                "this checkout's runs still held were held under {}, and this is under {}: hold it under the same (the windows of one configuration start them), or cancel those first",
                says(was.as_deref()),
                says(config)
            )));
        }
        return Ok(());
    }
    let held = dir_in(state_dir);
    fsutil::make_dir(&held)?;
    let text = serde_json::to_vec(&Under {
        version: VERSION,
        config: config.map(String::from),
    })
    .map_err(|e| Error(e.to_string()))?;
    fsutil::write_by_rename_mode(&held.join(UNDER), &text, 0o600)
}

/// One held run, read. One of a later version is read as far as this lt can (what it shows), and
/// is [`State::Later`] whatever its events say.
pub fn read(state_dir: &Path, id: u64) -> Result<Option<Entry>> {
    let dir = run_dir(&dir_in(state_dir), id)?;
    let Ok(text) = std::fs::read_to_string(dir.join("run.json")) else {
        return Ok(None);
    };
    let at = || dir.join("run.json").display().to_string();
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| Error(format!("{}: {e}", at())))?;
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .and_then(|f| u32::try_from(f).ok())
        .ok_or_else(|| {
            Error(format!(
                "{}: no version of its format this lt can read",
                at()
            ))
        })?;
    let run: Held = if version > VERSION {
        later(&value, id, version)
    } else {
        serde_json::from_value(value).map_err(|e| Error(format!("{}: {e}", at())))?
    };
    if run.id != id {
        return Err(Error(format!(
            "{}: it says it is #{}, in the directory of #{id}: passed over",
            dir.join("run.json").display(),
            run.id
        )));
    }
    let events: Vec<Event> = std::fs::read_to_string(dir.join("events.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    Ok(Some(Entry {
        state: if version > VERSION {
            State::Later(version)
        } else {
            state_of(&events)
        },
        run,
        events,
    }))
}

/// A later version's run as far as this lt reads it: the words it knows, where they are as it
/// knows them, else blank. Never run, planned or written by this lt; only shown.
fn later(v: &serde_json::Value, id: u64, version: u32) -> Held {
    let text = |k: &str| {
        v.get(k)
            .and_then(serde_json::Value::as_str)
            .map(String::from)
    };
    Held {
        version,
        id: v
            .get("id")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(id),
        kind: text("kind"),
        argv: v
            .get("argv")
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
        dir: text("dir").unwrap_or_default(),
        window: text("window").unwrap_or_default(),
        for_: text("for").unwrap_or_default(),
        asker: text("asker"),
        group: text("group"),
        added: v
            .get("added")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0),
        host: text("host").unwrap_or_default(),
        path: None,
        config: None,
        env: BTreeMap::new(),
        notes_sha: text("notes_sha"),
        units: v.get("units").and_then(serde_json::Value::as_f64),
        note: text("note"),
        class: text("class"),
        deferred: v
            .get("deferred")
            .and_then(|d| serde_json::from_value(d.clone()).ok()),
    }
}

/// Every held run there is, by number; one that cannot be read is said and passed over.
pub fn list(state_dir: &Path) -> Result<Vec<Entry>> {
    Ok(list_all(state_dir).0)
}

/// Every held run there is, by number, and the numbers of those half written (a directory
/// with no `run.json`: being written, or its writer stopped). One that cannot be read is said
/// and passed over.
pub fn list_all(state_dir: &Path) -> (Vec<Entry>, Vec<u64>) {
    let mut ids = numbers(&dir_in(state_dir));
    ids.sort_unstable();
    let (mut out, mut half) = (vec![], vec![]);
    for id in ids {
        match read(state_dir, id) {
            Ok(Some(e)) => out.push(e),
            Ok(None) => half.push(id),
            Err(e) => eprintln!("lt: {e}"),
        }
    }
    (out, half)
}

/// How many runs in a checkout's state are still to be done: held, going, or a later lt's
/// (what `lt state remove`, `adopt` and the configuration's record count).
pub fn still_held(state_dir: &Path) -> usize {
    list_all(state_dir)
        .0
        .iter()
        .filter(|e| e.state.still_held())
        .count()
}
