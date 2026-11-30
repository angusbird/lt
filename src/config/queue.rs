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
    Ok(crate::queue::Queues {
        default,
        named: out,
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "one stanza a key of a queue's table, each checked and laid the same way"
)]
fn queue_of(q: &QueueT, at: &str, root: &Path) -> Result<crate::queue::QueueConf> {
    use crate::queue::{Class, QueueConf, Say, seconds};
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
        if let Some(b) = &c.beside {
            for other in b.keys() {
                if !q.classes.contains_key(other) {
                    bail!("{at}: [queue.classes.{name}] beside names {other:?}, which is no class");
                }
            }
        }
        classes.insert(
            name.clone(),
            Class {
                name: name.clone(),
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
            },
        );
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
