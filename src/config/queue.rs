// SPDX-License-Identifier: MIT OR Apache-2.0
//! `[queue]` and `[queues.NAME]` read into the queue's own types.

use std::path::Path;

use super::{QueueT, expand_home, parse_bytes, tracker_name_ok};
use crate::bail;
use crate::error::{Error, Result};
use crate::name::{Name, of};

pub(super) fn queues_of(
    q: &QueueT,
    named: &std::collections::BTreeMap<String, QueueT>,
    at: &str,
    root: &Path,
) -> Result<crate::queue::Queues> {
    use crate::queue::{Ask, Group, Sel, Tier, seconds};
    let mut default = queue_of(q, at, root)?;
    let mut out = std::collections::BTreeMap::new();
    for (name, n) in named {
        if !tracker_name_ok(name) || name == "default" {
            bail!(
                "{at}: [queues.{name}]: a queue's name is letters, digits, - and _, and not \"default\" ([queue] is)"
            );
        }
        if !n.windows.is_empty() || n.held.is_set() {
            bail!(
                "{at}: [queues.{name}]: windows and held runs are [queue]'s ([queue.windows.NAME], [queue.held])"
            );
        }
        no_defer_in(name, &n.classes, at)?;
        if !n.groups.is_empty() || n.group.is_some() {
            bail!(
                "{at}: [queues.{name}]: groups are [queue]'s; a group names its queue with uses_queue = {name:?}"
            );
        }
        let mut c = queue_of(n, &format!("{at}: [queues.{name}]"), root)?;
        // It names the queue's directory: a `Name`, by the check just made.
        c.name = Some(Name::<of::Config>::checked(name)?);
        out.insert(name.clone(), c);
    }
    let mins = |v: &Option<String>, what: &str| -> Result<Option<f64>> {
        v.as_ref()
            .map(|t| {
                seconds(t).map(|s| s / 60.0).ok_or_else(|| {
                    Error(format!(
                        "{at}: {what} = {t:?}: a number and a unit (\"3 min\")"
                    ))
                })
            })
            .transpose()
    };
    for (name, g) in &q.groups {
        if !tracker_name_ok(name) {
            bail!("{at}: [queue.groups.{name}]: a group's name is letters, digits, - and _");
        }
        if let Some(u) = &g.uses_queue
            && !out.contains_key(u)
        {
            bail!("{at}: [queue.groups.{name}] uses_queue = {u:?}, which is no [queues.NAME]");
        }
        let mut tiers = vec![];
        for (i, t) in g.tiers.iter().enumerate() {
            let w = format!("[queue.groups.{name}] tiers[{i}].when");
            tiers.push(Tier {
                priority: t.priority,
                expected_under: mins(&t.when.expected_under, &format!("{w}.expected_under"))?,
                expected_over: mins(&t.when.expected_over, &format!("{w}.expected_over"))?,
                load_under: t.when.load_under,
                load_over: t.when.load_over,
            });
        }
        default.groups.insert(
            name.clone(),
            Group {
                name: name.clone(),
                exempt: g.exempt,
                tiers,
                ask: Ask {
                    sel: g.class.clone().map(|c| {
                        if c == "auto" {
                            Sel::Auto
                        } else {
                            Sel::Class(c)
                        }
                    }),
                    exclusive: g.exclusive,
                    max_wait: mins(&g.max_wait, &format!("[queue.groups.{name}] max_wait"))?
                        .map(|m| m * 60.0),
                    then: g.then,
                    priority: None,
                    group: None,
                },
                uses_queue: g.uses_queue.clone(),
            },
        );
    }
    let mut windows = std::collections::BTreeMap::new();
    for (name, w) in &q.windows {
        windows.insert(name.clone(), window_of(name, w, at)?);
    }
    defer_names_a_window(&default.classes, &windows, at)?;
    Ok(crate::queue::Queues {
        default,
        named: out,
        windows,
        held_off: q.held.enabled == Some(false),
        held_env: held_env(q.held.env.as_deref().unwrap_or_default(), at)?,
        classes_held: None,
        held_max_retries: max_retries(q.held.max_retries, at)?,
        held_notes: notes_asked(q.held.notes.as_deref(), at)?,
        held_notes_headings: q.held.notes_headings.clone().unwrap_or_default(),
        held_notes_template: q.held.notes_template.clone(),
        held_on_end: on_end(q.held.on_end.as_ref(), at)?,
    })
}

/// Each class's `defer` names a window that is set.
fn defer_names_a_window(
    classes: &std::collections::BTreeMap<String, crate::queue::Class>,
    windows: &std::collections::BTreeMap<String, crate::queue::window::Window>,
    at: &str,
) -> Result<()> {
    for (name, c) in classes {
        if let Some(w) = &c.defer
            && !windows.contains_key(w)
        {
            bail!(
                "{at}: [queue.classes.{name}] defer = {w:?}, which is no window: set [queue.windows.{w}], or name one that is"
            );
        }
    }
    Ok(())
}

/// No class of `[queues.NAME]` defers: windows and held runs are `[queue]`'s. Checked in each
/// level's file as it is read, and in the levels combined.
pub(super) fn no_defer_in(
    name: &str,
    classes: &std::collections::BTreeMap<String, super::file::ClassT>,
    at: &str,
) -> Result<()> {
    if classes.values().any(|c| c.defer.is_some()) {
        bail!(
            "{at}: [queues.{name}]: windows and held runs are [queue]'s, a class's defer with them ([queue.windows.NAME], [queue.classes.NAME] defer)"
        );
    }
    Ok(())
}

/// `[queue.held] notes`: whether a hold takes notes, and must.
/// `[queue.held] on_end`, checked: its words as `queue::on_end` reads them.
pub(super) fn on_end(words: Option<&Vec<String>>, at: &str) -> Result<Option<Vec<String>>> {
    let Some(w) = words else { return Ok(None) };
    crate::queue::on_end::checked(w).map_err(|e| crate::error::Error(format!("{at}: {e}")))?;
    Ok(Some(w.clone()))
}

fn notes_asked(v: Option<&str>, at: &str) -> Result<crate::queue::NotesAsked> {
    use crate::queue::NotesAsked;
    Ok(match v {
        None | Some("optional") => NotesAsked::Optional,
        Some("none") => NotesAsked::None,
        Some("required") => NotesAsked::Required,
        Some(t) => {
            bail!("{at}: [queue.held] notes = {t:?}: \"none\", \"optional\" or \"required\"")
        }
    })
}

/// The built-in `[queue.held] max_retries`.
pub const MAX_RETRIES: u32 = 1;

/// `[queue.held] max_retries`, checked: 0 to 10 (1 where unset). Checked in each level's file
/// as it is read, as `env` is: a number's range is no matter of trust.
pub(super) fn max_retries(n: Option<i64>, at: &str) -> Result<u32> {
    match n {
        None => Ok(MAX_RETRIES),
        Some(n) => u32::try_from(n).ok().filter(|n| *n <= 10).ok_or_else(|| {
            Error(format!(
                "{at}: [queue.held] max_retries = {n}: how many times an ended run may be held again, from 0 to 10"
            ))
        }),
    }
}

/// The most runs a window starts at once.
pub const MAX_AT_ONCE: u32 = 64;

/// `[queue.held] env`: variables' names, never PATH or lt's own. Checked in each level's file
/// as it is read (`check_level`), whether it is allowed or not: a name's shape is no matter of
/// trust.
pub(super) fn held_env(names: &[String], at: &str) -> Result<Vec<String>> {
    for n in names {
        let ok = n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !ok {
            bail!("{at}: [queue.held] env: {n:?} is no variable's name (letters, digits and _)");
        }
        if n == "PATH" {
            bail!(
                "{at}: [queue.held] env: PATH is kept by lt itself (as it was when held, the shims first): leave it out"
            );
        }
        if n.starts_with("LINEAR_TIME_") {
            bail!(
                "{at}: [queue.held] env: {n}: lt's own variables are not named here: a held run keeps LINEAR_TIME_CONFIG and LINEAR_TIME_GROUP as they were, and no other of them (it is timed on the machine and in the zone of whatever starts it)"
            );
        }
    }
    let mut v = names.to_vec();
    v.sort();
    v.dedup();
    Ok(v)
}

/// `[queue.windows.NAME]`, checked: its times, its days, how many at once.
fn window_of(name: &str, w: &super::WindowT, at: &str) -> Result<crate::queue::window::Window> {
    use crate::queue::window::{DAYS, Window, after, time_of_day};
    let t = format!("{at}: [queue.windows.{name}]");
    if let Err(e) = crate::name::Name::<crate::name::of::Window>::checked(name) {
        bail!("{t}: {e}");
    }
    let time = |v: &Option<String>, key: &str| -> Result<Option<u16>> {
        v.as_ref()
            .map(|s| {
                time_of_day(s).ok_or_else(|| {
                    Error(format!(
                        "{t} {key} = {s:?}: a time of day, two digits each (\"08:30\")"
                    ))
                })
            })
            .transpose()
    };
    let (Some(from), Some(until)) = (time(&w.from, "from")?, time(&w.until, "until")?) else {
        bail!("{t}: from and until are both needed (\"00:05\", \"08:30\")");
    };
    if from == until {
        bail!("{t}: from and until are the same time: a window must last");
    }
    let end_by = time(&w.end_by, "end_by")?;
    if let Some(e) = end_by
        && after(from, e) < after(from, until)
    {
        bail!("{t}: end_by comes before until (each is the first such time after from)");
    }
    let mut days = [w.days.is_none(); 7];
    for d in w.days.iter().flatten() {
        let Some(i) = DAYS.iter().position(|x| x == d) else {
            bail!("{t} days: {d:?} is none of {}", DAYS.join(", "));
        };
        days[i] = true;
    }
    if !days.contains(&true) {
        bail!("{t} days = []: a window of no day opens never");
    }
    let at_once = w.at_once.unwrap_or(1);
    if at_once == 0 {
        bail!("{t} at_once = 0: at least 1");
    }
    if at_once > MAX_AT_ONCE {
        bail!("{t} at_once = {at_once}: at most {MAX_AT_ONCE}");
    }
    Ok(Window {
        name: name.to_string(),
        from,
        until,
        end_by,
        days,
        at_once,
        keep_awake: w.keep_awake.unwrap_or(false),
    })
}

fn queue_of(q: &QueueT, at: &str, root: &Path) -> Result<crate::queue::QueueConf> {
    use crate::queue::{QueueConf, Say, seconds};
    let secs = |v: &Option<String>, key: &str, default: f64| -> Result<f64> {
        match v {
            None => Ok(default),
            Some(t) => seconds(t).ok_or_else(|| {
                Error(format!(
                    "{at}: [queue] {key} = {t:?}: a number and a unit (\"5 s\", \"3 min\", \"2 h\")"
                ))
            }),
        }
    };
    let d = QueueConf::default();
    let say = match q.say.as_deref() {
        None | Some("changes") => Say::Changes,
        Some("none") => Say::None,
        Some("start") => Say::Start,
        Some(t) => match t.strip_prefix("every ").and_then(seconds) {
            Some(s) => Say::Every(s),
            None => bail!("{at}: [queue] say = {t:?}: none, start, changes or \"every DURATION\""),
        },
    };
    let mut classes = std::collections::BTreeMap::new();
    for (name, c) in &q.classes {
        classes.insert(name.clone(), class_of(name, c, at, root, Some(&q.classes))?);
    }
    Ok(QueueConf {
        enabled: q.enabled,
        poll: secs(&q.poll, "poll", d.poll)?,
        max_wait: secs(&q.max_wait, "max_wait", d.max_wait)?,
        then: q.then.unwrap_or_default(),
        say,
        dir: q.dir.as_ref().map(|t| {
            let p = expand_home(t);
            if p.is_absolute() { p } else { root.join(p) }
        }),
        age_step: secs(&q.age_step, "age_step", d.age_step)?,
        group: q.group.clone(),
        classes,
        ..QueueConf::default()
    })
}

/// One class, checked: its name, its policy, its numbers and durations, its disk; with `all`,
/// that each class `beside` names is one of them. Without `all` (a level's file read alone, as
/// `check_level` reads it) only what the class says of itself: a key's shape is no matter of
/// trust, so a class held back until `lt allow` is checked as it is read.
pub(super) fn class_of(
    name: &str,
    c: &super::file::ClassT,
    at: &str,
    root: &Path,
    all: Option<&std::collections::BTreeMap<String, super::file::ClassT>>,
) -> Result<crate::queue::Class> {
    use crate::queue::{Class, seconds};
    let secs = |v: &Option<String>, key: &str, default: f64| -> Result<f64> {
        match v {
            None => Ok(default),
            Some(t) => seconds(t).ok_or_else(|| {
                Error(format!(
                    "{at}: [queue] {key} = {t:?}: a number and a unit (\"5 s\", \"3 min\", \"2 h\")"
                ))
            }),
        }
    };
    if !tracker_name_ok(name) {
        bail!("{at}: [queue.classes.{name}]: a class's name is letters, digits, - and _");
    }
    if name == "auto" {
        bail!(
            "{at}: [queue.classes.auto]: \"auto\" is no class's name: queue = \"auto\" asks for the automatic policy"
        );
    }
    let auto = match c.policy.as_deref() {
        None | Some("plain") => false,
        Some("auto") => true,
        Some(other) => {
            bail!("{at}: [queue.classes.{name}] policy is \"plain\" or \"auto\", not {other:?}")
        }
    };
    if let Some(m) = c.max_slowdown
        && !(m.is_finite() && m >= 0.0)
    {
        bail!(
            "{at}: [queue.classes.{name}] max_slowdown = {m}: a share of a run's estimate, 0 or more (0.25 is a quarter)"
        );
    }
    let minutes = |v: &Option<String>, key: &str| -> Result<Option<f64>> {
        v.as_ref()
            .map(|t| {
                seconds(t).map(|s| s / 60.0).ok_or_else(|| {
                    Error(format!("{at}: [queue.classes.{name}] when.{key} = {t:?}: a number and a unit (\"3 min\")"))
                })
            })
            .transpose()
    };
    let free_disk = match &c.free_disk {
        None => None,
        Some(dk) => {
            let p = expand_home(&dk.path);
            let p = if p.is_absolute() { p } else { root.join(p) };
            let Some(b) = parse_bytes(&dk.at_least) else {
                bail!(
                    "{at}: [queue.classes.{name}] free_disk.at_least = {:?}: a size (\"15 GB\")",
                    dk.at_least
                );
            };
            Some((p, b))
        }
    };
    if let (Some(b), Some(all)) = (&c.beside, all) {
        for other in b.keys() {
            if !all.contains_key(other) {
                bail!("{at}: [queue.classes.{name}] beside names {other:?}, which is no class");
            }
        }
    }
    Ok(Class {
        name: name.to_string(),
        expected_over: minutes(&c.when.expected_over, "expected_over")?,
        expected_under: minutes(&c.when.expected_under, "expected_under")?,
        kinds: c.kinds.clone(),
        calls: c.calls.clone(),
        at_once: c.at_once,
        load_under: c.load_under,
        free_disk,
        beside: c
            .beside
            .as_ref()
            .map(|b| b.iter().map(|(k, v)| (k.clone(), v.env.clone())).collect()),
        max_wait: c
            .max_wait
            .as_ref()
            .map(|_| secs(&c.max_wait, &format!("classes.{name}.max_wait"), 0.0))
            .transpose()?,
        then: c.then,
        auto,
        max_slowdown: c.max_slowdown,
        background: c.background.unwrap_or(false),
        defer: c.defer.clone(),
    })
}
