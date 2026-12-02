// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt await`: sleep on a run in place of polling it or guessing a sleep, and say why it woke.
//!
//! It reads what lt keeps already and writes nothing: a run waiting its turn is its ticket in
//! the queue's directory (which keeps the run's id and its checkout's root); a run going, its
//! start line in its checkout's start lines (the user's state); a run ended, the end line kept
//! beside its start (else, for a run of an older lt, this checkout's record); a run that left
//! the queue unrun, its `left` line. A run is named by its id (any unique beginning of it, here
//! or in another checkout of the user's), by a kind (the run of that kind going or waiting in
//! this checkout), or by nothing (the last run started or queued here).
//!
//! With no daemon, it checks the processes it waits on (each lt by its pid and its start) every
//! half second, and reads the files again every 2 s, growing to 30 s, and at once when one of
//! those processes is gone: an lt keeps a run's end before it exits, so an end is seen within
//! half a second of it.

#[cfg(feature = "held")]
mod held;
mod read;
#[cfg(test)]
mod tests;

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::cli::AwaitUntil;
use crate::clock::{Clock, duration};
use crate::config::Config;
use crate::error::Result;
use read::{Kept, Known, Now};

/// Woken with the run still going: its estimate (and `--past`) passed.
pub const STILL_GOING: i32 = 75;
/// Woken by `--max`.
pub const MAX_PASSED: i32 = 124;
/// The run will not run: it left the queue unrun.
pub const WILL_NOT_RUN: i32 = 77;
/// Not found, or words that cannot be read.
pub const NOT_FOUND: i32 = 2;

/// The built-in `[await] max`, seconds: four hours.
pub const MAX: f64 = 4.0 * 3600.0;

/// What `lt await` was asked.
#[derive(Clone, Debug)]
pub struct Ask {
    pub runs: Vec<String>,
    /// Names taken as kinds alone (`--kind`), and as ids alone (`--id`).
    pub kinds: Vec<String>,
    pub ids: Vec<String>,
    /// A window of held runs, waited on in place of a run (`--window`).
    pub window: Option<String>,
    pub until: AwaitUntil,
    pub max: Option<String>,
    pub past: Option<String>,
    pub all: bool,
    pub status: bool,
    pub json: bool,
}

/// How far past its estimate a run is waited on before the wait wakes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Past {
    /// So many seconds.
    Seconds(f64),
    /// A share of the estimate (`0.2` for `20%`).
    Share(f64),
}

impl Past {
    /// Seconds past an estimate of `minutes`.
    fn seconds(self, minutes: f64) -> f64 {
        match self {
            Past::Seconds(s) => s,
            Past::Share(f) => minutes * 60.0 * f,
        }
    }
}

/// `[await]`, as read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Conf {
    /// `max`: the longest a wait lasts, seconds.
    pub max: f64,
    /// `past`: how far past the estimate `estimate` goes on; None, not at all.
    pub past: Option<Past>,
}

impl Default for Conf {
    fn default() -> Self {
        Conf {
            max: MAX,
            past: None,
        }
    }
}

impl Conf {
    /// From the file's words; an error names the key that cannot be read.
    pub fn of(max: Option<&str>, past: Option<&str>) -> std::result::Result<Conf, String> {
        let max = match max {
            Some(t) => crate::queue::seconds(t)
                .filter(|s| *s <= LONGEST)
                .ok_or_else(|| {
                    format!("max {t:?} is no duration of at most a year (\"4 h\", \"30 min\")")
                })?,
            None => MAX,
        };
        let past = match past {
            Some(t) => Some(parse_past(t).ok_or_else(|| {
                format!(
                    "past {t:?} is no duration (\"10 min\") nor share of the estimate (\"20%\")"
                )
            })?),
            None => None,
        };
        Ok(Conf { max, past })
    }

    /// Its keys as `lt config` prints them.
    pub fn lines(&self) -> Vec<String> {
        vec![
            format!("max = \"{} s\"", self.max),
            match self.past {
                None => "past = (not set)    # it wakes at the estimate".into(),
                Some(Past::Seconds(s)) => format!("past = \"{s} s\""),
                Some(Past::Share(f)) => format!("past = \"{}%\"", f * 100.0),
            },
        ]
    }
}

/// Whether `[await] past` from a file not allowed goes on past the estimate at all (trust's
/// test): built in, it does not, so any time past it waits for `lt allow`.
pub fn past_goes_on(v: &toml::Value) -> bool {
    v.as_str()
        .and_then(parse_past)
        .is_none_or(|p| p.seconds(1.0) > 0.0)
}

/// A duration as `--max` and `[await] max` take it, in seconds: a number and a unit, with or
/// without a space (`2s`, `10 min`, `1.5 h`). None where it is no duration.
pub fn parse_duration(text: &str) -> Option<f64> {
    let t = text.trim();
    let split = t.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (n, unit) = (t[..split].trim(), t[split..].trim());
    if n.is_empty() || unit.is_empty() {
        return None;
    }
    crate::config::parse_days(&format!("{n} {unit}"))
        .map(|d| d * 86_400.0)
        .filter(|s| *s <= LONGEST)
}

/// The longest a wait, or a time past an estimate, may be: a year.
pub const LONGEST: f64 = 366.0 * 86_400.0;

/// `--past` and `[await] past`: a duration, or a share of the estimate (`20%`).
pub fn parse_past(text: &str) -> Option<Past> {
    let t = text.trim();
    if let Some(n) = t.strip_suffix('%') {
        let f: f64 = n.trim().parse().ok()?;
        return (f.is_finite() && f >= 0.0).then_some(Past::Share(f / 100.0));
    }
    parse_duration(t).map(Past::Seconds)
}

/// Why the wait woke, for one run or for the whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Woke {
    Ended,
    Lost,
    Left,
    Started,
    Estimate,
    Max,
}

impl Woke {
    fn word(self) -> &'static str {
        match self {
            Woke::Ended => "ended",
            Woke::Lost => "lost",
            Woke::Left => "never ran",
            Woke::Started => "started",
            Woke::Estimate => "still going",
            Woke::Max => "max",
        }
    }
}

/// `lt await`: its exit status.
pub fn cmd_await(ask: &Ask) -> Result<i32> {
    let c = crate::config::load(false)?;
    let clock = c.clock()?;
    let max = match &ask.max {
        Some(t) => match parse_duration(t) {
            Some(s) => s,
            None => return Ok(unreadable("--max", t)),
        },
        None => c.await_.max,
    };
    let past = match &ask.past {
        Some(t) => match parse_past(t) {
            Some(p) => Some(p),
            None => return Ok(unreadable("--past", t)),
        },
        None => c.await_.past,
    };
    if let Some(name) = &ask.window {
        #[cfg(feature = "held")]
        return Ok(held::wait_window(
            &c,
            &clock,
            &held::WindowAsk {
                name,
                until: ask.until,
                max: Duration::from_secs_f64(max.max(0.0)),
                past,
                json: ask.json,
            },
        ));
        #[cfg(not(feature = "held"))]
        {
            println!("not found: no window {name:?}: this lt is built without held runs");
            return Ok(NOT_FOUND);
        }
    }
    let mut kept = Kept::read(&c);
    let ids = match read::resolve(&kept, ask, &clock) {
        Ok(ids) => ids,
        Err(words) => {
            println!("{words}");
            return Ok(NOT_FOUND);
        }
    };
    let wait = Wait {
        ask,
        c: &c,
        clock: &clock,
        max: Duration::from_secs_f64(max.max(0.0)),
        past,
    };
    Ok(wait.run(&mut kept, &ids))
}

/// Words that cannot be read: said, and 2.
fn unreadable(flag: &str, text: &str) -> i32 {
    eprintln!(
        "lt await: {flag} {text:?} is no duration of at most a year (a number and a unit: 30s, 10 min, 2 h){}",
        if flag == "--past" {
            ", nor a share of the estimate (20%)"
        } else {
            ""
        }
    );
    NOT_FOUND
}

/// One wait, as asked.
struct Wait<'a> {
    ask: &'a Ask,
    c: &'a Config,
    clock: &'a Clock,
    max: Duration,
    past: Option<Past>,
}

/// The pause between two checks of the processes waited on.
const CHECK: Duration = Duration::from_millis(500);

impl Wait<'_> {
    /// Waits until the runs named by `ids` wake it; says why and gives the exit.
    fn run(&self, kept: &mut Kept, ids: &[String]) -> i32 {
        let begun = Instant::now();
        let mut every = 2.0_f64;
        let mut next_read = Instant::now() + Duration::from_secs_f64(every);
        loop {
            let now: Vec<(Known, Now)> = states(kept, ids, || Kept::read(self.c));
            if let Some(code) = self.woken(kept, &now, begun) {
                return code;
            }
            // Sleep to the next check, and read the files again when due or when a process
            // waited on is gone.
            let pids: Vec<(i64, Option<u64>)> = now.iter().filter_map(|(_, n)| n.pid()).collect();
            let until_max = self.max.saturating_sub(begun.elapsed());
            std::thread::sleep(CHECK.min(until_max).max(Duration::from_millis(10)));
            let gone = pids
                .iter()
                .any(|&(pid, start)| !crate::fsutil::process_is(pid, start));
            if gone || Instant::now() >= next_read {
                *kept = Kept::read(self.c);
                if begun.elapsed() > Duration::from_secs(60) {
                    every = (every * 1.5).min(30.0);
                }
                next_read = Instant::now() + Duration::from_secs_f64(every);
            }
        }
    }

    /// Whether the wait is over, and if it is, its lines said and its exit.
    fn woken(&self, kept: &Kept, now: &[(Known, Now)], begun: Instant) -> Option<i32> {
        let done: Vec<Option<Woke>> = now.iter().map(|(_, n)| self.done(n)).collect();
        let at = self.clock.epoch();
        let late: Vec<bool> = now
            .iter()
            .map(|(k, n)| self.due(kept, k, n).is_some_and(|d| at >= d))
            .collect();
        let max = begun.elapsed() >= self.max;
        let whys: Vec<Woke> = if self.ask.all {
            let all_done = done.iter().all(Option::is_some);
            let all_over = done.iter().zip(&late).all(|(d, l)| d.is_some() || *l);
            if all_done {
                done.iter().flatten().copied().collect()
            } else if max {
                done.iter().map(|d| d.unwrap_or(Woke::Max)).collect()
            } else if self.ask.until == AwaitUntil::Estimate && all_over {
                done.iter().map(|d| d.unwrap_or(Woke::Estimate)).collect()
            } else {
                return None;
            }
        } else if let Some(i) = done.iter().position(Option::is_some) {
            return Some(self.say(kept, &now[i..=i], &[done[i]?]));
        } else if max {
            vec![Woke::Max; now.len()]
        } else if self.ask.until == AwaitUntil::Estimate
            && let Some(i) = late.iter().position(|l| *l)
        {
            return Some(self.say(kept, &now[i..=i], &[Woke::Estimate]));
        } else {
            return None;
        };
        Some(self.say(kept, now, &whys))
    }

    /// Whether this run's part of the wait is over, and how.
    fn done(&self, n: &Now) -> Option<Woke> {
        match n {
            // Asked when it starts: one going, or started and ended since, is said as started.
            Now::Ended { .. } | Now::Going { .. } if self.ask.until == AwaitUntil::Started => {
                Some(Woke::Started)
            }
            Now::Ended { .. } | Now::Stopped { .. } => Some(Woke::Ended),
            Now::Lost { .. } => Some(Woke::Lost),
            Now::Left { .. } => Some(Woke::Left),
            _ => None,
        }
    }

    /// When the estimate mode wakes on this run (seconds since the epoch, `--past` added): a
    /// run going, at its start and its estimate; a run waiting, at the queue's expected end of
    /// it. None where nothing says, or the mode is another.
    fn due(&self, kept: &Kept, k: &Known, n: &Now) -> Option<f64> {
        if self.ask.until != AwaitUntil::Estimate {
            return None;
        }
        let (end, minutes) = match n {
            Now::Going { t0, estimate, .. } => {
                let m = (*estimate)?;
                (t0 + m * 60.0, m)
            }
            Now::Waiting { .. } => {
                let m = k.ticket.as_ref()?.expected?;
                (kept.queue_start(k, self.clock)? + m * 60.0, m)
            }
            Now::Held { end, .. } => {
                let (e, m) = (*end)?;
                (e, m.unwrap_or(0.0))
            }
            _ => return None,
        };
        Some(end + self.past.map_or(0.0, |p| p.seconds(minutes)))
    }

    /// Says why the wait woke, a line a run (or `--json`), and gives the exit.
    fn say(&self, kept: &Kept, now: &[(Known, Now)], whys: &[Woke]) -> i32 {
        let code = self.exit(now, whys);
        if self.ask.json {
            let runs: Vec<Value> = now
                .iter()
                .zip(whys)
                .map(|((k, n), w)| self.entry(kept, k, n, *w))
                .collect();
            let why = whys
                .iter()
                .copied()
                .max_by_key(|w| rank(*w))
                .unwrap_or(Woke::Ended);
            println!("{}", json!({"why": why.word(), "exit": code, "runs": runs}));
        } else {
            for ((k, n), w) in now.iter().zip(whys) {
                println!("{}", self.line(kept, k, n, *w));
            }
        }
        code
    }

    /// The exit: the first of `--max`, the estimate and a run that will not run that applies,
    /// else 0 (with `--status`, the first non-zero exit of the runs, in the order named).
    fn exit(&self, now: &[(Known, Now)], whys: &[Woke]) -> i32 {
        if whys.contains(&Woke::Max) {
            return MAX_PASSED;
        }
        if whys.contains(&Woke::Estimate) {
            return STILL_GOING;
        }
        if whys.contains(&Woke::Left) {
            return WILL_NOT_RUN;
        }
        if !self.ask.status {
            return 0;
        }
        now.iter()
            .map(|(_, n)| match n {
                // An exit not kept is never taken for a success.
                Now::Ended { exit, .. } => exit.unwrap_or(1),
                Now::Lost { .. } | Now::Stopped { .. } => 1,
                _ => 0,
            })
            .find(|e| *e != 0)
            .unwrap_or(0)
    }

    /// A run's line.
    fn line(&self, kept: &Kept, k: &Known, n: &Now, w: Woke) -> String {
        let at = self.clock.epoch();
        let name = k.name();
        match (w, n) {
            (Woke::Ended, Now::Ended { exit, minutes, .. }) => format!(
                "ended: {name} took {}, exit {}",
                minutes.map_or_else(|| "a time not known".into(), |m| duration(m, false)),
                exit.map_or_else(|| "not known".into(), |e| e.to_string())
            ),
            (Woke::Lost, Now::Lost { t0 }) => format!(
                "lost: {name} its lt is gone and nothing of its end was kept (started {})",
                self.clock.show(*t0, None)
            ),
            (Woke::Left, Now::Left { why, .. }) => format!("never ran: {name} {why}"),
            (Woke::Ended, Now::Stopped { by }) => format!(
                "stopped: {name}{}",
                by.as_ref()
                    .map(|b| format!(" (by {b})"))
                    .unwrap_or_default()
            ),
            (Woke::Max, Now::Held { window, .. }) => {
                format!("the wait's maximum passed: {name} held for the window {window}")
            }
            (Woke::Estimate, Now::Held { window, .. }) => {
                format!("still held: {name} for the window {window}, past its plan's end")
            }
            (
                Woke::Started,
                Now::Ended {
                    exit, t0, minutes, ..
                },
            ) => format!(
                "started: {name}{}, and has ended since: took {}, exit {}",
                t0.map(|t| format!(" at {}", self.clock.show(t, None)))
                    .unwrap_or_default(),
                minutes.map_or_else(|| "a time not known".into(), |m| duration(m, false)),
                exit.map_or_else(|| "not known".into(), |e| e.to_string())
            ),
            (Woke::Started, Now::Going { t0, .. }) => {
                format!("started: {name} at {}", self.clock.show(*t0, None))
            }
            (Woke::Estimate | Woke::Max, Now::Going { t0, estimate, .. }) => {
                let taken = ((at - t0) / 60.0).max(0.0);
                let expected = estimate.map_or_else(
                    || "no estimate".into(),
                    |m| format!("expected {}", duration(m, false)),
                );
                if w == Woke::Max {
                    format!(
                        "the wait's maximum passed: {name} {} in, still going ({expected})",
                        duration(taken, false)
                    )
                } else {
                    format!(
                        "still going: {name} {} in, {expected}; {}",
                        duration(taken, false),
                        kept.left_words(k, taken)
                    )
                }
            }
            (_, Now::Waiting { since, .. }) => {
                let waited = ((at - since) / 60.0).max(0.0);
                if w == Woke::Max {
                    format!(
                        "the wait's maximum passed: {name} still waiting its turn, {} in the queue",
                        duration(waited, false)
                    )
                } else {
                    format!(
                        "still waiting: {name} {} in the queue, past when the queue expected it to have ended",
                        duration(waited, false)
                    )
                }
            }
            (w, _) => format!("{}: {name}", w.word()),
        }
    }

    /// A run's entry in `--json`.
    fn entry(&self, kept: &Kept, k: &Known, n: &Now, w: Woke) -> Value {
        let iso = |t: f64| self.clock.show(t, Some(crate::clock::Form::Iso));
        let mut v = json!({"id": k.id, "kind": k.kind, "state": n.word(), "why": w.word(),
            "exit": null, "started": null, "ended": null, "took": null, "estimate": null, "left": null});
        match n {
            Now::Ended {
                exit,
                t0,
                t1,
                minutes,
            } => {
                v["exit"] = json!(exit);
                v["started"] = json!(t0.map(iso));
                v["ended"] = json!(t1.map(iso));
                v["took"] = json!(minutes);
            }
            Now::Going { t0, estimate, .. } => {
                let taken = ((self.clock.epoch() - t0) / 60.0).max(0.0);
                v["started"] = json!(iso(*t0));
                v["took"] = json!(taken);
                v["estimate"] = json!(estimate);
                v["left"] = json!(kept.left_minutes(k, taken).map(|(m, _, _)| m));
            }
            Now::Lost { t0 } => v["started"] = json!(iso(*t0)),
            Now::Held { window, end } => {
                v["window"] = json!(window);
                v["estimate"] = json!(end.and_then(|e| e.1));
            }
            Now::Stopped { by } => v["stopped_by"] = json!(by),
            Now::Left { why, .. } => v["left_why"] = json!(why),
            Now::Waiting { .. } => {
                v["estimate"] = json!(k.ticket.as_ref().and_then(|t| t.expected));
            }
        }
        v
    }
}

/// Each run as it stands. A run found lost (its lt gone, nothing kept of its end) is read
/// again (`reread`) a moment later before it is believed: an lt keeps its end just before it
/// exits, which a reading made before then has not seen.
fn states(kept: &mut Kept, ids: &[String], reread: impl FnOnce() -> Kept) -> Vec<(Known, Now)> {
    let read = |kept: &Kept| -> Vec<(Known, Now)> {
        ids.iter()
            .map(|id| {
                let k = kept.known(id);
                let n = k.now();
                (k, n)
            })
            .collect()
    };
    let now = read(kept);
    if now.iter().any(|(_, n)| matches!(n, Now::Lost { .. })) {
        std::thread::sleep(Duration::from_millis(300));
        *kept = reread();
        return read(kept);
    }
    now
}

/// Which of several reasons names the whole wake in `--json`: the one that sets the exit.
fn rank(w: Woke) -> u8 {
    match w {
        Woke::Max => 5,
        Woke::Estimate => 4,
        Woke::Left => 3,
        Woke::Lost => 2,
        Woke::Started => 1,
        Woke::Ended => 0,
    }
}
