// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt await`: a run named by its id, its kind or as the last started here, waited on until it
//! ends, reaches its estimate or starts, and why it woke said in a line and by the exit. The
//! runs are real `lt run`s of `sleep`; the estimates are made-up records; the clock is the
//! tests' own, moved through a file where a test needs time to pass.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{MadeUp, Out, Project};
use linear_time::queue::Ticket;

const QUEUE: &str = "[queue]\npoll = \"0.05 s\"\nage_step = \"0 s\"\n\
    [queue.classes.heavy]\nkinds = [\"ci\"]\nat_once = 1\n";

fn project(extra: &str) -> Project {
    Project::new(Some(&format!("[time]\nzone = \"UTC\"\n{extra}")))
}

/// A project with a queue whose class `heavy` takes `ci` one at a time, its file allowed.
fn queued(extra: &str) -> Project {
    let p = project(&format!("{QUEUE}{extra}"));
    p.ok(&["allow", "--yes"]);
    p
}

/// The tests' clock read from a file in the project, set to `at`; its value for
/// `LINEAR_TIME_TEST_NOW`.
fn clock_file(p: &mut Project, at: &str) {
    set_clock(p, at);
    let v = format!("@{}", p.path().join("clock").display());
    for (k, val) in &mut p.env {
        if k == "LINEAR_TIME_TEST_NOW" {
            *val = v.clone();
        }
    }
}

fn set_clock(p: &Project, at: &str) {
    std::fs::write(p.path().join("clock.new"), at).unwrap();
    std::fs::rename(p.path().join("clock.new"), p.path().join("clock")).unwrap();
}

/// Waits for `what`, at most a minute (a debug lt on a loaded machine is slow to start).
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let t = Instant::now();
    while !done() {
        assert!(t.elapsed() < Duration::from_secs(60), "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A run going through `lt run`, ended (its group killed, its lt reaped) when dropped.
struct Going {
    child: Child,
    id: String,
}

impl Going {
    fn group(&self, p: &Project) -> Option<i64> {
        p.lines("starts")
            .iter()
            .find(|l| l["event"] == "group" && l["id"] == self.id.as_str())
            .and_then(|l| l["pgid"].as_i64())
    }
}

impl Drop for Going {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Kills a process group outright.
fn kill_group(g: i64) {
    let _ = Command::new("kill")
        .args(["-KILL", "--", &format!("-{g}")])
        .status();
}

/// `lt ARGS` started in `p`, and the run it begins once its start line is kept: the latest start
/// of `kind` there.
fn start(p: &Project, kind: &str, args: &[&str]) -> Going {
    start_in(p, &p.state_dir(), kind, args)
}

/// As `start`, its start lines read from the checkout's state `state`.
fn start_in(p: &Project, state: &Path, kind: &str, args: &[&str]) -> Going {
    let starts_of = |_: &Project, kind: &str| starts_in(state, kind);
    let before = starts_of(p, kind).len();
    let child = p
        .command(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    until("the run's start line", || starts_of(p, kind).len() > before);
    let s = starts_of(p, kind).pop().unwrap();
    Going {
        child,
        id: s["id"].as_str().unwrap().to_string(),
    }
}

fn starts_of(p: &Project, kind: &str) -> Vec<serde_json::Value> {
    starts_in(&p.state_dir(), kind)
}

/// The start lines of `kind` in a checkout's state.
fn starts_in(state: &Path, kind: &str) -> Vec<serde_json::Value> {
    let Ok(rd) = std::fs::read_dir(state.join("runs")) else {
        return vec![];
    };
    let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    paths.sort();
    paths
        .iter()
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("starts-"))
        })
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .flat_map(|t| {
            t.lines()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .collect::<Vec<_>>()
        })
        .filter(|l| l["event"] == "start" && l["kind"] == kind)
        .collect()
}

/// `lt await ARGS`, and how long it took.
fn awaited(p: &Project, args: &[&str]) -> (Out, Duration) {
    let mut all = vec!["await"];
    all.extend_from_slice(args);
    let t = Instant::now();
    let out = p.run(&all, None);
    (out, t.elapsed())
}

/// Three runs of `kind` kept, taking these minutes.
fn record(p: &Project, kind: &'static str, minutes: &[f64]) {
    for (i, m) in minutes.iter().enumerate() {
        p.made_up(MadeUp {
            t1: Some(1_930_380_000.0 + i as f64 * 600.0),
            ..MadeUp::kind(kind, *m)
        });
    }
}

// ------------------------------------------------------------------ waking

/// In the default mode, a run that ends before its estimate wakes the
/// wait then, not at the estimate.
#[test]
fn a_run_that_ends_before_its_estimate_wakes_the_wait_then() {
    let p = project("");
    record(&p, "k", &[10.0, 10.0, 10.0]);
    let r = start(&p, "k", &["run", "k", "--", "sleep", "2"]);
    let (out, took) = awaited(&p, &["k"]);
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout.starts_with(&format!("ended: k ({}", &r.id[..8])),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("exit 0"), "{}", out.stdout);
    assert!(took < Duration::from_secs(15), "took {took:?}");
}

/// `--until ended` waits for the end and says the run's own exit; the exit is 0 whatever the
/// run's, and `--status` passes the run's own through.
#[test]
fn ended_says_the_runs_exit_and_status_passes_it_through() {
    let p = project("");
    let r = start(&p, "k", &["run", "k", "--", "sh", "-c", "sleep 1; exit 3"]);
    let (out, _) = awaited(&p, &["--until", "ended", &r.id]);
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(out.stdout.contains("exit 3"), "{}", out.stdout);
    let (out, _) = awaited(&p, &["--until", "ended", "--status", &r.id]);
    assert_eq!(out.code, 3, "{}{}", out.stdout, out.stderr);
    let (out, _) = awaited(&p, &["--json", &r.id]);
    let v: serde_json::Value = serde_json::from_str(out.stdout.trim()).unwrap();
    assert_eq!(v["why"], "ended", "{v}");
    assert_eq!(v["exit"], 0, "{v}");
    assert_eq!(v["runs"][0]["id"], r.id.as_str(), "{v}");
    assert_eq!(v["runs"][0]["exit"], 3, "{v}");
    assert_eq!(v["runs"][0]["state"], "ended", "{v}");
}

/// Past its estimate and still going: 75, with a fresh estimate of what is left and what it
/// rests on; past every run before, no number.
#[test]
fn a_run_past_its_estimate_wakes_with_what_is_left() {
    let mut p = project("");
    clock_file(&mut p, "2031-03-04T10:00:00Z");
    record(&p, "k", &[1.0, 3.0, 6.0]);
    let r = start(&p, "k", &["run", "k", "--", "sleep", "60"]);
    set_clock(&p, "2031-03-04T10:04:00Z");
    let (out, took) = awaited(&p, &[&r.id]);
    assert_eq!(out.code, 75, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout
            .starts_with(&format!("still going: k ({}", &r.id[..8])),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout
            .contains("about 2 min left, by 1 of its 3 runs that took longer"),
        "{}",
        out.stdout
    );
    assert!(took < Duration::from_secs(15), "took {took:?}");
    set_clock(&p, "2031-03-04T10:20:00Z");
    let (out, _) = awaited(&p, &[&r.id]);
    assert_eq!(out.code, 75, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout
            .contains("longer than any of its 3 runs before; nothing to say what is left"),
        "{}",
        out.stdout
    );
}

/// `--past` moves the estimate's wake, by a duration or a share of the estimate.
#[test]
fn past_goes_on_past_the_estimate() {
    let mut p = project("");
    clock_file(&mut p, "2031-03-04T10:00:00Z");
    record(&p, "k", &[3.0, 3.0, 3.0]);
    let r = start(&p, "k", &["run", "k", "--", "sleep", "60"]);
    set_clock(&p, "2031-03-04T10:04:00Z");
    let mut wrong = vec![];
    for (past, code) in [("2 min", 124), ("50%", 124), ("20%", 75), ("30s", 75)] {
        let (out, _) = awaited(&p, &["--past", past, "--max", "2s", &r.id]);
        if out.code != code {
            wrong.push(format!("--past {past}: {} {}", out.code, out.stdout));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `--max` ends any wait, whatever the mode.
#[test]
fn max_ends_any_wait() {
    let p = project("");
    let r = start(&p, "k", &["run", "k", "--", "sleep", "60"]);
    let (out, took) = awaited(&p, &["--until", "ended", "--max", "2s", &r.id]);
    assert_eq!(out.code, 124, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout
            .starts_with(&format!("the wait's maximum passed: k ({}", &r.id[..8])),
        "{}",
        out.stdout
    );
    assert!(took < Duration::from_secs(12), "took {took:?}");
}

/// `[await] max` is the default `--max`; a project's file shortening it needs no allowing.
#[test]
fn the_configurations_max_is_the_default() {
    let p = project("[await]\nmax = \"1 s\"\n");
    let r = start(&p, "k", &["run", "k", "--", "sleep", "60"]);
    let (out, took) = awaited(&p, &["--until", "ended", &r.id]);
    assert_eq!(out.code, 124, "{}{}", out.stdout, out.stderr);
    assert!(took < Duration::from_secs(12), "took {took:?}");
}

/// Words that cannot be read are 2, and nothing is waited.
#[test]
fn words_that_cannot_be_read_are_two() {
    let p = project("");
    let r = start(&p, "k", &["run", "k", "--", "sleep", "60"]);
    let mut wrong = vec![];
    for args in [
        vec!["--max", "soon", r.id.as_str()],
        vec!["--past", "much", r.id.as_str()],
        vec!["--past", "-5%", r.id.as_str()],
    ] {
        let (out, took) = awaited(&p, &args);
        if out.code != 2 || took > Duration::from_secs(5) || !out.stdout.is_empty() {
            wrong.push(format!("{args:?}: {} {:?}", out.code, out.stderr));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// ------------------------------------------------------------------ naming a run

/// Named by nothing (or `--last`): the last run started here, whatever its state.
#[test]
fn nothing_named_is_the_last_run_started_here() {
    let p = project("");
    let (out, _) = awaited(&p, &[]);
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert!(out.stdout.starts_with("not found"), "{}", out.stdout);
    p.ok(&["run", "a", "--", "true"]);
    p.run(&["run", "b", "--", "sh", "-c", "exit 5"], None);
    let id = starts_of(&p, "b")[0]["id"].as_str().unwrap().to_string();
    for args in [vec![], vec!["--last"]] {
        let (out, _) = awaited(&p, &args);
        assert_eq!(out.code, 0, "{args:?}: {}{}", out.stdout, out.stderr);
        assert!(
            out.stdout.starts_with(&format!("ended: b ({}", &id[..8])),
            "{args:?}: {}",
            out.stdout
        );
        assert!(out.stdout.contains("exit 5"), "{}", out.stdout);
    }
}

/// A kind with nothing going or waiting is not found (its run that ended is not woken on), and
/// the line names that run so the caller can await it by id.
#[test]
fn a_kind_with_nothing_going_is_not_found_and_names_its_last() {
    let p = project("");
    p.ok(&["run", "k", "--", "true"]);
    let id = starts_of(&p, "k")[0]["id"].as_str().unwrap().to_string();
    let (out, _) = awaited(&p, &["k"]);
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert!(out.stdout.starts_with("not found: "), "{}", out.stdout);
    assert!(out.stdout.contains(&id), "{}", out.stdout);
    let (out, _) = awaited(&p, &["never-ran"]);
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
}

/// A run of another checkout of the same user is found by its id, never by its kind.
#[test]
fn another_checkouts_run_is_found_by_id_alone() {
    let a = project("");
    let mut b = Project::new_in(&a.path(), Some("[time]\nzone = \"UTC\"\n"));
    b.env = a.env.clone();
    // B's state is under A's directories, as the user's one state holds every checkout's.
    let state = linear_time::state::project_dir_in(&a.path().join(".user-state"), &b.path());
    let r = start_in(&b, &state, "k", &["run", "k", "--", "sleep", "3"]);
    let (out, _) = awaited(&a, &["k"]);
    assert_eq!(out.code, 2, "by kind: {}{}", out.stdout, out.stderr);
    let (out, _) = awaited(&a, &["--until", "ended", &r.id[..6]]);
    assert_eq!(out.code, 0, "by id: {}{}", out.stdout, out.stderr);
    assert!(out.stdout.starts_with("ended: k ("), "{}", out.stdout);
}

/// A beginning of an id that names two runs names both, and waits on neither.
#[test]
fn a_beginning_naming_two_runs_is_refused() {
    let p = project("");
    p.ok(&["run", "x", "--", "true"]);
    let mut sleeper = Command::new("sleep").arg("60").spawn().unwrap();
    let pid = sleeper.id();
    let started = linear_time::fsutil::process_started(pid);
    let file = p.state_dir().join("runs/starts-test-machine-2031-03.jsonl");
    for id in ["abcd00000001", "abcd00000002"] {
        let line = serde_json::json!({"event": "start", "id": id, "kind": "k", "sig": "k",
            "pid": pid, "pid_start": started, "host": linear_time::fsutil::hostname(),
            "t0": 1_930_384_800.0, "machine": "test-machine"});
        linear_time::fsutil::append_line(&file, &line.to_string()).unwrap();
    }
    let (out, took) = awaited(&p, &["abcd"]);
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    let said = format!("{}{}", out.stdout, out.stderr);
    assert!(
        said.contains("abcd00000001") && said.contains("abcd00000002"),
        "{said}"
    );
    assert!(took < Duration::from_secs(5), "took {took:?}");
    let (out, _) = awaited(&p, &["--until", "ended", "--max", "1s", "abcd00000002"]);
    assert_eq!(out.code, 124, "{}{}", out.stdout, out.stderr);
    let _ = sleeper.kill();
    let _ = sleeper.wait();
}

// ------------------------------------------------------------------ several runs

/// `--any` wakes at the first to end, naming it; `--all` when each has, saying each.
#[test]
fn several_runs_any_and_all() {
    let p = project("");
    let a = start(&p, "a", &["run", "a", "--", "sleep", "1"]);
    let b = start(&p, "b", &["run", "b", "--", "sleep", "5"]);
    let (out, took) = awaited(&p, &["--until", "ended", &a.id, &b.id]);
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(out.stdout.lines().count(), 1, "{}", out.stdout);
    assert!(out.stdout.starts_with("ended: a ("), "{}", out.stdout);
    assert!(took < Duration::from_secs(4), "took {took:?}");
    let (out, _) = awaited(&p, &["--until", "ended", "--all", &a.id, &b.id]);
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(lines.len(), 2, "{}", out.stdout);
    assert!(
        lines.iter().any(|l| l.starts_with("ended: b (")),
        "{}",
        out.stdout
    );
    let (out, _) = awaited(&p, &["--json", "--all", &a.id, &b.id]);
    let v: serde_json::Value = serde_json::from_str(out.stdout.trim()).unwrap();
    assert_eq!(v["runs"].as_array().map(Vec::len), Some(2), "{v}");
    // One of several not found: 2 at once, nothing waited.
    let (out, took) = awaited(&p, &["--until", "ended", &a.id, "nothing-of-the-kind"]);
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert!(took < Duration::from_secs(5), "took {took:?}");
}

// ------------------------------------------------------------------ runs that end otherwise

/// A run whose lt was killed outright with nothing of its command left is lost: 0, or 1 under
/// `--status`, and said so.
#[test]
fn a_lost_run_is_said_lost() {
    let p = project("");
    let mut r = start(&p, "k", &["run", "k", "--", "sleep", "60"]);
    until("its group", || r.group(&p).is_some());
    // Its lt first (killed outright and reaped), so it cannot keep the end of its command;
    // then what the command left.
    let _ = r.child.kill();
    let _ = r.child.wait();
    kill_group(r.group(&p).unwrap());
    let (out, _) = awaited(&p, &["--until", "ended", "--max", "20s", &r.id]);
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout.starts_with(&format!("lost: k ({}", &r.id[..8])),
        "{}",
        out.stdout
    );
    let (out, _) = awaited(&p, &["--status", "--max", "20s", &r.id]);
    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
}

/// A run whose lt was killed while its command still runs is still going, not lost.
#[test]
fn a_run_whose_command_outlives_its_lt_is_still_going() {
    let p = project("");
    let mut r = start(&p, "k", &["run", "k", "--", "sleep", "60"]);
    until("its group", || r.group(&p).is_some());
    let g = r.group(&p).unwrap();
    // Its lt killed outright and reaped (a process not yet reaped still answers to its pid).
    let _ = r.child.kill();
    let _ = r.child.wait();
    let (out, _) = awaited(&p, &["--until", "ended", "--max", "2s", &r.id]);
    kill_group(g);
    assert_eq!(out.code, 124, "{}{}", out.stdout, out.stderr);
}

// ------------------------------------------------------------------ the queue

fn queue_dir(p: &Project) -> PathBuf {
    p.path().join(".user-state/linear-time/queue")
}

/// A running ticket of `class` for a `sleep` of the test's own, which holds the class until it
/// is killed.
fn hold(p: &Project, class: &str) -> Child {
    let child = Command::new("sleep").arg("60").spawn().unwrap();
    let dir = queue_dir(p);
    std::fs::create_dir_all(&dir).unwrap();
    let t = Ticket {
        id: format!("{:024}-{}", 1, child.id()),
        pid: child.id(),
        host: linear_time::fsutil::hostname(),
        class: class.into(),
        label: "holder".into(),
        expected: Some(20.0),
        came: 1_930_384_800.0,
        started: Some(1_930_384_800.0),
        exclusive: false,
        priority: 0,
        group: None,
        tier: String::new(),
        arrived: 0.0,
        cwd: String::new(),
        fit: None,
        fit_note: String::new(),
        auto: false,
        parent: 0,
        session: 0,
        uid: 0,
        pid_start: linear_time::fsutil::process_started(child.id()).unwrap_or(0),
        pgid: None,
        pgid_start: None,
        background: false,
        load_share: None,
        run: None,
        root: None,
        borrowed: None,
    };
    std::fs::write(
        dir.join(format!("{}.json", t.id)),
        serde_json::to_string(&t).unwrap(),
    )
    .unwrap();
    child
}

/// The tickets in the queue that are not the holder's. Only a ticket's own file is read
/// (`*.json`, as lt reads them): it is written beside, under a temporary name, and synced to disk
/// before it takes its name, and until then it is no ticket `lt await` can find.
fn waiting(p: &Project) -> Vec<serde_json::Value> {
    let Ok(rd) = std::fs::read_dir(queue_dir(p)) else {
        return vec![];
    };
    rd.flatten()
        .map(|e| e.path())
        .filter(|f| f.extension().is_some_and(|x| x == "json"))
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .filter_map(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .filter(|t| t["label"] != "holder")
        .collect()
}

/// `lt run --queue ci` started behind a holder, waiting; its standard error to `err`.
fn wait_behind(p: &Project, err: &Path) -> Child {
    let c = p
        .command(&["run", "ci", "--queue", "--", "true"])
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(err).unwrap())
        .spawn()
        .unwrap();
    until("its ticket", || !waiting(p).is_empty());
    c
}

/// A run taken out of the queue unrun: 77, said with why, found by its kind while it waited.
#[test]
fn a_run_that_leaves_the_queue_unrun_is_77() {
    let p = queued("");
    let mut holder = hold(&p, "heavy");
    let mut run = wait_behind(&p, &p.path().join("err"));
    let waiter = p
        .command(&["await", "ci", "--until", "ended"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(1));
    p.ok(&["queue", "leave", "--pid", &run.id().to_string()]);
    let out = waiter.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(77), "{stdout}");
    assert!(stdout.starts_with("never ran: ci ("), "{stdout}");
    assert!(stdout.contains("left the queue (leave)"), "{stdout}");
    let _ = run.wait();
    let left: Vec<_> = p
        .lines("starts")
        .into_iter()
        .filter(|l| l["event"] == "left")
        .collect();
    assert!(
        left.iter().all(|l| l["id"].as_str().is_some()),
        "a left line names its run: {left:?}"
    );
    let _ = holder.kill();
    let _ = holder.wait();
}

/// `--until started` wakes as a waiting run leaves the queue and starts.
#[test]
fn started_wakes_when_a_waiting_run_starts() {
    let p = queued("");
    let mut holder = hold(&p, "heavy");
    let mut run = wait_behind(&p, &p.path().join("err"));
    let waiter = p
        .command(&["await", "--until", "started"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let _ = holder.kill();
    let _ = holder.wait();
    let out = waiter.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.starts_with("started: ci ("), "{stdout}");
    let _ = run.wait();
}

/// A run's id is said where a caller can read it: at the end of `lt run`'s first line (its
/// waiting line where it waits), on its ticket and in `lt queue`.
#[test]
fn a_runs_id_is_said_by_lt_run_and_lt_queue() {
    let p = queued("");
    let out = p.run(&["run", "k", "--", "true"], None);
    let id = p.lines("runs")[0]["id"].as_str().unwrap().to_string();
    let first = out.stdout.lines().next().unwrap_or_default().to_string();
    assert!(first.ends_with(&format!("(run {id})")), "{first}");
    let mut holder = hold(&p, "heavy");
    let err = p.path().join("err");
    let mut run = wait_behind(&p, &err);
    let t = waiting(&p).pop().unwrap();
    let wid = t["run"].as_str().unwrap_or_default().to_string();
    assert_eq!(wid.len(), 12, "{t}");
    assert_eq!(t["root"], p.path().display().to_string(), "{t}");
    let shown = p.ok(&["queue"]);
    assert!(shown.contains(&format!("run {wid}")), "{shown}");
    until("its waiting line", || {
        std::fs::read_to_string(&err).is_ok_and(|s| !s.is_empty())
    });
    let said = std::fs::read_to_string(&err).unwrap();
    assert!(
        said.lines()
            .next()
            .is_some_and(|l| l.ends_with(&format!("(run {wid})"))),
        "{said}"
    );
    let _ = holder.kill();
    let _ = holder.wait();
    let _ = run.wait();
}

/// Every run's end is kept beside its start, with its exit.
#[test]
fn a_runs_end_is_kept_beside_its_start() {
    let p = project("");
    assert_eq!(
        p.run(&["run", "k", "--", "sh", "-c", "exit 4"], None).code,
        4
    );
    let id = starts_of(&p, "k")[0]["id"].as_str().unwrap().to_string();
    let end = p
        .lines("starts")
        .into_iter()
        .find(|l| l["event"] == "end" && l["id"] == id.as_str());
    let end = end.expect("an end line");
    assert_eq!(end["exit"], 4, "{end}");
    assert!(end["t1"].as_f64().is_some(), "{end}");
}

/// `lt await` writes nothing: the user's state, the record and the caches are as they were.
#[test]
fn awaiting_writes_nothing() {
    let p = project("");
    record(&p, "k", &[1.0, 2.0, 3.0]);
    p.ok(&["run", "k", "--", "true"]);
    let id = starts_of(&p, "k")[0]["id"].as_str().unwrap().to_string();
    let before = files(&p.path());
    for args in [
        vec![id.as_str()],
        vec![],
        vec!["k"],
        vec!["--json", "--all", id.as_str()],
    ] {
        let _ = awaited(&p, &args);
    }
    assert_eq!(files(&p.path()), before);
}

/// Every file under `dir`, with its length and modification time.
fn files(dir: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    let mut out = vec![];
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let m = e.metadata().unwrap();
            if m.is_dir() {
                todo.push(e.path());
            } else {
                out.push((e.path(), m.len(), m.modified().unwrap()));
            }
        }
    }
    out.sort();
    out
}

// ------------------------------------------------------------------ what review found

/// A line kept by hand in `p`'s start lines, as `lt run` keeps one.
fn start_line(p: &Project, line: &serde_json::Value) {
    let file = p.state_dir().join("runs/starts-test-machine-2031-03.jsonl");
    linear_time::fsutil::append_line(&file, &line.to_string()).unwrap();
}

/// A name that is both a kind known here and the beginning of a run's id is refused, naming
/// both; `--kind` and `--id` say which it is.
#[test]
fn a_name_that_is_both_a_kind_and_an_ids_beginning_is_refused() {
    let p = project("");
    p.ok(&["run", "first", "--", "true"]);
    let id = starts_of(&p, "first")[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let kind = id[..6].to_string();
    let r = start(&p, &kind, &["run", &kind, "--", "sleep", "3"]);
    let (out, took) = awaited(&p, &[&kind]);
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    let said = format!("{}{}", out.stdout, out.stderr);
    assert!(
        said.contains(&id) && said.contains("--kind") && said.contains("--id"),
        "{said}"
    );
    assert!(took < Duration::from_secs(5), "took {took:?}");
    let (out, _) = awaited(&p, &["--until", "ended", "--kind", &kind]);
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout.starts_with(&format!("ended: {kind} ({})", r.id)),
        "{}",
        out.stdout
    );
    let (out, _) = awaited(&p, &["--id", &kind]);
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout.starts_with(&format!("ended: first ({id})")),
        "{}",
        out.stdout
    );
}

/// A run's lt is known by its pid and its start together: a start line, or a waiting ticket,
/// whose pid is alive but was another process's start is no run going or waiting, and is lost.
#[test]
fn a_pid_taken_by_another_process_is_not_the_run() {
    let p = project("");
    p.ok(&["run", "x", "--", "true"]);
    let mut sleeper = Command::new("sleep").arg("60").spawn().unwrap();
    let pid = sleeper.id();
    let not_its_own = linear_time::fsutil::process_started(pid).unwrap() + 1_000_000;
    start_line(
        &p,
        &serde_json::json!({"event": "start", "id": "feedface0001", "kind": "k", "sig": "k",
            "pid": pid, "pid_start": not_its_own, "host": linear_time::fsutil::hostname(),
            "t0": 1_930_384_800.0, "machine": "test-machine"}),
    );
    let mut wrong = vec![];
    let (out, took) = awaited(&p, &["--until", "ended", "--max", "20s", "feedface0001"]);
    if out.code != 0 || !out.stdout.starts_with("lost: k (feedface0001)") || took.as_secs() > 10 {
        wrong.push(format!("start line: {} {} {took:?}", out.code, out.stdout));
    }
    let (out, _) = awaited(&p, &["--max", "20s", "k"]);
    if out.code != 2 {
        wrong.push(format!("by kind: {} {}", out.code, out.stdout));
    }
    let mut t: Ticket = serde_json::from_str(&format!(
        r#"{{"id": "{:024}-{pid}", "pid": {pid}, "host": "{}", "class": "default", "label": "w",
            "came": 1930384800.0, "pid_start": {not_its_own}, "run": "feedface0002", "root": "{}"}}"#,
        2,
        linear_time::fsutil::hostname(),
        p.path().display()
    ))
    .unwrap();
    t.started = None;
    let dir = queue_dir(&p);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{}.json", t.id)),
        serde_json::to_string(&t).unwrap(),
    )
    .unwrap();
    let (out, took) = awaited(&p, &["--until", "ended", "--max", "20s", "feedface0002"]);
    if out.code != 0 || !out.stdout.starts_with("lost: w (feedface0002)") || took.as_secs() > 10 {
        wrong.push(format!("ticket: {} {} {took:?}", out.code, out.stdout));
    }
    let _ = sleeper.kill();
    let _ = sleeper.wait();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A `--max` or `--past` too large for a wait, or an `[await] max` so, is refused in lt's
/// words, exit 2: never a panic.
#[test]
fn a_duration_too_large_is_refused() {
    let p = project("");
    p.ok(&["run", "k", "--", "true"]);
    let mut wrong = vec![];
    for args in [
        ["--max", "99999999999999999999 d"],
        ["--past", "99999999999999999999 d"],
    ] {
        let (out, _) = awaited(&p, &args);
        if out.code != 2 || out.stderr.contains("panicked") {
            wrong.push(format!("{args:?}: {} {}", out.code, out.stderr));
        }
    }
    let q = project("[await]\nmax = \"99999999999999999999 d\"\n");
    let (out, _) = awaited(&q, &[]);
    if out.code != 2 || out.stderr.contains("panicked") {
        wrong.push(format!("[await] max: {} {}", out.code, out.stderr));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A run ended with no exit kept (an older lt's end line) is said so, and is 1 under
/// `--status`, as a lost run is: never taken for a success.
#[test]
fn an_ended_run_whose_exit_is_not_known_is_one_under_status() {
    let p = project("");
    p.ok(&["run", "x", "--", "true"]);
    start_line(
        &p,
        &serde_json::json!({"event": "start", "id": "abad1dea0001", "kind": "k", "sig": "k",
            "pid": 1, "host": linear_time::fsutil::hostname(), "t0": 1_930_384_800.0,
            "machine": "test-machine"}),
    );
    start_line(
        &p,
        &serde_json::json!({"event": "end", "id": "abad1dea0001"}),
    );
    let (out, _) = awaited(&p, &["abad1dea0001"]);
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(out.stdout.contains("exit not known"), "{}", out.stdout);
    let (out, _) = awaited(&p, &["--status", "abad1dea0001"]);
    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
}

/// `--id` with fewer characters than name a run says it is too short, not that no run's id
/// begins so.
#[test]
fn an_id_too_short_is_said_too_short() {
    let p = project("");
    p.ok(&["run", "k", "--", "true"]);
    let (out, _) = awaited(&p, &["--id", "abc"]);
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert!(
        format!("{}{}", out.stdout, out.stderr).contains("too short"),
        "{}{}",
        out.stdout,
        out.stderr
    );
}
