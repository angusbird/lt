// SPDX-License-Identifier: MIT OR Apache-2.0
//! The held runs' commands: `lt queue hold`, `held`, `show` and `cancel`, and what a stamp's
//! `{{queue start #N}}` and `{{queue end #N}}` ask of them.

use super::plan::{Plan, lines, plan};
use super::{Entry, Held, State};
use crate::bail;
use crate::clock::Clock;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::queue::window::Window;
use crate::timer::Timer;
use std::path::Path;

/// The window a run is held for: the one named, else the one there is.
pub fn window<'a>(c: &'a Config, asked: Option<&str>) -> Result<&'a Window> {
    if c.queue.held_off {
        bail!("runs are not held here: [queue.held] enabled = false");
    }
    window_named(c, asked)
}

/// The window named, else the one there is, whether or not runs are held here (what reads what
/// was held, as `summary` does).
pub(super) fn window_named<'a>(c: &'a Config, asked: Option<&str>) -> Result<&'a Window> {
    let ws = &c.queue.windows;
    match asked {
        Some(n) => ws.get(n).ok_or_else(|| {
            let near = crate::fsutil::nearest(n, ws.keys().map(String::as_str))
                .map(|m| format!(" (did you mean {m:?}?)"))
                .unwrap_or_default();
            Error(format!(
                "no window {n:?}{near}: the windows are {}",
                if ws.is_empty() {
                    "none: set one as [queue.windows.NAME] with from and until".to_string()
                } else {
                    ws.keys().cloned().collect::<Vec<_>>().join(", ")
                }
            ))
        }),
        None => match ws.len() {
            1 => Ok(ws.values().next().expect("one")),
            0 => bail!(
                "no window to hold a run for: set one as [queue.windows.NAME] with from and until"
            ),
            _ => bail!(
                "name the window (--window): there are {}",
                ws.keys().cloned().collect::<Vec<_>>().join(", ")
            ),
        },
    }
}

/// The plan of one window, from the record's estimates; its words redacted as the record's are.
fn plan_of(c: &Config, w: &Window, clock: &Clock, held: &[Entry]) -> Result<Plan> {
    let now = clock.epoch();
    let Some(opening) = w.opening(clock, now) else {
        bail!("the window {} opens on no day", w.name);
    };
    let shown: Vec<Entry> = held
        .iter()
        .map(|e| {
            let mut e = e.clone();
            e.run.for_ = words(c, &e.run.for_);
            e.run.asker = e.run.asker.as_deref().map(|a| words(c, a));
            e
        })
        .collect();
    let mut t = Timer::new(c.clone())?;
    let mut p = plan(w, opening, now, &shown, clock, |r| {
        start_estimate(c, clock, &mut t, r)
    });
    placed(c, clock, &mut t, &mut p, &shown);
    Ok(p)
}

/// A held run's estimate as its start will make it (`Timer::plan`), so the plan, the start and
/// what `mine` compares with are one figure: by its kind and its command, and again from the
/// background's runs where the class it would wait in runs it at the background's priority.
fn start_estimate(
    c: &Config,
    clock: &Clock,
    timer: &mut Timer,
    run: &Held,
) -> Option<crate::timer::Estimate> {
    let first = timer.estimate(run.kind.as_deref(), run.units, Some(run.argv.as_slice()));
    let background = matches!(
        class_of(c, clock, timer, run, first.as_ref().map(|e| e.minutes)),
        Some(crate::queue::Prep::Queued(p)) if p.conf.classes.get(&p.class).is_some_and(|k| k.background)
    );
    if !background {
        return first;
    }
    timer.background = true;
    let again = timer.estimate(run.kind.as_deref(), run.units, Some(run.argv.as_slice()));
    timer.background = false;
    again
}

/// The class a held run's start would wait in, found as a drain's start finds it (`lt run
/// --queue --held-run N`, by the one ask both make; its group settled by that ask, never the
/// reader's), judged by `expected`, the estimate it queues with; None where the queue has no
/// classes.
fn class_of(
    c: &Config,
    clock: &Clock,
    timer: &mut Timer,
    run: &Held,
    expected: Option<f64>,
) -> Option<crate::queue::Prep> {
    let queues = &c.queue;
    if queues.default.classes.is_empty() && queues.named.values().all(|n| n.classes.is_empty()) {
        return None;
    }
    let (call, _) = timer.signature(&run.argv);
    let label = run.kind.clone().unwrap_or_else(|| call.clone());
    let ask = super::drain::start_ask(
        run,
        crate::queue::Ask {
            sel: Some(crate::queue::Sel::Match),
            ..crate::queue::Ask::default()
        },
        queues,
    );
    let req = crate::queue::Request {
        ask,
        kind: run.kind.as_deref(),
        label: &label,
        call: &call,
        expected,
        gate_only: true,
        fit: Err(String::new()),
    };
    let group = req
        .ask
        .group
        .clone()
        .map(|g| (g, crate::queue::GroupFrom::Asked));
    Some(crate::queue::prepare_in(queues, clock, &req, group))
}

/// Each row's class, where the queue has classes: the one its start would wait in, found as a
/// drain's start finds it (the class it named when held, else whatever its kind, call or
/// estimate matches, else `default`), with the rule that gives it, or why it would not wait.
/// A run in `default` there is warned of: it takes no class's limits, and waits by the queue's
/// order alone.
fn placed(c: &Config, clock: &Clock, timer: &mut Timer, made: &mut Plan, held: &[Entry]) {
    let queues = &c.queue;
    if queues.default.classes.is_empty() && queues.named.values().all(|n| n.classes.is_empty()) {
        return;
    }
    let (mut defaults, mut gone) = (vec![], vec![]);
    for r in &mut made.rows {
        let Some(entry) = held.iter().find(|e| e.run.id == r.id) else {
            continue;
        };
        let run = &entry.run;
        // The estimate its start will queue with (`Timer::plan`), which a class's `when` reads.
        let expected = timer
            .estimate(run.kind.as_deref(), run.units, Some(run.argv.as_slice()))
            .map(|e| e.minutes);
        let Some(prep) = class_of(c, clock, timer, run, expected) else {
            continue;
        };
        match prep {
            crate::queue::Prep::Queued(prep) => {
                // `default` by no class matching, where other classes are set and none of
                // them is itself named `default` (whose limits it would then take).
                if prep.rule.key == "default"
                    && !prep.conf.classes.is_empty()
                    && !prep.conf.classes.contains_key("default")
                {
                    defaults.push(entry.tag());
                }
                if let Some(k) = run
                    .class
                    .as_ref()
                    .filter(|k| !prep.conf.classes.contains_key(*k))
                {
                    gone.push(format!(
                        "{} names the class {k}, which is no longer set: it would queue as a class of its own, one at a time",
                        entry.tag()
                    ));
                }
                r.class = Some(prep.class.clone());
                r.class_why = Some(prep.rule.words.clone());
            }
            crate::queue::Prep::NotQueued { why, .. } => r.class_why = Some(why),
        }
    }
    made.warnings.extend(gone);
    if let Some(under) = super::held_under(&c.state_dir)
        && under != super::config_here()
    {
        made.warnings.push(format!(
            "these runs were held under {}; this plan reads {}: the classes named are this configuration's, and their starts read the other",
            under.as_deref().map_or_else(|| "no LINEAR_TIME_CONFIG".to_string(), |f| format!("LINEAR_TIME_CONFIG={f}")),
            super::config_here().map_or_else(|| "none".to_string(), |f| format!("LINEAR_TIME_CONFIG={f}"))
        ));
    }
    if !defaults.is_empty() {
        made.warnings.push(format!(
            "{} would wait in the class default: no class's kinds, calls or when match {}, so {} no class's limits and {} by the queue's order alone (add its kind to a class's `kinds`, or its call to its `calls`)",
            defaults.join(", "),
            if defaults.len() == 1 { "it" } else { "them" },
            if defaults.len() == 1 { "it takes" } else { "they take" },
            if defaults.len() == 1 { "waits" } else { "wait" },
        ));
    }
}

/// A held run's free text as lt prints it: redacted as the record's notes are (on disk it is
/// whole).
fn words(c: &Config, text: &str) -> String {
    crate::timer::log::redact_words(text, &c.log.redact)
}

/// One held run as `show --json` prints it: its words redacted as the record's are, and of
/// what it keeps of the environment the names alone, each `kept` or `unset`, never a value.
fn shown_json(c: &Config, e: &Entry) -> serde_json::Value {
    let r = &e.run;
    let kept = |set: bool| if set { "kept" } else { "unset" };
    serde_json::json!({
        "version": r.version,
        "id": r.id,
        "kind": r.kind,
        "argv": crate::timer::log::redact(&r.argv, &c.log.redact),
        "dir": r.dir,
        "window": r.window,
        "for": words(c, &r.for_),
        "asker": r.asker.as_deref().map(|a| words(c, a)),
        "group": r.group,
        "added": r.added,
        "host": r.host,
        "path": kept(r.path.is_some()),
        "config": kept(r.config.is_some()),
        "env": r.env.iter().map(|(k, v)| (k.clone(), kept(v.is_some()))).collect::<std::collections::BTreeMap<_, _>>(),
        "notes_sha": r.notes_sha,
        "units": r.units,
        "note": r.note.as_deref().map(|n| words(c, n)),
        "class": r.class,
        "deferred": r.deferred,
        "state": e.state,
        "events": e.events.iter().map(|ev| serde_json::json!({
            "event": ev.event, "t": ev.t, "by": ev.by.as_deref().map(|b| words(c, b)),
        })).collect::<Vec<_>>(),
    })
}

/// What `lt queue hold` is given.
pub struct Hold<'a> {
    pub window: Option<&'a str>,
    pub for_: &'a str,
    pub asker: Option<&'a str>,
    /// The file of notes given, kept whole with it.
    pub notes: Option<&'a Path>,
    pub kind: &'a str,
    pub argv: &'a [String],
}

/// `lt queue notes N` (a held run's notes, whole) or `--template` (the project's template).
pub fn cmd_notes(c: &Config, id: Option<&str>, template: bool) -> Result<()> {
    let text = if template {
        super::notes::template(c)?
    } else {
        let Some(id) = id else {
            bail!("give the run's number (`lt queue notes 3`), or --template");
        };
        let e = entry(c, id)?;
        let Some(sha) = &e.run.notes_sha else {
            bail!("{} has no notes: it was held with none", e.tag());
        };
        let Some(text) = super::notes::kept(&c.state_dir, e.run.id)? else {
            bail!(
                "{}'s notes are gone: notes.md is no longer in its directory",
                e.tag()
            );
        };
        if crate::fsutil::sha256_hex(text.as_bytes()) != *sha {
            eprintln!(
                "lt: {}'s notes have changed since it was held (they are not what its notes_sha records)",
                e.tag()
            );
        }
        text
    };
    print!("{text}");
    Ok(())
}

/// `lt queue hold`: the run held, its number said, and the window's plan.
pub fn cmd_hold(c: &Config, h: &Hold, json: bool) -> Result<()> {
    crate::timer::kind_ok(h.kind)?;
    if h.argv.is_empty() {
        bail!("give the command to hold after --");
    }
    if h.for_.trim().is_empty() {
        bail!("--for says what the run is for, for whoever reads it later: it is needed");
    }
    let w = window(c, h.window)?;
    let asker = h.asker.map(String::from).or_else(super::marks::asker_var);
    if let Some(a) = &asker {
        super::marks::asker_ok(a)?;
    }
    let notes = h.notes.map(super::notes::read_given).transpose()?;
    super::notes::check(c, notes.as_ref())?;
    let clock = c.clock()?;
    let run = hold_now(
        c,
        &clock,
        Held {
            version: super::VERSION,
            id: 0,
            kind: Some(h.kind.to_string()),
            argv: h.argv.to_vec(),
            dir: String::new(),
            window: w.name.clone(),
            for_: h.for_.to_string(),
            asker: asker.clone(),
            group: crate::queue::group_of(&c.queue, None),
            added: 0.0,
            host: String::new(),
            path: None,
            config: None,
            env: std::collections::BTreeMap::new(),
            notes_sha: notes.as_ref().map(|n| n.sha.clone()),
            units: None,
            note: None,
            class: None,
            deferred: None,
        },
        asker.as_deref(),
        notes.as_ref(),
    )?;
    if let Some(f) = super::window_not_allowed(c, &w.name) {
        eprintln!("lt: {}", super::not_allowed_words(&w.name, &f));
    }
    // Said before the plan is made, so a failure after it leaves no doubt that it is held.
    if !json {
        println!(
            "held #{} for the window {}: {}",
            run.id,
            w.name,
            run.kind_words()
        );
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
    let state = crate::state::ensure(&c.root)?;
    let p = super::list(&state)
        .and_then(|all| plan_of(c, w, &clock, &all))
        .map_err(|e| {
            Error(format!(
                "#{} is held all the same (`lt queue show {}`), but its window's plan could not be made: {e}",
                run.id, run.id
            ))
        })?;
    if json {
        println!(
            "{}",
            serde_json::json!({"id": run.id, "window": w.name, "plan": p})
        );
        return Ok(());
    }
    for l in lines(&p, &clock) {
        println!("{l}");
    }
    Ok(())
}

/// A run held now: `run` as asked (its command, window, words, and what a deferral keeps),
/// with where it runs (inside the project), `PATH`, `LINEAR_TIME_CONFIG` and the variables
/// `[queue.held] env` names taken as they are now; made under the held runs' lock, the
/// configuration it is held under checked. What a project's `env` not allowed kept of it is
/// said. (`lt queue hold`, and a run its class's `defer` holds.)
pub(super) fn hold_now(
    c: &Config,
    clock: &Clock,
    mut run: Held,
    by: Option<&str>,
    notes: Option<&super::notes::Notes>,
) -> Result<Held> {
    let cwd = std::env::current_dir().map_err(|e| Error(format!("the working directory: {e}")))?;
    let root = crate::state::real_root(&c.root);
    let here = crate::state::real_root(&cwd);
    let Ok(rel) = here.strip_prefix(&root) else {
        bail!(
            "{} is outside the project ({}): a held run runs inside it",
            cwd.display(),
            c.root.display()
        );
    };
    let dir = if rel.as_os_str().is_empty() {
        ".".to_string()
    } else {
        rel.display().to_string()
    };
    let state = crate::state::ensure(&c.root)?;
    let var = |k: &str| -> Result<Option<String>> {
        match std::env::var(k) {
            Ok(v) => Ok(Some(v)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            Err(std::env::VarError::NotUnicode(_)) => {
                bail!("{k} is not UTF-8 text: a held run keeps it as text, so it cannot be held")
            }
        }
    };
    let mut env = std::collections::BTreeMap::new();
    for k in &c.queue.held_env {
        env.insert(k.clone(), var(k)?);
    }
    let config = var(crate::levels::ENV_CONFIG)?.filter(|v| !v.is_empty());
    // One step under the lock: the configuration checked (or recorded), then the run made.
    let lock = super::lock(&state)?;
    // Recorded as an absolute path, made from the holder's working directory (not resolved
    // through links): a relative name and the absolute one agree, and the record is read later
    // from no directory in particular.
    let under = crate::levels::named_config().map(|p| p.display().to_string());
    super::hold_under(&state, under.as_deref())?;
    run.dir = dir;
    run.added = clock.epoch();
    run.host = crate::fsutil::hostname();
    run.path = var("PATH")?;
    run.config = config;
    run.env = env;
    let run = super::add(&state, run, by, notes.map(|n| n.text.as_str()))?;
    drop(lock);
    // A project's `env` not yet allowed kept nothing: said each time, or the run starts hours
    // later without what it needs.
    for held in c.levels.held.iter().filter(|x| x.key == "queue.held.env") {
        eprintln!(
            "lt: [queue.held] env in {} waits for `lt allow`: nothing it names was kept with #{}",
            held.path.display(),
            run.id
        );
    }
    Ok(run)
}

/// `lt queue held`: each window's plan (or the one named).
pub fn cmd_held(c: &Config, only: Option<&str>, json: bool) -> Result<()> {
    if c.queue.held_off {
        bail!("runs are not held here: [queue.held] enabled = false");
    }
    let clock = c.clock()?;
    let ws: Vec<&Window> = match only {
        Some(_) => vec![window(c, only)?],
        None => c.queue.windows.values().collect(),
    };
    let (all, half) = super::list_all(&c.state_dir);
    // Held for a window no longer set: said whatever else is, so it is not lost from sight.
    let orphans: Vec<String> = all
        .iter()
        .filter(|e| e.state == State::Held && !c.queue.windows.contains_key(&e.run.window))
        .map(|e| format!("{} (for {:?})", e.tag(), e.run.window))
        .collect();
    // A later lt's runs, and those half written: named, and left alone.
    let alone: Vec<String> = all
        .iter()
        .filter(|e| e.state.left_alone())
        .map(|e| {
            format!(
                "{}: {} (`lt queue cancel {} --force` sets it aside)",
                e.tag(),
                e.state.alone_words(),
                e.run.id
            )
        })
        .chain(
            half.iter()
                .map(|n| format!("#{n}: half written (no run.json), passed over")),
        )
        .collect();
    let mut plans = vec![];
    for w in &ws {
        plans.push(plan_of(c, w, &clock, &all)?);
    }
    let overlaps = overlapping(&plans);
    // The windows a drain will refuse, and the file that makes it.
    let refused: Vec<(String, std::path::PathBuf)> = ws
        .iter()
        .filter_map(|w| super::window_not_allowed(c, &w.name).map(|f| (w.name.clone(), f)))
        .collect();
    if json {
        let drain_refuses: Vec<_> = refused
            .iter()
            .map(|(w, f)| serde_json::json!({"window": w, "file": f.display().to_string()}))
            .collect();
        println!(
            "{}",
            serde_json::json!({"plans": plans, "for_no_window": orphans, "left_alone": alone, "overlapping": overlaps, "drain_refuses": drain_refuses})
        );
        return Ok(());
    }
    if ws.is_empty() {
        println!("no window is set ([queue.windows.NAME])");
    }
    for p in &plans {
        for l in lines(p, &clock) {
            println!("{l}");
        }
        if let Some((w, f)) = refused.iter().find(|(w, _)| *w == p.window) {
            println!("  {}", super::not_allowed_words(w, f));
        }
    }
    for (a, b) in &overlaps {
        println!(
            "warning: the windows {a} and {b} overlap and both hold runs: each is planned as if it had the machine alone"
        );
    }
    if !orphans.is_empty() {
        println!(
            "held for a window that is no longer set: {}: cancel them, or set the window again",
            orphans.join(", ")
        );
    }
    for l in &alone {
        println!("{l}");
    }
    Ok(())
}

/// The pairs of windows whose openings overlap (from when each opens to when its runs should
/// be done) and that both hold runs: each is planned on its own.
fn overlapping(plans: &[Plan]) -> Vec<(String, String)> {
    let mut out = vec![];
    for (i, a) in plans.iter().enumerate() {
        for b in &plans[i + 1..] {
            if !a.rows.is_empty() && !b.rows.is_empty() && a.open < b.end_by && b.open < a.end_by {
                out.push((a.window.clone(), b.window.clone()));
            }
        }
    }
    out
}

pub(super) fn entry(c: &Config, id: &str) -> Result<Entry> {
    let n = super::id_of(id)?;
    super::read(&c.state_dir, n)?.ok_or_else(|| {
        Error(format!(
            "no held run #{n} here (`lt queue held` lists them)"
        ))
    })
}

/// `lt queue show N`: one held run whole.
pub fn cmd_show(c: &Config, id: &str, json: bool) -> Result<()> {
    let e = entry(c, id)?;
    if json {
        println!("{}", shown_json(c, &e));
        return Ok(());
    }
    let clock = c.clock()?;
    let r = &e.run;
    println!("{} {}: {}", e.tag(), r.kind_words(), e.state.word());
    println!("  for: {}", words(c, &r.for_));
    if let Some(a) = &r.asker {
        println!("  asked by: {}", words(c, a));
    }
    deferral_lines(c, r);
    println!("  window: {}", r.window);
    println!(
        "  runs: {}",
        shown_argv(&crate::timer::log::redact(&r.argv, &c.log.redact))
    );
    println!("  in: {}", r.dir);
    if let Some(g) = &r.group {
        println!("  group: {g}");
    }
    println!("  environment kept: {}", kept_names(r));
    if let Some(sha) = &r.notes_sha {
        match super::notes::kept(&c.state_dir, r.id)? {
            Some(n) => println!(
                "  notes: {} (`lt queue notes {}`)",
                super::notes::summary(&n, sha),
                r.id
            ),
            None => println!("  notes: gone (notes.md is no longer in its directory)"),
        }
    }
    if let Some(l) = super::marks::show_line(c, r.id)? {
        println!("  {l}");
    }
    if let Some(l) = super::hook::show_line(&c.state_dir, &e) {
        println!("  {l}");
    }
    if e.state == State::SetAside {
        let by = e
            .events
            .iter()
            .rev()
            .find(|ev| ev.event == "set-aside")
            .and_then(|ev| ev.by.as_deref())
            .map_or_else(
                || "by a person".to_string(),
                |b| format!("by {}", words(c, b)),
            );
        let last = e
            .events
            .iter()
            .rev()
            .find(|ev| ev.event != "set-aside")
            .map_or("", |ev| ev.event.as_str());
        println!("  set aside {by}; its last event was {last:?}, which this lt may not know");
    }
    for ev in &e.events {
        let by = ev
            .by
            .as_ref()
            .map(|b| format!(" by {}", words(c, b)))
            .unwrap_or_default();
        // What else it says: an exit, how long, lost, why.
        let mut more = vec![];
        if let Some(x) = ev.more.get("exit") {
            more.push(if x.is_null() {
                "no exit".to_string()
            } else {
                format!("exit {x}")
            });
        }
        if let Some(m) = ev.more.get("minutes").and_then(serde_json::Value::as_f64) {
            more.push(format!("took {}", crate::clock::duration(m, false)));
        }
        if ev.more.get("lost") == Some(&serde_json::Value::Bool(true)) {
            more.push("lost: its starter was gone".into());
        }
        if let Some(w) = ev.more.get("why").and_then(serde_json::Value::as_str) {
            more.push(format!("why: {w}"));
        }
        if let Some(x) = ev.more.get("error").and_then(serde_json::Value::as_str) {
            more.push(words(c, x));
        }
        if let Some(g) = ev.more.get("pgid") {
            more.push(format!("process group {g}"));
        }
        let more = if more.is_empty() {
            String::new()
        } else {
            format!(" ({})", more.join(", "))
        };
        println!("  {} {}{by}{more}", clock.show(ev.t, None), ev.event);
    }
    Ok(())
}

/// What a held run keeps of the environment, by name, never by value: the values are the
/// user's, on disk only.
fn kept_names(r: &Held) -> String {
    std::iter::once(if r.path.is_some() {
        "PATH (as held, the shims first)".to_string()
    } else {
        "PATH (unset when held: the shims alone)".to_string()
    })
    .chain(r.config.as_ref().map(|_| "LINEAR_TIME_CONFIG".to_string()))
    .chain(r.env.iter().map(|(k, v)| match v {
        Some(_) => k.clone(),
        None => format!("{k} (unset)"),
    }))
    .collect::<Vec<_>>()
    .join(", ")
}

/// A command's words as a shell would read them back.
fn shown_argv(argv: &[String]) -> String {
    argv.iter()
        .map(|a| {
            if !a.is_empty()
                && a.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_./=:,+@%".contains(c))
            {
                a.clone()
            } else {
                format!("'{}'", a.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `lt queue cancel N`: a held run taken out before it runs; with `running`, one going stopped.
pub fn cmd_cancel(
    c: &Config,
    id: &str,
    by: Option<&str>,
    force: bool,
    running: bool,
) -> Result<i32> {
    if running {
        return cancel_running(c, id, by);
    }
    let e = entry(c, id)?;
    if force {
        if !e.state.left_alone() {
            bail!(
                "--force is for a run this lt cannot read whole (a later lt's); {} is {}: {}",
                e.tag(),
                e.state.word(),
                if e.state == State::Held {
                    "`lt queue cancel` takes it out"
                } else {
                    "nothing to set aside"
                }
            );
        }
        let clock = c.clock()?;
        let state = crate::state::ensure(&c.root)?;
        super::event(&state, e.run.id, "set-aside", clock.epoch(), by)?;
        println!(
            "{} set aside: it no longer counts as held here (its files are left as they are)",
            e.tag()
        );
        return Ok(0);
    }
    if let State::Later(_) = e.state {
        bail!("{} is {}", e.tag(), e.state.alone_words());
    }
    let clock = c.clock()?;
    let state = crate::state::ensure(&c.root)?;
    // Under the lock a starter claims by and has its last word under: a run whose command began
    // first is not cancelled, and a starter let go after this sees it cancelled.
    let lock = super::lock(&state)?;
    let e = entry(c, id)?;
    let claim = super::drain::claim_of(&state, e.run.id);
    let starter = claim.as_ref().map_or_else(String::new, |cl| {
        format!(
            " (pid {} on {}, started by {} at {})",
            cl.pid,
            cl.host,
            cl.by.replacen(':', " ", 1),
            clock.show(cl.t, None)
        )
    });
    if e.state == State::Running {
        bail!(
            "{} is running{starter}: it is not cancelled; `lt queue cancel {} --running` stops it",
            e.tag(),
            e.run.id
        );
    }
    if e.state != State::Held {
        bail!(
            "{} is {}, not held: nothing to cancel",
            e.tag(),
            e.state.word()
        );
    }
    // Starting: claimed, its starter waiting its turn in the queue (or about to), its command
    // not begun. Cancelled all the same: the line is written under the lock its starter's last
    // word takes, so the starter either wrote `running` first (refused above) or reads this.
    let starting = claim
        .filter(super::drain::Claim::holds)
        .map(|cl| refuse_another_hosts(&e, cl))
        .transpose()?;
    super::event(&state, e.run.id, "cancelled", clock.epoch(), by)?;
    drop(lock);
    let Some(cl) = starting else {
        println!("{} cancelled: it will not run", e.tag());
        return Ok(0);
    };
    match settle(c, &state, &e, cl, "cancelled", by)? {
        Settled::Left { said, .. } => println!("{} cancelled: {said}; it will not run", e.tag()),
        Settled::NotYet(said) => println!("{} cancelled: {said}", e.tag()),
        // Its `cancelled` is history now ([`super::in_force`]): every reader, an earlier lt's
        // too, reads the run by its `running` after it.
        Settled::Started(now) => {
            eprintln!(
                "lt: {} started before it could be taken out (its starter is an earlier lt's, which does not read a cancel){}",
                e.tag(),
                if now.state == State::Running {
                    format!(
                        ": it is running, and `lt queue cancel {} --running` stops it",
                        e.run.id
                    )
                } else {
                    format!(": it is {} now", now.state.word())
                }
            );
            return Ok(1);
        }
    }
    Ok(0)
}

/// What came of a starting run's cancel or stop once its starter was taken out of the queue.
enum Settled {
    /// Its starter has left without starting the command, in words; and whether it was an
    /// earlier lt's, which left a `left` (and runs no hook for a stop).
    Left { said: String, earlier: bool },
    /// Its starter has not left within the wait; in words.
    NotYet(String),
    /// Its starter started the command all the same (an earlier lt's, which reads no such
    /// line): the run as it now stands.
    Started(Box<Entry>),
}

/// A starting run's starter taken out of the queue after `line` (`cancelled`, or `stopped` of
/// its attempt) was written, and the run read again under the lock once it has left, or
/// started, or the wait is over. A starter of lt 1.1.1 or later reads the line at its last word
/// and leaves, writing nothing. One of an earlier lt reads no such line: taken out of the queue
/// it writes its own `left` (held again, to it), after which `line` is written again, with no
/// attempt's number (so that lt reads it too: it passes over a line of an attempt a `left` has
/// closed), as the last word any version reads; or, where its turn had come, it starts the
/// command. And where such a starter claimed the run again meanwhile (it read the run as held),
/// that one is taken out too.
fn settle(
    c: &Config,
    state: &Path,
    e: &Entry,
    mut cl: super::drain::Claim,
    line: &str,
    by: Option<&str>,
) -> Result<Settled> {
    let clock = c.clock()?;
    let here = crate::fsutil::hostname();
    let mut again = false;
    loop {
        let left = take_out_starting(c, state, e.run.id, &cl, line);
        let _lock = super::lock(state)?;
        let now = entry(c, &e.run.id.to_string())?;
        let after: Vec<&str> = now
            .events
            .iter()
            .rev()
            .take_while(|ev| ev.event != line)
            .map(|ev| ev.event.as_str())
            .collect();
        if after.contains(&"running") {
            return Ok(Settled::Started(Box::new(now)));
        }
        // An earlier lt's `left` (its claim has no version): a starter of 1.1.1 or later that
        // left (its start failed, or its directory is gone) wrote one the lines in force pass
        // over, and runs the stop's hook itself.
        if after.contains(&"left") && cl.version.is_none() {
            super::event(state, e.run.id, line, clock.epoch(), by)?;
            again = true;
        }
        match super::drain::claim_of(state, e.run.id) {
            Some(next) if next.pid != cl.pid && next.host == here && next.lives() => {
                cl = next;
                continue;
            }
            _ => {}
        }
        let words = if left {
            format!(
                "taken out of the queue before its command started (its starter, pid {}, has left{})",
                cl.pid,
                if again {
                    ", an earlier lt's, which read the run as held again: the last word is this one"
                } else {
                    ""
                }
            )
        } else {
            format!(
                "its starter (pid {}) has not left the queue yet: one of lt 1.1.1 or later never starts the command now, and one of an earlier lt may (`lt queue show {}` says)",
                cl.pid, e.run.id
            )
        };
        return Ok(if left {
            Settled::Left {
                said: words,
                earlier: again,
            }
        } else {
            Settled::NotYet(words)
        });
    }
}

/// A starting run claimed on another host: refused, as a stop of a running one is.
fn refuse_another_hosts(e: &Entry, cl: super::drain::Claim) -> Result<super::drain::Claim> {
    if cl.host != crate::fsutil::hostname() {
        bail!(
            "{} is starting on {}: nothing is taken out from this host; cancel it there",
            e.tag(),
            cl.host
        );
    }
    Ok(cl)
}

/// A starting run's starter taken out of the queue it waits in (its waiting ticket, by its
/// pid, as `lt queue leave --pid` takes one) and waited for until it has left (its process
/// gone, or its claim set aside where it is of lt 1.1.1 or later): whether it has. The line written first (`line`), under the held runs' lock, is what
/// makes it leave, at its last word before its command; taking its ticket out makes it leave
/// now, not when its turn comes. Looked at again until it has left, so a starter that made its
/// ticket only after the first look is taken out too. Not waited for past a `running` written
/// after `line` (an earlier lt's starter, whose turn had come), nor past ten seconds and one look
/// of the queue's (`poll`, a minute at most), the longest a starter takes to see its ticket gone.
///
/// **The order of the locks.** This runs with the held runs' lock let go, and takes each
/// queue's lock alone, briefly (`cmd_leave`). The starter takes the held runs' lock at its last
/// word holding no queue's lock: its turn is a ticket, not a lock. Neither ever holds one of
/// the two while it waits for the other, so neither can wait on the other.
fn take_out_starting(
    c: &Config,
    state: &Path,
    n: u64,
    cl: &super::drain::Claim,
    line: &str,
) -> bool {
    let poll = c.queue.default.poll.clamp(0.0, 60.0);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs_f64(10.0 + poll);
    let started = || {
        super::read(state, n).ok().flatten().is_some_and(|now| {
            now.events
                .iter()
                .rev()
                .take_while(|ev| ev.event != line)
                .any(|ev| ev.event == "running")
        })
    };
    loop {
        // Gone: its process ended (a starter exits once it has written what it writes on
        // leaving, an earlier lt's `left` included); or, a starter of lt 1.1.1 or later, which
        // writes nothing on leaving that this waits for, its claim set aside: it has left the
        // queue and may still be running the run's hook, which this does not wait out.
        let aside = cl.version.is_some()
            && super::drain::claim_of(state, n).is_none_or(|now| now.pid != cl.pid);
        if !cl.lives() || aside {
            return true;
        }
        if started() || std::time::Instant::now() > deadline {
            return false;
        }
        let _ = crate::queue::cmd_leave(&c.queue, &crate::queue::Leaving::Pid(cl.pid));
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// `lt queue cancel N --running`: a held run that is going stopped, as a stop of `lt run` stops
/// one: its starter told (TERM), which passes it on to the command (its group, where it has one
/// of its own) and sweeps what is left of the group once the command has ended; where the
/// starter has not exited after `stop_grace` and ten seconds, or is gone while the group lives,
/// the group stopped here, only where it is provably the current attempt's. `stopped` is written
/// first, with who asked and the attempt, and stays over the `ended` the starter writes after.
/// Then it looks: "stopped" only where nothing of the attempt still runs, else what does, and 1.
/// A run claimed on another host is never stopped from this one.
fn cancel_running(c: &Config, id: &str, by: Option<&str>) -> Result<i32> {
    let clock = c.clock()?;
    let state = crate::state::ensure(&c.root)?;
    let (e, claim) = 'locked: {
        let _lock = super::lock(&state)?;
        let e = entry(c, id)?;
        if e.state.left_alone() {
            bail!("{} is {}", e.tag(), e.state.alone_words());
        }
        let claim = super::drain::claim_of(&state, e.run.id);
        // Starting: claimed, its command not begun.
        if e.state == State::Held
            && let Some(cl) = claim
        {
            let stopped = stop_starting(&state, &e, cl, by, clock.epoch())?;
            break 'locked (e, Err(stopped));
        }
        if e.state != State::Running {
            bail!(
                "{} is {}, not running: {}",
                e.tag(),
                e.state.word(),
                if e.state == State::Held {
                    format!("`lt queue cancel {}` takes a held run out", e.run.id)
                } else {
                    "nothing to stop".to_string()
                }
            );
        }
        let Some(claim) = claim else {
            bail!(
                "{} is running and has no claim: nothing is known to stop",
                e.tag()
            );
        };
        if claim.host != crate::fsutil::hostname() {
            bail!(
                "{} was started on {}: nothing is stopped from this host; stop it there",
                e.tag(),
                claim.host
            );
        }
        super::drain::test_point("stopping")?;
        let k = claim.attempt.or_else(|| super::current_attempt(&e.events));
        let mut more = serde_json::Map::new();
        if let Some(k) = k {
            more.insert("attempt".into(), k.into());
        }
        super::event_with(&state, e.run.id, "stopped", clock.epoch(), by, more)?;
        // Ended by itself as the stop was being written: the stop is history, and nothing is
        // signalled.
        let now = entry(c, id)?;
        if now.state == State::Ended {
            println!(
                "{} had ended by itself (exit {}) before it was stopped: nothing was signalled",
                e.tag(),
                exit_words(&now, k)
            );
            return Ok(0);
        }
        (e, Ok(claim))
    };
    let claim = match claim {
        Ok(cl) => cl,
        Err((cl, hook_here)) => {
            return said_stopped_starting(c, &state, &e, cl, by, hook_here);
        }
    };
    // Its starter gone, nothing will write its end: this stop runs its hook once it is stopped.
    let starter_gone = !claim.lives();
    let stop = stop_going(&claim, super::current_group(&e.events), c.stop_grace);
    for l in &stop.notes {
        eprintln!("lt: {}: {l}", e.tag());
    }
    // Stopped as far as it could be, and something may still run: said, and 1 (2 is a refusal).
    if !stop.still.is_empty() {
        eprintln!(
            "lt: {} may still be running: {}; `lt queue show {}` says when it has ended, and `lt doctor` names what is left of its group",
            e.tag(),
            stop.still.join("; "),
            e.run.id
        );
        return Ok(1);
    }
    let who = by.map_or_else(String::new, |b| format!(" by {}", words(c, b)));
    println!(
        "{} stopped{who}: {}",
        e.tag(),
        if stop.done.is_empty() {
            "nothing of it was running".to_string()
        } else {
            stop.done.join("; ")
        }
    );
    if starter_gone {
        let k = claim.attempt.or_else(|| super::current_attempt(&e.events));
        let end = super::hook::End {
            state: "stopped",
            exit: None,
        };
        super::hook::on_end(c, &state, &e, k, &end);
    }
    Ok(0)
}

/// An ended attempt's exit, in words.
fn exit_words(e: &Entry, k: Option<u64>) -> String {
    super::attempt_lines(&e.events, k)
        .iter()
        .rev()
        .find(|ev| ev.event == "ended")
        .and_then(|ev| ev.more.get("exit"))
        .map_or_else(|| "unknown".to_string(), ToString::to_string)
}

/// `lt queue cancel N --running` of a starting run (claimed, its command not begun), under the
/// held runs' lock: its attempt `stopped` before its command, with who asked, and where its
/// starter is gone, its claim set aside here. Over as a stopped run is: `retry` holds it again.
fn stop_starting(
    state: &Path,
    e: &Entry,
    cl: super::drain::Claim,
    by: Option<&str>,
    now: f64,
) -> Result<(super::drain::Claim, bool)> {
    let cl = refuse_another_hosts(e, cl)?;
    let mut more = serde_json::Map::new();
    if let Some(k) = cl.attempt {
        more.insert("attempt".into(), k.into());
    }
    super::event_with(state, e.run.id, "stopped", now, by, more)?;
    // Who runs its hook is decided here, under the lock, once: whoever sets its claim aside.
    // The starter gone, the stop does; else the starter does as it leaves, and where it dies
    // first, the next drain of its window or `retry` does (`drain::hook_if_missed`).
    let gone = !cl.lives();
    if gone {
        super::drain::claim_aside_under_lock(state, e.run.id)?;
    }
    Ok((cl, gone))
}

/// A starting run's stop, the held runs' lock let go: its starter taken out of the queue
/// (`settle`), or, where it was gone under the lock (`hook_here`), the hook run here, as a stop
/// of a run whose starter is gone runs it. A starter of lt 1.1.1 or later leaves at its last
/// word and runs the run's hook itself; one of an earlier lt runs none, so where it left (its
/// `left` written, and the stop written again after it) the hook is run here, once. Where such a
/// starter started the command all the same, the run is stopped as a running run is: never said
/// to leave before its command starts.
fn said_stopped_starting(
    c: &Config,
    state: &Path,
    e: &Entry,
    cl: super::drain::Claim,
    by: Option<&str>,
    hook_here: bool,
) -> Result<i32> {
    let _ = super::drain::test_point("stop-decided");
    let who = by.map_or_else(String::new, |b| format!(" by {}", words(c, b)));
    let end = super::hook::End {
        state: "stopped",
        exit: None,
    };
    if hook_here {
        println!(
            "{} stopped{who} before its command started: its starter (pid {}) was gone",
            e.tag(),
            cl.pid
        );
        if let Ok(now) = entry(c, &e.run.id.to_string()) {
            super::hook::on_end(c, state, &now, cl.attempt, &end);
        }
        return Ok(0);
    }
    let k = cl.attempt;
    match settle(c, state, e, cl, "stopped", by)? {
        Settled::Left { said, earlier } => {
            println!(
                "{} stopped{who} before its command started: {said}",
                e.tag()
            );
            if earlier && let Ok(now) = entry(c, &e.run.id.to_string()) {
                super::hook::on_end(c, state, &now, k, &end);
            }
            Ok(0)
        }
        Settled::NotYet(said) => {
            println!(
                "{} stopped{who} before its command started: {said}",
                e.tag()
            );
            Ok(0)
        }
        Settled::Started(now) if now.state == State::Running => {
            eprintln!(
                "lt: {} started before it could be taken out (its starter is an earlier lt's, which does not read such a stop): stopped as a running run is",
                e.tag()
            );
            cancel_running(c, &e.run.id.to_string(), by)
        }
        Settled::Started(now) => {
            println!(
                "{} started before it could be taken out, and had ended by itself (exit {}) before it was stopped: nothing was signalled",
                e.tag(),
                exit_words(&now, super::current_attempt(&now.events))
            );
            Ok(0)
        }
    }
}

/// `lt queue held --remove-half N`: a half-written run's directory (no `run.json`) older than
/// an hour removed, by the full path made from its number; one with a `run.json`, or younger
/// (its writer may be at it), refused.
pub fn cmd_remove_half(c: &Config, id: &str) -> Result<()> {
    let n = super::id_of(id)?;
    let dir = super::run_dir(&super::dir_in(&c.state_dir), n)?;
    if !dir.is_dir() {
        bail!(
            "#{n} has no directory here ({}): nothing to remove",
            dir.display()
        );
    }
    if dir.join("run.json").exists() {
        bail!(
            "#{n} has its run.json ({}): it is whole, never removed this way (`lt queue cancel {n}` takes a held run out)",
            dir.display()
        );
    }
    let age = super::doctor::half_age(&dir).unwrap_or(0);
    if age < super::doctor::HALF_AGE {
        bail!(
            "#{n} ({}) was made {} ago, under an hour: its writer may still be at it; try again later",
            dir.display(),
            crate::clock::duration(age as f64 / 60.0, false)
        );
    }
    super::drain::test_point("remove-half")?;
    // A link where its directory should be: the link alone goes, what it leads to is left.
    if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
        crate::fsutil::remove(&dir)?;
        println!(
            "removed the link {}, where #{n}'s directory would be (what it led to is left as it was)",
            dir.display()
        );
        return Ok(());
    }
    // Taken out of the runs' place first, then looked at again: a writer that was only slow and
    // made its run.json meanwhile keeps its run.
    let aside = crate::name::Name::<crate::name::of::Held>::checked(&n.to_string())?
        .path_in(&super::dir_in(&c.state_dir).join("removing"));
    crate::fsutil::rename_dir(&dir, &aside)?;
    if aside.join("run.json").exists() {
        crate::fsutil::rename_dir(&aside, &dir).map_err(|e| {
            Error(format!(
                "#{n} gained its run.json as it was being removed, and could not be put back: it is at {} ({e})",
                aside.display()
            ))
        })?;
        bail!(
            "#{n} ({}) gained its run.json as it was being removed: it is whole, and kept",
            dir.display()
        );
    }
    crate::fsutil::remove_dir_all(&aside)?;
    println!("removed {}: #{n}, half written", dir.display());
    Ok(())
}

/// What a stop of a going run did: what it stopped, what it says beside (what it did not touch,
/// and why), and what still runs when it looked last.
struct Stop {
    done: Vec<String>,
    notes: Vec<String>,
    still: Vec<String>,
}

/// A going run's starter told to stop, and its current attempt's group stopped where it is
/// provably the run's; then looked at again.
fn stop_going(claim: &super::drain::Claim, group: Option<(i64, Option<u64>)>, grace: f64) -> Stop {
    let wait = |done: &dyn Fn() -> bool, secs: f64| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs_f64(secs);
        while !done() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        done()
    };
    let provable = super::group_provable(group);
    let group_there = || provable.is_some() && super::group_provable(group).is_some();
    let sweep = |g: i64, grace: f64| crate::timer::sweep(i32::try_from(g).unwrap_or(0), grace);
    let mut done = vec![];
    let mut notes = vec![];
    if claim.lives() {
        // Its own stop passes the signal on to the command and sweeps what is left.
        // SAFETY: kill sends a signal to the starter this claim names, alive as recorded.
        unsafe { libc::kill(libc::pid_t::try_from(claim.pid).unwrap_or(0), libc::SIGTERM) };
        if wait(&|| !claim.lives(), grace + 10.0) {
            done.push(format!("its starter (pid {}) stopped", claim.pid));
        } else if let Some(g) = provable {
            sweep(g, 0.0);
            done.push(format!(
                "its starter (pid {}) did not stop at TERM, so its command's group {g} was sent TERM and KILL",
                claim.pid
            ));
            wait(&|| !claim.lives(), 10.0);
        }
    } else if let Some(g) = provable {
        sweep(g, grace);
        done.push(format!(
            "its command's group {g} stopped (its starter was gone)"
        ));
    }
    match group {
        None => notes.push(
            "no group of its command is recorded for this attempt (a start by hand in a terminal's foreground has none), so its command's own processes were not swept".into(),
        ),
        Some((g, _)) if provable.is_none() && !crate::fsutil::group_lives(g, None) => {}
        Some((_, None)) if provable.is_none() => {}
        Some((g, Some(_))) if provable.is_none() => notes.push(format!(
            "the recorded group {g} is not this run's (its leader started at another time): it was not signalled"
        )),
        _ => {}
    }
    // Killed processes take a moment to go.
    wait(&|| !claim.lives() && !group_there(), 2.0);
    let mut still = vec![];
    if claim.lives() {
        still.push(format!("its starter (pid {}) still runs", claim.pid));
    }
    if let Some(g) = provable.filter(|_| group_there()) {
        still.push(format!("its command's group {g} still runs"));
    }
    if let Some((g, None)) = group
        && crate::fsutil::group_lives(g, None)
    {
        still.push(format!(
            "the recorded group {g} still runs, and with no start recorded for its leader it is not provably this run's, so it was not signalled: look at it, and stop it by hand if it is"
        ));
    }
    Stop { done, notes, still }
}

/// Whether a run's last attempt is over, as `retry` must know before it holds the run again:
/// refused while its starter, or the process group its command ran in, still runs (or a group
/// of that id that cannot be told to be the run's or not), and while another host's claim holds
/// with no `ended` of the attempt written there. The other host, where the claim is another's.
fn last_attempt_over(e: &Entry, claim: Option<&super::drain::Claim>) -> Result<Option<String>> {
    let here = crate::fsutil::hostname();
    // Over by the claim's own attempt: its `ended`. An attempt stopped before its command has no
    // `running`, so the latest start's `ended` is an earlier attempt's.
    let ended = |cl: &super::drain::Claim| match cl.attempt {
        Some(k) => super::attempt_lines(&e.events, Some(k))
            .iter()
            .any(|ev| ev.event == "ended"),
        None => super::current_ended(&e.events),
    };
    let not_over = if e.state == State::Stopped {
        "is still stopping"
    } else {
        "is not over"
    };
    if let Some(cl) = claim.filter(|cl| cl.holds() && !ended(cl)) {
        if cl.host != here {
            bail!(
                "{} was started on {}, and its starter there has not written its end: retry it once it has (a process of that host cannot be judged from here)",
                e.tag(),
                cl.host
            );
        }
        bail!(
            "{} {not_over} (pid {}): try again when it has ended",
            e.tag(),
            cl.pid
        );
    }
    let elsewhere = claim.map(|cl| cl.host.clone()).filter(|h| *h != here);
    // Refusing needs no proof, as signalling does: a living group of the recorded id with no
    // start recorded for its leader may be the run's, so it is waited for too.
    if elsewhere.is_none()
        && let Some((g, g0)) = super::current_group(&e.events)
    {
        if super::group_provable(Some((g, g0))).is_some() {
            bail!(
                "{} {not_over}: its command's group {g} still runs; try again when it has ended (`lt doctor` names what is left of it)",
                e.tag()
            );
        }
        if g0.is_none() && g > 1 && crate::fsutil::group_lives(g, None) {
            bail!(
                "{} {not_over}, or may be: a process group {g} lives, the id its command's group had, and with no start recorded for its leader lt cannot tell whether it is this run's; try again once it has ended, or look at its processes (`pgrep -l -g {g}`)",
                e.tag()
            );
        }
    }
    Ok(elsewhere)
}

/// `lt queue retry N`: a run that ended (or was stopped) held again for its window, its claim
/// set aside and kept, at most `[queue.held] max_retries` times. Retrying is holding again: it
/// is checked against the configuration runs still held were held under, as a hold is. A
/// refusal writes nothing.
pub fn cmd_retry(c: &Config, id: &str, by: Option<&str>) -> Result<()> {
    if c.queue.held_off {
        bail!("runs are not held here: [queue.held] enabled = false, so none is held again");
    }
    let n = super::id_of(id)?;
    let clock = c.clock()?;
    let state = crate::state::ensure(&c.root)?;
    let lock = super::lock(&state)?;
    let e = entry(c, id)?;
    match &e.state {
        State::Ended | State::Stopped => {}
        State::Left => bail!(
            "{} left: its directory {} could not be run in; hold it again from where it should run",
            e.tag(),
            e.run.dir
        ),
        State::Held => bail!(
            "{} is held: it has not run, so there is nothing to retry",
            e.tag()
        ),
        State::Running => bail!("{} is running: retry it once it has ended", e.tag()),
        State::Cancelled => bail!(
            "{} was cancelled before it ran: hold it again to run it",
            e.tag()
        ),
        State::SetAside => bail!("{} was set aside: hold it again to run it", e.tag()),
        alone => bail!("{} is {}", e.tag(), alone.alone_words()),
    }
    // The last attempt over first: a stopped run's starter, or its command's group, may still be
    // stopping, and a second start beside it would run the command twice. Another host's claim
    // is never judged over from here: its attempt is over only on its own `ended`.
    let claim = super::drain::claim_of(&state, n);
    let elsewhere = last_attempt_over(&e, claim.as_ref())?;
    // Checked as a hold is: its window still set (a window a file not allowed sets is said below,
    // once it is held again).
    if !c.queue.windows.contains_key(&e.run.window) {
        bail!(
            "{} was held for the window {}, which is no longer set: nothing to hold it again for; hold it anew for a window there is",
            e.tag(),
            e.run.window
        );
    }
    let max = c.queue.held_max_retries;
    let tries = e.events.iter().filter(|ev| ev.event == "retried").count();
    if tries >= usize::try_from(max).unwrap_or(usize::MAX) {
        bail!(
            "{} has been held again {tries} time(s), as many as [queue.held] max_retries ({max}) allows: hold it anew to run it once more",
            e.tag()
        );
    }
    super::hold_under(&state, super::config_here().as_deref())?;
    // The attempt it closes: its claim's, else its outcome's (an attempt stopped as it waited
    // its turn wrote no `running`), else its latest start's.
    let k = claim
        .as_ref()
        .and_then(|cl| cl.attempt)
        .or_else(|| super::marks::outcome_attempt(&e.events))
        .or_else(|| super::current_attempt(&e.events));
    // A stop before the command whose starter died before it ran the hook: its claim set aside
    // here, and the hook run once the lock is let go. Not before the refusals: a retry refused
    // writes nothing and runs nothing.
    let missed = super::drain::missed_under_lock(&state, n)?;
    super::drain::claim_aside_under_lock(&state, n)?;
    let mut more = serde_json::Map::new();
    if let Some(k) = k {
        more.insert("attempt".into(), k.into());
    }
    super::event_with(&state, n, "retried", clock.epoch(), by, more)?;
    drop(lock);
    super::drain::stop_hook(
        c,
        &state,
        missed.as_ref().map(|m| &m.0),
        missed.as_ref().and_then(|m| m.1),
    );
    if let Some(h) = elsewhere {
        eprintln!(
            "lt: {} was started on {h}: retried on its `ended` alone; whether processes it started still live there cannot be seen from here",
            e.tag()
        );
    }
    println!(
        "{} held again for the window {}: its next drain starts it (retry {} of {max})",
        e.tag(),
        e.run.window,
        tries + 1
    );
    if let Some(f) = super::window_not_allowed(c, &e.run.window) {
        eprintln!("lt: {}", super::not_allowed_words(&e.run.window, &f));
    }
    Ok(())
}

/// When a held run (`#N`) would start, or end, if its window opens on time: for a stamp.
pub fn moment(conf: &Config, id: &str, end: bool) -> Result<f64> {
    if conf.queue.held_off {
        bail!("runs are not held here: [queue.held] enabled = false, so none will start");
    }
    let held = entry(conf, id)?;
    if held.state.left_alone() {
        bail!("{} is {}", held.tag(), held.state.alone_words());
    }
    if held.state != State::Held {
        bail!("{} is {}: it will not start", held.tag(), held.state.word());
    }
    let window = conf.queue.windows.get(&held.run.window).ok_or_else(|| {
        Error(format!(
            "{} is held for the window {:?}, which is no longer set",
            held.tag(),
            held.run.window
        ))
    })?;
    let clock = conf.clock()?;
    let all = super::list(&conf.state_dir)?;
    let plan = plan_of(conf, window, &clock, &all)?;
    let row = plan
        .rows
        .iter()
        .find(|x| x.id == held.run.id)
        .ok_or_else(|| Error(format!("{} is not in its window's plan", held.tag())))?;
    // A run before it with no estimate makes its start a floor: not a time to write.
    if let Some(before) = plan
        .rows
        .iter()
        .take_while(|x| x.id != row.id)
        .find(|x| x.minutes.is_none())
    {
        bail!(
            "#{} before {} in its window has no estimate ({}), so when {} would start cannot be said",
            before.id,
            held.tag(),
            why_none(before),
            held.tag()
        );
    }
    // Left for the next opening: when that is, no plan made now can say.
    if row.start > plan.until {
        bail!(
            "{} would start after until ({}): left for the next opening, so when it would {} cannot be said",
            held.tag(),
            clock.show(plan.until, None),
            if end { "end" } else { "start" }
        );
    }
    if end && row.minutes.is_none() {
        bail!(
            "{} has no estimate ({}), so when it would end cannot be said",
            held.tag(),
            why_none(row)
        );
    }
    Ok(if end { row.end } else { row.start })
}

/// Why a row of the plan has no estimate, in words, as the plan says it: the only runs like it
/// are of one other call (too little to plan by), or there is no run of its kind or of a call
/// like it.
fn why_none(r: &super::plan::Row) -> String {
    match &r.refused {
        Some(b) => format!(
            "the only runs like it are of one other call, `{}`, {} run{}",
            b.call.as_deref().unwrap_or(&b.words),
            b.runs,
            if b.runs == 1 { "" } else { "s" }
        ),
        None => format!(
            "{} or of a call like it",
            r.kind.as_deref().map_or_else(
                || "no run of its command".to_string(),
                |k| format!("no run of {k:?}")
            )
        ),
    }
}

/// What `show` says of a run its class's `defer` held: by which class and from what, and the
/// class, units and note it keeps.
fn deferral_lines(c: &Config, r: &Held) {
    if let Some(d) = &r.deferred {
        println!("  deferred by the class {}, from {}", d.class, d.from);
    }
    if let Some(k) = &r.class {
        println!("  class: {k} (named when it was started)");
    }
    if let Some(u) = r.units {
        println!("  units: {u}");
    }
    if let Some(n) = &r.note {
        println!("  note: {}", words(c, n));
    }
}
