// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt await` on runs held for later: each held run of this checkout as a run to wait on
//! (`#N`), a run its class deferred found by its own id, and a window waited on to its opening
//! or to its runs' end.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::json;

use super::read::{HeldNow, Known};
use super::{MAX_PASSED, NOT_FOUND, Past, STILL_GOING, WILL_NOT_RUN};
use crate::cli::AwaitUntil;
use crate::clock::Clock;
use crate::config::Config;
use crate::held::{Entry, State};
use crate::timer::Timer;

/// Each held run of this checkout into `runs`: as `#N`, and, where its class deferred it, by
/// the id its run had. A held run going takes its start line's (its attempt's) facts.
pub(super) fn add(c: &Config, clock: &Clock, runs: &mut BTreeMap<String, Known>) {
    let entries = crate::held::list(&c.state_dir).unwrap_or_default();
    let ends = plan_ends(c, clock, &entries);
    for e in &entries {
        let n = e.run.id;
        let kind = e.run.kind_words().to_string();
        let running = e.events.iter().rev().find(|v| v.event == "running");
        let now = held_now(c, e, running, ends.get(&n).copied());
        let mut k = running
            .and_then(|r| attempt_of(runs, n, r))
            .unwrap_or_default();
        k.run_id = (!k.id.is_empty()).then(|| k.id.clone());
        k.id = format!("#{n}");
        k.kind.clone_from(&kind);
        k.here = false;
        k.running = running.map(|r| {
            (
                r.t,
                r.more.get("estimated").and_then(serde_json::Value::as_f64),
            )
        });
        k.held = Some(now);
        let deferred_as = e.run.deferred.as_ref().and_then(|d| d.run.clone());
        // Once it has left its hold, a deferred run's own id follows it, as `#N` does.
        if e.state != State::Held
            && let Some(rid) = &deferred_as
        {
            let mut alias = k.clone();
            alias.deferred_as = Some(rid.clone());
            alias.here = true;
            alias.added = Some(e.run.added);
            runs.insert(rid.clone(), alias);
        }
        runs.insert(k.id.clone(), k);
        // A deferred run still held, by its own id: it will not run now, and says where it went.
        if e.state == State::Held
            && let Some(rid) = deferred_as
        {
            let k = runs.entry(rid.clone()).or_insert_with(|| Known::named(rid));
            k.kind.clone_from(&kind);
            k.here = true;
            k.added = Some(e.run.added);
            k.held = Some(HeldNow::Deferred {
                n,
                window: e.run.window.clone(),
            });
        }
    }
}

/// The start line of a held run's attempt (its `running` line): the one its starter kept, by
/// the starter's process (its pid, on both lines), naming the run, kept after the attempt
/// began. Never by time alone: an earlier attempt begun moments before is another's.
fn attempt_of(
    runs: &BTreeMap<String, Known>,
    n: u64,
    running: &crate::held::Event,
) -> Option<Known> {
    let pid = running
        .more
        .get("pid")
        .and_then(serde_json::Value::as_i64)?;
    runs.values()
        .filter(|k| {
            k.start.as_ref().is_some_and(|s| {
                s["held"].as_u64() == Some(n)
                    && s["pid"].as_i64() == Some(pid)
                    && s["t0"].as_f64().is_some_and(|t0| t0 >= running.t - 5.0)
            })
        })
        .max_by(|a, b| super::read::later_of(a, b))
        .cloned()
}

/// Where a held run stands, from its events. One stopped is still going ("stopping") until its
/// attempt is over, as `retry` judges it: its starter's end written, or its starter and its
/// command's group gone.
fn held_now(
    c: &Config,
    e: &Entry,
    running: Option<&crate::held::Event>,
    end: Option<(f64, Option<f64>)>,
) -> HeldNow {
    let lines = crate::held::in_force(&e.events);
    let last = |name: &str| lines.iter().rev().find(|v| v.event == name).copied();
    match &e.state {
        State::Held => HeldNow::Held {
            window: e.run.window.clone(),
            end,
        },
        State::Running => HeldNow::Running,
        State::Ended => {
            let ended = last("ended");
            let num = |k: &str| {
                ended
                    .and_then(|v| v.more.get(k))
                    .and_then(serde_json::Value::as_f64)
            };
            HeldNow::Ended {
                exit: ended
                    .and_then(|v| v.more.get("exit"))
                    .and_then(serde_json::Value::as_i64)
                    .map(|x| x as i32),
                t0: running.map(|r| r.t),
                t1: ended.map(|v| v.t),
                minutes: num("minutes"),
            }
        }
        // Stopped before its command: nothing ran or runs; its starter, if it still lives, only
        // leaves. The stopped answer at once, never a run going since no start.
        State::Stopped if stopped_before_command(e) => HeldNow::Stopped {
            by: last("stopped").and_then(|v| v.by.clone()),
        },
        State::Stopped if !attempt_over(c, e) => HeldNow::Stopping {
            t0: running.map_or(0.0, |r| r.t),
            pid: crate::held::drain::claim_of(&c.state_dir, e.run.id)
                .map(|cl| (i64::from(cl.pid), cl.pid_start)),
        },
        State::Stopped => HeldNow::Stopped {
            by: last("stopped").and_then(|v| v.by.clone()),
        },
        State::Cancelled => HeldNow::Over {
            why: "was cancelled".into(),
        },
        State::Left => HeldNow::Over {
            why: format!(
                "left for good ({})",
                last("left")
                    .and_then(|v| v.more.get("why"))
                    .and_then(|w| w.as_str())
                    .unwrap_or("left")
            ),
        },
        State::SetAside => HeldNow::Over {
            why: "was set aside".into(),
        },
        other => HeldNow::Over {
            why: other.alone_words(),
        },
    }
}

/// Whether a held run's stop was of an attempt that never reached its command: its latest
/// `stopped` names an attempt with no `running`.
fn stopped_before_command(e: &Entry) -> bool {
    let lines = crate::held::in_force(&e.events);
    let Some(stop) = lines.iter().rev().find(|v| v.event == "stopped") else {
        return false;
    };
    let Some(k) = crate::held::attempt_of(stop) else {
        return false;
    };
    crate::held::attempt_lines(&e.events, Some(k))
        .iter()
        .all(|v| v.event != "running")
}

/// Whether a held run's latest attempt is over: its starter's end written, or, its starter
/// gone (or another host's, which is not judged from here), nothing of its command's group left.
fn attempt_over(c: &Config, e: &Entry) -> bool {
    if crate::held::current_ended(&e.events) {
        return true;
    }
    let claim = crate::held::drain::claim_of(&c.state_dir, e.run.id);
    if claim.as_ref().is_some_and(crate::held::drain::Claim::holds) {
        return false;
    }
    crate::held::group_provable(crate::held::current_group(&e.events)).is_none()
}

/// When each run still held is planned to end, and its estimate, by its window's plan as it
/// stands now: only where every run before it has an estimate and it starts before `until`.
fn plan_ends(c: &Config, clock: &Clock, entries: &[Entry]) -> BTreeMap<u64, (f64, Option<f64>)> {
    let mut out = BTreeMap::new();
    let now = clock.epoch();
    let Ok(mut t) = Timer::new(c.clone()) else {
        return out;
    };
    // An estimate here keeps no model: `lt await` writes nothing.
    t.keep_model = false;
    for w in c.queue.windows.values() {
        if !entries
            .iter()
            .any(|e| e.state == State::Held && e.run.window == w.name)
        {
            continue;
        }
        let Some(opening) = w.opening(clock, now) else {
            continue;
        };
        let plan = crate::held::plan::plan(w, opening, now, entries, clock, |r| {
            let command = r.kind.is_none().then_some(r.argv.as_slice());
            t.estimate_best(r.kind.as_deref(), r.units, command, false)
        });
        for (i, row) in plan.rows.iter().enumerate() {
            let known_before = plan.rows[..i].iter().all(|x| x.minutes.is_some());
            if known_before && row.minutes.is_some() && row.start <= plan.until {
                out.insert(row.id, (row.end, row.minutes));
            }
        }
    }
    out
}

/// The plan's end of a window's runs still held, where every one has an estimate.
fn window_end(c: &Config, clock: &Clock, name: &str, entries: &[Entry]) -> Option<f64> {
    let ends = plan_ends(c, clock, entries);
    let mine: Vec<u64> = entries
        .iter()
        .filter(|e| e.state == State::Held && e.run.window == name)
        .map(|e| e.run.id)
        .collect();
    if mine.is_empty() || mine.iter().any(|n| !ends.contains_key(n)) {
        return None;
    }
    mine.iter()
        .filter_map(|n| ends.get(n))
        .map(|e| e.0)
        .reduce(f64::max)
}

/// What a wait on a window was asked.
pub(super) struct WindowAsk<'a> {
    pub(super) name: &'a str,
    pub(super) until: AwaitUntil,
    pub(super) max: Duration,
    pub(super) past: Option<Past>,
    pub(super) json: bool,
}

/// `lt await --window W`: to its opening (`started`), to its runs' end (`ended`; the drain of
/// an opening seen open has ended once its `until` has passed with nothing going), or to its
/// plan's end (`estimate`). Its exit.
pub(super) fn wait_window(c: &Config, clock: &Clock, ask: &WindowAsk) -> i32 {
    if c.queue.held_off {
        println!(
            "not found: runs are not held here ([queue.held] enabled = false): the window {} starts nothing",
            ask.name
        );
        return NOT_FOUND;
    }
    let Some(w) = c.queue.windows.get(ask.name) else {
        let names: Vec<&str> = c.queue.windows.keys().map(String::as_str).collect();
        println!(
            "not found: no window {:?}; the windows are {}",
            ask.name,
            if names.is_empty() {
                "none".to_string()
            } else {
                names.join(", ")
            }
        );
        return NOT_FOUND;
    };
    if w.opening(clock, clock.epoch()).is_none() {
        println!("not found: the window {} opens on no day", ask.name);
        return NOT_FOUND;
    }
    let begun = Instant::now();
    let mut entries = crate::held::list(&c.state_dir).unwrap_or_default();
    let mut read_at = Instant::now();
    let mut end = window_end(c, clock, ask.name, &entries);
    let mut open_until: Option<f64> = None;
    loop {
        let now = clock.epoch();
        let opening = w.opening(clock, now);
        let open = opening.is_some_and(|o| o.open <= now);
        if open {
            open_until = opening.map(|o| o.until);
        }
        let mine = entries.iter().filter(|e| e.run.window == ask.name);
        let going = mine.clone().filter(|e| e.state == State::Running).count();
        let held = mine.clone().filter(|e| e.state == State::Held).count();
        let ended = mine.filter(|e| e.state == State::Ended).count();
        let seen = Seen {
            now,
            opening,
            open,
            going,
            held,
            ended,
            open_until,
            end,
            max_passed: begun.elapsed() >= ask.max,
        };
        let said = decide(ask, clock, &seen);
        if let Some((why, code, line)) = said {
            if ask.json {
                println!(
                    "{}",
                    json!({"why": why, "exit": code, "window": ask.name, "going": going, "held": held, "ended": ended})
                );
            } else {
                println!("{line}");
            }
            return code;
        }
        std::thread::sleep(
            super::CHECK
                .min(ask.max.saturating_sub(begun.elapsed()))
                .max(Duration::from_millis(10)),
        );
        if read_at.elapsed() >= Duration::from_secs(2) {
            entries = crate::held::list(&c.state_dir).unwrap_or_default();
            end = window_end(c, clock, ask.name, &entries);
            read_at = Instant::now();
        }
    }
}

/// What a wait on a window has seen at one look.
struct Seen {
    now: f64,
    opening: Option<crate::queue::window::Opening>,
    open: bool,
    going: usize,
    held: usize,
    ended: usize,
    /// The `until` of an opening seen open during the wait.
    open_until: Option<f64>,
    /// The window's plan's end, where every run held for it has an estimate.
    end: Option<f64>,
    max_passed: bool,
}

/// Whether the wait on a window is over, and if so why, its exit and its line.
fn decide(ask: &WindowAsk, clock: &Clock, s: &Seen) -> Option<(&'static str, i32, String)> {
    let at = |t: f64| clock.show(t, None);
    if ask.until == AwaitUntil::Started && (s.open || s.going > 0) {
        Some((
            "opened",
            0,
            format!(
                "opened: the window {} at {} (open until {})",
                ask.name,
                at(s.opening.map_or(s.now, |o| o.open)),
                at(s.opening.map_or(s.now, |o| o.until))
            ),
        ))
    } else if ask.until != AwaitUntil::Started && s.going == 0 && s.held == 0 {
        Some((
            "over",
            0,
            format!(
                "over: the window {}: nothing of it is held or going ({} ended)",
                ask.name, s.ended
            ),
        ))
    } else if ask.until != AwaitUntil::Started
        && s.going == 0
        && let Some(u) = s.open_until.filter(|u| s.now >= *u)
    {
        Some((
            "closed",
            WILL_NOT_RUN,
            format!(
                "closed: the window {} closed at {} with {} still held, unrun: they stay held for its next opening",
                ask.name,
                at(u),
                s.held
            ),
        ))
    } else if s.max_passed {
        let state = if s.open || s.going > 0 {
            format!("open, {} going and {} held", s.going, s.held)
        } else {
            format!(
                "{} held, opening {}",
                s.held,
                s.opening.map_or_else(|| "on no day".into(), |o| at(o.open))
            )
        };
        Some((
            "max",
            MAX_PASSED,
            format!("the wait's maximum passed: the window {} {state}", ask.name),
        ))
    } else if ask.until == AwaitUntil::Estimate
        && let Some(e) = s.end
        && s.now
            >= e + ask.past.map_or(0.0, |p| {
                // A share is of the plan's length, from the opening to its end.
                p.seconds(s.opening.map_or(0.0, |o| ((e - o.open) / 60.0).max(0.0)))
            })
    {
        Some((
            "still going",
            STILL_GOING,
            format!(
                "still going: the window {}, past its plan's end ({}): {} going, {} held",
                ask.name,
                at(e),
                s.going,
                s.held
            ),
        ))
    } else {
        None
    }
}
