// SPDX-License-Identifier: MIT OR Apache-2.0
//! `[queue]` and `[queues.NAME]` read into the queue's own types.

use std::path::Path;

use super::{QueueT, expand_home, parse_bytes, tracker_name_ok};
use crate::bail;
use crate::error::{Error, Result};
use crate::name::{Name, of};

/// `[queue]` and every `[queues.NAME]`, checked and read. With `combined`, the levels combined
/// (every command's configuration); without, one level's file as it says itself
/// (`shape::check`): a name another key must match (`uses_queue`, a class's `defer` and
/// `beside`) and a window's keys together are judged only once combined.
pub(super) fn queues_of(
    q: &QueueT,
    named: &std::collections::BTreeMap<String, QueueT>,
    at: &str,
    root: &Path,
    combined: bool,
) -> Result<crate::queue::Queues> {
    use crate::queue::{Ask, Group, Sel, Tier, seconds};
    let mut default = queue_of(q, at, root, combined)?;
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
        let mut c = queue_of(n, &format!("{at}: [queues.{name}]"), root, combined)?;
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
            && combined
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
    let windows = windows_of(q, &default.classes, at, combined)?;
    template_form(q.held.notes_template.as_deref(), at)?;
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

/// `[queue.windows.NAME]`: each window's keys checked; `combined`, each window whole, and each
/// class's `defer` naming one of them.
fn windows_of(
    q: &QueueT,
    classes: &std::collections::BTreeMap<String, crate::queue::Class>,
    at: &str,
    combined: bool,
) -> Result<std::collections::BTreeMap<String, crate::queue::window::Window>> {
    let mut windows = std::collections::BTreeMap::new();
    for (name, w) in &q.windows {
        let keys = window_keys(name, w, at)?;
        if combined {
            windows.insert(name.clone(), window_of(name, keys, at)?);
        }
    }
    if combined {
        defer_names_a_window(classes, &windows, at)?;
    }
    Ok(windows)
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

/// `[queue.held] notes_template`'s form: a file inside the project, relative to its root, by
/// plain parts. Where it leads, links followed, is judged where it is read.
fn template_form(t: Option<&str>, at: &str) -> Result<()> {
    if let Some(t) = t
        && crate::name::InsideDir::checked(t).is_err()
    {
        bail!(
            "{at}: [queue.held] notes_template = {t:?}: a template is a file inside the project, relative to its root (no `..`, not absolute)"
        );
    }
    Ok(())
}

/// A window's keys, each as it says itself: its name, its times, its days, how many at once.
/// A nearer level may set some of a farther level's window, so they are judged together only
/// once combined (`window_of`).
#[derive(Clone, Copy)]
struct WindowKeys {
    from: Option<u16>,
    until: Option<u16>,
    end_by: Option<u16>,
    days: [bool; 7],
    at_once: u32,
    keep_awake: bool,
}

fn window_keys(name: &str, w: &super::WindowT, at: &str) -> Result<WindowKeys> {
    use crate::queue::window::{DAYS, time_of_day};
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
    let from = time(&w.from, "from")?;
    let until = time(&w.until, "until")?;
    let end_by = time(&w.end_by, "end_by")?;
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
    Ok(WindowKeys {
        from,
        until,
        end_by,
        days,
        at_once,
        keep_awake: w.keep_awake.unwrap_or(false),
    })
}

/// `[queue.windows.NAME]` as the levels combined set it, its keys checked (`window_keys`):
/// both times, a window that lasts, an end after `until`.
fn window_of(name: &str, k: WindowKeys, at: &str) -> Result<crate::queue::window::Window> {
    use crate::queue::window::{Window, after};
    let t = format!("{at}: [queue.windows.{name}]");
    let (Some(from), Some(until)) = (k.from, k.until) else {
        bail!("{t}: from and until are both needed (\"00:05\", \"08:30\")");
    };
    if from == until {
        bail!("{t}: from and until are the same time: a window must last");
    }
    if let Some(e) = k.end_by
        && after(from, e) < after(from, until)
    {
        bail!("{t}: end_by comes before until (each is the first such time after from)");
    }
    Ok(Window {
        name: name.to_string(),
        from,
        until,
        end_by: k.end_by,
        days: k.days,
        at_once: k.at_once,
        keep_awake: k.keep_awake,
    })
}

fn queue_of(q: &QueueT, at: &str, root: &Path, combined: bool) -> Result<crate::queue::QueueConf> {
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
        let all = combined.then_some(&q.classes);
        classes.insert(name.clone(), class_of(name, c, at, root, all)?);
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
