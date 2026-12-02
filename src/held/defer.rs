// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs deferred by their class: `[queue.classes.NAME] defer = "WINDOW"` holds a run of the
//! class started outside that window for it, in place of running it, and it exits
//! [`DEFERRED`]. `lt run --now` and a shim's `defer = false` run it at once; a held run's own
//! start is never deferred, nor is anything run inside a timed run (never classed).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

use super::{Deferred, Held, VERSION};
use crate::clock::{Clock, duration};
use crate::config::Config;
use crate::fsutil;
use crate::queue::{Class, DEFERRED, DeferAsk, Prepared};

/// What a run's class's `defer` comes to now.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// Its class defers nothing.
    Nothing,
    /// Held for the window, not run.
    Hold { window: String },
    /// Run: the window is open.
    Inside { window: String },
    /// Run, for this: `--now`, the shim's `defer = false`, a held run's own start.
    Off { window: String, why: &'static str },
    /// Run: held runs are off here (`[queue.held] enabled = false`).
    HeldOff { window: String },
    /// Run: a linear-time file that applies here (the project's, a directory's, with the
    /// shims file beside each) is not allowed, so `defer` waits for it.
    NotAllowed { window: String, file: PathBuf },
}

/// What `defer` comes to for a run of `class` asking `ask`, now. Writes nothing.
pub fn verdict(c: &Config, clock: &Clock, class: Option<&Class>, ask: &DeferAsk) -> Verdict {
    let Some(window) = class.and_then(|k| k.defer.clone()) else {
        return Verdict::Nothing;
    };
    if let Some(why) = ask.off {
        return Verdict::Off { window, why };
    }
    if c.queue.held_off {
        return Verdict::HeldOff { window };
    }
    if let Some(file) = not_allowed_here(c) {
        return Verdict::NotAllowed { window, file };
    }
    let now = clock.epoch();
    let open = c
        .queue
        .windows
        .get(&window)
        .and_then(|w| w.opening(clock, now))
        .is_some_and(|o| o.open <= now);
    if open {
        Verdict::Inside { window }
    } else {
        Verdict::Hold { window }
    }
}

/// The first linear-time file that applies here, but the user's own, that is not allowed (or
/// changed since it was): its shims file is allowed with it. While one is, no run is deferred:
/// what such a file says could otherwise move a run of the user's into a deferring class (a
/// shim's kind or queue, the queue turned on, a pattern that redacts a kind, the zone, the
/// record an estimate reads), and a run moved from now to a window starts unattended.
fn not_allowed_here(c: &Config) -> Option<PathBuf> {
    c.levels
        .files
        .iter()
        .find(|f| f.kind != crate::levels::Kind::User && !f.trusted)
        .map(|f| f.path.clone())
}

impl Verdict {
    /// For `lt config --for`: the window, whether the run would be held, and in words; None
    /// where its class defers nothing.
    pub fn said(&self) -> Option<(String, bool, String)> {
        let (window, held, words) = match self {
            Verdict::Nothing => return None,
            Verdict::Hold { window } => (
                window,
                true,
                "outside it now, so it would be held for it and not run (exit 77; `lt run --now` runs it at once)".to_string(),
            ),
            Verdict::Inside { window } => (window, false, "inside the window now, so it runs".into()),
            Verdict::Off { window, why } => (window, false, format!("not applied ({why})")),
            Verdict::HeldOff { window } => (
                window,
                false,
                "not applied (held runs are off here: [queue.held] enabled = false)".into(),
            ),
            Verdict::NotAllowed { window, file } => (
                window,
                false,
                format!(
                    "not applied ({} applies here and is not allowed: `lt allow`)",
                    file.display()
                ),
            ),
        };
        Some((
            window.clone(),
            held,
            format!("to the window {window}: {words}"),
        ))
    }
}

/// A run as it was asked for, kept where it is held in place of running.
pub struct Run<'a> {
    /// The id the run has: kept on the deferral.
    pub id: &'a str,
    pub kind: Option<&'a str>,
    pub argv: &'a [String],
    pub units: Option<f64>,
    pub note: Option<&'a str>,
}

/// A run's class's `defer` at its start (its ticket made, before it waits): None to run it,
/// having said why its class's `defer` is not applied where that is worth saying and the run
/// speaks; else the exit status of a run held in its place ([`DEFERRED`]), or of one that
/// could be neither run nor held (2). That it was held is said on standard error, always.
pub fn at_start(
    c: &Config,
    clock: &Clock,
    p: &Prepared,
    ask: &DeferAsk,
    run: &Run,
    speaks: bool,
) -> Option<i32> {
    let class = &p.class;
    match verdict(c, clock, p.conf.classes.get(class), ask) {
        Verdict::Hold { window } => Some(hold(c, clock, p, ask, run, &window)),
        Verdict::HeldOff { window } => {
            if speaks && off_not_yet_said(c, class, &window) {
                say(&format!(
                    "lt: the class {class} defers its runs to the window {window}, but held runs are off here ([queue.held] enabled = false): they go now"
                ));
            }
            None
        }
        Verdict::NotAllowed { window, file } => {
            if speaks {
                say(&format!(
                    "lt: the class {class} defers its runs to the window {window}, but {} applies here and is not allowed: this run goes now (read it and the shims file beside it, then `lt allow`)",
                    file.display()
                ));
            }
            None
        }
        Verdict::Nothing | Verdict::Inside { .. } | Verdict::Off { .. } => None,
    }
}

/// The run held for `window`, and said; its exit status.
fn hold(c: &Config, clock: &Clock, p: &Prepared, ask: &DeferAsk, run: &Run, window: &str) -> i32 {
    let class = &p.class;
    let for_ = ask
        .for_
        .clone()
        .filter(|f| !f.trim().is_empty())
        .unwrap_or_else(|| format!("deferred: the class {class}"));
    let from = ask
        .shim
        .as_ref()
        .map_or_else(|| "lt run".to_string(), |s| format!("the shim {s}"));
    let asked = Held {
        version: VERSION,
        id: 0,
        kind: run.kind.map(String::from),
        argv: run.argv.to_vec(),
        dir: String::new(),
        window: window.to_string(),
        for_,
        // Who asks, where it is said: so a deferred run is in its asker's `lt queue mine`.
        asker: super::marks::deferral_asker(),
        group: p.me.group.clone(),
        added: 0.0,
        host: String::new(),
        path: None,
        config: None,
        env: BTreeMap::new(),
        notes_sha: None,
        units: run.units,
        note: run.note.map(String::from),
        // Named by the run (a flag, its shim, its group): it starts in it as it would have now.
        class: (p.rule.key == "asked").then(|| class.clone()),
        deferred: Some(Deferred {
            class: class.clone(),
            from,
            run: Some(run.id.to_string()),
        }),
    };
    let by = asked.asker.clone();
    match super::commands::hold_now(c, clock, asked, by.as_deref(), None) {
        Ok(h) => {
            let now = clock.epoch();
            let opens = c
                .queue
                .windows
                .get(window)
                .and_then(|w| w.opening(clock, now))
                .map(|o| {
                    format!(
                        ", which opens {} {} (in {})",
                        clock.show(o.open, None),
                        clock.zone_name(),
                        duration((o.open - now).max(0.0) / 60.0, false)
                    )
                })
                .unwrap_or_default();
            say(&format!(
                "lt: not run now: the class {class} defers it to the window {window}{opens}; held as #{n} (`lt queue show {n}`; `lt run --now` runs it at once)",
                n = h.id
            ));
            DEFERRED
        }
        Err(e) => {
            say(&format!(
                "lt: not run: the class {class} defers it to the window {window}, and it could not be held ({e}): `lt run --now` runs it at once"
            ));
            2
        }
    }
}

/// A line on standard error that never stops the run (a closed pipe loses it).
fn say(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// The file in a checkout's state that says which classes' `defer` held runs being off was
/// already said of.
const OFF_SAID: &str = "defer-off-said";

/// Whether that held runs are off was not yet said of `class` deferring to `window`; marked
/// said if so. Once a class and window, as the classes held back are said once.
fn off_not_yet_said(c: &Config, class: &str, window: &str) -> bool {
    let Ok(state) = crate::state::ensure(&c.root) else {
        return true;
    };
    let at = state.join(OFF_SAID);
    let key = format!("{class} {window}");
    let text = std::fs::read_to_string(&at).unwrap_or_default();
    if text.lines().any(|l| l == key) {
        return false;
    }
    let _ = fsutil::write_by_rename(&at, format!("{text}{key}\n").as_bytes());
    true
}
