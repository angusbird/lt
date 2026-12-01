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

/// The window a run is held for: the one named, else the one there is.
pub fn window<'a>(c: &'a Config, asked: Option<&str>) -> Result<&'a Window> {
    if c.queue.held_off {
        bail!("runs are not held here: [queue.held] enabled = false");
    }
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
    Ok(plan(w, opening, now, &shown, clock, |k| {
        t.estimate_best(Some(k), None, None, false)
    }))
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
    pub kind: &'a str,
    pub argv: &'a [String],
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
    let clock = c.clock()?;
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
    let run = super::add(
        &state,
        Held {
            version: super::VERSION,
            id: 0,
            kind: h.kind.to_string(),
            argv: h.argv.to_vec(),
            dir,
            window: w.name.clone(),
            for_: h.for_.to_string(),
            asker: h.asker.map(String::from),
            group: crate::queue::group_of(&c.queue, None),
            added: clock.epoch(),
            host: crate::fsutil::hostname(),
            path: var("PATH")?,
            config,
            env,
        },
        h.asker,
    )?;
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
    if let Some(f) = super::window_not_allowed(c, &w.name) {
        eprintln!("lt: {}", super::not_allowed_words(&w.name, &f));
    }
    // Said before the plan is made, so a failure after it leaves no doubt that it is held.
    if !json {
        println!("held #{} for the window {}: {}", run.id, w.name, run.kind);
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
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

fn entry(c: &Config, id: &str) -> Result<Entry> {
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
    println!("{} {}: {}", e.tag(), r.kind, e.state.word());
    println!("  for: {}", words(c, &r.for_));
    if let Some(a) = &r.asker {
        println!("  asked by: {}", words(c, a));
    }
    println!("  window: {}", r.window);
    println!(
        "  runs: {}",
        shown_argv(&crate::timer::log::redact(&r.argv, &c.log.redact))
    );
    println!("  in: {}", r.dir);
    if let Some(g) = &r.group {
        println!("  group: {g}");
    }
    // By name, never by value: the values are the user's, on disk only.
    let kept: Vec<String> = std::iter::once(if r.path.is_some() {
        "PATH (as held, the shims first)".to_string()
    } else {
        "PATH (unset when held: the shims alone)".to_string()
    })
    .chain(r.config.as_ref().map(|_| "LINEAR_TIME_CONFIG".to_string()))
    .chain(r.env.iter().map(|(k, v)| match v {
        Some(_) => k.clone(),
        None => format!("{k} (unset)"),
    }))
    .collect();
    println!("  environment kept: {}", kept.join(", "));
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

/// `lt queue cancel N`: a held run taken out before it runs.
pub fn cmd_cancel(c: &Config, id: &str, by: Option<&str>, force: bool) -> Result<()> {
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
        return Ok(());
    }
    if let State::Later(_) = e.state {
        bail!("{} is {}", e.tag(), e.state.alone_words());
    }
    let clock = c.clock()?;
    let state = crate::state::ensure(&c.root)?;
    // Under the lock a starter claims by: a run claimed first is not cancelled, and a starter
    // let go after this sees it cancelled.
    let _lock = super::lock(&state)?;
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
            "{} is running{starter}: it is not cancelled; stopping that process stops it",
            e.tag()
        );
    }
    if e.state == State::Held && claim.as_ref().is_some_and(super::drain::Claim::holds) {
        bail!(
            "{} is starting{starter}: it is not cancelled; stopping that process stops it",
            e.tag()
        );
    }
    if e.state != State::Held {
        bail!(
            "{} is {}, not held: nothing to cancel",
            e.tag(),
            e.state.word()
        );
    }
    super::event(&state, e.run.id, "cancelled", clock.epoch(), by)?;
    println!("{} cancelled: it will not run", e.tag());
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
            "#{} before {} in its window has no estimate (no run of {:?}), so when {} would start cannot be said",
            before.id,
            held.tag(),
            before.kind,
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
            "{} has no estimate (no run of {:?} or of a call like it), so when it would end cannot be said",
            held.tag(),
            row.kind
        );
    }
    Ok(if end { row.end } else { row.start })
}
