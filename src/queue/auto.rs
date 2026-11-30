// SPDX-License-Identifier: MIT OR Apache-2.0
//! `auto`: a class's slowdown from the record's runs, fitted against the load they ran under.

use serde::{Deserialize, Serialize};

use super::{Ticket, Why};
use crate::clock::Clock;

// ---------------------------------------------------------------------- auto

/// How a run's time bears on the machine's load, read from its family's record: the slope
/// of ln(minutes) on the load per core at its start, and the load per core one run adds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LoadFit {
    /// d ln(minutes) / d (load per core), 0 to 3: load never makes a run faster.
    pub slope: f64,
    /// The mean load per core at the start of the runs it was read from.
    pub mean_load: f64,
    /// The load per core one run adds while it runs (its processor time over its time, over
    /// the cores), 0 to 1.
    pub adds: f64,
    /// Over how many runs.
    pub runs: u32,
}

/// Runs of a family, ended well, with the load at their start kept, before its slope is
/// trusted; before that, `auto` leaves the class's plain rule to decide.
pub const FIT_MIN_RUNS: usize = 8;
/// How far apart (per core) the loads those runs started under must lie: a slope read from
/// runs that all started at one load says nothing.
pub const FIT_MIN_SPREAD: f64 = 0.5;

/// One run of the family, as the fit reads it: minutes (a unit, where units were given), the
/// load per core at its start, and the processor's minutes it used.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub minutes: f64,
    pub load: f64,
    pub cpu_cores: Option<f64>,
}

/// The fit over a family's runs, or why there is none, in words.
pub fn fit_load(samples: &[Sample]) -> std::result::Result<LoadFit, String> {
    let s: Vec<&Sample> = samples
        .iter()
        .filter(|s| s.minutes > 0.0 && s.minutes.is_finite() && s.load.is_finite())
        .collect();
    if s.len() < FIT_MIN_RUNS {
        return Err(format!(
            "{} run{} of its family ended well with the load kept; {FIT_MIN_RUNS} needed",
            s.len(),
            if s.len() == 1 { "" } else { "s" }
        ));
    }
    let lo = s.iter().map(|x| x.load).fold(f64::INFINITY, f64::min);
    let hi = s.iter().map(|x| x.load).fold(f64::NEG_INFINITY, f64::max);
    if hi - lo < FIT_MIN_SPREAD {
        return Err(format!(
            "its runs started under loads within {:.2} per core of each other; {FIT_MIN_SPREAD} needed",
            hi - lo
        ));
    }
    let n = s.len() as f64;
    let mx = s.iter().map(|x| x.load).sum::<f64>() / n;
    let my = s.iter().map(|x| x.minutes.ln()).sum::<f64>() / n;
    let sxy: f64 = s
        .iter()
        .map(|x| (x.load - mx) * (x.minutes.ln() - my))
        .sum();
    let sxx: f64 = s.iter().map(|x| (x.load - mx).powi(2)).sum();
    let slope = (sxy / sxx).clamp(0.0, 3.0);
    let mut used: Vec<f64> = s.iter().filter_map(|x| x.cpu_cores).collect();
    if used.len() * 2 < s.len() {
        return Err("too few of its runs kept the processor time they used".into());
    }
    used.sort_by(f64::total_cmp);
    let adds = used[used.len() / 2].clamp(0.0, 1.0);
    Ok(LoadFit {
        slope,
        mean_load: mx,
        adds,
        runs: s.len() as u32,
    })
}

/// What `auto` found, and why.
#[derive(Clone, Debug, PartialEq)]
pub enum AutoKind {
    /// Start now: it ends sooner than by waiting, and slows no holder past `max_slowdown`.
    Go,
    /// Wait, as the plain rule says, because starting now would not pay.
    Wait,
    /// The record cannot say: the class's plain rule decides.
    Plain,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Auto {
    pub kind: AutoKind,
    /// Where it could reckon: its expected end by starting now and by waiting (epoch seconds).
    pub end_now: Option<f64>,
    pub end_wait: Option<f64>,
    /// Each holder it would run beside, by label, and the share its time would grow by.
    pub slows: Vec<(String, f64)>,
    pub max_slowdown: f64,
    /// Why the plain rule decides, or which holder it would slow too much.
    pub why: String,
}

impl Auto {
    pub(super) fn plain(why: impl Into<String>, max_slowdown: f64) -> Auto {
        Auto {
            kind: AutoKind::Plain,
            end_now: None,
            end_wait: None,
            slows: vec![],
            max_slowdown,
            why: why.into(),
        }
    }
}

/// Whether a waiter the plain rule holds back should start now: where all it waits on is its
/// class being full or runs it may not run beside, it starts if, by the record, starting now
/// ends sooner than waiting, and no run it would join grows by more than `max_slowdown` of
/// its estimate. It never passes an earlier waiter, a load or disk the class waits on, or an
/// exclusive run; where the record cannot say, the plain rule decides. `now` is the
/// configured clock's, as the tickets' times are.
pub fn auto(
    me: &Ticket,
    all: &[Ticket],
    why: &[Why],
    load: Option<f64>,
    now: f64,
    max_slowdown: f64,
) -> Auto {
    let plain = |w: &str| Auto::plain(w, max_slowdown);
    for w in why {
        match w {
            Why::Behind(_) => {
                return plain("it waits on an earlier waiter, which auto never passes");
            }
            Why::Load(..) => {
                return plain("it waits on the machine's load, which auto never passes");
            }
            Why::Disk(..) => return plain("it waits on free disk, which auto never passes"),
            Why::Full(_) | Why::NotBeside(_) => {}
        }
    }
    if me.exclusive {
        return plain("an exclusive run waits for its class to be empty");
    }
    let blocking: Vec<&Ticket> = all
        .iter()
        .filter(|t| t.id != me.id && t.running())
        .filter(|t| {
            why.iter().any(|w| match w {
                Why::Full(_) => t.class == me.class,
                Why::NotBeside(_) => t.class != me.class,
                _ => false,
            })
        })
        .collect();
    if let Some(t) = blocking.iter().find(|t| t.exclusive) {
        return plain(&format!(
            "`{}` runs alone of its class (exclusive)",
            t.label
        ));
    }
    let Some(minutes) = me.expected else {
        return plain("this run has no estimate");
    };
    let Some(fit) = me.fit else {
        return plain(&format!(
            "no slowdown by load for this run: {}",
            me.fit_note
        ));
    };
    let Some(load) = load else {
        return plain("the machine's load cannot be read");
    };
    let mut start = now;
    let mut freed = 0.0;
    for t in &blocking {
        let (Some(m), Some(s), Some(f)) = (t.expected, t.started, t.fit) else {
            return plain(&format!(
                "`{}` has no estimate or no slowdown by load on its ticket",
                t.label
            ));
        };
        start = start.max(s + m * 60.0);
        freed += f.adds;
    }
    let at = |l: f64| minutes * (fit.slope * (l - fit.mean_load)).exp();
    let took_now = at(load);
    let end_now = now + took_now * 60.0;
    let end_wait = start + at((load - freed).max(0.0)) * 60.0;
    let mut slows = vec![];
    for t in &blocking {
        let (m, s, f) = (
            t.expected.unwrap_or_default(),
            t.started.unwrap_or_default(),
            t.fit.unwrap_or_default(),
        );
        let left = ((s + m * 60.0 - now) / 60.0).max(0.0);
        let extra = took_now.min(left) * ((f.slope * fit.adds).exp() - 1.0);
        slows.push((t.label.clone(), if m > 0.0 { extra / m } else { 0.0 }));
    }
    let over = slows.iter().find(|(_, s)| *s > max_slowdown).cloned();
    let (kind, why) = match over {
        Some((l, s)) => (
            AutoKind::Wait,
            format!(
                "starting now would slow `{l}` by {:.0}%, past max_slowdown {:.0}%",
                s * 100.0,
                max_slowdown * 100.0
            ),
        ),
        None if end_now < end_wait => (AutoKind::Go, String::new()),
        None => (
            AutoKind::Wait,
            "starting now would end no sooner than waiting".into(),
        ),
    };
    Auto {
        kind,
        end_now: Some(end_now),
        end_wait: Some(end_wait),
        slows,
        max_slowdown,
        why,
    }
}

/// The line a waiter says of what `auto` found.
pub fn auto_line(clock: &Clock, a: &Auto) -> String {
    let ends = match (a.end_now, a.end_wait) {
        (Some(n), Some(w)) => format!(
            "it ends about {} by starting now, about {} by waiting",
            clock.show(n, None),
            clock.show(w, None)
        ),
        _ => String::new(),
    };
    let slows = a
        .slows
        .iter()
        .map(|(l, s)| format!("`{l}` by {:.0}%", s * 100.0))
        .collect::<Vec<_>>()
        .join(", ");
    match a.kind {
        AutoKind::Go => format!(
            "lt: auto: starting now ({ends}; it slows {slows}, max_slowdown {:.0}%)",
            a.max_slowdown * 100.0
        ),
        AutoKind::Wait => format!("lt: auto: waiting: {} ({ends})", a.why),
        AutoKind::Plain => format!("lt: auto: the class's plain rule decides: {}", a.why),
    }
}
