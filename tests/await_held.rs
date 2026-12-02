// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt await` on runs held for later: a held run (`#N`) waited on through its window in every
//! mode, a window (`--window W`) to its opening and to its runs' end, and a run deferred by its
//! class, which named by its id, its kind or as the last will not run now (77) and says its
//! number. The clock is the tests' own, read from a file, so a drain and the waits read one time.

#![cfg(feature = "held")]

mod common;

use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use common::{MadeUp, Out, Project};

/// The window: from 00:05 to 08:30 each day, in UTC.
const NIGHT: &str = "[time]\nzone = \"UTC\"\n[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"08:30\"\nend_by = \"09:00\"\n";
/// A class of `ci` that defers its runs to the night.
const DEFER: &str =
    "[queue]\nenabled = true\n[queue.classes.heavy]\nkinds = [\"ci\"]\ndefer = \"night\"\n";
/// Before the window (the day the runs are held).
const BEFORE: &str = "2031-03-04T10:00:00Z";
/// Inside the night after.
const IN_NIGHT: &str = "2031-03-05T00:10:00Z";

/// A project with the night window, its file allowed, five runs of `ci` of a minute in its
/// record, and the clock read from a file set to `BEFORE`.
fn project(extra: &str) -> Project {
    let mut p = Project::new(Some(&format!("{NIGHT}{extra}")));
    for _ in 0..5 {
        p.made_up(MadeUp::kind("ci", 1.0));
    }
    p.ok(&["allow", "--yes"]);
    set_clock(&p, BEFORE);
    let v = format!("@{}", p.path().join("clock").display());
    for (k, val) in &mut p.env {
        if k == "LINEAR_TIME_TEST_NOW" {
            *val = v.clone();
        }
    }
    p
}

fn set_clock(p: &Project, at: &str) {
    std::fs::write(p.path().join("clock.new"), at).unwrap();
    std::fs::rename(p.path().join("clock.new"), p.path().join("clock")).unwrap();
}

/// `lt await ARGS` started and not waited on.
fn awaiting(p: &Project, args: &[&str]) -> Child {
    let mut all = vec!["await"];
    all.extend_from_slice(args);
    p.command(&all)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// A started `lt await`, waited on a minute at most.
fn finish(mut c: Child) -> Out {
    let t = Instant::now();
    while c.try_wait().unwrap().is_none() {
        if t.elapsed() > Duration::from_secs(60) {
            let _ = c.kill();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let o = c.wait_with_output().unwrap();
    Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn awaited(p: &Project, args: &[&str]) -> Out {
    finish(awaiting(p, args))
}

/// A run of `ci` held for the night, its command a short sleep.
fn hold(p: &Project) {
    p.ok(&["queue", "hold", "--for", "a test", "ci", "--", "sleep", "1"]);
}

/// A held run is waited on through its window: before it opens, any wait ends at `--max`
/// saying it is held for the window; once drained, `--until started` wakes at its start and a
/// wait on it says it ended.
#[test]
fn a_held_run_is_waited_on_through_its_window() {
    let p = project("");
    hold(&p);
    let mut wrong = vec![];
    for until in ["estimate", "ended", "started"] {
        let out = awaited(&p, &["--until", until, "--max", "2s", "#1"]);
        if out.code != 124
            || !out
                .stdout
                .starts_with("the wait's maximum passed: #1 ci held for the window night")
        {
            wrong.push(format!(
                "{until} before: {} {}{}",
                out.code, out.stdout, out.stderr
            ));
        }
    }
    set_clock(&p, IN_NIGHT);
    let started = awaiting(&p, &["--until", "started", "#1"]);
    std::thread::sleep(Duration::from_secs(1));
    let drain = p.run(&["queue", "drain"], None);
    if drain.code != 0 {
        wrong.push(format!("drain: {} {}", drain.code, drain.stderr));
    }
    let out = finish(started);
    if out.code != 0 || !out.stdout.starts_with("started: #1 ci") {
        wrong.push(format!(
            "started: {} {}{}",
            out.code, out.stdout, out.stderr
        ));
    }
    let out = awaited(&p, &["#1"]);
    if out.code != 0 || !out.stdout.starts_with("ended: #1 ci") || !out.stdout.contains("exit 0") {
        wrong.push(format!("ended: {} {}{}", out.code, out.stdout, out.stderr));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A held run cancelled will not run: 77, said so. A number that is no held run is not found.
#[test]
fn a_cancelled_held_run_will_not_run() {
    let p = project("");
    hold(&p);
    p.ok(&["queue", "cancel", "1"]);
    let out = awaited(&p, &["#1"]);
    assert_eq!(out.code, 77, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout.starts_with("never ran: #1 ci was cancelled"),
        "{}",
        out.stdout
    );
    let out = awaited(&p, &["#9"]);
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
}

/// A run its class deferred, named by its id, its kind or as the last, will not run now: 77,
/// its line naming its number and window, whatever `--until` asks. Only `#N` waits through
/// the window.
#[test]
fn a_deferred_run_is_77_naming_its_number() {
    let p = project(DEFER);
    let out = p.run(&["run", "ci", "--", "true"], None);
    assert_eq!(out.code, 77, "{}{}", out.stdout, out.stderr);
    let run: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(p.state_dir().join("held/1/run.json")).unwrap(),
    )
    .unwrap();
    let id = run["deferred"]["run"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(id.len(), 12, "the deferral keeps its run's id: {run}");
    let mut wrong = vec![];
    for args in [
        vec![id.as_str()],
        vec!["ci"],
        vec![],
        vec!["--until", "started", id.as_str()],
    ] {
        let out = awaited(&p, &args);
        if out.code != 77
            || !out.stdout.contains("deferred to the window night as #1")
            || !out.stdout.contains(&id)
        {
            wrong.push(format!(
                "{args:?}: {} {}{}",
                out.code, out.stdout, out.stderr
            ));
        }
    }
    let out = awaited(&p, &["--max", "2s", "#1"]);
    if out.code != 124 {
        wrong.push(format!("#1: {} {}", out.code, out.stdout));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A window: `--until started` wakes at its opening; `--until ended` when its runs are over;
/// one not set is not found; before it opens, `--max` ends the wait.
#[test]
fn a_window_to_its_opening_and_its_runs_end() {
    let p = project("");
    hold(&p);
    let mut wrong = vec![];
    let out = awaited(
        &p,
        &["--window", "night", "--until", "started", "--max", "2s"],
    );
    if out.code != 124 || !out.stdout.contains("the window night") {
        wrong.push(format!("before: {} {}{}", out.code, out.stdout, out.stderr));
    }
    let opened = awaiting(&p, &["--window", "night", "--until", "started"]);
    std::thread::sleep(Duration::from_secs(1));
    set_clock(&p, IN_NIGHT);
    let out = finish(opened);
    if out.code != 0 || !out.stdout.starts_with("opened: the window night") {
        wrong.push(format!("opened: {} {}{}", out.code, out.stdout, out.stderr));
    }
    let over = awaiting(&p, &["--window", "night", "--until", "ended"]);
    std::thread::sleep(Duration::from_secs(1));
    let _ = p.run(&["queue", "drain"], None);
    let out = finish(over);
    if out.code != 0 || !out.stdout.starts_with("over: the window night") {
        wrong.push(format!("over: {} {}{}", out.code, out.stdout, out.stderr));
    }
    let out = awaited(&p, &["--window", "day"]);
    if out.code != 2 {
        wrong.push(format!(
            "no window: {} {}{}",
            out.code, out.stdout, out.stderr
        ));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// ------------------------------------------------------------------ what review found

/// Past the night's `until`.
const PAST_UNTIL: &str = "2031-03-05T09:00:00Z";

fn events(p: &Project, n: u32) -> Vec<serde_json::Value> {
    std::fs::read_to_string(p.state_dir().join(format!("held/{n}/events.jsonl")))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let t = Instant::now();
    while !ready() {
        assert!(t.elapsed() < Duration::from_secs(60), "never: {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// A held run's attempt is its own start line's, matched by its starter, never by time: a
/// retry begun within the minute of a quick failure, its start line not yet kept, is going,
/// not the first attempt ended.
#[test]
fn a_retry_begun_is_not_its_first_attempt_ended() {
    let p = project("");
    p.ok(&[
        "queue", "hold", "--for", "a test", "ci", "--", "sh", "-c", "exit 3",
    ]);
    set_clock(&p, IN_NIGHT);
    let _ = p.run(&["queue", "drain"], None);
    p.ok(&["queue", "retry", "1"]);
    // Its second attempt begun by a starter that has not yet kept its start line.
    let path = p.state_dir().join("held/1/events.jsonl");
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str(&format!(
        "{}\n",
        serde_json::json!({"event": "running", "t": 1_930_435_830.0, "by": "drain:night",
            "pid": 999_999, "attempt": 2})
    ));
    std::fs::write(&path, text).unwrap();
    let mut wrong = vec![];
    let out = awaited(&p, &["--until", "ended", "--max", "2s", "#1"]);
    if out.code != 124 {
        wrong.push(format!("ended: {} {}", out.code, out.stdout));
    }
    let out = awaited(&p, &["--until", "started", "#1"]);
    if out.code != 0 || !out.stdout.starts_with("started: #1") || out.stdout.contains("ended") {
        wrong.push(format!("started: {} {}", out.code, out.stdout));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A held run being stopped (`cancel --running`) is going until its attempt is over: a wait
/// to its end wakes only once its command's group has gone.
#[test]
fn a_run_being_stopped_is_going_until_its_attempt_is_over() {
    let p = project("[timer]\nstop_grace = 6\n");
    p.ok(&[
        "queue",
        "hold",
        "--for",
        "a test",
        "ci",
        "--",
        "sh",
        "-c",
        "trap '' TERM; i=0; while [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done",
    ]);
    set_clock(&p, IN_NIGHT);
    let drain = p
        .command(&["queue", "drain"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    until("its group", || {
        events(&p, 1).iter().any(|e| e["event"] == "group")
    });
    let g = events(&p, 1)
        .iter()
        .find(|e| e["event"] == "group")
        .and_then(|e| Some((e["pgid"].as_i64()?, e["pgid_start"].as_u64())))
        .unwrap();
    let cancel = p
        .command(&["queue", "cancel", "1", "--running"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    until("its stop", || {
        events(&p, 1).iter().any(|e| e["event"] == "stopped")
    });
    let out = awaited(&p, &["--until", "ended", "#1"]);
    let lives = linear_time::fsutil::group_lives(g.0, g.1);
    let _ = finish(cancel);
    let _ = finish(drain);
    assert!(!lives, "woke with its group alive: {}", out.stdout);
    assert!(out.stdout.starts_with("stopped: #1"), "{}", out.stdout);
}

/// `lt await` keeps no estimate model: a held run's plan, read from a record with sizes,
/// leaves none in the cache.
#[test]
fn awaiting_a_held_run_keeps_no_model() {
    let p = project(DEFER);
    for _ in 0..3 {
        p.made_up(MadeUp {
            units: Some(4.0),
            ..MadeUp::kind("ci", 2.0)
        });
    }
    // Held by its class's deferral, which keeps its units.
    assert_eq!(
        p.run(&["run", "ci", "--units", "4", "--", "true"], None)
            .code,
        77
    );
    let model = p
        .path()
        .join(".user-cache/linear-time/projects")
        .join(p.state_dir().file_name().unwrap())
        .join("model.json");
    let _ = std::fs::remove_file(&model);
    let _ = awaited(&p, &["--max", "1s", "#1"]);
    assert!(!model.exists(), "lt await kept a model");
}

/// A window that can never open (held runs turned off) is refused at once; an opening that
/// closed with its runs still held, none run, wakes a wait to its end with 77, saying how many
/// stay held.
#[test]
fn a_window_never_opening_or_closed_unrun() {
    let off = project("[queue.held]\nenabled = false\n");
    let t = Instant::now();
    let out = awaited(&off, &["--window", "night"]);
    let mut wrong = vec![];
    if out.code != 2 || t.elapsed() > Duration::from_secs(10) {
        wrong.push(format!("off: {} {}{}", out.code, out.stdout, out.stderr));
    }
    let p = project("");
    hold(&p);
    set_clock(&p, IN_NIGHT);
    let waiting = awaiting(&p, &["--window", "night", "--until", "ended"]);
    std::thread::sleep(Duration::from_secs(2));
    set_clock(&p, PAST_UNTIL);
    let out = finish(waiting);
    if out.code != 77 || !out.stdout.contains("1 still held") {
        wrong.push(format!("closed: {} {}{}", out.code, out.stdout, out.stderr));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A deferred run's own id follows its held run in every state: once drained, `lt await ID`
/// says how it ended, naming both.
#[test]
fn a_deferred_runs_id_follows_its_held_run() {
    let p = project(DEFER);
    assert_eq!(p.run(&["run", "ci", "--", "true"], None).code, 77);
    let run: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(p.state_dir().join("held/1/run.json")).unwrap(),
    )
    .unwrap();
    let id = run["deferred"]["run"].as_str().unwrap().to_string();
    set_clock(&p, IN_NIGHT);
    let _ = p.run(&["queue", "drain"], None);
    let out = awaited(&p, &[&id]);
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout.starts_with("ended: #1 ci") && out.stdout.contains(&id),
        "{}",
        out.stdout
    );
}
