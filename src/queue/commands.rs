// SPDX-License-Identifier: MIT OR Apache-2.0
//! The queue's commands: `lt queue` (its status) and `lt queue leave`.

use std::collections::BTreeMap;

use super::{QueueConf, Queues, dir_of, machine, ticket_path, tickets};
use crate::bail;
use crate::clock::{Clock, duration};
use crate::error::{Error, Result};
use crate::fsutil;
use crate::name::Name;

// ---------------------------------------------------------------------- lt queue

/// `lt queue status`: every queue (or the one named), what is running and waiting in it, and
/// what of the machine its classes wait on.
pub fn cmd_status(qs: &Queues, clock: &Clock, json: bool, only: Option<&str>) -> Result<()> {
    let mut all: Vec<&QueueConf> = vec![&qs.default];
    all.extend(qs.named.values());
    if let Some(n) = only {
        all.retain(|q| match &q.name {
            Some(name) => name == n,
            None => n == "default",
        });
        if all.is_empty() {
            return Err(Error(format!(
                "no queue {n:?}: [queue] is \"default\"; others are [queues.NAME]"
            )));
        }
    }
    for q in all {
        status_one(q, clock, json, qs.classes_held.as_deref())?;
    }
    if !json && let Some(words) = &qs.classes_held {
        println!("{words}");
    }
    Ok(())
}

fn status_one(conf: &QueueConf, clock: &Clock, json: bool, held: Option<&str>) -> Result<()> {
    let dir = dir_of(conf).ok_or_else(|| Error("no directory for the queue".into()))?;
    let all = tickets(&dir, conf.age_step)?;
    let m = machine(conf);
    let name = conf.name.as_ref().map_or("default", Name::as_str);
    if json {
        let v = serde_json::json!({
            "queue": name,
            "dir": dir.display().to_string(),
            "now": clock.show(clock.epoch(), Some(crate::clock::Form::Iso)),
            "load_a_core": m.load,
            "free": m.free.iter().map(|(p, f)| (p.display().to_string(), *f)).collect::<BTreeMap<_, _>>(),
            "tickets": all,
            "classes_held": held,
        });
        println!("{v}");
        return Ok(());
    }
    println!("the queue {name}: {}", dir.display());
    if let Some(l) = m.load {
        let theirs: f64 = all
            .iter()
            .filter(|t| t.running() && t.background && t.host == fsutil::hostname())
            .filter_map(|t| t.load_share)
            .sum();
        if theirs > 0.0 {
            println!(
                "the machine's load: {l:.2} per core, of it about {theirs:.2} lt's own background runs' (from their records' processor time), which a usual run does not wait on"
            );
        } else {
            println!("the machine's load: {l:.2} per core");
        }
    }
    for (p, f) in &m.free {
        println!("free at {}: {}", p.display(), crate::timer::log::size(*f));
    }
    if all.is_empty() {
        println!("nothing running or waiting through the queue");
    }
    let now = clock.epoch();
    for t in &all {
        let (state, since) = match t.started {
            Some(s) => ("running", s),
            None => ("waiting", t.came),
        };
        let end = match (t.started, t.expected) {
            (Some(s), Some(m)) => {
                let due = s + m * 60.0;
                // Past its end by more than a minute: said by how much, so a stuck run is seen.
                let past = if now - due >= 60.0 {
                    format!(", {} past", duration((now - due) / 60.0, false))
                } else {
                    String::new()
                };
                format!(", expected to end about {}{past}", clock.show(due, None))
            }
            (None, Some(m)) => format!(", about {} once started", duration(m, false)),
            _ => String::new(),
        };
        let end = match (&t.borrowed, end.is_empty()) {
            (Some(b), false) => format!("{end} (borrowed from {})", b.from_words()),
            _ => end,
        };
        let group = t
            .group
            .as_ref()
            .map(|g| {
                format!(
                    ", group {g}, priority {} ({})",
                    t.priority,
                    if t.tier.is_empty() {
                        "by default"
                    } else {
                        t.tier.as_str()
                    }
                )
            })
            .unwrap_or_default();
        println!(
            "  {state} {} `{}` (pid {}{}{}{group}) since {}{end}",
            t.class,
            t.label,
            t.pid,
            t.run
                .as_ref()
                .map(|r| format!(", run {r}"))
                .unwrap_or_default(),
            if t.exclusive { ", exclusive" } else { "" }.to_string()
                + if t.background { ", background" } else { "" },
            clock.show(since.min(now), None),
        );
        if let Some(g) = t.left() {
            println!("    left behind: {}", t.left_line(g));
        }
    }
    Ok(())
}

/// Which waiters `lt queue leave` takes out.
#[derive(Clone, Debug)]
pub enum Leaving {
    /// Those the caller's parent (the shell or agent that runs `lt queue leave`) started.
    Mine,
    /// The waiter that is this process.
    Pid(u32),
    /// Every waiter of the caller's session (its terminal, as a rule).
    Session,
    /// Every waiter of this group that runs as this user, only when named (`--group`): an
    /// agent whose commands each run in a shell of their own leaves its own waiters by its
    /// group, and never takes out by default a group others may share.
    Group(String),
}

/// `lt queue leave`: remove waiting tickets, under each queue's lock, so a waiter either sees
/// its ticket gone and runs nothing, or has started already and is left alone.
pub fn cmd_leave(qs: &Queues, who: &Leaving) -> Result<usize> {
    // SAFETY: getppid and getsid only read this process's own numbers.
    let parent = unsafe { libc::getppid() } as u32;
    // SAFETY: as above.
    let session = i64::from(unsafe { libc::getsid(0) });
    // SAFETY: getuid only reads this process's user's number.
    let uid = unsafe { libc::getuid() };
    let host = fsutil::hostname();
    let mut n = 0;
    for q in std::iter::once(&qs.default).chain(qs.named.values()) {
        let Some(dir) = dir_of(q) else { continue };
        // Under the queue's lock or not at all: a waiter deciding meanwhile would race
        // its ticket's removal.
        let Some(lock) =
            fsutil::Lock::take(&dir.join(".lock"), std::time::Duration::from_secs(10))?
        else {
            bail!(
                "the queue in {} is busy (its lock was not had in 10 s): nothing taken out there; run it again",
                dir.display()
            );
        };
        for t in tickets(&dir, q.age_step)? {
            // This user's tickets on this host alone, however they are named.
            let mine = t.host == host
                && t.uid == uid
                && match who {
                    Leaving::Pid(p) => t.pid == *p,
                    Leaving::Mine => t.parent == parent && t.parent != 0,
                    Leaving::Session => t.session == session && t.session > 0,
                    Leaving::Group(g) => t.group.as_deref() == Some(g.as_str()),
                };
            // Its id is its file's name (`tickets`) and a ticket's (`NameRule::Ticket`).
            // A waiter, or a run left behind (its lt gone, its command's processes running
            // on): taken out, they run on without holding their class.
            if mine
                && (!t.running() || t.left().is_some())
                && let Ok(p) = ticket_path(&dir, &t.id)
            {
                let _ = fsutil::remove(&p);
                n += 1;
            }
        }
        drop(lock);
    }
    Ok(n)
}

/// Parse a duration (`5 s`, `3 min`, `2 h`) to seconds.
pub fn seconds(text: &str) -> Option<f64> {
    crate::config::parse_days(text).map(|d| d * 86_400.0)
}
