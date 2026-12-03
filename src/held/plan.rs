// SPDX-License-Identifier: MIT OR Apache-2.0
//! A window's plan: each run held for it, with its estimate, when it would start and end if the
//! window opens on time (from now, where it is open already), the whole, and what will not
//! fit. Its runs go in their order (by number), `at_once` at a time, each as soon as one before
//! it ends. It is made from the estimates alone: a held run is started through the queue when
//! its turn comes, and may wait there on what else runs then, which no plan made now can see.

use serde::Serialize;

use super::Entry;
use crate::clock::{Clock, duration};
use crate::queue::window::{Opening, Window};
use crate::timer::{Borrowed, Estimate};

/// One run's line of the plan.
#[derive(Clone, Debug, Serialize)]
pub struct Row {
    pub id: u64,
    /// None for a run with no kind.
    pub kind: Option<String>,
    #[serde(rename = "for")]
    pub for_: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asker: Option<String>,
    /// The estimate in minutes, its range, the runs it rests on and what they are; None where
    /// there is none.
    pub minutes: Option<f64>,
    pub low: Option<f64>,
    pub high: Option<f64>,
    pub runs: Option<u32>,
    pub basis: Option<String>,
    /// The words its estimate is borrowed from (a call's, or a family's), where it is: the key
    /// and the form lt 1.1.0 gave, kept so.
    #[serde(rename = "borrowed", skip_serializing_if = "Option::is_none")]
    pub borrowed_words: Option<String>,
    /// What its estimate is borrowed from, where it is not from runs of its own kind (or call):
    /// `borrowing`, as `lt estimate --json` and a ticket give it.
    #[serde(rename = "borrowing", skip_serializing_if = "Option::is_none")]
    pub borrowed: Option<Borrowed>,
    /// An estimate not taken, and why: it would rest on one other call alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<Borrowed>,
    /// The class its start would wait in, where the queue has classes (`default` where none
    /// matches), and the rule that gives it, or why it would not wait at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class_why: Option<String>,
    /// When it would start and end (seconds since the epoch), and end at the slow end.
    pub start: f64,
    pub end: f64,
    pub end_slow: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Plan {
    pub window: String,
    pub open: f64,
    pub until: f64,
    pub end_by: f64,
    /// When its first run would start: the opening, or now where it is open.
    pub from: f64,
    pub rows: Vec<Row>,
    /// When the last would end, and at the slow end.
    pub end: f64,
    pub end_slow: f64,
    pub warnings: Vec<String>,
}

/// The plan for a window's held runs (those of `held` still held for it), `estimate` answering
/// for a kind.
pub fn plan(
    window: &Window,
    opening: Opening,
    now: f64,
    held: &[Entry],
    clock: &Clock,
    mut estimate: impl FnMut(&super::Held) -> Option<Estimate>,
) -> Plan {
    let from = opening.open.max(now);
    let mine: Vec<&Entry> = held
        .iter()
        .filter(|e| e.state == super::State::Held && e.run.window == window.name)
        .collect();
    // No more lanes than runs: `at_once` is the configuration's, the runs are what there is.
    let lanes = usize::try_from(window.at_once.max(1))
        .unwrap_or(1)
        .min(mine.len().max(1));
    let (mut free, mut free_slow) = (vec![from; lanes], vec![from; lanes]);
    let mut rows = vec![];
    let mut warnings = vec![];
    let (mut none, mut borrowed, mut thin) = (vec![], vec![], vec![]);
    for e in mine {
        // An estimate resting on one other call alone is not planned by: a run of hours may
        // share its first word with a call of seconds.
        let (est, refused) = match estimate(&e.run) {
            Some(x)
                if x.borrowed
                    .as_ref()
                    .is_some_and(Borrowed::too_thin_to_plan_by) =>
            {
                (None, x.borrowed)
            }
            other => (other, None),
        };
        let (m, hi) = est.as_ref().map_or((0.0, 0.0), |e| (e.minutes, e.high));
        // The lane free first takes the next run, at the usual estimate and at the slow end.
        let lane = |f: &[f64]| {
            (0..f.len())
                .min_by(|a, b| f[*a].total_cmp(&f[*b]))
                .unwrap_or(0)
        };
        let (i, j) = (lane(&free), lane(&free_slow));
        let start = free[i];
        free[i] = start + m * 60.0;
        free_slow[j] += hi * 60.0;
        match &est {
            None if refused.is_some() => thin.push(e.tag()),
            None => none.push(e.tag()),
            Some(x) if x.borrowed.is_some() => borrowed.push(e.tag()),
            Some(_) => {}
        }
        if start > opening.until {
            warnings.push(format!(
                "{} would start about {}, after until ({}): it would be left for the next opening",
                e.tag(),
                clock.show(start, None),
                clock.show(opening.until, None)
            ));
        }
        rows.push(Row {
            id: e.run.id,
            kind: e.run.kind.clone(),
            for_: e.run.for_.clone(),
            asker: e.run.asker.clone(),
            minutes: est.as_ref().map(|e| e.minutes),
            low: est.as_ref().map(|e| e.low),
            high: est.as_ref().map(|e| e.high),
            runs: est.as_ref().map(|e| e.runs),
            basis: est.as_ref().map(crate::timer::basis_words),
            borrowed_words: est
                .as_ref()
                .and_then(|e| e.borrowed.as_ref())
                .map(|b| b.words.clone()),
            borrowed: est.and_then(|e| e.borrowed),
            refused,
            class: None,
            class_why: None,
            start,
            end: free[i],
            end_slow: free_slow[j],
        });
    }
    let end = free.iter().copied().fold(from, f64::max);
    let end_slow = free_slow.iter().copied().fold(from, f64::max);
    if !rows.is_empty() {
        if end > opening.end_by {
            warnings.push(format!(
                "its runs would end about {}, after end_by ({})",
                clock.show(end, None),
                clock.show(opening.end_by, None)
            ));
        } else if end_slow > opening.end_by {
            warnings.push(format!(
                "at the slow end its runs would end about {}, after end_by ({})",
                clock.show(end_slow, None),
                clock.show(opening.end_by, None)
            ));
        }
    }
    warnings.extend(estimate_warnings(&none, &thin, &borrowed));
    Plan {
        window: window.name.clone(),
        open: opening.open,
        until: opening.until,
        end_by: opening.end_by,
        from,
        rows,
        end,
        end_slow,
        warnings,
    }
}

/// The plan's warnings on its runs' estimates: those with none, those whose only like runs are
/// one other call, and those borrowed.
fn estimate_warnings(none: &[String], thin: &[String], borrowed: &[String]) -> Vec<String> {
    let mut warnings = vec![];
    if !none.is_empty() {
        warnings.push(format!(
            "{} {} no estimate (no run of its kind or of a call like it): the times are a floor",
            none.join(", "),
            if none.len() == 1 { "has" } else { "have" }
        ));
    }
    if !thin.is_empty() {
        warnings.push(format!(
            "{} {} no estimate: the only runs like {} are of one other call, too little to plan by; the times are a floor",
            thin.join(", "),
            if thin.len() == 1 { "has" } else { "have" },
            if thin.len() == 1 { "it" } else { "each" }
        ));
    }
    if !borrowed.is_empty() {
        warnings.push(format!(
            "{} {} a borrowed estimate (not from runs of {} own kind): the times rest on it, and a new kind of run can take far longer than those it borrows from",
            borrowed.join(", "),
            if borrowed.len() == 1 { "has" } else { "have" },
            if borrowed.len() == 1 { "its" } else { "their" }
        ));
    }
    warnings
}

/// A row's estimate as a person reads it: `about 42 min (35 to 49 min, from 12 runs of `ci`)`,
/// a borrowed one said to be so, or that there is none.
pub fn estimate_words(r: &Row) -> String {
    let (Some(m), Some(lo), Some(hi), Some(n)) = (r.minutes, r.low, r.high, r.runs) else {
        return match &r.refused {
            Some(b) => format!(
                "no estimate: the only runs like it are of one other call, `{}` ({} run{})",
                b.call.as_deref().unwrap_or(&b.words),
                b.runs,
                if b.runs == 1 { "" } else { "s" }
            ),
            None => "no estimate".into(),
        };
    };
    let basis = r.basis.as_deref().unwrap_or("");
    let (borrowed, whose) = r
        .borrowed
        .as_ref()
        .map_or((String::new(), String::new()), |b| {
            ("borrowed: ".to_string(), format!(", {}", b.not_whose()))
        });
    format!(
        "about {} ({}, {borrowed}from {n} {basis}{whose})",
        duration(m, false),
        crate::clock::span(lo, hi)
    )
}

/// The plan as lines for a person.
pub fn lines(p: &Plan, clock: &Clock) -> Vec<String> {
    let mut out = vec![format!(
        "the window {}: opens {}, starts nothing after {}, should be done by {}",
        p.window,
        clock.show(p.open, None),
        clock.show(p.until, None),
        clock.show(p.end_by, None)
    )];
    if p.rows.is_empty() {
        out.push("  nothing held for it".into());
        return out;
    }
    for r in &p.rows {
        let asker = r
            .asker
            .as_ref()
            .map(|a| format!(", asked by {a}"))
            .unwrap_or_default();
        let class = match (&r.class, &r.class_why) {
            (Some(k), _) => format!("; in the class {k}"),
            (None, Some(why)) => format!("; not queued: {why}"),
            (None, None) => String::new(),
        };
        out.push(format!(
            "  #{} {} for {:?}{asker}: {}; {} to {}{class}",
            r.id,
            r.kind.as_deref().unwrap_or("no kind"),
            r.for_,
            estimate_words(r),
            clock.show(r.start, None),
            clock.show(r.end, None)
        ));
    }
    out.push(format!(
        "  all of it: {} to about {} ({} at the slow end)",
        clock.show(p.from, None),
        clock.show(p.end, None),
        clock.show(p.end_slow, None)
    ));
    for w in &p.warnings {
        out.push(format!("  warning: {w}"));
    }
    out
}
