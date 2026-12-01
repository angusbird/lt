// SPDX-License-Identifier: MIT OR Apache-2.0
//! A window (`[queue.windows.NAME]`): the hours in which runs held for later are started. A
//! window opens at `from` on each day it names, in the project's zone, and starts nothing after
//! `until`; `end_by` is when its runs should all have ended, which the plan's warnings are
//! reckoned against. `until` and `end_by` are the first such times of day after `from`, so a
//! window may cross midnight (`from = "22:00"`, `until = "06:00"`): it is the day it opens on.
//!
//! Read in every build, so one configuration serves a build with held runs and one without.

use crate::clock::Clock;

/// The days of the week as the configuration writes them, Monday first.
pub const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub name: String,
    /// Minutes since midnight, here.
    pub from: u16,
    pub until: u16,
    /// None: `until`.
    pub end_by: Option<u16>,
    /// Monday first.
    pub days: [bool; 7],
    /// How many of its held runs go at once.
    pub at_once: u32,
    /// Whether the machine is kept from sleeping while one of its held runs goes.
    pub keep_awake: bool,
}

/// One opening of a window: when it opens, when it starts nothing more, and when its runs
/// should have ended (seconds since the epoch).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Opening {
    pub open: f64,
    pub until: f64,
    pub end_by: f64,
}

impl Window {
    /// The opening going on at `now`, else the next to come (within the week), else None
    /// (a window of no day, which the configuration refuses).
    pub fn opening(&self, clock: &Clock, now: f64) -> Option<Opening> {
        let today = clock.date_at(now);
        // From yesterday: an opening that crossed midnight may still be going.
        for d in -1..=7_i32 {
            let Ok(date) = today.checked_add(jiff::Span::new().days(d)) else {
                continue;
            };
            let wd = usize::try_from(date.weekday().to_monday_zero_offset()).unwrap_or(0);
            if !self.days[wd] {
                continue;
            }
            let at = |minutes: u16| -> Option<f64> {
                // The first such time after `from`: the next day's where it is not later.
                let next = minutes <= self.from;
                let day = if next {
                    date.checked_add(jiff::Span::new().days(1)).ok()?
                } else {
                    date
                };
                clock.local(day, minutes)
            };
            let (Some(open), Some(until)) = (clock.local(date, self.from), at(self.until)) else {
                continue;
            };
            let end_by = self.end_by.map_or(Some(until), at).unwrap_or(until);
            if until > now {
                // A `from` in the spring change's gap is moved past it, an `until` beside it
                // may not be: never open after it starts nothing.
                return Some(Opening {
                    open: open.min(until),
                    until,
                    end_by,
                });
            }
        }
        None
    }
}

/// A time of day as the configuration writes it (`"08:30"`), as minutes since midnight.
pub fn time_of_day(text: &str) -> Option<u16> {
    let (h, m) = text.split_once(':')?;
    let two = |s: &str| s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit());
    if !two(h) || !two(m) {
        return None;
    }
    let (h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Minutes from `from` to `t`, the first such time after it (a whole day where they are one).
pub fn after(from: u16, t: u16) -> u16 {
    match (t + 1440 - from) % 1440 {
        0 => 1440,
        d => d,
    }
}
