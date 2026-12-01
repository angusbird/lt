// SPDX-License-Identifier: MIT OR Apache-2.0
//! The clock, read, never typed, in the zone the configuration names (the system's where it
//! names none), with the zone read from the system's own database.
//!
//! Every time is kept as seconds since the epoch and given a zone only when it is shown. The
//! environment variable `LINEAR_TIME_FAKE_NOW` (an ISO 8601 time; one without an offset is read
//! in the configured zone) stands the clock still. It is for tests and nothing else: a time
//! set there is a time typed.

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

use crate::bail;
use crate::error::Result;

pub const FAKE: &str = "LINEAR_TIME_FAKE_NOW";
/// The tests' own clock, read in a debug build alone (`crate::test_var`), with no guard. A
/// time stands it still; `@FILE` makes it read the time written in `FILE` each time it is read,
/// so a test moves it, between two steps, for every process given it (a drain and the runs it
/// starts).
pub const TEST: &str = "LINEAR_TIME_TEST_NOW";

/// The public fake clock's time, where it is set: while it is, nothing is sent to a tracker
/// and a run says its record is written with it.
pub fn faked() -> Option<String> {
    std::env::var(FAKE).ok().filter(|v| !v.is_empty())
}

/// The forms a moment is written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Form {
    /// `2026-11-26`
    Date,
    /// `15:42`
    Time,
    /// `2026-11-26 15:42`
    Datetime,
    /// `2026-11-26T15:42:00-05:00`
    Iso,
}

impl Form {
    pub fn parse(word: &str) -> Option<Form> {
        match word {
            "date" => Some(Form::Date),
            "time" => Some(Form::Time),
            "datetime" => Some(Form::Datetime),
            "iso" => Some(Form::Iso),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Clock {
    tz: TimeZone,
    fixed: Option<Timestamp>,
    /// The file the tests' clock is read from (`@FILE`), each time it is read.
    file: Option<String>,
}

impl Clock {
    /// The clock in a zone named by its IANA name, or the system's zone; the time now from the
    /// system, unless `LINEAR_TIME_FAKE_NOW` stands it still.
    pub fn new(zone: Option<&str>) -> Result<Clock> {
        let tz = match zone {
            Some(name) => match TimeZone::get(name) {
                Ok(tz) => tz,
                Err(_) => bail!(
                    "no time zone is named {name:?} on this system (an IANA name, like Europe/Paris)"
                ),
            },
            None => TimeZone::system(),
        };
        let test = crate::test_var(TEST).map(|v| v.to_string_lossy().into_owned());
        if let Some(file) = test.as_deref().and_then(|t| t.strip_prefix('@')) {
            let Ok(at) = std::fs::read_to_string(file) else {
                bail!("{TEST} names {file:?} (`@FILE`), which cannot be read");
            };
            return Ok(Clock {
                fixed: Some(parse_moment(at.trim(), &tz)?),
                tz,
                file: Some(file.to_string()),
            });
        }
        let fixed = match test.or_else(faked) {
            Some(s) => Some(parse_moment(&s, &tz)?),
            None => None,
        };
        Ok(Clock {
            tz,
            fixed,
            file: None,
        })
    }

    /// A clock that never moves, for tests in-process.
    pub fn fixed(zone: &str, at: &str) -> Result<Clock> {
        let tz = TimeZone::get(zone).map_err(|e| crate::error::Error(e.to_string()))?;
        let fixed = Some(parse_moment(at, &tz)?);
        Ok(Clock {
            tz,
            fixed,
            file: None,
        })
    }

    pub fn is_fixed(&self) -> bool {
        self.fixed.is_some()
    }

    pub fn now(&self) -> Timestamp {
        // The tests' clock read from its file as it is now; what was read last where it cannot be.
        if let Some(f) = &self.file
            && let Ok(at) = std::fs::read_to_string(f)
            && let Ok(t) = parse_moment(at.trim(), &self.tz)
        {
            return t;
        }
        self.fixed.unwrap_or_else(Timestamp::now)
    }

    /// Seconds since the epoch, now.
    pub fn epoch(&self) -> f64 {
        to_epoch(self.now())
    }

    pub fn zoned(&self, epoch: f64) -> ZonedDateTime {
        from_epoch(epoch).to_zoned_datetime(self.tz.clone())
    }

    /// A moment written in a form. With none: the time alone when the moment falls on today's
    /// date here, the date and the time otherwise, so a bare time is never read as the wrong day.
    pub fn show(&self, epoch: f64, form: Option<Form>) -> String {
        let z = self.zoned(epoch);
        let form = form.unwrap_or_else(|| {
            if z.date() == self.zoned(self.epoch()).date() {
                Form::Time
            } else {
                Form::Datetime
            }
        });
        match form {
            Form::Date => z.strftime("%Y-%m-%d").to_string(),
            Form::Time => z.strftime("%H:%M").to_string(),
            Form::Datetime => z.strftime("%Y-%m-%d %H:%M").to_string(),
            Form::Iso => z.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(),
        }
    }

    /// The zone's IANA name where the system says it, else its abbreviation now.
    pub fn zone_name(&self) -> String {
        if let Some(name) = self.tz.iana_name() {
            return name.to_string();
        }
        self.zoned(self.epoch()).strftime("%Z").to_string()
    }

    /// A time as a tracker stored it (RFC 3339, `2031-03-04T10:00:00Z`), written in this zone
    /// with its offset, `2031-03-04 11:00 +01:00`, so it reads like every other time lt writes
    /// and is never ambiguous; None where the text is no such time.
    pub fn show_stored(&self, stored: &str) -> Option<String> {
        let ts: Timestamp = stored.trim().parse().ok()?;
        Some(
            ts.to_zoned_datetime(self.tz.clone())
                .strftime("%Y-%m-%d %H:%M %:z")
                .to_string(),
        )
    }

    /// The date here at a moment.
    pub fn date_at(&self, epoch: f64) -> jiff::civil::Date {
        self.zoned(epoch).date()
    }

    /// The moment a time of day (minutes since midnight) falls on a date here; where the
    /// clocks skip that time, the moment as far past the gap (jiff's `compatible`).
    pub fn local(&self, date: jiff::civil::Date, minutes: u16) -> Option<f64> {
        let (h, m) = (
            i8::try_from(minutes / 60).ok()?,
            i8::try_from(minutes % 60).ok()?,
        );
        let z = date
            .at(h, m, 0, 0)
            .to_zoned_datetime(self.tz.clone())
            .ok()?;
        Some(to_epoch(z.timestamp()))
    }

    /// The hour of the day now, here.
    pub fn hour(&self) -> i8 {
        self.zoned(self.epoch()).hour()
    }

    /// `YYYY-MM` now, here: the month a record's file is named by.
    pub fn month(&self) -> String {
        self.zoned(self.epoch()).strftime("%Y-%m").to_string()
    }
}

fn parse_moment(s: &str, tz: &TimeZone) -> Result<Timestamp> {
    if let Ok(ts) = s.parse::<Timestamp>() {
        return Ok(ts);
    }
    if let Ok(dt) = s.parse::<jiff::civil::DateTime>()
        && let Ok(z) = dt.to_zoned_datetime(tz.clone())
    {
        return Ok(z.timestamp());
    }
    bail!("{FAKE} is set to {s:?}, which is not an ISO 8601 time")
}

pub fn to_epoch(ts: Timestamp) -> f64 {
    ts.as_microsecond() as f64 / 1e6
}

pub fn from_epoch(epoch: f64) -> Timestamp {
    Timestamp::from_microsecond((epoch * 1e6).round() as i64).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// Minutes written for a person (`42 min`, `1 h 05 min`, `15 s`), or bare (`42`, `2.5`).
///
/// Every form of a duration rounds the same way, half away from zero, so two forms of one
/// value never disagree: 12.5 minutes is `13 min` and `13`. Formatting with `{:.0}` alone
/// would not do: it rounds half to even, giving 12.
pub fn duration(minutes: f64, bare: bool) -> String {
    if bare {
        return if minutes >= 10.0 {
            format!("{}", minutes.round())
        } else {
            tenths(minutes)
        };
    }
    // Rounded to the second first, so the unit is chosen from what is shown (59.7 s is 1 min).
    let seconds = (minutes * 60.0).round() as i64;
    if seconds < 60 {
        return format!("{} s", seconds.max(1));
    }
    let whole = minutes.round() as i64;
    if whole < 60 {
        format!("{whole} min")
    } else {
        format!("{} h {:02} min", whole / 60, whole % 60)
    }
}

/// A range of minutes in one unit, chosen from its high end: `18 to 40 s`, `0.5 to 3 min`,
/// `50 min to 1 h 10 min`.
pub fn span(low: f64, high: f64) -> String {
    let hi = duration(high, false);
    if hi.ends_with(" s") {
        let lo = ((low * 60.0).round() as i64).max(1);
        format!("{lo} to {hi}")
    } else if hi.ends_with(" h") || hi.contains(" h ") {
        format!("{} to {hi}", duration(low, false))
    } else {
        format!("{} to {hi}", duration(low, true))
    }
}

/// Minutes to a tenth, rounded half away from zero as [`duration`] rounds (`2.3`, `12.5`, `3`):
/// the form `lt estimate --bare` prints, and a bare duration under ten minutes.
pub fn tenths(minutes: f64) -> String {
    let t = (minutes * 10.0).round() / 10.0;
    if t.fract() == 0.0 {
        format!("{t}")
    } else {
        format!("{t:.1}")
    }
}

pub mod doctor {
    //! `lt doctor`'s checks of time: the zone, the system's zone files, and a clock stood still.

    use crate::doctor::{Check, Ctx, Finding};

    pub const CHECKS: &[Check] = &[
        Check {
            id: "time.zone",
            looks_at: "the zone every time is written in, and where it was set (default: the system's)",
            faults: &[(
                "the zone named is not one the system's zone files know",
                "name it as the zone files do (`America/Halifax`, `Europe/Lisbon`, `UTC`) in [time] zone",
            )],
            slow: false,
            network: false,
            needs_config: true,
            run: zone,
        },
        Check {
            id: "time.database",
            looks_at: "the system's zone files, which lt reads (no zone is compiled in)",
            faults: &[(
                "no zone files where the system keeps them (TZDIR, /usr/share/zoneinfo, /etc/zoneinfo)",
                "install the system's time zone data (tzdata)",
            )],
            slow: false,
            network: false,
            needs_config: false,
            run: database,
        },
        Check {
            id: "time.fake_now",
            looks_at: "LINEAR_TIME_FAKE_NOW, which stands the clock still for tests",
            faults: &[(
                "it is set: every time lt reads, writes or stamps is that one moment",
                "unset LINEAR_TIME_FAKE_NOW (it is for tests alone)",
            )],
            slow: false,
            network: false,
            needs_config: false,
            run: fake_now,
        },
    ];

    fn zone(ctx: &Ctx) -> Vec<Finding> {
        let id = "time.zone";
        let Ok(c) = &ctx.config else { return vec![] };
        match c.clock() {
            Ok(k) => vec![Finding::ok(
                id,
                format!(
                    "{} ({})",
                    k.zone_name(),
                    c.levels
                        .origin("time.zone")
                        .to_string()
                        .replace("built in", "the system's")
                ),
            )],
            Err(e) => {
                vec![Finding::fail(id, e.0, "no time can be written").fix(
                    "name the zone as the zone files do in [time] zone (`Europe/Lisbon`, `UTC`)",
                )]
            }
        }
    }

    fn database(_: &Ctx) -> Vec<Finding> {
        let id = "time.database";
        let places: Vec<std::path::PathBuf> = std::env::var_os("TZDIR")
            .map(std::path::PathBuf::from)
            .into_iter()
            .chain(["/usr/share/zoneinfo", "/etc/zoneinfo"].map(std::path::PathBuf::from))
            .collect();
        match places.iter().find(|p| p.join("UTC").exists() || p.join("Etc").is_dir()) {
        Some(p) => vec![Finding::ok(id, format!("the zone files at {}", p.display()))],
        None => vec![
            Finding::fail(
                id,
                "no zone files at TZDIR, /usr/share/zoneinfo or /etc/zoneinfo",
                "a zone named in the configuration cannot be read, and lt falls back to UTC or fails",
            )
            .fix("install the system's time zone data (tzdata)"),
        ],
    }
    }

    fn fake_now(_: &Ctx) -> Vec<Finding> {
        let id = "time.fake_now";
        // The tests' own clock is read by a debug build alone, and named only there.
        let test = crate::test_var(crate::clock::TEST).map(|v| v.to_string_lossy().into_owned());
        match (crate::clock::faked(), test) {
        (Some(v), _) => vec![
            Finding::fail(
                id,
                format!("LINEAR_TIME_FAKE_NOW={v} is set: the clock stands still"),
                "every time lt reads, writes, records or stamps is that one moment, and nothing is sent to a tracker while it is set: it is for trying things alone",
            )
            .fix("unset LINEAR_TIME_FAKE_NOW"),
        ],
        (None, Some(v)) => vec![
            Finding::fail(
                id,
                format!("LINEAR_TIME_TEST_NOW={v} is set (a debug build reads it): the clock stands still"),
                "every time this build reads, writes, records or stamps is that one moment: it is for the tests alone",
            )
            .fix("unset LINEAR_TIME_TEST_NOW"),
        ],
        _ => vec![Finding::ok(id, "the clock is the system's")],
    }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The unit follows what is shown: 59.7 seconds is a minute, not "60 s".
    #[test]
    fn under_a_minute_rounds_to_the_unit_shown() {
        assert_eq!(duration(0.995, false), "1 min");
        assert_eq!(duration(0.5, false), "30 s");
    }

    /// A range is said in one unit, chosen from its high end.
    #[test]
    fn a_range_is_in_one_unit() {
        assert_eq!(span(0.3, 0.67), "18 to 40 s");
        assert_eq!(span(0.3, 3.2), "0.3 to 3 min");
        assert_eq!(span(50.0, 70.0), "50 min to 1 h 10 min");
    }

    #[test]
    fn forms_in_the_zone() {
        let c = Clock::fixed("America/New_York", "2031-03-04T15:00:00Z").unwrap();
        assert_eq!(c.show(c.epoch(), Some(Form::Datetime)), "2031-03-04 10:00");
        assert_eq!(c.show(c.epoch(), Some(Form::Date)), "2031-03-04");
        assert_eq!(c.show(c.epoch(), Some(Form::Time)), "10:00");
        assert_eq!(
            c.show(c.epoch(), Some(Form::Iso)),
            "2031-03-04T10:00:00-05:00"
        );
        assert_eq!(c.zone_name(), "America/New_York");
    }

    #[test]
    fn a_time_without_offset_is_read_in_the_zone() {
        let c = Clock::fixed("Asia/Tokyo", "2031-03-04T15:00").unwrap();
        assert_eq!(
            c.show(c.epoch(), Some(Form::Iso)),
            "2031-03-04T15:00:00+09:00"
        );
    }

    #[test]
    fn the_default_form_carries_the_date_off_today() {
        let c = Clock::fixed("UTC", "2031-03-04T10:00:00Z").unwrap();
        let now = c.epoch();
        assert_eq!(c.show(now + 3600.0, None), "11:00");
        assert_eq!(c.show(now + 15.0 * 3600.0, None), "2031-03-05 01:00");
        assert_eq!(c.show(now - 11.0 * 3600.0, None), "2031-03-03 23:00");
    }

    #[test]
    fn bad_zone_and_bad_time_fail() {
        assert!(Clock::fixed("Nowhere/Town", "2031-03-04T10:00:00Z").is_err());
        assert!(Clock::fixed("UTC", "yesterday").is_err());
    }

    #[test]
    fn durations() {
        assert_eq!(duration(0.25, false), "15 s");
        assert_eq!(duration(42.4, false), "42 min");
        assert_eq!(duration(65.0, false), "1 h 05 min");
        assert_eq!(duration(42.4, true), "42");
        assert_eq!(duration(2.5, true), "2.5");
        assert_eq!(duration(3.0, true), "3");
        // Half rounds up in both forms, so they agree.
        assert_eq!(duration(12.5, true), "13");
        assert_eq!(duration(12.5, false), "13 min");
        assert_eq!(duration(2.25, true), "2.3");
        assert_eq!(duration(0.5, false), "30 s");
        assert_eq!(tenths(12.25), "12.3");
        assert_eq!(tenths(12.0), "12");
    }

    #[test]
    fn a_stored_time_is_shown_in_the_zone_with_its_offset() {
        let c = Clock::fixed("Europe/Lisbon", "2031-07-04T10:00:00Z").unwrap();
        assert_eq!(
            c.show_stored("2031-07-04T10:00:00Z").as_deref(),
            Some("2031-07-04 11:00 +01:00")
        );
        // Winter: no summer hour; the day before, across midnight, in New York.
        let c = Clock::fixed("America/New_York", "2031-03-04T10:00:00Z").unwrap();
        assert_eq!(
            c.show_stored("2031-03-04T03:00:00Z").as_deref(),
            Some("2031-03-03 22:00 -05:00")
        );
        assert_eq!(c.show_stored("yes, soon"), None);
    }

    #[test]
    fn epoch_round_trip() {
        let t = 1_930_385_400.25;
        assert_eq!(to_epoch(from_epoch(t)), t);
    }
}
