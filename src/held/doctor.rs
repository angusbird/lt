// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt doctor`'s check of held runs: which are held (`lt queue drain` inside their window starts
//! them), a window that passed with runs held and no drain, what was left half written, and what
//! left for good in the last day.

use super::{Entry, State};
use crate::doctor::{Check, Ctx, Finding, Status};

pub const CHECKS: &[Check] = &[Check {
    id: "held.windows",
    looks_at: "runs held for later: which are held, a window passed with runs held, half-written runs, directories left being removed, runs that left for good in the last day",
    faults: &[
        (
            "a window passed with runs held and no drain",
            "`lt queue drain` inside the window, at its next opening",
        ),
        (
            "a run's directory with no run.json, older than an hour (its writer stopped)",
            "lt queue held --remove-half N",
        ),
        (
            "a directory left in held/removing/ by a `lt queue held --remove-half` stopped between its two steps",
            "look at it; where it holds a run.json, move it back to held/N, else remove it",
        ),
        (
            "a run left for good: its directory is gone, or leads outside the project",
            "hold it again from where it should run",
        ),
    ],
    slow: false,
    network: false,
    needs_config: true,
    run: windows,
}];

/// How long a half-written run's directory stands before it is taken for one whose writer
/// stopped (seconds).
pub const HALF_AGE: u64 = 3600;

/// A half-written run's directory and its age in seconds, by the file system's clock.
pub fn half_age(dir: &std::path::Path) -> Option<u64> {
    // A link's own time, never what it leads to.
    let m = std::fs::symlink_metadata(dir).ok()?.modified().ok()?;
    std::time::SystemTime::now()
        .duration_since(m)
        .ok()
        .map(|d| d.as_secs())
}

fn windows(ctx: &Ctx) -> Vec<Finding> {
    let id = "held.windows";
    let Ok(c) = &ctx.config else { return vec![] };
    let Ok(clock) = c.clock() else { return vec![] };
    let now = clock.epoch();
    let state = c.state_dir.clone();
    let (runs, half) = super::list_all(&state);
    let mut out = vec![];
    for n in half {
        let Ok(dir) = super::run_dir(&super::dir_in(&state), n) else {
            continue;
        };
        if half_age(&dir).is_some_and(|a| a >= HALF_AGE) {
            out.push(
                Finding::warn(
                    id,
                    format!("#{n} is half written ({} holds no run.json), and has been for over an hour", dir.display()),
                    "its writer stopped; it is passed over, and keeps its number",
                )
                .fix(format!("lt queue held --remove-half {n}")),
            );
        }
    }
    // Taken aside by a `--remove-half` that stopped before it removed it: no run, and nothing
    // else removes it.
    let removing = super::dir_in(&state).join("removing");
    for left in std::fs::read_dir(&removing).into_iter().flatten().flatten() {
        let at = left.path().display().to_string();
        out.push(
            Finding::warn(
                id,
                format!("{at} was left there by `lt queue held --remove-half`, stopped between its two steps"),
                "it is no run, and nothing removes it",
            )
            .fix(format!("look at it; where it holds a run.json, move it back to held/ under its number; else rm -r {at}")),
        );
    }
    out.extend(left_for_good(id, &runs, now));
    let held: Vec<&Entry> = runs.iter().filter(|e| e.state == State::Held).collect();
    if !held.is_empty() {
        out.push(Finding::info(
            id,
            format!(
                "{} run(s) held for a window: `lt queue drain` inside it starts them",
                held.len()
            ),
        ));
    }
    for w in c.queue.windows.values() {
        let Some(prev) = super::drain::passed(w, &clock, now) else {
            continue;
        };
        let opening = serde_json::json!(prev.open);
        let missed: Vec<String> = held
            .iter()
            .filter(|e| e.run.window == w.name && e.held_since() < prev.until)
            .filter(|e| {
                !e.events
                    .iter()
                    .any(|ev| ev.event == "left" && ev.more.get("opening") == Some(&opening))
            })
            .map(|e| e.tag())
            .collect();
        if !missed.is_empty() {
            out.push(
                Finding::warn(
                    id,
                    format!(
                        "the window {} passed (until {}) with {} held and no drain",
                        w.name,
                        clock.show(prev.until, None),
                        missed.join(", ")
                    ),
                    "no drain ran in that opening",
                )
                .fix("`lt queue drain` inside the window, at its next opening"),
            );
        }
    }
    // Nothing held and nothing left: nothing to say. Else what is only said leaves the ok.
    if !out.is_empty()
        && !out
            .iter()
            .any(|f| matches!(f.status, Status::Warn | Status::Fail))
    {
        out.push(Finding::ok(
            id,
            "no opening went by with runs held and no drain, and no run is half written",
        ));
    }
    out
}

/// How long a run that left for good is named: a day, after which `lt queue show` alone says it.
const LEFT_SAID: f64 = 86_400.0;

/// The runs that left for good (their directory gone, or leading outside) in the last day, each
/// named.
fn left_for_good(id: &str, runs: &[Entry], now: f64) -> Vec<Finding> {
    let mut out = vec![];
    for e in runs.iter().filter(|e| e.state == State::Left) {
        let Some(left) = e.events.iter().rev().find(|ev| ev.event == "left") else {
            continue;
        };
        if left.t < now - LEFT_SAID {
            continue;
        }
        let why = left
            .more
            .get("why")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("left");
        let words = if why == "gone" {
            "is gone"
        } else {
            "leads outside the project"
        };
        out.push(
            Finding::info(
                id,
                format!(
                    "{} left for good: its directory {} {words} ({why})",
                    e.tag(),
                    e.run.dir
                ),
            )
            .fix("hold it again from where it should run"),
        );
    }
    out
}
