// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt config --for -- CMD`: what would govern a command run here now, said from the answers
//! a real run acts on, never worked out again beside them. A shim's call goes through
//! `shims::reach` (the function `exec_shim` acts on), a timed run through `Timer::plan` (the
//! one `Timer::run` takes its record, estimate and queue from), its turn through
//! `queue::prepare` and `queue::would` (what `queue::turn_prepared` waits on). This module
//! only reads those answers and says them, with where each setting came from.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::clock::{Clock, Form, duration};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::queue::{Ask, Prep, Prepared};
use crate::shims::{self, Facts, LetThrough, Reach};
use crate::timer::{Estimate, Plan, Speech, Timer};

/// How the command would be started: typed as it is (a shim may reach it), or `lt run`.
pub enum How {
    Typed(Vec<String>),
    Run {
        /// The command as typed, `lt run` and its flags included.
        typed: Vec<String>,
        kind: Option<String>,
        units: Option<f64>,
        ask: Ask,
        /// `--background` or `--no-background`.
        background: Option<bool>,
        /// `--now`: its class's `defer` not applied.
        now: bool,
        stamp: bool,
        command: Vec<String>,
    },
}

#[derive(Serialize, Default)]
pub struct Report {
    pub command: Vec<String>,
    /// The directory it is resolved from.
    pub at: String,
    pub now: String,
    pub zone: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zone_from: Option<String>,
    pub reached: Reached,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept: Option<Kept>,
    /// The tree's estimate, which the run says, keeps and queues by.
    pub estimate: Option<Est>,
    /// What `lt estimate` and the stamps answer, where it differs from the run's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimate_lt: Option<Est>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue: Option<Queued>,
    pub says: String,
    pub held: Vec<String>,
}

#[derive(Serialize, Default)]
pub struct Reached {
    /// "shim", "lt run", or "itself" (no shim comes first on PATH).
    pub by: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shim: Option<String>,
    /// The shim's file on PATH, and whether it is a script or a link.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    /// The files its definition was laid from, the farther first.
    pub defined_in: Vec<String>,
    /// Each of its settings that bears on this call, with the file and line it came from
    /// (with `--origin`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<Setting>,
    pub timed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub untimed: Option<String>,
    /// The program that would run, its path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub real: Option<String>,
    /// The command as it would run, its placeholders filled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runs: Option<Vec<String>>,
    /// Placeholders that could not be filled: it would not run (exit 2).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_run: Vec<String>,
    /// It would not run at all: no real program (127), or a placeholder unfilled (2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
}

#[derive(Serialize, Default)]
pub struct Setting {
    pub key: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

#[derive(Serialize, Default)]
pub struct Kept {
    /// The call made alike and redacted, as the record keeps it.
    pub call: String,
    pub family: String,
    pub kind: Option<String>,
    pub kind_from: String,
    /// Where its record goes.
    pub record: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record_from: Option<String>,
    /// When it is kept.
    pub kept_when: String,
    /// At the background's priority, and why; absent where at the usual one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept_from: Option<String>,
    /// How deep in timed runs it would be (inside one, it never queues).
    pub nested: u32,
}

#[derive(Serialize, Default)]
pub struct Est {
    pub minutes: f64,
    pub low: f64,
    pub high: f64,
    pub runs: u32,
    pub rung: String,
    pub basis: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// When it would end if started now.
    pub ends: String,
}

#[derive(Serialize, Default)]
pub struct Queued {
    pub queued: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why_not: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why_not_from: Option<String>,
    /// The queue's name ("" for `[queue]`) and its directory.
    pub queue: String,
    pub dir: String,
    pub class: String,
    pub rule: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_from: Option<String>,
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_from: Option<String>,
    pub tier: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier_from: Option<String>,
    pub priority: i64,
    pub exclusive: bool,
    pub at_once: Option<u32>,
    pub load_under: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_disk: Option<String>,
    pub max_wait_minutes: f64,
    pub then: String,
    /// `auto`'s bound on a run already going, where `auto` decides.
    pub auto: Option<f64>,
    /// Whether it would start at once, and else when, and what it would be told.
    pub starts_now: bool,
    pub expected_start: Option<String>,
    pub lines: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<(String, String)>,
    /// Its class's `beside`: the classes it may run beside, each with the variables a run
    /// beside it is given, whether or not one runs now. None where the class has no `beside`
    /// (it runs beside any class, given nothing).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beside: Option<BTreeMap<String, BTreeMap<String, String>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beside_from: Option<String>,
    /// Its class's `defer`, where it has one: the window, whether the run would be held, and
    /// in words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defer: Option<DeferSaid>,
}

/// What a class's `defer` would do with the run now.
#[derive(Serialize, Default)]
pub struct DeferSaid {
    pub window: String,
    pub held: bool,
    pub words: String,
}

/// `lt config --for`: the report, printed as text or JSON.
pub fn cmd_for(how: How, origin: bool, json: bool) -> Result<i32> {
    let r = report(how, origin)?;
    if json {
        println!(
            "{}",
            serde_json::to_string(&r).map_err(|e| Error(e.to_string()))?
        );
    } else {
        print!("{}", text(&r));
    }
    Ok(0)
}

/// What would govern the command, from here, now.
#[expect(
    clippy::too_many_lines,
    reason = "one step a part of the report, in the order a run meets them"
)]
pub fn report(how: How, origin: bool) -> Result<Report> {
    let at = std::env::current_dir().map_err(|e| Error(format!("the working directory: {e}")))?;
    let mut r = Report {
        at: at.display().to_string(),
        ..Report::default()
    };
    let depth: u32 = crate::own_var("LINEAR_TIME_DEPTH")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    match how {
        How::Typed(command) => {
            r.command.clone_from(&command);
            let lt = shims::lt_exe()?;
            let (program, args) = command
                .split_first()
                .ok_or_else(|| Error("no command: lt config --for -- <command ...>".into()))?;
            let name = Path::new(program)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let found = if program.contains('/') {
                Some(PathBuf::from(program)).filter(|p| p.is_file())
            } else {
                shims::first_on_path(program)
            };
            let shim_file = found.filter(|p| shims::is_shim(p, &lt));
            let loaded = shims::load_for_call();
            let Some(file) = shim_file else {
                // Nothing of lt's stands in its way: it runs as it is.
                r.reached.by = "itself".into();
                r.reached.real = shims::first_on_path(program)
                    .map(|p| p.display().to_string())
                    .or_else(|| program.contains('/').then(|| program.clone()));
                let defined = loaded
                    .as_ref()
                    .ok()
                    .and_then(Option::as_ref)
                    .is_some_and(|e| e.defs.contains_key(&name));
                r.reached.untimed = Some(if defined {
                    format!(
                        "a shim {name} is defined, but none comes first on PATH: `lt shims install`, and evaluate what `lt shims env` prints, which puts the shims first on PATH"
                    )
                } else {
                    format!(
                        "no shim of {name} comes first on PATH, so it runs untimed: `lt run -- {}` would time it",
                        command.join(" ")
                    )
                });
                if r.reached.real.is_none() {
                    r.reached.exit = Some(127);
                }
                r.reached.runs = Some(command.clone());
                return finish_reached(r, &Ok(None), origin);
            };
            let link = file.canonicalize().is_ok_and(|t| {
                t == lt
                    || t.file_name()
                        .is_some_and(|n| n == "lt" || n == "linear-time")
            });
            let here = (!link)
                .then(|| file.parent().map(Path::to_path_buf))
                .flatten();
            r.reached.by = "shim".into();
            r.reached.shim = Some(name.clone());
            r.reached.file = Some(file.display().to_string());
            r.reached.style = Some(if link { "link" } else { "script" }.into());
            if let Ok(Some(e)) = &loaded {
                r.reached.defined_in = e
                    .from
                    .get(&name)
                    .into_iter()
                    .flatten()
                    .map(|p| p.display().to_string())
                    .collect();
                if let Some(d) = e.defs.get(&name) {
                    r.reached.settings = settings(e, d, origin);
                }
                for h in e.queue_held.get(&name).into_iter().flatten() {
                    r.held.push(format!("the shim {name}'s {h}"));
                }
            }
            let reach = shims::reach(&loaded, here.as_deref(), &name, args, Facts::now(), &lt);
            match reach {
                Reach::NoReal => {
                    r.reached.untimed = Some(format!("no real {name} on PATH past the shims"));
                    r.reached.exit = Some(127);
                    return finish_reached(r, &loaded, origin);
                }
                Reach::NotRun(e) => {
                    r.reached.not_run = e;
                    r.reached.exit = Some(2);
                    r.reached.untimed = Some(
                        "a placeholder in its arguments could not be filled: nothing runs".into(),
                    );
                    return finish_reached(r, &loaded, origin);
                }
                Reach::Untimed { cmd, why } => {
                    r.reached.real = cmd.first().cloned();
                    r.reached.runs = Some(cmd);
                    if let LetThrough::Held(p) = &why {
                        r.held.push(format!(
                            "the shim {name}'s runs, real or stamp, from {} (not yet allowed: `lt allow {}`)",
                            p.display(),
                            p.parent().unwrap_or(Path::new(".")).display()
                        ));
                    }
                    r.reached.untimed = Some(why.words());
                    return finish_reached(r, &loaded, origin);
                }
                Reach::Timed(t) => {
                    r.reached.timed = true;
                    r.reached.real = t.cmd.first().cloned();
                    r.reached.runs = Some(t.cmd.clone());
                    r.says = says(t.speech);
                    if let Some(w) = &t.ask_err {
                        r.held.push(format!("not queued by its own keys: {w}"));
                    }
                    let kind_from = t
                        .shim
                        .kind
                        .as_ref()
                        .map(|k| format!("the shim's kind = {k:?}"));
                    let mut timer = Timer::new(t.config.clone())?;
                    timer.background_ask = t.shim.background;
                    let run = RunArgs {
                        kind: t.kind.clone(),
                        units: None,
                        ask: t.ask.clone(),
                        command: t.cmd.clone(),
                        depth,
                        kind_from,
                        min_seconds: t.min_seconds,
                        defer: crate::queue::DeferAsk {
                            off: (!t.shim.defer).then_some(crate::queue::OFF_SHIM),
                            for_: None,
                            shim: Some(name.clone()),
                        },
                        asked_group: format!(
                            "the shim's group{}",
                            r.reached
                                .settings
                                .iter()
                                .find(|s| s.key == "group")
                                .and_then(|s| s.origin.as_ref())
                                .map(|o| format!(", {o}"))
                                .unwrap_or_default()
                        ),
                    };
                    plan_into(&mut r, &mut timer, run, origin)?;
                    finish_clock(&mut r, &t.config, origin)?;
                    return Ok(r);
                }
            }
        }
        How::Run {
            typed,
            kind,
            units,
            ask,
            background,
            now,
            stamp,
            command,
        } => {
            r.command = typed;
            if let Some(k) = &kind {
                crate::timer::kind_ok(k)?;
            }
            let config = match crate::config::load(true) {
                Ok(c) => c,
                Err(why) => {
                    // As `lt run` meets it: the command runs untimed, and it says why.
                    r.reached.by = "lt run".into();
                    r.reached.real = command.first().cloned();
                    r.reached.runs = Some(command.clone());
                    r.reached.untimed = Some(format!(
                        "would run untimed, because the configuration cannot be read ({why})"
                    ));
                    clock_alone(&mut r);
                    return Ok(r);
                }
            };
            let command = if stamp {
                let (program, args) = command
                    .split_first()
                    .ok_or_else(|| Error("no command after --".into()))?;
                match crate::stamp::fill_args(Ok(config.clone()), args, crate::stamp::Mode::Strict)
                {
                    Ok(f) => std::iter::once(program.clone()).chain(f).collect(),
                    Err(e) => {
                        r.reached.by = "lt run".into();
                        r.reached.not_run = e;
                        r.reached.exit = Some(2);
                        finish_clock(&mut r, &config, origin)?;
                        return Ok(r);
                    }
                }
            } else {
                command
            };
            r.reached.by = "lt run".into();
            r.reached.timed = true;
            r.reached.real = command.first().cloned();
            r.reached.runs = Some(command.clone());
            r.says =
                "the estimate before it starts and what it took after, on standard output".into();
            let mut timer = Timer::new(config.clone())?;
            timer.background_ask = background;
            let run = RunArgs {
                kind_from: kind.as_ref().map(|_| "lt run's KIND".to_string()),
                kind,
                units,
                ask,
                command,
                depth,
                min_seconds: None,
                asked_group: "--group".into(),
                defer: crate::queue::DeferAsk {
                    off: now.then_some(crate::queue::OFF_NOW),
                    ..crate::queue::DeferAsk::default()
                },
            };
            plan_into(&mut r, &mut timer, run, origin)?;
            finish_clock(&mut r, &config, origin)?;
        }
    }
    Ok(r)
}

/// A report whose command is reached and not timed, finished: the clock and what the levels
/// hold back, from the shims' configuration where it was read, the configuration here where
/// not, or the clock alone where neither can be (one ending for every such arm).
fn finish_reached(
    mut r: Report,
    loaded: &std::result::Result<Option<shims::Effective>, String>,
    origin: bool,
) -> Result<Report> {
    match loaded {
        Ok(Some(e)) => finish_clock(&mut r, &e.config, origin)?,
        _ => match crate::config::load(false) {
            Ok(c) => finish_clock(&mut r, &c, origin)?,
            Err(_) => clock_alone(&mut r),
        },
    }
    Ok(r)
}

/// The clock alone, where no configuration can be read: the system's zone (or
/// `LINEAR_TIME_ZONE`), as a run untimed would see it.
fn clock_alone(r: &mut Report) {
    if let Ok(clock) = Clock::new(None) {
        r.now = clock.show(clock.epoch(), Some(Form::Iso));
        r.zone = clock.zone_name();
    }
}

/// The clock and what the levels hold back, said for every report.
fn finish_clock(r: &mut Report, c: &Config, origin: bool) -> Result<()> {
    let clock = c.clock()?;
    r.now = clock.show(clock.epoch(), Some(Form::Iso));
    r.zone = clock.zone_name();
    if origin {
        r.zone_from = said_origin(c, "time.zone");
    }
    for h in &c.levels.held {
        let dir = h
            .path
            .parent()
            .unwrap_or(Path::new("."))
            .display()
            .to_string();
        if ["queue", "queues", "timer", "data"]
            .iter()
            .any(|k| h.key == *k || h.key.starts_with(&format!("{k}.")))
        {
            r.held.push(format!(
                "{} = {} ({}; {}): until `lt allow {dir}`",
                h.key,
                h.value,
                h.why,
                h.path.display()
            ));
        }
    }
    if r.says.is_empty() {
        "nothing of its own".clone_into(&mut r.says);
    }
    Ok(())
}

fn says(s: Speech) -> String {
    match s {
        Speech::Stdout => {
            "the estimate before it starts and what it took after, on standard output".into()
        }
        Speech::Quiet => "nothing".into(),
        Speech::Stderr { before, after } => match (before, after) {
            (false, false) => "nothing (say = \"none\"): the program's own output alone".into(),
            (true, false) => {
                "the estimate before it starts, on standard error (say = \"estimate\")".into()
            }
            (false, true) => {
                "what it took after it ends, on standard error (say = \"took\")".into()
            }
            (true, true) => {
                "the estimate before and what it took after, on standard error (say = \"both\")"
                    .into()
            }
        },
    }
}

/// The shim's settings that bear on a call, each with the file and line it came from.
fn settings(e: &shims::Effective, d: &shims::Shim, origin: bool) -> Vec<Setting> {
    let t = toml::Value::try_from(d).ok();
    let Some(toml::Value::Table(t)) = t else {
        return vec![];
    };
    t.iter()
        .map(|(k, v)| Setting {
            key: k.clone(),
            value: v.to_string(),
            origin: origin.then(|| e.field_origin(&d.name, k)).flatten(),
        })
        .collect()
}

/// The run's half: what `Timer::plan` gives it, said.
/// What a timed run is asked, as `Timer::plan` is given it.
struct RunArgs {
    kind: Option<String>,
    units: Option<f64>,
    ask: Ask,
    command: Vec<String>,
    depth: u32,
    /// Where its kind came from, in words.
    kind_from: Option<String>,
    /// The shim's own shortest kept call, where it sets one.
    min_seconds: Option<f64>,
    /// Where a group the run asks for comes from, in words: `--group`, or the shim's.
    asked_group: String,
    /// What it asks of its class's `defer`.
    defer: crate::queue::DeferAsk,
}

fn plan_into(rep: &mut Report, timer: &mut Timer, run: RunArgs, origin: bool) -> Result<()> {
    let RunArgs {
        kind,
        units,
        ask,
        command,
        depth,
        kind_from,
        min_seconds,
        asked_group,
        defer,
    } = run;
    let conf = timer.config.clone();
    let asked_background = timer.background_ask;
    let plan: Plan = timer.plan(kind.as_deref(), &command, units, None, ask, depth);
    let from = |key: &str| origin.then(|| said_origin(&conf, key)).flatten();
    rep.kept = Some(Kept {
        call: plan.sig.clone(),
        family: plan.family.clone(),
        kind: plan.kind.clone(),
        kind_from: match (&plan.kind, kind_from) {
            (Some(_), Some(f)) => f,
            (Some(_), None) => "given".into(),
            (None, _) => "none: it is known by its call".into(),
        },
        record: timer.dir.display().to_string(),
        record_from: from("data.dir"),
        background: plan.background.then(|| {
            format!(
                "at the background's priority ({}), its estimate from its background runs",
                if asked_background.is_some() {
                    "as lt run's --background or the shim's background asks"
                } else {
                    "as its queue's class says"
                }
            )
        }),
        kept_when: if plan.kind.is_some() {
            "always: it names a kind".into()
        } else {
            let s = min_seconds.unwrap_or(conf.min_seconds);
            format!(
                "where it takes {s} s or more ({})",
                if min_seconds.is_some() {
                    "the shim's min_seconds"
                } else {
                    "[timer] min_seconds"
                }
            )
        },
        // A run that names a kind is always kept: min_seconds has no bearing on it, and its
        // origin is not shown.
        kept_from: if min_seconds.is_some() || plan.kind.is_some() {
            None
        } else {
            from("timer.min_seconds")
        },
        nested: depth,
    });
    let clock = timer.clock.clone();
    rep.estimate = plan.estimate.as_ref().map(|e| est(&clock, e));
    let best = timer.estimate_best(plan.kind.as_deref(), units, Some(&command), true);
    rep.estimate_lt = match (&best, &plan.estimate) {
        (Some(b), Some(e)) if (b.minutes - e.minutes).abs() < 1e-9 && b.rung == e.rung => None,
        (None, None) => None,
        (b, _) => Some(b.as_ref().map_or_else(
            || Est {
                basis: "nothing in the record".into(),
                ..Est::default()
            },
            |b| est(&clock, b),
        )),
    };
    rep.queue = Some(match plan.queue {
        None => Queued {
            why_not: Some(format!(
                "inside a timed run (LINEAR_TIME_DEPTH = {depth}), which never queues: it would wait on its parent"
            )),
            ..Queued::default()
        },
        Some(Prep::NotQueued { why, .. }) => Queued {
            why_not_from: origin
                .then(|| {
                    if why.contains("enabled") {
                        Some(conf.levels.origin("queue.enabled").to_string())
                    } else {
                        None
                    }
                })
                .flatten(),
            why_not: Some(why),
            ..Queued::default()
        },
        Some(Prep::Queued(p)) => {
            let mut q = queued(&conf, &clock, &p, origin, &asked_group)?;
            q.defer = defer_said(&conf, &clock, &p, &defer);
            q
        }
    });
    Ok(())
}

/// What the run's class's `defer` would do with it now, where it has one (held runs built).
fn defer_said(
    conf: &Config,
    clock: &Clock,
    p: &Prepared,
    defer: &crate::queue::DeferAsk,
) -> Option<DeferSaid> {
    #[cfg(feature = "held")]
    {
        crate::held::defer::verdict(conf, clock, p.conf.classes.get(&p.class), defer)
            .said()
            .map(|(window, held, words)| DeferSaid {
                window,
                held,
                words,
            })
    }
    #[cfg(not(feature = "held"))]
    {
        let _ = (conf, clock, p, defer);
        None
    }
}

/// Where a key was set, where a file or the environment set it (None: built in).
fn said_origin(c: &Config, key: &str) -> Option<String> {
    match c.levels.origin(key) {
        crate::levels::Origin::Builtin => None,
        x => Some(x.to_string()),
    }
}

fn est(clock: &Clock, e: &Estimate) -> Est {
    let x = e.explain.as_ref();
    let field = |k: &str| x.and_then(|x| x[k].as_str()).map(String::from);
    Est {
        minutes: e.minutes,
        low: e.low,
        high: e.high,
        runs: e.runs,
        rung: e.rung.to_string(),
        basis: e.basis.clone(),
        scope: field("scope"),
        why: field("why"),
        ends: clock.show(clock.epoch() + e.minutes * 60.0, Some(Form::Iso)),
    }
}

/// The queue's half: what `prepare` made of it and what `would` finds now.
/// `asked_group`: where a group the run asked for came from, in words.
fn queued(
    c: &Config,
    clock: &Clock,
    p: &Prepared,
    origin: bool,
    asked_group: &str,
) -> Result<Queued> {
    let prefix = match &p.conf.name {
        None => "queue".to_string(),
        Some(n) => format!("queues.{n}"),
    };
    let o = |key: &str| origin.then(|| said_origin(c, key)).flatten();
    let class = p.conf.classes.get(&p.class);
    let w = crate::queue::would(p, clock)?;
    let group_from = p.group_from.map(|f| match f {
        crate::queue::GroupFrom::Asked => asked_group.to_string(),
        crate::queue::GroupFrom::Environment => "environment: LINEAR_TIME_GROUP".to_string(),
        crate::queue::GroupFrom::Configuration => {
            o("queue.group").unwrap_or_else(|| "[queue] group".into())
        }
    });
    Ok(Queued {
        queued: true,
        queue: p
            .conf
            .name
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default(),
        dir: p.dir.display().to_string(),
        class: p.class.clone(),
        rule: p.rule.words.clone(),
        rule_from: o(&format!("{prefix}.classes.{}.{}", p.class, p.rule.key)),
        group: p.me.group.clone(),
        group_from,
        tier: p.me.tier.clone(),
        tier_from: p
            .me
            .group
            .as_ref()
            .and_then(|g| o(&format!("queue.groups.{g}.tiers"))),
        priority: i64::from(p.me.priority),
        exclusive: p.me.exclusive,
        at_once: class.and_then(|c| c.at_once),
        load_under: class.and_then(|c| c.load_under),
        free_disk: class
            .and_then(|c| c.free_disk.as_ref())
            .map(|(path, n)| format!("{} at {}", crate::timer::log::size(*n), path.display())),
        max_wait_minutes: p.max_wait / 60.0,
        then: format!("{:?}", p.then).to_lowercase(),
        auto: p.auto,
        starts_now: w.go,
        expected_start: w.start.map(|s| clock.show(s, Some(Form::Iso))),
        lines: w.lines,
        env: w.env,
        beside: class.and_then(|c| c.beside.clone()),
        beside_from: origin
            .then(|| {
                match c
                    .levels
                    .origin_within(&format!("{prefix}.classes.{}.beside", p.class))
                {
                    crate::levels::Origin::Builtin => None,
                    found => Some(found.to_string()),
                }
            })
            .flatten(),
        ..Queued::default()
    })
}

/// The report in words, one thing a line, its origin beside it where asked.
#[expect(
    clippy::too_many_lines,
    reason = "one stanza a part of the report, in the order it is printed"
)]
pub fn text(r: &Report) -> String {
    let mut out = String::new();
    let mut line = |label: &str, what: &str, from: Option<&String>| {
        out.push_str(&format!("{label:<12}{what}"));
        if let Some(f) = from {
            out.push_str(&format!("  [{f}]"));
        }
        out.push('\n');
    };
    let now = r.now.get(11..16).unwrap_or(&r.now);
    line("command", &r.command.join(" "), None);
    line("from", &format!("{}, now {now}", r.at), None);
    line("zone", &r.zone, r.zone_from.as_ref());
    let reached = match r.reached.by.as_str() {
        "shim" => format!(
            "the shim {} at {} (a {}){}",
            r.reached.shim.as_deref().unwrap_or_default(),
            r.reached.file.as_deref().unwrap_or_default(),
            r.reached.style.as_deref().unwrap_or_default(),
            if r.reached.defined_in.is_empty() {
                String::new()
            } else {
                format!(", defined in {}", r.reached.defined_in.join(", then "))
            }
        ),
        "lt run" => "lt run".into(),
        _ => "itself: nothing of lt's stands in its way".into(),
    };
    line("reached by", &reached, None);
    for s in &r.reached.settings {
        line("", &format!("{} = {}", s.key, s.value), s.origin.as_ref());
    }
    match (&r.reached.exit, &r.reached.untimed) {
        (Some(2), _) => {
            line(
                "runs",
                "nothing: a placeholder in its arguments could not be filled (exit 2)",
                None,
            );
            for e in &r.reached.not_run {
                line("", e, None);
            }
        }
        (Some(127), Some(w)) => line("runs", &format!("nothing: {w} (exit 127)"), None),
        (_, Some(w)) => line("timed", &format!("no: {w}"), None),
        _ => line("timed", "yes", None),
    }
    if let Some(real) = &r.reached.real {
        line("program", real, None);
    }
    if let Some(runs) = &r.reached.runs
        && runs.get(1..) != r.command.get(1..)
        && r.reached.by != "lt run"
    {
        line("as", &runs.join(" "), None);
    }
    if let Some(k) = &r.kept {
        line(
            "kept as",
            &format!("`{}`, of the family `{}`", k.call, k.family),
            None,
        );
        line(
            "kind",
            &match &k.kind {
                Some(kind) => format!("{kind} ({})", k.kind_from),
                None => k.kind_from.clone(),
            },
            None,
        );
        line(
            "record",
            &format!("{}, {}", k.record, k.kept_when),
            k.record_from.as_ref().or(k.kept_from.as_ref()),
        );
        if let Some(b) = &k.background {
            line("priority", b, None);
        }
        match &r.estimate {
            Some(e) => line(
                "estimate",
                &format!(
                    "{} ({}over {} run{}; {}: {}), ending about {} if started now: what the run says, keeps and queues by",
                    duration(e.minutes, false),
                    if duration(e.low, false) == duration(e.high, false) {
                        String::new()
                    } else {
                        format!(
                            "{} to {}, ",
                            duration(e.low, false),
                            duration(e.high, false)
                        )
                    },
                    e.runs,
                    if e.runs == 1 { "" } else { "s" },
                    e.rung,
                    e.basis,
                    e.ends.get(11..16).unwrap_or(&e.ends)
                ),
                None,
            ),
            None => line(
                "estimate",
                "none: no earlier run of this or a similar call to go by",
                None,
            ),
        }
        if let Some(b) = &r.estimate_lt {
            let what = if b.runs == 0 && b.minutes == 0.0 {
                "nothing".to_string()
            } else {
                format!(
                    "{} ({}{}{})",
                    duration(b.minutes, false),
                    b.rung,
                    b.scope
                        .as_ref()
                        .map(|s| format!(", from {s} model"))
                        .unwrap_or_default(),
                    b.why.as_ref().map(|w| format!("; {w}")).unwrap_or_default()
                )
            };
            line(
                "",
                &format!("`lt estimate` and the stamps answer {what}"),
                None,
            );
        }
    }
    if let Some(q) = &r.queue {
        if q.queued {
            let queue = if q.queue.is_empty() {
                "the default queue".to_string()
            } else {
                format!("the queue {}", q.queue)
            };
            line(
                "queue",
                &format!("waits its turn in {queue} ({})", q.dir),
                None,
            );
            line(
                "class",
                &format!("{}: {}", q.class, q.rule),
                q.rule_from.as_ref(),
            );
            if let Some(d) = &q.defer {
                line("defer", &d.words, None);
            }
            if let Some(g) = &q.group {
                line(
                    "group",
                    &format!(
                        "{g} ({}); {}, priority {}",
                        q.group_from.as_deref().unwrap_or_default(),
                        q.tier,
                        q.priority
                    ),
                    q.tier_from.as_ref(),
                );
            }
            let mut limits = vec![match q.at_once {
                Some(n) => format!("{n} of its class at once"),
                None => "any number of its class at once".into(),
            }];
            if q.exclusive {
                limits.push("exclusive".into());
            }
            if let Some(l) = q.load_under {
                limits.push(format!("waits while the load is {l} per core or more"));
            }
            if let Some(d) = &q.free_disk {
                limits.push(format!("waits for {d} free"));
            }
            limits.push(format!(
                "waits at most {}, then {}",
                duration(q.max_wait_minutes, false),
                if q.then == "fail" {
                    "fails (exit 75)"
                } else {
                    "runs"
                }
            ));
            if let Some(a) = q.auto {
                limits.push(format!(
                    "auto decides, slowing a run going by at most {:.0}%",
                    a * 100.0
                ));
            }
            line("limits", &limits.join("; "), None);
            line(
                "beside",
                &beside_words(q.beside.as_ref()),
                q.beside_from.as_ref(),
            );
            if q.starts_now {
                line("now", "it would start at once", None);
            } else {
                line(
                    "now",
                    &match &q.expected_start {
                        Some(s) => format!(
                            "it would wait, expected to start about {}",
                            s.get(11..16).unwrap_or(s)
                        ),
                        None => "it would wait, and when it would start cannot be said".into(),
                    },
                    None,
                );
            }
            for l in &q.lines {
                line("", l, None);
            }
            for (k, v) in &q.env {
                line("", &format!("it would start with {k}={v}"), None);
            }
        } else if let Some(w) = &q.why_not {
            line(
                "queue",
                &format!("not queued: {w}"),
                q.why_not_from.as_ref(),
            );
        }
    }
    line("says", &r.says, None);
    for h in &r.held {
        line("held back", h, None);
    }
    out
}

/// What a class's `beside` lets it run beside, and what each gives a run beside it.
fn beside_words(beside: Option<&BTreeMap<String, BTreeMap<String, String>>>) -> String {
    let Some(b) = beside else {
        return "runs beside any class, given nothing".into();
    };
    if b.is_empty() {
        return "runs beside no other class".into();
    }
    let each: Vec<String> = b
        .iter()
        .map(|(class, env)| {
            if env.is_empty() {
                class.clone()
            } else {
                let vars: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
                format!("{class} (given {})", vars.join(", "))
            }
        })
        .collect();
    format!("runs beside {} alone", each.join("; "))
}

/// Every key of a JSON report, for the tests: the property reads it.
pub fn as_value(r: &Report) -> Value {
    serde_json::to_value(r).unwrap_or(Value::Null)
}
