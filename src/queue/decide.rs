// SPDX-License-Identifier: MIT OR Apache-2.0
//! The decision: whether a ticket runs now, a function of the tickets and the machine alone; a run's class and its rule.

use std::collections::BTreeMap;

use serde::Serialize;

use super::{Class, Decision, Machine, QueueConf, Sel, Ticket, Why};
use crate::clock::duration;

/// Whether a run of class `a` may run beside one of class `b`: each class with `beside` runs
/// beside the classes it names alone; one without runs beside any.
pub fn may_run_beside(classes: &BTreeMap<String, Class>, a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let names = |x: &str, y: &str| {
        classes
            .get(x)
            .and_then(|c| c.beside.as_ref())
            .is_none_or(|m| m.contains_key(y))
    };
    names(a, b) && names(b, a)
}

/// How many of `me`'s class may run at once, as `decide` counts them: one where it is
/// exclusive or its class is not configured, None where the class sets no bound.
pub fn slots_of(me: &Ticket, classes: &BTreeMap<String, Class>) -> Option<usize> {
    if me.exclusive {
        return Some(1);
    }
    classes
        .get(&me.class)
        .map_or(Some(1), |c| c.at_once.map(|n| n as usize))
}

/// The load per core that lt's own background runs on `me`'s machine make, as their records give
/// it (`Ticket::load_share`): not held against a usual run, which they yield to. Nothing for a
/// background run, which yields to them as to the rest.
pub fn background_load(me: &Ticket, all: &[Ticket]) -> f64 {
    if me.background {
        return 0.0;
    }
    all.iter()
        .filter(|t| t.id != me.id && t.running() && t.background && t.host == me.host)
        .filter_map(|t| t.load_share)
        .sum()
}

/// Whether `me` may start now, among `all` (every live ticket, `me` among them). A function of
/// what it is given alone.
pub fn decide(
    me: &Ticket,
    all: &[Ticket],
    classes: &BTreeMap<String, Class>,
    machine: &Machine,
) -> Decision {
    let class = classes.get(&me.class).cloned().unwrap_or_else(|| Class {
        name: me.class.clone(),
        at_once: Some(1),
        ..Class::default()
    });
    let others: Vec<&Ticket> = all.iter().filter(|t| t.id != me.id).collect();
    let mut why = vec![];
    // Its class: how many at once, and an exclusive run of it alone.
    let mine: Vec<&Ticket> = others
        .iter()
        .copied()
        .filter(|t| t.running() && t.class == me.class)
        .collect();
    let at_once = if me.exclusive { Some(1) } else { class.at_once };
    if !mine.is_empty()
        && (mine.iter().any(|t| t.exclusive) || at_once.is_some_and(|n| mine.len() >= n as usize))
    {
        why.push(Why::Full(mine.iter().map(|t| t.label.clone()).collect()));
    }
    // Ahead of it: one of its class, or of a class it may not run beside.
    let mine_place = me.place(machine.now, machine.age_step);
    let ahead: Vec<String> = others
        .iter()
        .filter(|t| !t.running() && t.place(machine.now, machine.age_step) < mine_place)
        .filter(|t| t.class == me.class || !may_run_beside(classes, &me.class, &t.class))
        .map(|t| t.label.clone())
        .collect();
    if !ahead.is_empty() {
        why.push(Why::Behind(ahead));
    }
    // Running: what it may not run beside.
    let blocking: Vec<String> = others
        .iter()
        .filter(|t| {
            t.running() && t.class != me.class && !may_run_beside(classes, &me.class, &t.class)
        })
        .map(|t| t.label.clone())
        .collect();
    if !blocking.is_empty() {
        why.push(Why::NotBeside(blocking));
    }
    if let (Some(limit), Some(load)) = (
        class.load_under,
        machine.load.map(|l| l - background_load(me, all)),
    ) && load >= limit
    {
        why.push(Why::Load(load, limit));
    }
    if let Some((path, need)) = &class.free_disk
        && let Some(free) = machine.free.get(path)
        && free < need
    {
        why.push(Why::Disk(*free, *need, path.clone()));
    }
    if !why.is_empty() {
        return Decision::Wait(why);
    }
    Decision::Go(beside_env(me, all, &class))
}

/// The variables of each class running beside `me`, as its class's `beside` names them: what a
/// run is started with, whoever let it go (the plain rule or `auto`).
pub(super) fn beside_env(me: &Ticket, all: &[Ticket], class: &Class) -> Vec<(String, String)> {
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    if let Some(beside) = &class.beside {
        for t in all
            .iter()
            .filter(|t| t.id != me.id && t.running() && t.class != me.class)
        {
            if let Some(vars) = beside.get(&t.class) {
                env.extend(vars.clone());
            }
        }
    }
    env.into_iter().collect()
}

/// The class a run is of, where it asks to be queued (or the configuration queues it): a match
/// by kind or call beats one by expected time, a tie going to the class's name; with no
/// estimate, by name alone, else `unknown` where defined.
pub fn class_of(
    conf: &QueueConf,
    sel: &Sel,
    kind: Option<&str>,
    call: &str,
    expected: Option<f64>,
) -> Option<String> {
    class_and_rule(conf, sel, kind, call, expected).map(|(c, _)| c)
}

/// The rule that put a run in its class: the class's key that matched (`kinds`, `calls`,
/// `when.expected_over`, ...) and in words, or `asked` where the run named its class.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Rule {
    pub key: String,
    pub words: String,
}

/// As `class_of`, with the rule that matched.
pub fn class_and_rule(
    conf: &QueueConf,
    sel: &Sel,
    kind: Option<&str>,
    call: &str,
    expected: Option<f64>,
) -> Option<(String, Rule)> {
    let rule = |key: &str, words: String| Rule {
        key: key.to_string(),
        words,
    };
    match sel {
        Sel::Off => return None,
        Sel::Class(c) => {
            return Some((c.clone(), rule("asked", format!("asked for by name: {c}"))));
        }
        Sel::Match | Sel::Auto => {}
    }
    for c in conf.classes.values() {
        if let Some(k) = kind.filter(|k| c.kinds.iter().any(|x| x == k)) {
            return Some((
                c.name.clone(),
                rule("kinds", format!("its kinds hold {k:?}")),
            ));
        }
        if let Some(p) = c.calls.iter().find(|p| {
            call == p.as_str()
                || call
                    .strip_prefix(p.as_str())
                    .is_some_and(|r| r.starts_with(' '))
        }) {
            return Some((
                c.name.clone(),
                rule(
                    "calls",
                    format!("its calls hold {p:?}, which the call begins with"),
                ),
            ));
        }
    }
    if let Some(m) = expected {
        let by_time = conf.classes.values().find(|c| {
            (c.expected_over.is_some() || c.expected_under.is_some())
                && c.expected_over.is_none_or(|o| m > o)
                && c.expected_under.is_none_or(|u| m < u)
        });
        if let Some(c) = by_time {
            let mut words = vec![];
            let mut key = "when.expected_over";
            if let Some(o) = c.expected_over {
                words.push(format!("over {}", duration(o, false)));
            }
            if let Some(u) = c.expected_under {
                if c.expected_over.is_none() {
                    key = "when.expected_under";
                }
                words.push(format!("under {}", duration(u, false)));
            }
            return Some((
                c.name.clone(),
                rule(
                    key,
                    format!(
                        "expected {}, which is {}",
                        duration(m, false),
                        words.join(" and ")
                    ),
                ),
            ));
        }
    } else if conf.classes.contains_key("unknown") {
        return Some((
            "unknown".into(),
            rule(
                "unknown",
                "no estimate yet, and a class unknown is defined".into(),
            ),
        ));
    }
    None
}
