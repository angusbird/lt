// SPDX-License-Identifier: MIT OR Apache-2.0
//! Starting held runs: `lt run --held-run N`, one run started by whoever claims it first, and
//! `lt queue drain`, a window's runs started in their order inside it, `at_once` at a time,
//! each as `lt run --held-run N`.
//!
//! **One starter a run, by its claim.** Whoever starts a held run first makes its claim,
//! `held/N/claim.json` (its process, when that process started, its host, when, and who: the
//! drain of a window, or a person by hand), under the held runs' lock (`held/.lock`), which
//! `cancel` takes too, and as a file linked into place without replacing: so of two starters
//! one alone claims it, and of a cancel and a claim one always sees the other. The one refused
//! starts nothing.
//!
//! **Its history says what came of it.** The starter writes `running` just before the command
//! starts and `group` (its process group) as it has started, then `ended` with its exit. A
//! start that does not reach the command says why in a `left` line: one that can never run
//! where it was held (its directory now `outside` the checkout, or `gone`) is done; one that
//! left the queue unrun (`leave`, `gave-up`), found `until` passed at its turn (`until`), or
//! failed before its command (`failed`, with the error) sets its claim aside
//! (`held/N/claims/K.json`) and is held again. A drain that finds a claim whose process is
//! gone holds the run again where its command never started, and ends it as lost, once, where
//! it did (it may have run), unless the command's group still runs. A claim made on another
//! host is never judged by a process of this one: such a run is left alone, and said so.
//!
//! **What it runs with** is the run's own: its command gets the environment it was held with
//! (`env_for`) over the starter's, given to the command and never set in lt's own; lt reads its
//! own variables (the configuration, the group) as the run had them; the checkout's
//! configuration is read for its root, never found from the run's directory, which is judged
//! inside the checkout before it is entered and again once it has been.
//!
//! **What a drain trusts.** It reads from the project what any use reads, its configuration
//! and its shims' definitions under the allow rule, and nothing else: the command, its
//! directory and its environment are what was held, from the user's own state. A project file
//! that was allowed and has changed since is no agreement: the drain refuses, naming it, and
//! the runs stay held. A drain under another `LINEAR_TIME_CONFIG` than the runs were held
//! under is refused too.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{Entry, State};
use crate::bail;
use crate::clock::{Clock, Form};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::fsutil;
use crate::name::{Name, of};
use crate::queue::window::{Opening, Window};
use crate::timer::Leave;

const CLAIM: &str = "claim.json";
const LOG: &str = "log";
/// The `left` of a start that failed before its command: held again.
const FAILED: &str = "failed";

/// `held/N/claim.json`: who started the run, made once.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Claim {
    pub pid: u32,
    #[serde(default)]
    pub pid_start: Option<u64>,
    pub host: String,
    pub t: f64,
    pub by: String,
    /// Its attempt: the claims already set aside, and one (the `K` of the `claims/K.json` it
    /// will be set aside as). None in a claim made before attempts were numbered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u64>,
    /// Where this attempt's output begins in `held/N/log`: the log's length when a drain's
    /// starter made the claim (a drain sends the run's output there). None for a start by hand,
    /// whose output is not kept, and in a claim made before lt 1.1.1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_from: Option<u64>,
    /// The version of the lt that made it (since 1.1.1); None: an earlier lt's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl Claim {
    /// Whether its process still lives, as recorded (a pid used again is not it).
    pub fn lives(&self) -> bool {
        match self.pid_start {
            Some(was) => fsutil::process_started(self.pid) == Some(was),
            None => fsutil::pid_alive(i64::from(self.pid)),
        }
    }

    /// Whether it still holds the run: its process lives, or it is another host's (never
    /// judged by a process of this one).
    pub fn holds(&self) -> bool {
        self.host != fsutil::hostname() || self.lives()
    }

    /// `pid P on H, by W at T`, as a person reads who holds it.
    fn words(&self, clock: &Clock) -> String {
        format!(
            "pid {} on {}, by {} at {}",
            self.pid,
            self.host,
            by_words(&self.by),
            clock.show(self.t, None)
        )
    }
}

fn run_dir(state: &Path, id: u64) -> Result<PathBuf> {
    super::run_dir(&super::dir_in(state), id)
}

/// A run's claim, where one has been made.
pub fn claim_of(state: &Path, id: u64) -> Option<Claim> {
    let text = std::fs::read_to_string(run_dir(state, id).ok()?.join(CLAIM)).ok()?;
    serde_json::from_str(&text).ok()
}

/// The claim made, as a file linked into place without replacing: false where one is there.
pub(super) fn take_claim(state: &Path, id: u64, claim: &Claim) -> Result<bool> {
    let text = serde_json::to_vec(claim).map_err(|e| Error(e.to_string()))?;
    fsutil::write_new(&run_dir(state, id)?.join(CLAIM), &text)
}

/// The claim set aside, by one that holds the held runs' lock already (`retry`,
/// [`claim_aside_owing`]), so the run can be claimed again: kept as `claims/K.json`, K its
/// attempt (or the next free, where that is taken or it has none), for whoever reads its
/// history.
pub(super) fn claim_aside_under_lock(state: &Path, id: u64) -> Result<()> {
    let dir = run_dir(state, id)?;
    let Ok(text) = std::fs::read(dir.join(CLAIM)) else {
        return Ok(());
    };
    let aside = dir.join("claims");
    fsutil::make_dir(&aside)?;
    let mut k = serde_json::from_slice::<Claim>(&text)
        .ok()
        .and_then(|c| c.attempt)
        .unwrap_or(1);
    while !fsutil::write_new(&aside_at(&dir, k)?, &text)? {
        k += 1;
    }
    fsutil::remove(&dir.join(CLAIM))
}

/// `claims/K.json` in a run's directory.
fn aside_at(dir: &Path, k: u64) -> Result<PathBuf> {
    Ok(Name::<of::Held>::checked(&k.to_string())?.file_in(&dir.join("claims"), ".json"))
}

/// The number the next claim of a run takes, under the held runs' lock: the claims already set
/// aside, and one.
fn next_attempt(state: &Path, id: u64) -> Result<u64> {
    let dir = run_dir(state, id)?;
    let mut k = 1;
    while aside_at(&dir, k)?.exists() {
        k += 1;
    }
    Ok(k)
}

/// A line's other words with its attempt's number, where it has one.
fn with_attempt(mut more: Map<String, Value>, k: Option<u64>) -> Map<String, Value> {
    if let Some(k) = k {
        more.insert("attempt".into(), json!(k));
    }
    more
}

/// Who a run's `by` names, as a person reads it: `hand`, or `drain night` for `drain:night`.
fn by_words(by: &str) -> String {
    by.replacen(':', " ", 1)
}

/// A test's point in a start (debug builds alone, as the record's own kill points are):
/// `LT_TEST_HELD_STOP=<point>` stops the starter dead there, as a kill would;
/// `LT_TEST_HELD_PAUSE=<point>:<file>` makes `<file>.ready` and waits there (a minute at most)
/// until `<file>` is made, so a test can change the world between two steps. The points:
/// `claim` (before the lock), `read` (under it, the state read and the claim not yet taken),
/// `claimed`, `enter` (the directory judged, not yet entered), `ended`; and outside a start,
/// `stopping` (`cancel --running` under the lock, the run read as going, `stopped` not yet
/// written) and `remove-half` (`held --remove-half`, the directory judged, not yet removed). And
/// `LT_TEST_HELD_FAIL=<point>` makes the step there fail, as an error of the system's would.
pub(super) fn test_point(point: &str) -> Result<()> {
    if crate::test_var("LT_TEST_HELD_FAIL").is_some_and(|v| v == point) {
        bail!("a test's failure at {point}");
    }
    if crate::test_var("LT_TEST_HELD_STOP").is_some_and(|v| v == point) {
        std::process::exit(9);
    }
    let Some(v) = crate::test_var("LT_TEST_HELD_PAUSE") else {
        return Ok(());
    };
    let v = v.to_string_lossy().into_owned();
    let Some((at, file)) = v.split_once(':') else {
        return Ok(());
    };
    if at != point {
        return Ok(());
    }
    // write: a test's own file, named by the test, in a debug build alone
    let _ = std::fs::write(format!("{file}.ready"), "");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !std::fs::exists(file).unwrap_or(false) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// `lt run --held-run N [--held-by drain:W]`: the held run started, by its claim; its exit.
pub fn cmd_held_run(id: &str, by: Option<&str>, ask: crate::queue::Ask) -> Result<i32> {
    let c = crate::config::load(true)?;
    if c.queue.held_off {
        bail!("runs are not held here: [queue.held] enabled = false, so none is started");
    }
    let n = super::id_of(id)?;
    let state = crate::state::ensure(&c.root)?;
    super::start_under(&state, super::config_here().as_deref())?;
    let by = by.unwrap_or("hand").to_string();
    test_point("claim")?;
    let (e, k) = claim(&c, &state, n, &by)?;
    test_point("claimed")?;
    // Claimed: whatever stops the start before its command runs is said in the run's history,
    // and the run is held again (or left, where it can never run where it was held).
    let began = Rc::new(Cell::new(false));
    match start_claimed(&c, &state, &e, k, &by, ask, &began) {
        Err(err) if !began.get() => {
            let now = c.clock().map_or(0.0, |k| k.epoch());
            not_started(&c, &state, &e, k, &err.to_string(), now)?;
            Err(err)
        }
        other => other,
    }
}

/// The run claimed for this starter, under the held runs' lock: a run cancelled (or started)
/// first is refused here, and `cancel` refuses one claimed here. The run, and its attempt's
/// number.
fn claim(c: &Config, state: &Path, n: u64, by: &str) -> Result<(Entry, Option<u64>)> {
    let _lock = super::lock(state)?;
    let Some(e) = super::read(state, n)? else {
        bail!("no held run #{n} here (`lt queue held` lists them)");
    };
    if e.state.left_alone() {
        bail!("{} is {}", e.tag(), e.state.alone_words());
    }
    let clock = c.clock()?;
    let claimed = |o: Option<Claim>| {
        format!(
            "{} is claimed{}: one starter a run",
            e.tag(),
            o.map_or_else(String::new, |o| format!(" by {}", o.words(&clock)))
        )
    };
    // Going, or claimed and not yet going: another starter has it.
    if e.state == State::Running || (e.state == State::Held && claim_of(state, n).is_some()) {
        bail!("{}", claimed(claim_of(state, n)));
    }
    if e.state != State::Held {
        bail!(
            "{} is {}: a held run is started once (`lt queue show {n}`)",
            e.tag(),
            e.state.word()
        );
    }
    // Between the state read and the claim taken: the lock is what keeps a cancel out of here.
    test_point("read")?;
    let me = std::process::id();
    let k = next_attempt(state, n)?;
    let mine = Claim {
        pid: me,
        pid_start: fsutil::process_started(me),
        host: fsutil::hostname(),
        t: clock.epoch(),
        by: by.to_string(),
        attempt: Some(k),
        log_from: by
            .starts_with("drain:")
            .then(|| std::fs::metadata(run_dir(state, n).ok()?.join(LOG)).ok())
            .flatten()
            .map(|m| m.len()),
        version: Some(env!("CARGO_PKG_VERSION").to_string()),
    };
    // Two guards, each covering the other: the lock over the read and the claim (which orders a
    // claim against a cancel; the starter's last word, under the same lock, orders the start
    // against it again), and the claim made without replacing (which alone keeps
    // one starter where the lock is not had, an older or a later lt's). With either gone the
    // other still keeps one starter a run (`two_starters_let_go_together_run_it_once` fails only
    // with both gone); `a_cancel_let_in_between_the_read_and_the_claim_waits_then_takes_it_out`
    // pins the lock, and the unit test `a_claim_in_the_way_refuses_another` the claim.
    if !take_claim(state, n, &mine)? {
        bail!("{}", claimed(claim_of(state, n)));
    }
    Ok((e, Some(k)))
}

/// A start that failed after its claim and before its command: said in the run's history
/// (`left`, why `failed`, with the error, closing its attempt `k`) and its claim set aside, so
/// it is held for the next. Where the attempt was stopped meanwhile, its hook runs here.
fn not_started(
    c: &Config,
    state: &Path,
    e: &Entry,
    k: Option<u64>,
    error: &str,
    now: f64,
) -> Result<()> {
    let owed = claim_aside_owing(state, e.run.id, k)?;
    let mut more = Map::new();
    more.insert("why".into(), json!(FAILED));
    more.insert("error".into(), json!(error));
    super::event_with(state, e.run.id, "left", now, None, with_attempt(more, k))?;
    stop_hook(c, state, owed.as_ref(), k);
    Ok(())
}

/// Whether the attempt `k` was stopped before its command: a `stopped` of it in force, and no
/// `running`. Its hook is then owed, as `stopped`, by whoever sets its claim aside.
fn stopped_before_command(e: &Entry, k: Option<u64>) -> bool {
    let lines = super::attempt_lines(&e.events, k);
    k.is_some()
        && lines.iter().any(|ev| ev.event == "stopped")
        && lines.iter().all(|ev| ev.event != "running")
}

/// The claim set aside under the lock, by a starter leaving any way but by its stop (a failure,
/// the queue left, its directory gone): the run as it then stood where this set aside the claim
/// of the attempt `k` and that attempt was stopped before its command, so that its hook is owed
/// here. The stop, written under the same lock, left the hook to the living starter: it runs
/// once, by whoever sets the claim aside.
fn claim_aside_owing(state: &Path, n: u64, k: Option<u64>) -> Result<Option<Entry>> {
    let _lock = super::lock(state)?;
    let mine = claim_of(state, n).is_some_and(|cl| k.is_some() && cl.attempt == k);
    claim_aside_under_lock(state, n)?;
    Ok(super::read(state, n)?.filter(|now| mine && stopped_before_command(now, k)))
}

/// The hook of a stopped attempt, where [`claim_aside_owing`] found it owed.
pub(super) fn stop_hook(c: &Config, state: &Path, owed: Option<&Entry>, k: Option<u64>) {
    if let Some(now) = owed {
        let end = super::hook::End {
            state: "stopped",
            exit: None,
        };
        super::hook::on_end(c, state, now, k, &end);
    }
}

/// The claimed run started: its directory judged and entered, its configuration read, its
/// command run through the queue with the environment it was held with; its exit.
#[expect(
    clippy::too_many_lines,
    reason = "one start in its order: judged, entered, its starter's words and its end, each a step a test pins"
)]
fn start_claimed(
    c: &Config,
    state: &Path,
    e: &Entry,
    attempt: Option<u64>,
    by: &str,
    ask: crate::queue::Ask,
    began: &Rc<Cell<bool>>,
) -> Result<i32> {
    let run = &e.run;
    let dir = match where_to_run(c, state, e, attempt)? {
        Ok(d) => d,
        Err(why) => {
            eprintln!("lt: {why}: not run");
            return Ok(2);
        }
    };
    test_point("enter")?;
    // lt's own variables as the run had them, given once and never set in the process's
    // environment; the checkout's own configuration read for its root under them, never one
    // found from the run's directory.
    // The configuration as recorded beside the runs (a whole path, as checked above), so a
    // relative name held from another directory reads the same file.
    let under = super::held_under(state).unwrap_or_else(|| run.config.clone());
    crate::own_vars_as(
        super::env_for(run, None)
            .into_iter()
            .filter(|(k, _)| k.starts_with("LINEAR_TIME_"))
            .map(|(k, v)| match k.as_str() {
                "LINEAR_TIME_CONFIG" => (k, under.clone()),
                _ => (k, v),
            })
            .collect(),
    );
    let conf = crate::config::load_at(&c.root, true)?;
    let real_root =
        std::fs::canonicalize(&conf.root).map_err(|x| crate::error::io(&conf.root, &x))?;
    std::env::set_current_dir(&dir).map_err(|x| crate::error::io(&dir, &x))?;
    // Judged again where it now stands: a part of its path made a link between the judging and
    // the entering is caught here.
    if !stands_inside(&real_root) {
        let why = leave_for_good(c, state, e, attempt, "outside", true)?;
        eprintln!("lt: {why}: not run");
        return Ok(2);
    }
    let mut t = starter_timer(conf, run, ask)?;
    let now = t.clock.epoch();
    t.held = record_words(c, e, now);
    t.starter.env = super::env_for(run, Some(&state.join("shims")));
    // A drain's run starts inside the opening it was claimed in, or not at all: `until` is read
    // again at its turn, however long it waited in the queue (and the opening is the one going
    // at its claim, or the last one before it where its claim came late). One started by hand
    // starts when asked.
    let claimed_at = claim_of(state, run.id).map_or(now, |cl| cl.t);
    let opening = by
        .strip_prefix("drain:")
        .and_then(|_| t.config.queue.windows.get(&run.window))
        .and_then(|w| {
            w.opening(&t.clock, claimed_at)
                .filter(|o| o.open <= claimed_at)
                .or_else(|| passed(w, &t.clock, claimed_at))
        });
    let n = run.id;
    // Its window's keeper, as its command starts: it watches this starter, so it ends with it.
    let keep = super::awake::wanted(&t.config, &run.window);
    t.starter.before = Some(super::awake::after(
        last_word(
            &t.clock,
            state,
            (n, attempt),
            by,
            opening.map(|o| o.until),
            real_root,
            Rc::clone(began),
        ),
        (n, state),
        keep,
    ));
    let at = state.to_path_buf();
    t.starter.taken_out = Some(Box::new(move || out_why(&at, n, attempt)));
    let (clock, at) = (t.clock.clone(), state.to_path_buf());
    t.starter.group = Some(Box::new(move |pgid, pgid_start| {
        let mut more = Map::new();
        more.insert("pgid".into(), json!(pgid));
        more.insert("pgid_start".into(), json!(pgid_start));
        let _ = super::event_with(
            &at,
            n,
            "group",
            clock.epoch(),
            None,
            with_attempt(more, attempt),
        );
    }));
    let began_at = Instant::now();
    let code = t.run(
        run.kind.as_deref(),
        &run.argv,
        run.units,
        run.note.as_deref(),
        crate::timer::Speech::Stdout,
    );
    if let Some(left) = t.starter.left.take() {
        left_unrun(c, state, e, attempt, &left, opening, t.clock.epoch())?;
        return Ok(code);
    }
    let mut more = Map::new();
    more.insert("exit".into(), json!(code));
    more.insert(
        "minutes".into(),
        json!((began_at.elapsed().as_secs_f64() / 60.0 * 1000.0).round() / 1000.0),
    );
    super::event_with(
        state,
        n,
        "ended",
        t.clock.epoch(),
        None,
        with_attempt(more, attempt),
    )?;
    test_point("ended")?;
    ended_hook(c, state, e, attempt, code);
    Ok(code)
}

/// The hook of an attempt its starter ended: `stopped` where a `cancel --running` came first.
fn ended_hook(c: &Config, state: &Path, e: &Entry, attempt: Option<u64>, code: i32) {
    let stopped = super::read(state, e.run.id)
        .ok()
        .flatten()
        .is_some_and(|now| {
            super::attempt_lines(&now.events, attempt)
                .iter()
                .any(|ev| ev.event == "stopped")
        });
    let end = super::hook::End {
        state: if stopped { "stopped" } else { "ended" },
        exit: Some(i64::from(code)),
    };
    super::hook::on_end(c, state, e, attempt, &end);
}

/// What the record's lines of a held run keep of it: its number, window, how long it was held
/// (since it was last held: its newest `held` or `retried`) and what it is for, redacted.
/// The timer a held run starts by: queued as its starter asks, in the class it named where it
/// named one, and never deferred (its class's `defer` held it already).
fn starter_timer(
    conf: Config,
    run: &super::Held,
    ask: crate::queue::Ask,
) -> Result<crate::timer::Timer> {
    let ask = start_ask(run, ask, &conf.queue);
    let mut t = crate::timer::Timer::new(conf)?;
    t.queue_ask = ask;
    t.defer.off = Some(crate::queue::OFF_HELD);
    Ok(t)
}

/// What a held run's start asks of the queue, over its starter's own ask (a drain's `--queue`):
/// the class it named, where it named one, and its own group, else the configuration's
/// `[queue] group`; never a reader's `LINEAR_TIME_GROUP`, which its start does not have. The one
/// ask the start and its window's plan (`commands::placed`) both make.
pub(super) fn start_ask(
    run: &super::Held,
    mut ask: crate::queue::Ask,
    queues: &crate::queue::Queues,
) -> crate::queue::Ask {
    if let Some(k) = &run.class {
        ask.sel = Some(crate::queue::Sel::Class(k.clone()));
    }
    if ask.group.is_none() {
        ask.group = run.group.clone().or_else(|| queues.default.group.clone());
    }
    ask
}

/// A held run's kind as the record's lines name it: its kind, else its command's call, as a
/// run with no kind is named.
fn record_kind(c: &Config, run: &super::Held) -> Value {
    match &run.kind {
        Some(k) => json!(k),
        None => crate::timer::Timer::new(c.clone())
            .map_or(Value::Null, |t| json!(t.signature(&run.argv).0)),
    }
}

fn record_words(c: &Config, e: &Entry, now: f64) -> Map<String, Value> {
    let run = &e.run;
    let mut held = Map::new();
    held.insert("held".into(), json!(run.id));
    held.insert("window".into(), json!(run.window));
    held.insert(
        "held_minutes".into(),
        json!(((now - e.held_since()) / 60.0 * 10.0).round() / 10.0),
    );
    held.insert(
        "for".into(),
        json!(crate::timer::log::redact_words(&run.for_, &c.log.redact)),
    );
    if let Some(sha) = &run.notes_sha {
        held.insert("notes_sha".into(), json!(sha));
    }
    held
}

/// A run that left without its command running, as its history keeps it: for good where its
/// directory now leads outside (its `left` line is the timer's, written as it left); else held
/// again, its claim set aside, with the opening it left in where a drain started it.
fn left_unrun(
    c: &Config,
    state: &Path,
    e: &Entry,
    k: Option<u64>,
    left: &Leave,
    opening: Option<Opening>,
    now: f64,
) -> Result<()> {
    if left.why == "outside" {
        let why = leave_for_good(c, state, e, k, "outside", false)?;
        eprintln!("lt: {why}: not run");
        return Ok(());
    }
    // Cancelled, or this attempt stopped, while it waited: the cancel's line says what came of
    // it, so none is written here (an earlier lt reads the run as that line left it); its claim
    // set aside, and a stop's hook run, since this attempt is over, by whoever sets the claim
    // aside, once.
    if matches!(left.why, "cancelled" | "stopped") {
        // Its own claim alone: never a later starter's, made once this attempt was over.
        let mine = {
            let _lock = super::lock(state)?;
            let mine = claim_of(state, e.run.id).is_some_and(|cl| cl.pid == std::process::id());
            if mine {
                claim_aside_under_lock(state, e.run.id)?;
            }
            mine
        };
        eprintln!(
            "lt: {} was {} before its command started: not run",
            e.tag(),
            left.why
        );
        if left.why == "stopped"
            && mine
            && let Some(now) = super::read(state, e.run.id)?
        {
            let end = super::hook::End {
                state: "stopped",
                exit: None,
            };
            super::hook::on_end(c, state, &now, k, &end);
        }
        return Ok(());
    }
    let owed = claim_aside_owing(state, e.run.id, k)?;
    let mut more = Map::new();
    more.insert("why".into(), json!(left.why));
    if let Some(o) = opening {
        more.insert("opening".into(), json!(o.open));
    }
    if let Some(err) = &left.error {
        more.insert("error".into(), json!(err));
    }
    super::event_with(state, e.run.id, "left", now, None, with_attempt(more, k))?;
    stop_hook(c, state, owed.as_ref(), k);
    eprintln!(
        "lt: {} left the queue unrun ({}): held for the next opening",
        e.tag(),
        left.why
    );
    Ok(())
}

/// Why a start must not go on, where its run says so: cancelled, or this very attempt stopped
/// while its starter waited (`lt queue cancel N`, with or without `--running`), or closed by a
/// `retried` since (which makes a new attempt, which only a new claim may start: this starter
/// leaves). Read from the lines in force ([`super::in_force`]) and, for a cancel, only those
/// since the `retried` that made this attempt: nothing written before that retry counts
/// against the attempt after it.
fn out_why(state: &Path, n: u64, attempt: Option<u64>) -> Option<&'static str> {
    let e = super::read(state, n).ok().flatten()?;
    let Some(k) = attempt else {
        return match e.state {
            State::Cancelled => Some("cancelled"),
            State::Stopped => Some("stopped"),
            _ => None,
        };
    };
    let lines = super::in_force(&e.events);
    let since = lines
        .iter()
        .rposition(|ev| ev.event == "retried" && super::attempt_of(ev).is_none_or(|j| j < k))
        .map_or(0, |i| i + 1);
    if lines[since..].iter().any(|ev| ev.event == "cancelled") {
        return Some("cancelled");
    }
    let closed = lines[since..]
        .iter()
        .any(|ev| ev.event == "stopped" && super::attempt_of(ev).is_none_or(|j| j == k))
        || lines
            .iter()
            .any(|ev| ev.event == "retried" && super::attempt_of(ev).is_some_and(|j| j >= k));
    closed.then_some("stopped")
}

/// The starter's last word, asked as the run's turn comes, just before its command starts: a
/// drain's run whose window's `until` has passed leaves unrun (held for the next opening); one
/// whose directory now resolves outside the checkout leaves for good; else `running` is written
/// (with the estimate the run starts with)
/// (and `began` set, so a failure after it is not said to be before the command), with the run's
/// number and its attempt's.
fn last_word(
    clock: &Clock,
    state: &Path,
    (n, attempt): (u64, Option<u64>),
    by: &str,
    until: Option<f64>,
    real_root: PathBuf,
    began: Rc<Cell<bool>>,
) -> crate::timer::LastWord {
    let (clock, at, who) = (clock.clone(), state.to_path_buf(), by_words(by));
    Box::new(move |estimated: Option<&crate::timer::Estimate>| {
        let failed = |err: Error| {
            Some(Leave {
                why: FAILED,
                code: 1,
                error: Some(err.to_string()),
            })
        };
        // Under the held runs' lock, which `cancel` writes under: a cancel or a stop of this
        // start is read here, or comes after `running` and finds the run going. Taken holding no
        // queue's lock (the turn is a ticket): see `take_out_starting` for the order.
        let _lock = match super::lock(&at) {
            Ok(l) => l,
            Err(err) => return failed(err),
        };
        if let Err(err) = test_point("last-word") {
            return failed(err);
        }
        if let Some(why) = out_why(&at, n, attempt) {
            return Some(Leave {
                why,
                code: crate::queue::TAKEN_OUT,
                error: None,
            });
        }
        if until.is_some_and(|u| clock.epoch() > u) {
            return Some(Leave::again("until"));
        }
        if !stands_inside(&real_root) {
            return Some(Leave {
                why: "outside",
                code: 2,
                error: None,
            });
        }
        let mut more = Map::new();
        more.insert("pid".into(), json!(std::process::id()));
        // The estimate it starts with, kept with the start: what `mine` and `summary` read, and
        // what it is borrowed from, where it is.
        if let Some(e) = estimated {
            more.insert("estimated".into(), json!(e.minutes));
            if let Some(b) = &e.borrowed {
                more.insert("borrowing".into(), json!(b));
            }
        }
        let more = with_attempt(more, attempt);
        if let Err(err) = super::event_with(&at, n, "running", clock.epoch(), Some(&who), more) {
            return failed(err);
        }
        began.set(true);
        None
    })
}

/// Whether the working directory, as the system resolves it, lies under the root's own
/// resolved path.
fn stands_inside(real_root: &Path) -> bool {
    std::env::current_dir().is_ok_and(|here| here.starts_with(real_root))
}

/// Where a held run would run now, or why it will not: a directory that leads out of the
/// checkout, or is gone, ends the run (`left`, why `outside` or `gone`), so it is not tried at
/// every opening; a person holds it again from where it should run.
fn where_to_run(
    c: &Config,
    state: &Path,
    e: &Entry,
    k: Option<u64>,
) -> Result<std::result::Result<PathBuf, String>> {
    let why = match super::run_dir_of(&c.root, &e.run)? {
        super::RunDir::At(d) => return Ok(Ok(d)),
        super::RunDir::Outside => "outside",
        super::RunDir::Gone => "gone",
    };
    Ok(Err(leave_for_good(c, state, e, k, why, true)?))
}

/// A run that can never run where it was held, ended (`left`, why `outside` or `gone`, in its
/// history and the record, of the attempt `k` where a starter found it); what is said of it.
fn leave_for_good(
    c: &Config,
    state: &Path,
    e: &Entry,
    k: Option<u64>,
    why: &str,
    line: bool,
) -> Result<String> {
    let words = if why == "gone" {
        "is gone"
    } else {
        "now leads outside the project"
    };
    // An attempt stopped before its command stays stopped (its `left` is not in force after the
    // stop), and its hook is owed, as `stopped`, by whoever sets its claim aside: here, where it
    // is this attempt's, so no drain finds it after and runs the hook again.
    let (stopped, owed) = {
        let _lock = super::lock(state)?;
        let now = super::read(state, e.run.id)?;
        let stopped = now.as_ref().is_some_and(|x| stopped_before_command(x, k));
        let mine = stopped && claim_of(state, e.run.id).is_some_and(|cl| cl.attempt == k);
        if mine {
            claim_aside_under_lock(state, e.run.id)?;
        }
        (stopped, now.filter(|_| mine))
    };
    let now = c.clock()?.epoch();
    let mut more = Map::new();
    more.insert("why".into(), json!(why));
    super::event_with(state, e.run.id, "left", now, None, with_attempt(more, k))?;
    if line {
        let line = json!({"event": "left", "kind": record_kind(c, &e.run), "class": Value::Null, "group": e.run.group,
            "why": why, "waited_minutes": ((now - e.held_since()) / 60.0 * 100.0).round() / 100.0,
            "t": (now * 10.0).round() / 10.0, "held": e.run.id, "window": e.run.window});
        crate::timer::Timer::new(c.clone())?.append(&line, "starts")?;
    }
    if stopped {
        stop_hook(c, state, owed.as_ref(), k);
    } else {
        let end = super::hook::End {
            state: "left",
            exit: None,
        };
        super::hook::on_end(c, state, e, k, &end);
    }
    Ok(format!(
        "{} left: its directory {} {words}; hold it again from where it should run",
        e.tag(),
        e.run.dir
    ))
}

/// `lt queue log N`: a held run's output as its drain kept it (`held/N/log`), one attempt at a
/// time: the last by default (and which it is, on standard error, where there are more),
/// `--attempt K` one, `--all` each headed by its number. Each attempt's output begins where its
/// claim says (`log_from`) and ends where the next kept one begins. A log whose claims say no
/// beginning (kept before lt 1.1.1) is printed whole, and that is said where it holds more than
/// one attempt.
pub fn cmd_log(c: &Config, id: &str, attempt: Option<u64>, all: bool) -> Result<()> {
    use std::io::Write;
    let n = super::id_of(id)?;
    let dir = run_dir(&c.state_dir, n)?;
    let Ok(bytes) = std::fs::read(dir.join(LOG)) else {
        match claim_of(&c.state_dir, n) {
            Some(cl) if cl.by == "hand" => bail!(
                "#{n} was started by hand at {} (pid {}): its output went where it was started, and is not kept",
                c.clock()?.show(cl.t, Some(Form::Datetime)),
                cl.pid
            ),
            _ => bail!(
                "#{n} has no output kept: a drain keeps a run's output; one started by hand writes it where it was started"
            ),
        }
    };
    let claims = claims_of(&dir);
    // Each kept attempt's number, where its output begins, and when it was claimed.
    let kept: Vec<(u64, usize, f64)> = claims
        .iter()
        .filter_map(|cl| Some((cl.attempt?, usize::try_from(cl.log_from?).ok()?, cl.t)))
        .filter(|(_, from, _)| *from <= bytes.len())
        .collect();
    let out = &mut std::io::stdout();
    if kept.is_empty() {
        if attempt.is_some() {
            bail!(
                "#{n}'s log was kept before lt 1.1.1, which did not tell its attempts apart: `lt queue log {n}` prints it whole"
            );
        }
        if claims.len() > 1 {
            eprintln!(
                "lt: #{n}'s log was kept before lt 1.1.1: its {} attempts are not told apart, and all of it follows",
                claims.len()
            );
        }
        let _ = out.write_all(&bytes);
        return Ok(());
    }
    let range = |i: usize| {
        let end = kept.get(i + 1).map_or(bytes.len(), |next| next.1);
        &bytes[kept[i].1..end.max(kept[i].1)]
    };
    let clock = c.clock()?;
    if all {
        if kept[0].1 > 0 {
            let _ = writeln!(out, "--- before attempts were told apart");
            let _ = out.write_all(&bytes[..kept[0].1]);
        }
        for (i, (k, _, t)) in kept.iter().enumerate() {
            let _ = writeln!(out, "--- attempt {k}, claimed {}", clock.show(*t, None));
            let _ = out.write_all(range(i));
        }
        return Ok(());
    }
    let i = match attempt {
        None => kept.len() - 1,
        Some(k) => kept.iter().position(|(a, _, _)| *a == k).ok_or_else(|| {
            // An attempt kept before lt 1.1.1 is in the log, before the first told apart.
            if k < kept[0].0 && kept[0].1 > 0 {
                return Error(format!(
                    "#{n}'s attempt {k} was kept before lt 1.1.1, which did not tell attempts apart: `lt queue log {n} --all` shows it first, before attempt {}",
                    kept[0].0
                ));
            }
            Error(format!(
                "#{n} has no output kept of attempt {k}: attempts kept: {}",
                kept.iter()
                    .map(|(a, _, _)| a.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?,
    };
    // How many attempts the run has, by its claims: those started by hand keep no output.
    let latest = claims.iter().filter_map(|cl| cl.attempt).max().unwrap_or(0);
    if attempt.is_none() && (kept.len() > 1 || latest > kept[i].0) {
        let of = if latest > kept[i].0 {
            format!(
                ", the last a drain kept (attempt {latest} was started by hand: its output went where it was started)"
            )
        } else {
            format!(" of {latest}")
        };
        eprintln!(
            "lt: #{n}'s attempt {}{of} (`--attempt K` for another, `--all` for every one)",
            kept[i].0
        );
    }
    let _ = out.write_all(range(i));
    Ok(())
}

/// A run's claims, the one in place and those set aside, in the order of their attempts (one
/// with no number first).
fn claims_of(dir: &Path) -> Vec<Claim> {
    let read = |p: PathBuf| {
        std::fs::read(p)
            .ok()
            .and_then(|t| serde_json::from_slice::<Claim>(&t).ok())
    };
    let mut out: Vec<Claim> = std::fs::read_dir(dir.join("claims"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| read(f.path()))
        .collect();
    out.extend(read(dir.join(CLAIM)));
    out.sort_by_key(|c| c.attempt);
    out
}

/// A project file allowed and changed since: no agreement to drain under.
pub(super) fn changed_since_allowed(c: &Config) -> Result<()> {
    if let Some(f) = c.levels.files.iter().find(|f| f.changed_since_allowed) {
        bail!(
            "{} has changed since it was allowed, so its runs are not drained under it: read it, then `lt allow` (they stay held meanwhile)",
            f.path.display()
        );
    }
    Ok(())
}

/// What came of draining one window.
enum Drained {
    /// Drained; whether a run failed.
    Done(bool),
    /// Another drain holds it: its pid, as it wrote it.
    Held(String),
}

/// `lt queue drain [--window W]`: each window's held runs (or the one named), started in
/// their order inside it; 1 where a run failed. A window another drain holds is refused where
/// it was named, and passed over, said, where every window is drained.
pub fn cmd_drain(c: &Config, only: Option<&str>) -> Result<i32> {
    if c.queue.held_off {
        bail!("runs are not held here: [queue.held] enabled = false, so none is drained");
    }
    let state = crate::state::ensure(&c.root)?;
    super::drain_under(&state, super::config_here().as_deref())?;
    changed_since_allowed(c)?;
    if let Some(f) = super::hook::held_back(c) {
        eprintln!("lt: {}", super::hook::held_back_words(f));
    }
    let clock = c.clock()?;
    let ws: Vec<&Window> = match only {
        Some(_) => vec![super::commands::window(c, only)?],
        None => c.queue.windows.values().collect(),
    };
    let mut failed = false;
    for w in ws {
        // A window a file not allowed sets or changes starts nothing: refused where it was
        // named, said and counted as failed where every window is drained.
        if let Some(f) = super::window_not_allowed(c, &w.name) {
            let why = super::not_allowed_words(&w.name, &f);
            if only.is_some() {
                bail!("{why}");
            }
            eprintln!("lt: {why}");
            failed = true;
            continue;
        }
        match drain_window(c, &state, w, &clock)? {
            Drained::Done(f) => failed |= f,
            Drained::Held(pid) if only.is_some() => {
                bail!(
                    "the window {} is being drained by pid {pid}: one drain a window",
                    w.name
                );
            }
            Drained::Held(pid) => eprintln!(
                "lt: skipped the window {}: it is being drained by pid {pid}",
                w.name
            ),
        }
    }
    Ok(i32::from(failed))
}

/// The latest opening of `w` that has ended (its `until` passed) by `now`, within the week.
pub(super) fn passed(w: &Window, clock: &Clock, now: f64) -> Option<Opening> {
    (1..=8)
        .filter_map(|d| w.opening(clock, now - f64::from(d) * 86_400.0))
        .filter(|o| o.until <= now)
        .max_by(|a, b| a.until.total_cmp(&b.until))
}

/// Whether a held run left the queue unrun in this opening, by a drain's start (`until`,
/// `leave`, `gave-up`): it waits for the next opening, and no drain of this one starts it.
pub(super) fn left_in(e: &Entry, o: Opening) -> bool {
    let opening = json!(o.open);
    e.events.last().is_some_and(|ev| {
        ev.event == "left"
            && ev.more.get("why").and_then(Value::as_str) != Some(FAILED)
            && ev.more.get("opening") == Some(&opening)
    })
}

/// A run whose starter is gone, as a drain finds it: one whose command never started is held
/// again (its claim set aside, `left` why `failed`), so it runs once; one whose command started
/// and has no `ended` is left alone while its process group still runs, and ended as lost,
/// once, after (it may have run, so it is never run again).
fn settle_gone(c: &Config, state: &Path, e: &Entry, cl: &Claim, now: f64) -> Result<()> {
    if e.state != State::Running {
        let why = format!(
            "its starter (pid {}) was gone before the command started",
            cl.pid
        );
        not_started(c, state, e, cl.attempt, &why, now)?;
        println!("{}: {why}: held again", e.tag());
        return Ok(());
    }
    // Its attempt's own group alone: an earlier attempt's, still there, is not this one's.
    if let Some((p, was)) = super::current_group(&e.events)
        && fsutil::group_lives(p, was)
    {
        println!(
            "{}: its starter is gone; its command still runs (group {p}): left alone",
            e.tag()
        );
        return Ok(());
    }
    let mut more = Map::new();
    more.insert("exit".into(), Value::Null);
    more.insert("lost".into(), json!(true));
    let more = with_attempt(more, cl.attempt);
    super::event_with(state, e.run.id, "ended", now, None, more)?;
    println!(
        "{} ended as lost: its starter (pid {}) is gone; it is not started again",
        e.tag(),
        cl.pid
    );
    let end = super::hook::End {
        state: "lost",
        exit: None,
    };
    super::hook::on_end(c, state, e, cl.attempt, &end);
    Ok(())
}

/// The hook of an attempt stopped before its command whose starter died before it could run
/// it (it was alive when the stop was written, so the stop left the hook to it): run here, once,
/// by whoever sets the dead starter's claim aside under the lock. Called by a drain of the
/// run's window, and by `retry` ([`missed_under_lock`], once it holds the run again); a claim of
/// another host, or a living starter, is left alone.
pub(super) fn hook_if_missed(c: &Config, state: &Path, e: &Entry) -> Result<()> {
    if e.state != State::Stopped {
        return Ok(());
    }
    let taken = {
        let _lock = super::lock(state)?;
        missed_under_lock(state, e.run.id)?
    };
    stop_hook(
        c,
        state,
        taken.as_ref().map(|t| &t.0),
        taken.as_ref().and_then(|t| t.1),
    );
    Ok(())
}

/// Under the held runs' lock: where the run is stopped before its command and its claim is a
/// dead starter's of this host, that claim set aside; the run as it stood and the attempt, whose
/// hook ([`stop_hook`]) is then owed by the caller, run once the lock is let go.
pub(super) fn missed_under_lock(state: &Path, n: u64) -> Result<Option<(Entry, Option<u64>)>> {
    let Some(cl) = claim_of(state, n) else {
        return Ok(None);
    };
    let Some(now) = super::read(state, n)? else {
        return Ok(None);
    };
    if now.state != State::Stopped
        || cl.host != fsutil::hostname()
        || cl.lives()
        || !stopped_before_command(&now, cl.attempt)
    {
        return Ok(None);
    }
    claim_aside_under_lock(state, n)?;
    Ok(Some((now, cl.attempt)))
}

/// One window drained under its lock.
fn drain_window(c: &Config, state: &Path, w: &Window, clock: &Clock) -> Result<Drained> {
    let drains = super::dir_in(state).join("drain");
    fsutil::make_dir(&drains)?;
    let name = Name::<of::Window>::checked(&w.name)?;
    let lock_at = name.file_in(&drains, ".lock");
    let pid_at = name.file_in(&drains, ".pid");
    let Some(_lock) = fsutil::Lock::take(&lock_at, Duration::ZERO)? else {
        let pid = std::fs::read_to_string(&pid_at).unwrap_or_default();
        return Ok(Drained::Held(pid.trim().to_string()));
    };
    fsutil::write_by_rename(&pid_at, std::process::id().to_string().as_bytes())?;
    let now = clock.epoch();
    let mine = |e: &Entry| e.run.window == w.name;
    let mut alone = vec![];
    // Runs claimed and not ended: going, starting, lost, or another host's.
    for e in super::list(state)?.iter().filter(|e| mine(e)) {
        if e.state.left_alone() {
            alone.push(format!("left alone: {} ({})", e.tag(), e.state.word()));
            continue;
        }
        if e.state == State::Stopped {
            hook_if_missed(c, state, e)?;
            continue;
        }
        if !matches!(e.state, State::Held | State::Running) {
            continue;
        }
        let Some(cl) = claim_of(state, e.run.id) else {
            continue;
        };
        if cl.host != fsutil::hostname() {
            alone.push(format!(
                "{} is claimed on {}: left alone here",
                e.tag(),
                cl.host
            ));
        } else if !cl.lives() {
            settle_gone(c, state, e, &cl, now)?;
        }
    }
    let startable = |state: &Path| -> Result<Vec<Entry>> {
        Ok(super::list(state)?
            .into_iter()
            .filter(|e| mine(e) && e.state == State::Held && claim_of(state, e.run.id).is_none())
            .collect())
    };
    let going_now = w.opening(clock, now).filter(|o| o.open <= now);
    let mut failed = false;
    match going_now {
        None => {
            if let Some(prev) = passed(w, clock, now) {
                for e in startable(state)?
                    .iter()
                    .filter(|e| e.held_since() < prev.until)
                {
                    left_until(c, state, e, prev, now)?;
                }
            }
            if let Some(next) = w.opening(clock, now) {
                println!(
                    "the window {} opens {}: nothing started",
                    w.name,
                    clock.show(next.open, None)
                );
            }
        }
        Some(o) => failed = run_window(c, state, w, clock, o)?,
    }
    for l in alone {
        println!("{l}");
    }
    Ok(Drained::Done(failed))
}

/// What came of one run the drain started, read from its history once its starter has
/// exited, said; whether it failed. A run another starter claimed meanwhile was not started
/// here, and is no failure; one that left the queue unrun is held for the next opening.
fn said_after(
    c: &Config,
    state: &Path,
    id: u64,
    child: u32,
    code: i32,
    took: Duration,
    clock: &Clock,
) -> Result<bool> {
    let Some(e) = super::read(state, id)? else {
        println!("#{id} is gone from the held runs");
        return Ok(true);
    };
    // Its hook's failure, which its starter said only to the run's log.
    if let Some(w) = super::hook::said_after(state, &e) {
        eprintln!("lt: {w}");
    }
    let cl = claim_of(state, id);
    // The claim this drain's child made, still in place or set aside since (a retry, say).
    let Some(mine) = claim_by(state, id, child) else {
        if let Some(cl) = cl.as_ref().filter(|cl| cl.pid != child) {
            println!("{} not started: claimed by {}", e.tag(), cl.words(clock));
            return Ok(false);
        }
        println!("{} not started: exit {code}", e.tag());
        return Ok(true);
    };
    // Cancelled while it waited its turn: no failure of the drain's.
    if e.state == State::Cancelled {
        println!("{} cancelled before its command started", e.tag());
        return Ok(false);
    }
    // What its attempt wrote, and nothing of another's.
    let lines = super::attempt_lines(&e.events, mine.attempt);
    // Stopped by a person while it ran (`cancel --running`), before its end: said, and no
    // failure of the drain's. A stop written after the attempt's `ended` is history.
    let ended_at = lines.iter().position(|ev| ev.event == "ended");
    if let Some((_, stop)) = lines
        .iter()
        .enumerate()
        .rfind(|(i, ev)| ev.event == "stopped" && ended_at.is_none_or(|j| *i < j))
    {
        println!(
            "{} stopped{}{}",
            e.tag(),
            stop.by
                .as_deref()
                .map_or_else(String::new, |b| format!(" by {b}")),
            if lines.iter().any(|ev| ev.event == "running") {
                ""
            } else {
                " before its command started"
            }
        );
        return Ok(false);
    }
    let last = lines
        .iter()
        .rev()
        .find(|ev| ev.event != "group" && ev.event != "stopped")
        .copied();
    let why = last
        .filter(|ev| ev.event == "left")
        .and_then(|ev| ev.more.get("why"))
        .and_then(Value::as_str);
    match (last.map(|ev| ev.event.as_str()), why) {
        (Some("ended"), _) => {
            let exit = last
                .and_then(|ev| ev.more.get("exit"))
                .and_then(Value::as_i64)
                .unwrap_or(i64::from(code));
            println!(
                "{} ended {}: exit {exit}, took {}",
                e.tag(),
                clock.show(clock.epoch(), None),
                crate::clock::duration(took.as_secs_f64() / 60.0, false)
            );
            Ok(exit != 0)
        }
        (Some("left"), Some(FAILED)) => {
            let error = last
                .and_then(|ev| ev.more.get("error"))
                .and_then(Value::as_str)
                .unwrap_or("");
            println!("{} not started: {error}; held for the next start", e.tag());
            Ok(true)
        }
        (Some("left"), Some(w)) if super::AGAIN.contains(&w) => {
            println!(
                "{} left the queue unrun ({w}): held for the next opening",
                e.tag()
            );
            Ok(false)
        }
        (Some("left"), Some(w)) => {
            println!(
                "{} left ({w}): it is not run (`lt queue show {id}`)",
                e.tag()
            );
            Ok(true)
        }
        _ => {
            // Its starter exited without a word in the history (killed, say).
            if let Some(cl) = cl.filter(|cl| cl.pid == child && !cl.holds()) {
                settle_gone(c, state, &e, &cl, clock.epoch())?;
            } else {
                println!("{} not started: exit {code}", e.tag());
            }
            Ok(true)
        }
    }
}

/// The claim the process `pid` of this host made of a run: its claim, or one set aside since.
fn claim_by(state: &Path, id: u64, pid: u32) -> Option<Claim> {
    let here = fsutil::hostname();
    let mine = |c: &Claim| c.pid == pid && c.host == here;
    if let Some(c) = claim_of(state, id).filter(mine) {
        return Some(c);
    }
    let aside = run_dir(state, id).ok()?.join("claims");
    std::fs::read_dir(aside)
        .ok()?
        .flatten()
        .filter_map(|f| std::fs::read(f.path()).ok())
        .filter_map(|t| serde_json::from_slice::<Claim>(&t).ok())
        .filter(mine)
        .max_by_key(|c| c.attempt)
}

/// The window's runs started in their order, `at_once` at a time, until none is left or
/// `until` passes; whether one failed. Past `until`, each run still held is said and keeps one
/// `left` for the opening.
fn run_window(
    conf: &Config,
    state: &Path,
    w: &Window,
    clock: &Clock,
    open: Opening,
) -> Result<bool> {
    let lanes = usize::try_from(w.at_once.max(1)).unwrap_or(1);
    let exe = std::env::current_exe().map_err(|e| Error(format!("this lt's own path: {e}")))?;
    let mut going: Vec<(Entry, Child, Instant)> = vec![];
    let mut failed = false;
    let mut started: Vec<u64> = vec![];
    loop {
        // Those ended, said.
        let mut i = 0;
        while i < going.len() {
            if let Ok(Some(st)) = going[i].1.try_wait() {
                let (e, child, began) = going.remove(i);
                let code = st.code().unwrap_or_else(|| {
                    use std::os::unix::process::ExitStatusExt;
                    128 + st.signal().unwrap_or(0)
                });
                failed |= said_after(
                    conf,
                    state,
                    e.run.id,
                    child.id(),
                    code,
                    began.elapsed(),
                    clock,
                )?;
            } else {
                i += 1;
            }
        }
        let now = clock.epoch();
        if going.len() < lanes && now <= open.until {
            // Read again before each start: a run held or cancelled meanwhile is seen.
            let next = super::list(state)?.into_iter().find(|e| {
                e.run.window == w.name
                    && e.state == State::Held
                    && !started.contains(&e.run.id)
                    && claim_of(state, e.run.id).is_none()
                    && !left_in(e, open)
            });
            if let Some(e) = next {
                if let Err(why) = where_to_run(conf, state, &e, None)? {
                    println!("{why}");
                    started.push(e.run.id);
                    continue;
                }
                let log = fsutil::open_append(&run_dir(state, e.run.id)?.join(LOG))?;
                let err = log.try_clone().map_err(|x| Error(x.to_string()))?;
                let child = Command::new(&exe)
                    .args([
                        "run",
                        "--queue",
                        "--held-run",
                        &e.run.id.to_string(),
                        "--held-by",
                        &format!("drain:{}", w.name),
                    ])
                    .current_dir(&conf.root)
                    .stdin(Stdio::null())
                    .stdout(log)
                    .stderr(err)
                    .spawn()
                    .map_err(|x| Error(format!("{} not started: {x}", e.tag())))?;
                println!(
                    "{} {} started {}",
                    e.tag(),
                    e.run.kind_words(),
                    clock.show(now, None)
                );
                started.push(e.run.id);
                going.push((e, child, Instant::now()));
                continue;
            }
        }
        if going.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Past `until` with runs left: each said, and kept once for this opening.
    let now = clock.epoch();
    if now > open.until {
        for e in super::list(state)?
            .iter()
            .filter(|e| e.run.window == w.name && e.state == State::Held)
            .filter(|e| claim_of(state, e.run.id).is_none())
        {
            left_until(conf, state, e, open, now)?;
        }
    }
    Ok(failed)
}

/// A run its window's `until` passed while it was held: said, and one `left` line (and event)
/// for that opening, however often it is said; none where it already left in that opening.
fn left_until(c: &Config, state: &Path, e: &Entry, prev: Opening, now: f64) -> Result<()> {
    println!("left for the next opening: {} (until passed)", e.tag());
    let opening = json!(prev.open);
    if e.events
        .iter()
        .any(|ev| ev.event == "left" && ev.more.get("opening") == Some(&opening))
    {
        return Ok(());
    }
    let mut more = Map::new();
    more.insert("why".into(), json!("until"));
    more.insert("opening".into(), opening);
    super::event_with(state, e.run.id, "left", now, None, more)?;
    let line = json!({"event": "left", "kind": record_kind(c, &e.run), "class": Value::Null, "group": e.run.group,
        "why": "until", "waited_minutes": ((now - e.held_since()) / 60.0 * 100.0).round() / 100.0,
        "t": (now * 10.0).round() / 10.0, "held": e.run.id, "window": e.run.window});
    crate::timer::Timer::new(c.clone())?.append(&line, "starts")
}
