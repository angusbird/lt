// SPDX-License-Identifier: MIT OR Apache-2.0
//! What lt prints for a moment, pinned in zones whose offsets are not whole hours, across a
//! daylight-saving fold and gap, and for a zone with no IANA name (`%Z`): so a change in the
//! date library (its formatting, its offsets, how it reads a time in a fold) shows as a failing
//! line here, never as a surprise in what is posted. The expected strings were computed apart
//! from lt, with the system's zone database.

mod common;

use linear_time::clock::{Clock, Form, to_epoch};

fn epoch(iso: &str) -> f64 {
    to_epoch(iso.parse::<jiff::Timestamp>().expect("an RFC 3339 time"))
}

/// Each form of `show`, at a moment whose date is not today's (so no form is chosen for it).
fn forms(zone: &str, at: &str) -> [String; 4] {
    let c = Clock::fixed(zone, "2040-01-01T00:00:00Z").unwrap();
    let e = epoch(at);
    [Form::Date, Form::Time, Form::Datetime, Form::Iso].map(|f| c.show(e, Some(f)))
}

#[test]
fn each_form_in_zones_of_odd_offsets() {
    assert_eq!(
        forms("UTC", "2031-03-04T10:00:00Z"),
        [
            "2031-03-04",
            "10:00",
            "2031-03-04 10:00",
            "2031-03-04T10:00:00+00:00"
        ]
    );
    assert_eq!(
        forms("Asia/Kathmandu", "2031-03-04T10:00:00Z"),
        [
            "2031-03-04",
            "15:45",
            "2031-03-04 15:45",
            "2031-03-04T15:45:00+05:45"
        ]
    );
    assert_eq!(
        forms("Pacific/Chatham", "2031-03-04T10:00:00Z"),
        [
            "2031-03-04",
            "23:45",
            "2031-03-04 23:45",
            "2031-03-04T23:45:00+13:45"
        ]
    );
}

#[test]
fn a_fold_and_a_gap_show_their_offsets() {
    // 01:30 comes twice on 2031-11-02 in New York: first at -04:00, then at -05:00.
    assert_eq!(
        forms("America/New_York", "2031-11-02T05:30:00Z")[3],
        "2031-11-02T01:30:00-04:00"
    );
    assert_eq!(
        forms("America/New_York", "2031-11-02T06:30:00Z")[3],
        "2031-11-02T01:30:00-05:00"
    );
    // On 2031-03-09 the clock goes from 01:59 to 03:00.
    assert_eq!(
        forms("America/New_York", "2031-03-09T06:59:00Z")[3],
        "2031-03-09T01:59:00-05:00"
    );
    assert_eq!(
        forms("America/New_York", "2031-03-09T07:00:00Z")[3],
        "2031-03-09T03:00:00-04:00"
    );
}

#[test]
fn a_time_without_an_offset_is_read_in_the_zone_fold_and_gap_alike() {
    // The test clock's time with no offset: in a fold the earlier of the two, in a gap the
    // offset before it (02:30, which never happens, is 03:30 daylight time).
    let fold = Clock::fixed("America/New_York", "2031-11-02T01:30:00").unwrap();
    assert_eq!(fold.epoch(), epoch("2031-11-02T05:30:00Z"));
    let gap = Clock::fixed("America/New_York", "2031-03-09T02:30:00").unwrap();
    assert_eq!(gap.epoch(), epoch("2031-03-09T07:30:00Z"));
    let plain = Clock::fixed("Asia/Kathmandu", "2031-03-04T15:45:00").unwrap();
    assert_eq!(plain.epoch(), epoch("2031-03-04T10:00:00Z"));
}

#[test]
fn a_trackers_time_is_shown_in_the_zone_with_its_offset() {
    let c = Clock::fixed("Asia/Kathmandu", "2031-03-04T10:00:00Z").unwrap();
    assert_eq!(
        c.show_stored("2031-03-04T10:00:00Z").as_deref(),
        Some("2031-03-04 15:45 +05:45")
    );
    let c = Clock::fixed("America/New_York", "2031-03-04T10:00:00Z").unwrap();
    assert_eq!(
        c.show_stored("2031-11-02T06:30:00Z").as_deref(),
        Some("2031-11-02 01:30 -05:00")
    );
    assert_eq!(c.show_stored("not a time"), None);
    assert_eq!(c.month(), "2031-03");
    assert_eq!(c.hour(), 5);
}

#[test]
fn a_zone_is_named_by_its_iana_name() {
    for zone in ["UTC", "Asia/Kathmandu", "America/New_York"] {
        let c = Clock::fixed(zone, "2031-03-04T10:00:00Z").unwrap();
        assert_eq!(c.zone_name(), zone);
    }
}

/// A system zone given as a POSIX string has no IANA name: it is named by its abbreviation
/// (`%Z`), as `lt estimate` prints it.
#[test]
fn a_zone_with_no_iana_name_is_named_by_its_abbreviation() {
    let p = common::Project::new(Some(""));
    let o = p
        .command(&["estimate", "nothing-yet"])
        .env("TZ", "<+0545>-5:45")
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.contains("now 15:45 +0545;"),
        "{out}{}",
        String::from_utf8_lossy(&o.stderr)
    );
}
