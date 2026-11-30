// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs started and gone: start lines with no end whose lt is no longer there. Doctor counts
//! them; `lt log close-gone` closes those it can be sure of, with an end line as a call under
//! `min_seconds` has, and says what it left and why. An lt killed outright, a machine stopped,
//! or an older lt (whose short calls were never closed) leaves them.

use std::collections::BTreeMap;

use super::{Run, Timer};
use crate::error::Result;
use crate::fsutil;

/// Why a start with no end is not closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Left {
    /// Begun on another machine: whether its lt lives cannot be asked from here.
    OtherHost,
    /// Its lt's process is there (or a process of its pid, where the start kept no start time).
    Going,
    /// Its lt is gone, and processes of its command are still running, in this group.
    GroupLives(i64),
    /// Newer than the age asked for.
    Young,
}

impl Left {
    fn why(self) -> &'static str {
        match self {
            Left::OtherHost => "begun on another machine",
            Left::Going => "its process is there",
            Left::GroupLives(_) => "processes of its command still run",
            Left::Young => "newer than asked",
        }
    }
}

/// The unended starts of this checkout, sorted: those that may be closed, and those left.
pub struct Sorted {
    pub close: Vec<Run>,
    pub left: Vec<(Run, Left)>,
}

impl Timer {
    /// The starts with no end, each closed or left: one older than `older` seconds whose lt is
    /// gone from this machine and whose command's group has nothing left may be closed.
    pub fn sort_gone(&mut self, older: f64) -> Sorted {
        let host = fsutil::hostname();
        let now = self.clock.epoch();
        let groups = self.groups();
        let mut out = Sorted {
            close: vec![],
            left: vec![],
        };
        for s in self.unended() {
            let left = if s.host.as_deref() != Some(host.as_str()) {
                Some(Left::OtherHost)
            } else if fsutil::process_is(s.pid.unwrap_or(0), s.pid_start) {
                Some(Left::Going)
            } else if let Some(&(g, g0)) = s.id.as_ref().and_then(|i| groups.get(i))
                && fsutil::group_lives(g, g0)
            {
                Some(Left::GroupLives(g))
            } else if now - s.t0.unwrap_or(f64::MAX) < older {
                Some(Left::Young)
            } else {
                None
            };
            match left {
                Some(l) => out.left.push((s, l)),
                None if s.id.is_some() => out.close.push(s),
                // A start with no id cannot be closed (an end names its id); none of lt's lacks one.
                None => out.left.push((s, Left::Going)),
            }
        }
        out
    }
}

/// A kind as one short line: whitespace (a newline in a query) made one space, at most
/// `width` characters.
pub fn short_kind(kind: &str, width: usize) -> String {
    let one: String = kind.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= width {
        one
    } else {
        format!(
            "{}...",
            one.chars()
                .take(width.saturating_sub(3))
                .collect::<String>()
        )
    }
}

/// Runs counted by kind, the commonest first, at most `most` named and each kind short:
/// "cargo fmt (412), simtrace sql (380) and 61 more kinds".
pub fn by_kind<'a>(runs: impl IntoIterator<Item = &'a Run>, most: usize) -> String {
    let mut n: BTreeMap<String, usize> = BTreeMap::new();
    for r in runs {
        *n.entry(short_kind(r.kind.as_deref().unwrap_or("(no kind)"), 40))
            .or_default() += 1;
    }
    let mut v: Vec<(String, usize)> = n.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let named: Vec<String> = v
        .iter()
        .take(most)
        .map(|(k, c)| format!("{k} ({c})"))
        .collect();
    let more = v.len().saturating_sub(most);
    let mut s = named.join(", ");
    if more > 0 {
        s.push_str(&format!(
            " and {more} more kind{}",
            if more == 1 { "" } else { "s" }
        ));
    }
    s
}

/// `lt log close-gone`: close each start older than `older_days` whose lt is gone from this
/// machine and whose command left nothing running, by an end line; say how many, and what was
/// left and why.
pub fn cmd_close_gone(older_days: f64, dry_run: bool) -> Result<()> {
    if !(older_days.is_finite() && older_days >= 0.0) {
        crate::bail!("--older: a number of days, 0 or more (not {older_days})");
    }
    let mut t = Timer::new(crate::config::load(true)?)?;
    let sorted = t.sort_gone(older_days * 86400.0);
    let mut closed = 0usize;
    if !dry_run {
        for s in &sorted.close {
            let id = s.id.as_deref().unwrap_or_default();
            t.append(
                &serde_json::json!({"event": "end", "id": id, "closed": "gone"}),
                "starts",
            )?;
            closed += 1;
        }
    }
    let total = sorted.close.len() + sorted.left.len();
    let verb = if dry_run { "would close" } else { "closed" };
    let n = if dry_run { sorted.close.len() } else { closed };
    if total == 0 {
        println!("no run started and not ended here: nothing to close");
        return Ok(());
    }
    println!(
        "{verb} {n} of {total} run(s) started and not ended (begun here more than {older_days} day(s) ago, their lt gone, nothing of their command left){}",
        if n > 0 {
            format!(": {}", by_kind(&sorted.close, 8))
        } else {
            String::new()
        }
    );
    let mut why: BTreeMap<Left, Vec<&Run>> = BTreeMap::new();
    for (r, l) in &sorted.left {
        let key = match l {
            Left::GroupLives(_) => Left::GroupLives(0),
            l => *l,
        };
        why.entry(key).or_default().push(r);
    }
    for (l, runs) in &why {
        println!(
            "  left {} ({}): {}",
            runs.len(),
            l.why(),
            by_kind(runs.iter().copied(), 8)
        );
        if let Left::GroupLives(_) = l {
            for (r, l) in &sorted.left {
                if let Left::GroupLives(g) = l {
                    println!(
                        "    {}: process group {g}: kill -TERM -{g} to end it",
                        short_kind(r.kind.as_deref().unwrap_or("(no kind)"), 40)
                    );
                }
            }
        }
    }
    Ok(())
}
