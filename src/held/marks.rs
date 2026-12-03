// SPDX-License-Identifier: MIT OR Apache-2.0
//! Handing a held run over: the watcher's report of a run that is over, the asker's
//! acknowledgement, and what is read from them (`lt queue report`, `mine`, `ack`, `summary`).
//!
//! **Marks, not events.** A report and an acknowledgement are kept beside the run, never in its
//! history: `held/N/marks.jsonl` (one line a mark, appended as the history is: `mark`, `t`,
//! `by`, `attempt`, and a report's `sha`) and `report.md` beside it (the latest report, whole, the
//! user's alone, replaced by rename). The run's state is read from its events alone, so an lt
//! that does not know a mark reads the run as it is; a mark this lt does not know, or a line it
//! cannot read, is passed over.
//!
//! **Each mark is of an attempt** (the run's current one; none where it never started), so a
//! retry makes a run unseen again once its new attempt is over. What `mine` and `summary` say
//! is read from the held runs' own files alone: the estimate a start was made with is on its
//! `running` line.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Entry, State};
use crate::bail;
use crate::clock::Clock;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::fsutil;

const REPORTED: &str = "reported";
const ACKNOWLEDGED: &str = "acknowledged";
/// The lines of a report `mine` shows; the rest is printed by `lt queue report N` alone.
const SHOWN: usize = 3;

/// One line of `marks.jsonl`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Mark {
    pub mark: String,
    pub t: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u64>,
    /// A report's SHA-256, as it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
}

/// Who asks, from `LINEAR_TIME_ASKER` (empty is unset): `--asker` wins where given.
pub fn asker_var() -> Option<String> {
    crate::own_var("LINEAR_TIME_ASKER")
}

/// The attempt a run's outcome is of, which its marks name: the greatest of its starts'
/// numbers (`running`), its `left` and `stopped` lines' and each closed retry's plus one. So a
/// retry that never reaches its next start (cancelled before it, stopped as it waited its turn,
/// or left for good at it) is an attempt of its own, which no earlier mark covers. None where
/// no attempt was made.
pub fn outcome_attempt(events: &[super::Event]) -> Option<u64> {
    events
        .iter()
        .filter_map(|e| match e.event.as_str() {
            "running" | "left" | "stopped" => super::attempt_of(e),
            "retried" => super::attempt_of(e).map(|k| k + 1),
            _ => None,
        })
        .max()
}

/// Whether a run is over, as a report and an acknowledgement need: ended (lost too), stopped,
/// left for good, cancelled or set aside. Held (left and held again too), going, or a later
/// lt's are not.
pub fn over(s: &State) -> bool {
    matches!(
        s,
        State::Ended | State::Stopped | State::Left | State::Cancelled | State::SetAside
    )
}

fn dir_of(state: &Path, id: u64) -> Result<PathBuf> {
    super::run_dir(&super::dir_in(state), id)
}

/// The marks of the run `id` this lt knows, in order.
pub fn read(state: &Path, id: u64) -> Vec<Mark> {
    let Ok(dir) = dir_of(state, id) else {
        return vec![];
    };
    std::fs::read_to_string(dir.join("marks.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Mark>(l).ok())
        .filter(|m| m.mark == REPORTED || m.mark == ACKNOWLEDGED)
        .collect()
}

/// Every line of the run's marks that reads as JSON, whatever its mark (a hook's too).
pub(super) fn raw(state: &Path, id: u64) -> Vec<Value> {
    let Ok(dir) = dir_of(state, id) else {
        return vec![];
    };
    std::fs::read_to_string(dir.join("marks.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect()
}

/// A mark of another form appended (a hook's).
pub(super) fn append_value(state: &Path, id: u64, v: &Value) -> Result<()> {
    fsutil::append_line(&dir_of(state, id)?.join("marks.jsonl"), &v.to_string())
}

/// An asker is a name, never one that begins with `-`: a hook could read it as an option.
pub fn asker_ok(a: &str) -> Result<()> {
    if a.starts_with('-') {
        bail!("an asker is a name, and may not begin with \"-\" ({a:?})");
    }
    Ok(())
}

/// A deferred run's asker: `LINEAR_TIME_ASKER`, where it is a name an asker may be (one that
/// begins with `-` is said, and the run held with none).
pub fn deferral_asker() -> Option<String> {
    let a = asker_var()?;
    if let Err(e) = asker_ok(&a) {
        eprintln!("lt: LINEAR_TIME_ASKER: {e}: the run is held with no asker");
        return None;
    }
    Some(a)
}

fn append(state: &Path, id: u64, m: &Mark) -> Result<()> {
    let line = serde_json::to_string(m).map_err(|e| Error(e.to_string()))?;
    fsutil::append_line(&dir_of(state, id)?.join("marks.jsonl"), &line)
}

/// The report kept with a run, where there is one: its text, and the mark that wrote it (None:
/// no mark's `sha` is the text's, so it was changed since).
pub struct Report {
    pub text: String,
    pub mark: Option<Mark>,
    /// The latest `reported` mark, whatever the text: who and which attempt, where it changed.
    pub latest: Option<Mark>,
}

impl Report {
    /// Who wrote it and of which attempt, in words: `by watch, of attempt 1`.
    fn whose(&self) -> Vec<String> {
        let m = self.mark.as_ref().or(self.latest.as_ref());
        let mut out = vec![];
        if let Some(b) = m.and_then(|m| m.by.as_deref()) {
            out.push(format!("by {b}"));
        }
        if let Some(k) = m.and_then(|m| m.attempt) {
            out.push(format!("of attempt {k}"));
        }
        if self.mark.is_none() {
            out.push("changed since it was reported".into());
        }
        out
    }
}

/// The report kept with the run `id`, where it has one.
pub fn report_of(state: &Path, id: u64, marks: &[Mark]) -> Result<Option<Report>> {
    let at = dir_of(state, id)?.join("report.md");
    let text = match std::fs::read_to_string(&at) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(crate::error::io(&at, &e)),
    };
    let sha = fsutil::sha256_hex(text.as_bytes());
    let reported = || marks.iter().rev().filter(|m| m.mark == REPORTED);
    Ok(Some(Report {
        mark: reported()
            .find(|m| m.sha.as_deref() == Some(sha.as_str()))
            .cloned(),
        latest: reported().next().cloned(),
        text,
    }))
}

/// Why a run that is not over is refused: its state, and what was asked.
fn not_over(e: &Entry, what: &str) -> Error {
    let state = if e.state.left_alone() {
        e.state.alone_words()
    } else {
        e.state.word()
    };
    Error(format!(
        "{} is {state}: it is not over, so there is nothing to {what} yet",
        e.tag()
    ))
}

/// `lt queue report N FILE`: the account kept, replacing any before; `lt queue report N`: the
/// one kept, printed whole.
pub fn cmd_report(c: &Config, id: &str, file: Option<&Path>, by: Option<&str>) -> Result<()> {
    let Some(file) = file else {
        let e = super::commands::entry(c, id)?;
        let marks = read(&c.state_dir, e.run.id);
        let Some(r) = report_of(&c.state_dir, e.run.id, &marks)? else {
            bail!(
                "{} has no report (`lt queue report {} FILE` keeps one)",
                e.tag(),
                e.run.id
            );
        };
        if r.mark.is_none() {
            eprintln!(
                "lt: {}'s report has changed since it was reported (it is not what its mark records)",
                e.tag()
            );
        }
        print!("{}", r.text);
        return Ok(());
    };
    let text = super::notes::read_text(file, "a report")
        .map_err(|e| Error(format!("{}: nothing was kept", e.0)))?;
    let clock = c.clock()?;
    let state = crate::state::ensure(&c.root)?;
    // Under the held runs' lock: a retry never comes between the state read and the mark.
    let _lock = super::lock(&state)?;
    let e = super::commands::entry(c, id)?;
    if !over(&e.state) {
        return Err(not_over(&e, "report"));
    }
    let dir = dir_of(&state, e.run.id)?;
    // What it replaces, said: one report a run, whatever its attempt.
    let replaced = report_of(&state, e.run.id, &read(&state, e.run.id))?.map(|r| {
        r.mark.or(r.latest).and_then(|m| m.attempt).map_or_else(
            || ", replacing the report kept".to_string(),
            |k| format!(", replacing the report of attempt {k}"),
        )
    });
    // The text first, so a mark is never without the report it names.
    fsutil::write_by_rename_mode(&dir.join("report.md"), text.as_bytes(), 0o600)?;
    append(
        &state,
        e.run.id,
        &Mark {
            mark: REPORTED.into(),
            t: clock.epoch(),
            by: by.map(String::from),
            attempt: outcome_attempt(&e.events),
            sha: Some(fsutil::sha256_hex(text.as_bytes())),
        },
    )?;
    println!(
        "{}'s report kept ({} lines){}",
        e.tag(),
        text.lines().count(),
        replaced.unwrap_or_default()
    );
    Ok(())
}

/// `lt queue ack N`: the run's current attempt marked read; a second writes nothing.
pub fn cmd_ack(c: &Config, id: &str, by: Option<&str>) -> Result<()> {
    let clock = c.clock()?;
    let state = crate::state::ensure(&c.root)?;
    let _lock = super::lock(&state)?;
    let e = super::commands::entry(c, id)?;
    if !over(&e.state) {
        return Err(not_over(&e, "acknowledge"));
    }
    let k = outcome_attempt(&e.events);
    let marks = read(&state, e.run.id);
    if let Some(m) = acked(&marks, k) {
        println!(
            "{} was already acknowledged {} at {}: nothing written",
            e.tag(),
            m.by.as_deref().map_or_else(
                || "by no one named".to_string(),
                |b| format!("by {}", words(c, b))
            ),
            clock.show(m.t, None)
        );
        return Ok(());
    }
    append(
        &state,
        e.run.id,
        &Mark {
            mark: ACKNOWLEDGED.into(),
            t: clock.epoch(),
            by: by.map(String::from),
            attempt: k,
            sha: None,
        },
    )?;
    println!("{} acknowledged", e.tag());
    Ok(())
}

/// The acknowledgement of the attempt `k`, where there is one.
fn acked(marks: &[Mark], k: Option<u64>) -> Option<&Mark> {
    marks
        .iter()
        .find(|m| m.mark == ACKNOWLEDGED && m.attempt == k)
}

fn words(c: &Config, text: &str) -> String {
    crate::timer::log::redact_words(text, &c.log.redact)
}

/// What an attempt's lines say: when it started and ended, its estimate, how long, its exit,
/// whether it was lost, who stopped it, why it left.
#[derive(Default)]
struct Attempt {
    started: Option<f64>,
    estimated: Option<f64>,
    /// What its estimate was borrowed from, where it was (`borrowing` on its `running`).
    borrowing: Option<Value>,
    ended: Option<f64>,
    minutes: Option<f64>,
    exit: Option<Value>,
    lost: bool,
    stopped: bool,
    stopped_by: Option<String>,
    left: Option<String>,
}

fn attempt_of(events: &[super::Event], k: Option<u64>) -> Attempt {
    let mut a = Attempt::default();
    for ev in super::attempt_lines(events, k) {
        let num = |key: &str| ev.more.get(key).and_then(Value::as_f64);
        match ev.event.as_str() {
            "running" => {
                a.started = Some(ev.t);
                a.estimated = num("estimated");
                a.borrowing = ev.more.get("borrowing").filter(|b| !b.is_null()).cloned();
            }
            "ended" => {
                a.ended = Some(ev.t);
                a.minutes = num("minutes");
                a.exit = ev.more.get("exit").cloned();
                a.lost = ev.more.get("lost") == Some(&Value::Bool(true));
            }
            "stopped" => {
                a.stopped = true;
                a.stopped_by.clone_from(&ev.by);
            }
            "left" => {
                a.left = ev.more.get("why").and_then(Value::as_str).map(String::from);
            }
            _ => {}
        }
    }
    a
}

/// How long it took against its estimate, in words.
fn took(a: &Attempt) -> Option<String> {
    let m = a.minutes?;
    Some(match a.estimated {
        Some(e) => format!(
            "took {} against about {}{}",
            crate::clock::duration(m, false),
            crate::clock::duration(e, false),
            if a.borrowing.is_some() {
                " (borrowed)"
            } else {
                ""
            }
        ),
        None => format!(
            "took {} (no estimate kept)",
            crate::clock::duration(m, false)
        ),
    })
}

/// A run as `mine` lists it.
struct Mine {
    entry: Entry,
    attempt: Option<u64>,
    lines: Attempt,
    unseen: bool,
    acked: Option<Mark>,
    report: Option<Report>,
}

/// `lt queue mine`: the runs `--asker` (or `LINEAR_TIME_ASKER`) asked for.
pub fn cmd_mine(c: &Config, asker: Option<&str>, unseen: bool, json: bool) -> Result<()> {
    let Some(who) = asker.map(String::from).or_else(asker_var) else {
        bail!(
            "whose runs? give --asker NAME, or set LINEAR_TIME_ASKER: lt does not guess who asks"
        );
    };
    asker_ok(&who)?;
    let clock = c.clock()?;
    let mut rows = vec![];
    for e in super::list(&c.state_dir)? {
        if e.run.asker.as_deref() != Some(who.as_str()) {
            continue;
        }
        let k = outcome_attempt(&e.events);
        let marks = read(&c.state_dir, e.run.id);
        let acked = acked(&marks, k).cloned();
        let row = Mine {
            attempt: k,
            lines: attempt_of(&e.events, k),
            unseen: over(&e.state) && acked.is_none(),
            acked,
            report: report_of(&c.state_dir, e.run.id, &marks)?,
            entry: e,
        };
        if !unseen || row.unseen {
            rows.push(row);
        }
    }
    if json {
        let runs: Vec<Value> = rows.iter().map(|r| mine_json(c, r)).collect();
        println!("{}", json!({"asker": words(c, &who), "runs": runs}));
        return Ok(());
    }
    if rows.is_empty() {
        if unseen {
            println!("nothing of {}'s is over and unseen", words(c, &who));
        } else {
            println!("nothing asked by {}", words(c, &who));
        }
    }
    for r in &rows {
        mine_lines(c, &clock, r);
    }
    Ok(())
}

/// A report's first lines of text as `mine` shows them, redacted, and how many lines it has.
fn shown_lines(c: &Config, report: &Report) -> (Vec<String>, usize) {
    (
        text_lines(&report.text)
            .into_iter()
            .take(SHOWN)
            .map(|line| words(c, line))
            .collect(),
        report.text.lines().count(),
    )
}

/// A report's lines of text: its lines less blank ones (inside a fence too), headings (`#` to
/// `######`), rules and a setext heading's underline (a line of `-`, `=`, `*` or `_` alone), and
/// a code fence's own lines (any other line inside a fence is text). Where none is left, its lines as they are: a report
/// of headings alone shows its headings.
pub fn text_lines(text: &str) -> Vec<&str> {
    let heading = |t: &str| {
        let hashes = t.len() - t.trim_start_matches('#').len();
        (1..=6).contains(&hashes) && t[hashes..].chars().next().is_none_or(char::is_whitespace)
    };
    let rule = |t: &str| {
        t.chars()
            .next()
            .is_some_and(|c| "-=*_".contains(c) && t.chars().all(|x| x == c || x == ' '))
    };
    let mut fenced = false;
    let text_only: Vec<&str> = text
        .lines()
        .filter(|line| {
            let t = line.trim();
            if t.starts_with("```") || t.starts_with("~~~") {
                fenced = !fenced;
                return false;
            }
            !t.is_empty() && (fenced || !(heading(t) || rule(t)))
        })
        .collect();
    if text_only.is_empty() {
        text.lines().collect()
    } else {
        text_only
    }
}

fn mine_json(c: &Config, row: &Mine) -> Value {
    let entry = &row.entry;
    let lines = &row.lines;
    json!({
        "id": entry.run.id,
        "kind": entry.run.kind,
        "for": words(c, &entry.run.for_),
        "window": entry.run.window,
        "state": entry.state,
        "attempt": row.attempt,
        "started": lines.started,
        "ended": lines.ended,
        "minutes": lines.minutes,
        "estimated": lines.estimated,
        "borrowing": lines.borrowing,
        "exit": lines.exit,
        "lost": lines.lost,
        "by": by_of(entry, lines).map(|who| words(c, &who)),
        "why": lines.left.clone().or_else(|| left_why(entry)),
        "unseen": row.unseen,
        "acknowledged": row.acked.as_ref().map(|mark| json!({
            "by": mark.by.as_deref().map(|who| words(c, who)), "t": mark.t,
        })),
        "report": row.report.as_ref().map(|rep| {
            let (lines, length) = shown_lines(c, rep);
            let latest = rep.mark.as_ref().or(rep.latest.as_ref());
            json!({
                "by": latest.and_then(|m| m.by.as_deref()).map(|who| words(c, who)),
                "t": latest.map(|m| m.t),
                "attempt": latest.and_then(|m| m.attempt),
                "lines": lines,
                "length": length,
                "changed": rep.mark.is_none(),
            })
        }),
    })
}

/// Who stopped or cancelled it, where someone did.
fn by_of(e: &Entry, a: &Attempt) -> Option<String> {
    match e.state {
        State::Stopped => a.stopped_by.clone(),
        State::Cancelled => super::in_force(&e.events)
            .into_iter()
            .rev()
            .find(|ev| ev.event == "cancelled")
            .and_then(|ev| ev.by.clone()),
        _ => None,
    }
}

/// Why a run left for good: its last `left`'s reason.
fn left_why(e: &Entry) -> Option<String> {
    (e.state == State::Left)
        .then(|| {
            super::in_force(&e.events)
                .into_iter()
                .rev()
                .find(|ev| ev.event == "left")
        })
        .flatten()
        .and_then(|ev| ev.more.get("why").and_then(Value::as_str).map(String::from))
}

/// How a run stands, in words, for `mine`.
fn standing(c: &Config, clock: &Clock, row: &Mine) -> String {
    let (entry, lines) = (&row.entry, &row.lines);
    let by = || {
        by_of(entry, lines)
            .map(|who| format!(" by {}", words(c, &who)))
            .unwrap_or_default()
    };
    match &entry.state {
        State::Held => format!("held for the window {}", entry.run.window),
        State::Running => lines.started.map_or_else(
            || "running".to_string(),
            |t| format!("running since {}", clock.show(t, None)),
        ),
        State::Ended if lines.lost => "ended as lost (its starter was gone)".to_string(),
        State::Ended => {
            let mut out = vec![match &lines.exit {
                Some(Value::Null) | None => "ended, no exit".to_string(),
                Some(x) => format!("ended, exit {x}"),
            }];
            out.extend(took(lines));
            out.extend(lines.ended.map(|t| clock.show(t, None)));
            out.join(", ")
        }
        State::Stopped => {
            let mut out = vec![format!("stopped{}", by())];
            out.extend(took(lines));
            out.join(", ")
        }
        State::Left => format!("left ({})", left_why(entry).unwrap_or_default()),
        State::Cancelled => format!("cancelled{}", by()),
        State::SetAside => "set aside".to_string(),
        alone => alone.alone_words(),
    }
}

fn mine_lines(c: &Config, clock: &Clock, r: &Mine) {
    let e = &r.entry;
    println!(
        "{} {} for \"{}\": {}{}",
        e.tag(),
        e.run.kind_words(),
        words(c, &e.run.for_),
        standing(c, clock, r),
        if r.unseen { "; unseen" } else { "" }
    );
    if let Some(rep) = &r.report {
        let whose = rep.whose();
        println!("  report {}:", whose.join(", "));
        let (lines, n) = shown_lines(c, rep);
        for l in lines {
            println!("  | {l}");
        }
        if n > SHOWN.min(text_lines(&rep.text).len()) {
            println!("  {n} lines in all (lt queue report {})", e.run.id);
        }
    }
}

/// What `show` says of a run's report: its length, who and which attempt, and never its text.
pub fn show_line(c: &Config, id: u64) -> Result<Option<String>> {
    let marks = read(&c.state_dir, id);
    Ok(report_of(&c.state_dir, id, &marks)?.map(|r| {
        let mut parts = vec![format!("{} lines", r.text.lines().count())];
        parts.extend(r.whose().into_iter().map(|w| words(c, &w)));
        format!("report: {} (lt queue report {id})", parts.join(", "))
    }))
}

/// The opening of `w` that opens on `date` (in the project's zone), where it has one.
fn opening_on(
    w: &crate::queue::window::Window,
    clock: &Clock,
    date: jiff::civil::Date,
) -> Option<crate::queue::window::Opening> {
    let mut t = clock.local(date, 0)?;
    for _ in 0..3 {
        let o = w.opening(clock, t)?;
        let day = clock.date_at(o.open);
        if day == date {
            return Some(o);
        }
        if day > date {
            return None;
        }
        t = o.until + 1.0;
    }
    None
}

/// The opening a summary is of: the one that opens on `--on`'s date, else the latest whose
/// `until` has passed.
fn opening_asked(
    w: &crate::queue::window::Window,
    clock: &Clock,
    on: Option<&str>,
) -> Result<crate::queue::window::Opening> {
    let now = clock.epoch();
    let Some(day) = on else {
        return super::drain::passed(w, clock, now).ok_or_else(|| {
            Error(format!(
                "the window {} has had no opening in the last week whose until has passed: name one with --on DATE",
                w.name
            ))
        });
    };
    let date: jiff::civil::Date = day.trim().parse().map_err(|_| {
        Error(format!(
            "--on {day:?}: a date is YYYY-MM-DD, in the project's zone"
        ))
    })?;
    let Some(opening) = opening_on(w, clock, date) else {
        bail!("the window {} has no opening on {date}", w.name);
    };
    if opening.open > now {
        bail!(
            "the window {}'s opening of {date} has not opened yet",
            w.name
        );
    }
    Ok(opening)
}

/// What every row of a summary says of its run: its number, kind, what for and who asked.
fn about(c: &Config, e: &Entry) -> serde_json::Map<String, Value> {
    let mut row = serde_json::Map::new();
    row.insert("id".into(), json!(e.run.id));
    row.insert("kind".into(), json!(e.run.kind));
    row.insert("for".into(), json!(words(c, &e.run.for_)));
    row.insert(
        "asker".into(),
        json!(e.run.asker.as_deref().map(|x| words(c, x))),
    );
    row
}

/// Each attempt of `e` started inside the opening, as a summary's row, with when it started.
fn started_in(c: &Config, e: &Entry, opening: &crate::queue::window::Opening) -> Vec<(f64, Value)> {
    let marks = read(&c.state_dir, e.run.id);
    let inside = |t: f64| opening.open <= t && t <= opening.until;
    let mut out = vec![];
    for ev in e
        .events
        .iter()
        .filter(|ev| ev.event == "running" && inside(ev.t))
    {
        let k = super::attempt_of(ev);
        let lines = attempt_of(&e.events, k);
        let state = if lines.stopped {
            "stopped"
        } else if lines.ended.is_some() {
            if lines.lost { "lost" } else { "ended" }
        } else if lines.left.is_some() {
            "left"
        } else {
            "going"
        };
        let mut row = about(c, e);
        for (key, value) in [
            ("attempt", json!(k)),
            ("started", json!(ev.t)),
            ("ended", json!(lines.ended)),
            ("minutes", json!(lines.minutes)),
            ("estimated", json!(lines.estimated)),
            ("borrowing", json!(lines.borrowing)),
            ("exit", json!(lines.exit)),
            ("state", json!(state)),
            (
                "by",
                json!(lines.stopped_by.as_deref().map(|b| words(c, b))),
            ),
            (
                "reported",
                json!(marks.iter().any(|m| m.mark == REPORTED && m.attempt == k)),
            ),
        ] {
            row.insert(key.into(), value);
        }
        out.push((ev.t, Value::Object(row)));
    }
    out
}

/// Each `left` of `e` written for the opening (its `opening`, or inside it where it names none),
/// as a summary's row.
fn left_in(c: &Config, e: &Entry, opening: &crate::queue::window::Opening) -> Vec<Value> {
    let open = json!(opening.open);
    super::in_force(&e.events)
        .into_iter()
        .filter(|ev| {
            ev.event == "left"
                && match ev.more.get("opening") {
                    Some(at) => *at == open,
                    None => opening.open <= ev.t && ev.t <= opening.until,
                }
        })
        .map(|ev| {
            let mut row = about(c, e);
            row.insert("why".into(), json!(ev.more.get("why")));
            row.insert("t".into(), json!(ev.t));
            Value::Object(row)
        })
        .collect()
}

/// The run taken out as it waited its turn in the opening (a start of this opening, claimed in
/// it, cancelled or stopped before its command): its row, with why and by whom. Such a run
/// wrote neither `running` nor `left`, so it is in neither of the other lists. A `cancelled`
/// carries no attempt: it is of the latest claim's, and only where that attempt was still
/// waiting when it was written (nothing of it closed it first: its `running`, `ended` or `left`,
/// or a `retried` of it). One written after, the run merely held, took out no start.
fn taken_out_in(c: &Config, e: &Entry, opening: &crate::queue::window::Opening) -> Vec<Value> {
    let Ok(dir) = super::run_dir(&super::dir_in(&c.state_dir), e.run.id) else {
        return vec![];
    };
    let claim_at = |k: Option<u64>| -> Option<(f64, Option<u64>)> {
        let read = |p: std::path::PathBuf| {
            std::fs::read(p)
                .ok()
                .and_then(|t| serde_json::from_slice::<super::drain::Claim>(&t).ok())
        };
        let mut claims: Vec<super::drain::Claim> = std::fs::read_dir(dir.join("claims"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|f| read(f.path()))
            .collect();
        claims.extend(read(dir.join("claim.json")));
        claims
            .into_iter()
            .filter(|cl| k.is_none() || cl.attempt == k)
            .max_by_key(|cl| cl.attempt)
            .map(|cl| (cl.t, cl.attempt))
    };
    let inside = |t: f64| opening.open <= t && t <= opening.until;
    let lines = super::in_force(&e.events);
    // Whether the claim's attempt `a` (made at `t`) was closed by a line before the `i`th.
    let closed_before = |i: usize, (t, a): (f64, Option<u64>)| {
        lines[..i].iter().any(|x| {
            matches!(x.event.as_str(), "running" | "ended" | "left" | "retried")
                && match a {
                    Some(a) => super::attempt_of(x) == Some(a),
                    None => x.t >= t,
                }
        })
    };
    lines
        .iter()
        .enumerate()
        .filter_map(|(i, ev)| {
            let k = super::attempt_of(ev);
            let why = match ev.event.as_str() {
                "cancelled" => "cancelled",
                "stopped"
                    if k.is_some()
                        && super::attempt_lines(&e.events, k)
                            .iter()
                            .all(|l| l.event != "running") =>
                {
                    "stopped"
                }
                _ => return None,
            };
            // Claimed in this opening, and the stop or cancel after that claim; a cancel only
            // while that claim's attempt still waited.
            let (claimed, _) = claim_at(k)
                .filter(|&(t, _)| inside(t) && t <= ev.t)
                .filter(|&cl| k.is_some() || !closed_before(i, cl))?;
            let mut row = about(c, e);
            row.insert("why".into(), json!(why));
            row.insert("by".into(), json!(ev.by.as_deref().map(|b| words(c, b))));
            row.insert("claimed".into(), json!(claimed));
            row.insert("t".into(), json!(ev.t));
            if let Some(k) = k {
                row.insert("attempt".into(), json!(k));
            }
            Some(Value::Object(row))
        })
        .collect()
}

/// `lt queue summary`: one opening's account.
pub fn cmd_summary(c: &Config, window: Option<&str>, on: Option<&str>, json: bool) -> Result<()> {
    let w = super::commands::window_named(c, window)?;
    let clock = c.clock()?;
    let opening = opening_asked(w, &clock, on)?;
    let all: Vec<Entry> = super::list(&c.state_dir)?
        .into_iter()
        .filter(|e| e.run.window == w.name)
        .collect();
    // In the order they started (two started at one moment, by number).
    let mut started: Vec<(f64, Value)> = all
        .iter()
        .flat_map(|e| started_in(c, e, &opening))
        .collect();
    started.sort_by(|x, y| {
        x.0.total_cmp(&y.0)
            .then(x.1["id"].as_u64().cmp(&y.1["id"].as_u64()))
    });
    let runs: Vec<Value> = started.into_iter().map(|(_, row)| row).collect();
    let left: Vec<Value> = all.iter().flat_map(|e| left_in(c, e, &opening)).collect();
    let mut taken_out: Vec<Value> = all
        .iter()
        .flat_map(|e| taken_out_in(c, e, &opening))
        .collect();
    taken_out.sort_by(|x, y| {
        x["t"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&y["t"].as_f64().unwrap_or(0.0))
    });
    let held: Vec<Value> = all
        .iter()
        .filter(|e| e.state == State::Held)
        .map(|e| {
            let mut row = about(c, e);
            row.insert("since".into(), json!(e.held_since()));
            Value::Object(row)
        })
        .collect();
    if json {
        println!(
            "{}",
            json!({"window": w.name, "open": opening.open, "until": opening.until,
                   "end_by": opening.end_by, "runs": runs, "left": left, "taken_out": taken_out,
                   "held": held})
        );
        return Ok(());
    }
    summary_lines(&clock, &w.name, opening, &runs, &left, &taken_out, &held);
    Ok(())
}

/// `#3 ci for "the suite", asked by ana` from a summary's row.
fn named(v: &Value) -> String {
    let mut out = format!(
        "#{} {} for \"{}\"",
        v["id"],
        v["kind"].as_str().unwrap_or("no kind"),
        v["for"].as_str().unwrap_or_default()
    );
    if let Some(a) = v["asker"].as_str() {
        out.push_str(&format!(", asked by {a}"));
    }
    out
}

fn summary_lines(
    clock: &Clock,
    window: &str,
    o: crate::queue::window::Opening,
    runs: &[Value],
    left: &[Value],
    taken_out: &[Value],
    held: &[Value],
) {
    let at = |v: &Value| v.as_f64().map(|t| clock.show(t, None));
    println!(
        "the window {window}, opened {}, started nothing after {}",
        clock.show(o.open, Some(crate::clock::Form::Datetime)),
        clock.show(o.until, Some(crate::clock::Form::Datetime))
    );
    if runs.is_empty() {
        println!("  no run started in it");
    }
    for r in runs {
        let mut parts = vec![match (at(&r["started"]), at(&r["ended"])) {
            (Some(s), Some(e)) => format!("{s} to {e}"),
            (Some(s), None) => format!("from {s}"),
            _ => String::new(),
        }];
        if let Some(m) = r["minutes"].as_f64() {
            parts.push(match r["estimated"].as_f64() {
                Some(e) => format!(
                    "took {} against about {}{}",
                    crate::clock::duration(m, false),
                    crate::clock::duration(e, false),
                    if r["borrowing"].is_null() {
                        ""
                    } else {
                        " (borrowed)"
                    }
                ),
                None => format!(
                    "took {} (no estimate kept)",
                    crate::clock::duration(m, false)
                ),
            });
        }
        parts.push(match r["state"].as_str().unwrap_or_default() {
            "stopped" => r["by"]
                .as_str()
                .map_or_else(|| "stopped".to_string(), |b| format!("stopped by {b}")),
            "ended" => format!("exit {}", r["exit"]),
            "lost" => "lost (its starter was gone)".to_string(),
            "left" => "left before its command".to_string(),
            _ => "still going".to_string(),
        });
        parts.push(format!("attempt {}", r["attempt"]));
        parts.push(if r["reported"] == true {
            "reported".to_string()
        } else {
            "not reported".to_string()
        });
        println!("  {}: {}", named(r), parts.join(", "));
    }
    println!("left:");
    if left.is_empty() {
        println!("  none");
    }
    for l in left {
        println!(
            "  {}: left unrun ({}), {}",
            named(l),
            l["why"].as_str().unwrap_or_default(),
            at(&l["t"]).unwrap_or_default()
        );
    }
    if !taken_out.is_empty() {
        println!("taken out as it waited:");
    }
    for t in taken_out {
        println!(
            "  {}: {}{} before its command, {}",
            named(t),
            t["why"].as_str().unwrap_or_default(),
            t["by"]
                .as_str()
                .map(|b| format!(" by {b}"))
                .unwrap_or_default(),
            at(&t["t"]).unwrap_or_default()
        );
    }
    println!("still held:");
    if held.is_empty() {
        println!("  none");
    }
    for h in held {
        println!(
            "  {}, held since {}",
            named(h),
            at(&h["since"]).unwrap_or_default()
        );
    }
}
