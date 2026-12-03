// SPDX-License-Identifier: MIT OR Apache-2.0
//! The plan on its own: the lanes, the warnings, and a borrowed estimate never shown as a
//! kind's own.

use super::plan::{estimate_words, plan};
use super::{Entry, Event, Held, State};
use crate::clock::Clock;
use crate::queue::window::{Opening, Window};
use crate::timer::Estimate;

fn entry(id: u64, kind: &str) -> Entry {
    Entry {
        run: Held {
            version: super::VERSION,
            id,
            kind: Some(kind.into()),
            argv: vec!["true".into()],
            dir: ".".into(),
            window: "night".into(),
            for_: "x".into(),
            asker: None,
            group: None,
            added: 0.0,
            host: "h".into(),
            path: Some("/usr/bin:/bin".into()),
            config: None,
            env: std::collections::BTreeMap::new(),
            notes_sha: None,
            units: None,
            note: None,
            class: None,
            deferred: None,
        },
        state: State::Held,
        events: vec![Event {
            event: "held".into(),
            t: 0.0,
            by: None,
            more: serde_json::Map::new(),
        }],
    }
}

fn est(minutes: f64, borrowed: Option<&str>) -> Estimate {
    Estimate {
        minutes,
        low: minutes * 0.8,
        high: minutes * 1.5,
        runs: 4,
        basis: "runs of `x`".into(),
        rung: "tree",
        explain: None,
        now: 0.0,
        ends: 0.0,
        borrowed: borrowed.map(|words| crate::timer::Borrowed {
            from: "family".into(),
            words: words.into(),
            runs: 4,
            calls: 3,
            call: None,
            asked: Some("long-main".into()),
            history: "test-machine".into(),
            own_on: None,
        }),
    }
}

fn window() -> Window {
    Window {
        name: "night".into(),
        from: 5,
        until: 510,
        end_by: Some(540),
        days: [true; 7],
        at_once: 1,
        keep_awake: false,
    }
}

#[test]
fn a_borrowed_estimate_is_said_to_be_one_and_counted() {
    let clock = Clock::fixed("UTC", "2031-03-04T10:00:00Z").unwrap();
    let now = clock.epoch();
    let o = Opening {
        open: now + 3600.0,
        until: now + 7200.0,
        end_by: now + 9000.0,
    };
    let held = [entry(1, "ci"), entry(2, "long-main"), entry(3, "new")];
    let p = plan(&window(), o, now, &held, &clock, |r| {
        match r.kind.as_deref().unwrap_or_default() {
            "ci" => Some(est(30.0, None)),
            "long-main" => Some(est(58.0, Some("long"))),
            _ => None,
        }
    });
    assert_eq!(p.rows.len(), 3);
    assert!(estimate_words(&p.rows[0]).ends_with("from 4 runs of `x`)"));
    assert!(
        estimate_words(&p.rows[1])
            .contains("borrowed: from 4 runs of `x`, none of `long-main`'s own"),
        "{}",
        estimate_words(&p.rows[1])
    );
    assert_eq!(estimate_words(&p.rows[2]), "no estimate");
    assert!(
        p.warnings
            .iter()
            .any(|w| w.starts_with("#2 has a borrowed estimate")),
        "{:?}",
        p.warnings
    );
    assert!(
        p.warnings
            .iter()
            .any(|w| w.starts_with("#3 has no estimate")),
        "{:?}",
        p.warnings
    );
    // In turn, from the opening: 30 min, then 58.
    assert!((p.rows[1].start - (o.open + 1800.0)).abs() < 1e-6);
    assert!((p.end - (o.open + 88.0 * 60.0)).abs() < 1e-6);
}

#[test]
fn a_cancelled_run_or_another_windows_is_not_in_the_plan() {
    let clock = Clock::fixed("UTC", "2031-03-04T10:00:00Z").unwrap();
    let now = clock.epoch();
    let o = Opening {
        open: now,
        until: now + 3600.0,
        end_by: now + 3600.0,
    };
    let mut gone = entry(1, "ci");
    gone.state = State::Cancelled;
    let mut other = entry(2, "ci");
    other.run.window = "noon".into();
    let p = plan(
        &window(),
        o,
        now,
        &[gone, other, entry(3, "ci")],
        &clock,
        |_| Some(est(10.0, None)),
    );
    assert_eq!(p.rows.iter().map(|r| r.id).collect::<Vec<_>>(), [3]);
}

#[test]
fn a_state_is_the_fold_of_its_events_and_an_unknown_one_leaves_it_alone() {
    let ev = |e: &str| Event {
        event: e.into(),
        t: 0.0,
        by: None,
        more: serde_json::Map::new(),
    };
    assert_eq!(super::state_of(&[ev("held")]), State::Held);
    let s = super::state_of(&[ev("held"), ev("started")]);
    assert_eq!(s, State::Unknown("started".into()));
    assert!(s.left_alone());
    assert!(!State::Held.left_alone() && !State::Cancelled.left_alone());
    assert!(State::Later(2).left_alone());
    assert_eq!(
        super::state_of(&[ev("held"), ev("cancelled")]),
        State::Cancelled
    );
}

fn env_of(run: &Held, shims: Option<&str>) -> std::collections::BTreeMap<String, Option<String>> {
    super::env_for(run, shims.map(std::path::Path::new))
        .into_iter()
        .collect()
}

#[test]
fn a_held_run_runs_with_what_it_was_held_with() {
    let mut e = entry(1, "ci");
    e.run.group = Some("night-owls".into());
    e.run.env.insert("SET".into(), Some("one".into()));
    e.run.env.insert("UNSET".into(), None);
    let env = env_of(&e.run, Some("/state/shims"));
    assert_eq!(env["PATH"].as_deref(), Some("/state/shims:/usr/bin:/bin"));
    assert_eq!(env["SET"].as_deref(), Some("one"));
    // Unset when held: unset when run, whatever the starter's environment has.
    assert_eq!(env["UNSET"], None);
    assert!(env.contains_key("UNSET"));
    assert_eq!(env["LINEAR_TIME_GROUP"].as_deref(), Some("night-owls"));
    assert_eq!(env["LINEAR_TIME_CONFIG"], None);
    assert_eq!(env["LINEAR_TIME_DEPTH"], None);
}

#[test]
fn the_shims_go_first_once_whether_or_not_they_were_on_path() {
    let mut e = entry(1, "ci");
    e.run.path = Some("/usr/bin:/state/shims:/bin".into());
    assert_eq!(
        env_of(&e.run, Some("/state/shims"))["PATH"].as_deref(),
        Some("/state/shims:/usr/bin:/bin")
    );
    e.run.path = None;
    assert_eq!(
        env_of(&e.run, Some("/state/shims"))["PATH"].as_deref(),
        Some("/state/shims")
    );
}

/// A number another writer has taken (its directory made, nothing in it yet) is never taken
/// again: the next is used, and the directory in the way is left as it is.
#[test]
fn a_number_taken_by_another_is_passed_for_the_next() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path();
    std::fs::create_dir_all(state.join("held/2")).unwrap();
    let run = super::add(state, entry(0, "ci").run, None, None).unwrap();
    assert_eq!(run.id, 3);
    assert!(state.join("held/3/run.json").is_file());
    assert_eq!(std::fs::read_dir(state.join("held/2")).unwrap().count(), 0);
    // And a directory made in the way of the very number it would take.
    assert!(!crate::fsutil::make_dir_new(&state.join("held/2")).unwrap());
}

/// No more lanes than runs, whatever `at_once` says; the runs still go side by side.
#[test]
fn the_lanes_are_no_more_than_the_runs() {
    let clock = Clock::fixed("UTC", "2031-03-04T10:00:00Z").unwrap();
    let now = clock.epoch();
    let o = Opening {
        open: now,
        until: now + 3600.0,
        end_by: now + 3600.0,
    };
    let mut w = window();
    w.at_once = u32::MAX;
    let p = plan(
        &w,
        o,
        now,
        &[entry(1, "ci"), entry(2, "ci")],
        &clock,
        |_| Some(est(10.0, None)),
    );
    assert!((p.rows[1].start - now).abs() < 1e-6);
    assert!((p.end - (now + 600.0)).abs() < 1e-6);
}

/// A window whose `from` the zone's spring change moves past `until` opens at `until`.
#[test]
fn an_opening_never_opens_after_its_until() {
    let clock = Clock::fixed("America/Chicago", "2031-03-04T10:00:00Z").unwrap();
    let w = Window {
        name: "gap".into(),
        from: 150,
        until: 180,
        end_by: None,
        days: [false, false, false, false, false, false, true],
        at_once: 1,
        keep_awake: false,
    };
    let o = w.opening(&clock, clock.epoch()).unwrap();
    assert!(o.open <= o.until, "{o:?}");
}

#[test]
fn a_time_of_day_is_two_digits_each() {
    use crate::queue::window::time_of_day;
    assert_eq!(time_of_day("08:30"), Some(510));
    for bad in ["+1:30", "8:30", "08:3", "-1:30", "08:+3", "24:00", "08:60"] {
        assert_eq!(time_of_day(bad), None, "{bad}");
    }
}

/// The fold: a `left` whose reason keeps the run held (`until`, `leave`, `gave-up`, `failed`)
/// holds it again; `outside` and `gone` end it; `group` changes nothing.
#[test]
fn a_left_that_keeps_it_holds_it_and_its_group_changes_nothing() {
    let ev = |name: &str, why: Option<&str>| {
        let mut more = serde_json::Map::new();
        if let Some(w) = why {
            more.insert("why".into(), w.into());
        }
        Event {
            event: name.into(),
            t: 0.0,
            by: None,
            more,
        }
    };
    for why in super::AGAIN {
        let s = super::state_of(&[ev("held", None), ev("left", Some(why))]);
        assert_eq!(s, State::Held, "{why}");
    }
    for why in ["outside", "gone"] {
        let s = super::state_of(&[ev("held", None), ev("left", Some(why))]);
        assert_eq!(s, State::Left, "{why}");
    }
    let s = super::state_of(&[ev("held", None), ev("running", None), ev("group", None)]);
    assert_eq!(s, State::Running);
}

/// A `left` after a cancel, or after a stop of its own attempt (a start that failed after it,
/// or an earlier lt's starter taken out of the queue), never makes the run held again.
#[test]
fn a_left_after_a_cancel_or_a_stop_keeps_it_cancelled_or_stopped() {
    let ev = |name: &str, why: Option<&str>, attempt: Option<u64>| {
        let mut more = serde_json::Map::new();
        if let Some(w) = why {
            more.insert("why".into(), w.into());
        }
        if let Some(k) = attempt {
            more.insert("attempt".into(), k.into());
        }
        Event {
            event: name.into(),
            t: 0.0,
            by: None,
            more,
        }
    };
    let s = super::state_of(&[
        ev("held", None, None),
        ev("cancelled", None, None),
        ev("left", Some("failed"), Some(1)),
    ]);
    assert_eq!(s, State::Cancelled);
    let s = super::state_of(&[
        ev("held", None, None),
        ev("stopped", None, Some(1)),
        ev("left", Some("leave"), Some(1)),
    ]);
    assert_eq!(s, State::Stopped);
}

/// Each attempt's lines are read as they stand: a stop or a cancel that an earlier lt's starter
/// ran past (its `running` after) is history, so is the `left` such a starter writes as it is
/// taken out, and the line written again after it. What an attempt wrote is read as what it did.
#[test]
fn lines_an_earlier_lts_starter_made_history_are_not_read_as_the_attempts() {
    let ev = |name: &str, attempt: Option<u64>| {
        let mut more = serde_json::Map::new();
        if let Some(k) = attempt {
            more.insert("attempt".into(), k.into());
        }
        if name == "left" {
            more.insert("why".into(), "leave".into());
        }
        Event {
            event: name.into(),
            t: 0.0,
            by: None,
            more,
        }
    };
    let names = |lines: Vec<&Event>| lines.iter().map(|e| e.event.clone()).collect::<Vec<_>>();
    // Stopped as it waited, and started all the same, then stopped as a running run, then ended.
    let ran = [
        ev("held", None),
        ev("stopped", Some(1)),
        ev("running", Some(1)),
        ev("stopped", Some(1)),
        ev("ended", Some(1)),
    ];
    assert_eq!(
        names(super::attempt_lines(&ran, Some(1))),
        ["running", "stopped", "ended"]
    );
    assert_eq!(super::state_of(&ran), State::Stopped);
    // Stopped as it waited, its starter's `left`, and the stop written again: one stop.
    let left = [
        ev("held", None),
        ev("stopped", Some(1)),
        ev("left", Some(1)),
        ev("stopped", None),
    ];
    assert_eq!(names(super::in_force(&left)), ["held", "stopped"]);
    assert_eq!(super::state_of(&left), State::Stopped);
    // Cancelled, and started all the same: running, then retried and running again.
    let cancelled = [
        ev("held", None),
        ev("cancelled", None),
        ev("running", Some(1)),
        ev("stopped", Some(1)),
        ev("retried", Some(1)),
    ];
    assert_eq!(super::state_of(&cancelled[..3]), State::Running);
    assert!(
        super::in_force(&cancelled)
            .iter()
            .all(|e| e.event != "cancelled")
    );
    assert_eq!(super::state_of(&cancelled), State::Held);
}

/// A claim made by an lt before 1.1.1 has no `version`, and is read all the same, as an
/// earlier lt's.
#[test]
fn a_claim_without_a_version_is_read_as_an_earlier_lts() {
    let cl: super::drain::Claim = serde_json::from_str(
        r#"{"pid":1,"pid_start":2,"host":"h","t":0.0,"by":"drain:night","attempt":1}"#,
    )
    .unwrap();
    assert_eq!(cl.version, None);
    assert_eq!(cl.attempt, Some(1));
}

/// A claim is exclusive of itself, whatever was read before it: with a claim already in the
/// way, another is refused and the first is left as it was.
#[test]
fn a_claim_in_the_way_refuses_another() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("held/1")).unwrap();
    let claim = |pid| super::drain::Claim {
        pid,
        pid_start: None,
        host: "h".into(),
        t: 0.0,
        by: "hand".into(),
        attempt: None,
        log_from: None,
        version: None,
    };
    assert!(super::drain::take_claim(d.path(), 1, &claim(1)).unwrap());
    let first = std::fs::read_to_string(d.path().join("held/1/claim.json")).unwrap();
    assert!(!super::drain::take_claim(d.path(), 1, &claim(2)).unwrap());
    assert_eq!(
        std::fs::read_to_string(d.path().join("held/1/claim.json")).unwrap(),
        first
    );
}

/// The fold reads a run's state from its latest attempt: an `ended`, `stopped` or `group` of an
/// earlier attempt (below the latest `running`'s, or at or below one a `retried` or a `left`
/// that holds it again closed) is history, however late it lands. A line with no attempt (one
/// written before attempts were numbered) counts as current.
#[test]
fn a_late_line_of_an_earlier_attempt_is_history() {
    let ev = |name: &str, attempt: Option<u64>, why: Option<&str>| {
        let mut more = serde_json::Map::new();
        if let Some(k) = attempt {
            more.insert("attempt".into(), k.into());
        }
        if let Some(w) = why {
            more.insert("why".into(), w.into());
        }
        Event {
            event: name.into(),
            t: 0.0,
            by: None,
            more,
        }
    };
    let retried_and_going = [
        ev("held", None, None),
        ev("running", Some(1), None),
        ev("stopped", Some(1), None),
        ev("retried", Some(1), None),
        ev("running", Some(2), None),
    ];
    for late in ["ended", "stopped"] {
        let mut h = retried_and_going.to_vec();
        h.push(ev(late, Some(1), None));
        assert_eq!(
            super::state_of(&h),
            State::Running,
            "a late {late} of attempt 1"
        );
    }
    // Retried and not yet started again: the first attempt's late `ended` leaves it held.
    let s = super::state_of(&[
        ev("held", None, None),
        ev("running", Some(1), None),
        ev("stopped", Some(1), None),
        ev("retried", Some(1), None),
        ev("ended", Some(1), None),
    ]);
    assert_eq!(s, State::Held);
    // An attempt that failed before its command closed it: a later line of it is history.
    let s = super::state_of(&[
        ev("held", None, None),
        ev("left", Some(1), Some("failed")),
        ev("running", Some(2), None),
        ev("left", Some(1), Some("failed")),
    ]);
    assert_eq!(s, State::Running);
    // The current attempt's own lines count, and so does a line with no attempt.
    let mut h = retried_and_going.to_vec();
    h.push(ev("ended", Some(2), None));
    assert_eq!(super::state_of(&h), State::Ended);
    let s = super::state_of(&[
        ev("held", None, None),
        ev("running", None, None),
        ev("ended", None, None),
    ]);
    assert_eq!(s, State::Ended);
}
