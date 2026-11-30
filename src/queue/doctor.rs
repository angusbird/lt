// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt doctor`'s checks of the queue: its directory, the tickets in it, rules that cannot be
//! met, waiters past their wait, free disk a class needs, and the group the environment names.

use super::{QueueConf, Queues, dir_of, free_bytes, real_now, tickets};
use crate::doctor::{Check, Ctx, Finding};
use crate::shims::QueueKey;

pub const CHECKS: &[Check] = &[
    Check {
        id: "queue.dir",
        looks_at: "each queue's directory (in the user's state, or [queue] dir): there or can be made, and can be written",
        faults: &[(
            "it cannot be written: runs that would queue start at once, each saying it was not queued",
            "give it to this user, or set [queue] dir in your own level to one that can be written",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: dir,
    },
    Check {
        id: "queue.tickets",
        looks_at: "each queue's tickets: runs going and waiting now, and waiters past their max_wait",
        faults: &[
            (
                "a waiter has waited past its max_wait",
                "it starts (then = \"run\") or gives up (then = \"fail\") at its next look; a run that holds the class too long is the one to look at (lt queue)",
            ),
            (
                "a run whose lt is gone holds its class while processes of its command still run",
                "kill -TERM -GROUP to end them, or lt queue leave --pid PID to let them run without holding the class",
            ),
        ],
        slow: false,
        network: false,
        needs_config: true,
        run: waiting,
    },
    Check {
        id: "queue.rules",
        looks_at: "rules that can never be met: a group's tier after one with no conditions, a shim's queue naming no class, more at once than this machine has cores, a group the environment names that is defined nowhere",
        faults: &[
            (
                "a tier after one with no conditions: the first that holds gives the priority, so it is never reached",
                "put the tier with no conditions last",
            ),
            (
                "a shim's queue names a class no [queue.classes] defines: its runs queue alone in a class with no limits",
                "define the class, or name one that is",
            ),
            (
                "LINEAR_TIME_GROUP names a group defined nowhere: its runs take priority 0 and no group's keys",
                "define [queue.groups.NAME], or name one that is",
            ),
            (
                "a group's tiers or priorities are not seen at all: set in a project's or directory's file not yet allowed, they are held back (trust.held says which)",
                "read the file, then: lt allow DIR",
            ),
        ],
        slow: false,
        network: false,
        needs_config: true,
        run: rules,
    },
    Check {
        id: "queue.disk",
        looks_at: "each class's free_disk, against what is free now",
        faults: &[(
            "less is free than a class waits for: its runs wait until there is",
            "free space on that file system, or lower the class's at_least",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: disk,
    },
];

fn all(qs: &Queues) -> impl Iterator<Item = &QueueConf> {
    std::iter::once(&qs.default).chain(qs.named.values())
}

fn name(q: &QueueConf) -> String {
    match &q.name {
        None => "the default queue".into(),
        Some(n) => format!("the queue {n}"),
    }
}

fn dir(ctx: &Ctx) -> Vec<Finding> {
    let id = "queue.dir";
    let Ok(c) = &ctx.config else { return vec![] };
    let mut out = vec![];
    for q in all(&c.queue) {
        let Some(d) = dir_of(q) else {
            out.push(
                Finding::warn(
                    id,
                    format!(
                        "{}: no directory: neither XDG_STATE_HOME nor HOME is set",
                        name(q)
                    ),
                    "runs that would queue start at once",
                )
                .fix("set HOME, or [queue] dir in your own level"),
            );
            continue;
        };
        let there = d
            .ancestors()
            .find(|a| a.exists())
            .unwrap_or(std::path::Path::new("/"));
        if crate::fsutil::writable(there) {
            out.push(Finding::ok(id, format!("{}: {}", name(q), d.display())));
        } else {
            out.push(
                Finding::fail(
                    id,
                    format!("{}: {} cannot be written", name(q), there.display()),
                    "runs that would queue start at once, each saying it was not queued",
                )
                .fix(
                    "give it to this user, or set [queue] dir in your own level to one that can be",
                ),
            );
        }
    }
    out
}

fn waiting(ctx: &Ctx) -> Vec<Finding> {
    let id = "queue.tickets";
    let Ok(c) = &ctx.config else { return vec![] };
    let mut out = vec![];
    let now = real_now();
    for q in all(&c.queue) {
        let Some(d) = dir_of(q).filter(|d| d.is_dir()) else {
            continue;
        };
        let Ok(ts) = tickets(&d, q.age_step) else {
            continue;
        };
        let going = ts.iter().filter(|t| t.running()).count();
        let waiting: Vec<_> = ts.iter().filter(|t| !t.running()).collect();
        out.push(Finding::info(
            id,
            format!(
                "{}: {going} going, {} waiting (lt queue says each)",
                name(q),
                waiting.len()
            ),
        ));
        for t in ts.iter().filter(|t| t.running()) {
            if let Some(g) = t.left() {
                out.push(
                    Finding::warn(
                        id,
                        format!("{}: `{}` holds {}, left behind: {}", name(q), t.label, t.class, t.left_line(g)),
                        "what a stopped run left may hold a build's lock or the machine; its ticket holds the class until it ends",
                    )
                    .fix(format!("kill -TERM -{g}, or lt queue leave --pid {} to let it run without holding the class", t.pid)),
                );
            }
        }
        for t in waiting {
            let max = q
                .classes
                .get(&t.class)
                .and_then(|k| k.max_wait)
                .unwrap_or(q.max_wait);
            if now - t.arrived > max + 2.0 * q.poll {
                out.push(
                    Finding::warn(
                        id,
                        format!("{}: `{}` (process {}) has waited past its max_wait", name(q), t.label, t.pid),
                        "a waiter looks every poll; one past its wait and not gone is stopped or stuck",
                    )
                    .fix(format!("lt queue leave --pid {}, if the process is not to go on", t.pid)),
                );
            }
        }
    }
    if out.is_empty() {
        out.push(Finding::ok(id, "no run going or waiting"));
    }
    out
}

fn rules(ctx: &Ctx) -> Vec<Finding> {
    let id = "queue.rules";
    let Ok(c) = &ctx.config else { return vec![] };
    let mut out = vec![];
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    for (g, group) in &c.queue.default.groups {
        if let Some(i) = group.tiers.iter().position(|t| {
            t.expected_under.is_none()
                && t.expected_over.is_none()
                && t.load_under.is_none()
                && t.load_over.is_none()
        }) && i + 1 < group.tiers.len()
        {
            out.push(
                Finding::warn(
                    id,
                    format!("[queue.groups.{g}]: tier {} has no conditions, so tiers {} to {} are never reached", i + 1, i + 2, group.tiers.len()),
                    "the first tier that holds gives the priority",
                )
                .fix("put the tier with no conditions last"),
            );
        }
    }
    for q in all(&c.queue) {
        for (n, class) in &q.classes {
            if let Some(a) = class.at_once
                && a as usize > cores
                && class.load_under.is_none()
            {
                out.push(Finding::info(
                    id,
                    format!("{}: the class {n} lets {a} run at once, and this machine has {cores} cores", name(q)),
                ));
            }
        }
    }
    if let Ok(e) = crate::shims::Effective::load(c.clone()) {
        for (n, d) in &e.defs {
            if let Some(QueueKey::Class(k)) = &d.queue
                && k != "auto"
                && !all(&c.queue).any(|q| q.classes.contains_key(k))
            {
                out.push(
                    Finding::warn(
                        id,
                        format!("the shim {n}: queue = {k:?}, which no [queue.classes] defines"),
                        "its runs queue alone in a class with no limits",
                    )
                    .fix("define the class, or name one that is"),
                );
            }
        }
    }
    if let Ok(g) = std::env::var("LINEAR_TIME_GROUP")
        && !g.is_empty()
    {
        if c.queue.default.groups.contains_key(&g) {
            out.push(Finding::info(
                id,
                format!("LINEAR_TIME_GROUP={g}: this shell's runs are of that group"),
            ));
        } else {
            out.push(
                Finding::warn(
                    id,
                    format!("LINEAR_TIME_GROUP={g}, which no [queue.groups] defines"),
                    "its runs take priority 0 and no group's keys",
                )
                .fix("define [queue.groups.NAME], or name one that is"),
            );
        }
    }
    if out.is_empty() {
        out.push(Finding::ok(id, "every rule can be met"));
    }
    out
}

fn disk(ctx: &Ctx) -> Vec<Finding> {
    let id = "queue.disk";
    let Ok(c) = &ctx.config else { return vec![] };
    let mut out = vec![];
    for q in all(&c.queue) {
        for (n, class) in &q.classes {
            let Some((path, need)) = &class.free_disk else {
                continue;
            };
            match free_bytes(path) {
                Some(free) if free < *need => out.push(
                    Finding::warn(
                        id,
                        format!(
                            "{}: the class {n} waits for {} free at {}, and {} is",
                            name(q),
                            crate::timer::log::size(*need),
                            path.display(),
                            crate::timer::log::size(free)
                        ),
                        "its runs wait until there is",
                    )
                    .fix("free space there, or lower the class's at_least"),
                ),
                Some(free) => out.push(Finding::ok(
                    id,
                    format!(
                        "{}: the class {n}: {} free at {}",
                        name(q),
                        crate::timer::log::size(free),
                        path.display()
                    ),
                )),
                None => out.push(Finding::info(
                    id,
                    format!(
                        "{}: the class {n}: what is free at {} cannot be read",
                        name(q),
                        path.display()
                    ),
                )),
            }
        }
    }
    if out.is_empty() {
        out.push(Finding::ok(id, "no class waits for free disk"));
    }
    out
}
