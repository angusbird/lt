// SPDX-License-Identifier: MIT OR Apache-2.0
//! Draining a window by hand (`lt queue drain`), and starting one held run (`lt run --held-run
//! N`): the order and the lanes, `until`, the claim that lets one starter alone start a run,
//! the lost run after a starter died, the drain's lock, the environment a held run gets, a
//! later lt's runs left alone, the configuration they were held under, a project file changed
//! since it was allowed, and the state's counts of held runs. Each test says the rule it pins.
//!
//! Every lt here runs on the stood-still clock, moved by the test between calls (`at`); a
//! held run's command is a shell line, run in the project's root, that writes what it did to
//! a file there (`trace`) and, where the test must hold it going, waits for a file (`gate`).

#![cfg(feature = "held")]

mod common;

use common::{MadeUp, Out, Project};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

/// The window every test drains: from 00:05 to 08:30 each day, in UTC.
const NIGHT: &str = "[time]\nzone = \"UTC\"\n[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"08:30\"\nend_by = \"09:00\"\n";
/// Inside the night after the stood-still clock's day (it is 2031-03-04 10:00 when runs are
/// held): 850 minutes after they were held.
const IN_NIGHT: &str = "2031-03-05T00:10:00Z";
/// Past that night's `until`.
const PAST_UNTIL: &str = "2031-03-05T09:00:00Z";
/// Inside the next night.
const NEXT_NIGHT: &str = "2031-03-06T00:10:00Z";

/// A project with its file allowed (a drain starts runs only by a window the user's own
/// levels or an allowed file set) and five runs of `ci` in its record.
fn project(config: &str) -> Project {
    let p = Project::new(Some(config));
    for _ in 0..5 {
        p.made_up(MadeUp::kind("ci", 1.0));
    }
    p.ok(&["allow", "--yes"]);
    p
}

/// `lt` in the directory `dir` of the project at the moment `now`, waited on.
fn at_in(p: &Project, dir: &std::path::Path, now: &str, args: &[&str]) -> Out {
    finish(
        p.command(args)
            .current_dir(dir)
            .env("LINEAR_TIME_TEST_NOW", now)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    )
}

/// `lt` with these arguments at the moment `now` (the faked clock), waited on (two minutes at
/// most: see `finish`).
fn at(p: &Project, now: &str, args: &[&str]) -> Out {
    finish(spawn(p, now, args))
}

/// `lt` started at `now` and not waited on (a drain held going by a gate).
fn spawn(p: &Project, now: &str, args: &[&str]) -> Child {
    spawn_with(p, now, args, &[])
}

/// As `spawn`, with these variables set.
fn spawn_with(p: &Project, now: &str, args: &[&str], vars: &[(&str, &str)]) -> Child {
    let mut c = p.command(args);
    c.env("LINEAR_TIME_TEST_NOW", now)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in vars {
        c.env(k, v);
    }
    c.spawn().unwrap()
}

/// What a started `lt` said and how it exited, waited on two minutes at most: one that runs
/// longer (a deadlock) is killed and fails the test, never hangs it. Its output is read
/// beside it, and given up at the same bound (a command it left going may hold the pipe).
fn finish(mut child: Child) -> Out {
    use std::io::Read;
    use std::sync::mpsc;
    let deadline = Instant::now() + Duration::from_secs(120);
    let read = |r: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut r) = r {
                let _ = r.read_to_string(&mut text);
            }
            let _ = tx.send(text);
        });
        rx
    };
    let so = read(
        child
            .stdout
            .take()
            .map(|r| Box::new(r) as Box<dyn Read + Send>),
    );
    let se = read(
        child
            .stderr
            .take()
            .map(|r| Box::new(r) as Box<dyn Read + Send>),
    );
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("lt ran two minutes and was killed: a wait that never ends");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let left = |rx: mpsc::Receiver<String>| {
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()) + Duration::from_secs(1))
            .unwrap_or_default()
    };
    Out {
        code: status.code().unwrap_or(-1),
        stdout: left(so),
        stderr: left(se),
    }
}

fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while !ready() {
        assert!(Instant::now() < deadline, "waited two minutes: {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Hold a run of `ci` whose command is the shell line `line`, with `--for` the given words.
fn hold(p: &Project, for_: &str, line: &str) {
    p.ok(&["queue", "hold", "--for", for_, "ci", "--", "sh", "-c", line]);
}

/// A line that writes `NAME began` and `NAME ended` to `trace`, a moment apart.
fn traced(name: &str) -> String {
    format!("echo {name} began >> trace; sleep 0.4; echo {name} ended >> trace")
}

/// A line that writes `NAME began`, waits (up to 10 s) until two runs have begun, then writes
/// `NAME ended`: two runs side by side overlap whatever the machine's speed, and a run alone
/// only waits out the bound.
fn paired(name: &str) -> String {
    format!(
        "echo {name} began >> trace; i=0; while [ $(grep -c began trace) -lt 2 ] && [ $i -lt 200 ]; do sleep 0.05; i=$((i+1)); done; echo {name} ended >> trace"
    )
}

/// A line that waits until the file `gate` is there (two minutes at most, so a test that
/// fails first leaves nothing going), then writes `NAME ended` to `trace`.
fn gated(name: &str) -> String {
    format!(
        "i=0; while [ ! -e gate ] && [ $i -lt 2400 ]; do sleep 0.05; i=$((i+1)); done; echo {name} ended >> trace"
    )
}

fn trace(p: &Project) -> Vec<String> {
    std::fs::read_to_string(p.path().join("trace"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

fn events(p: &Project, n: u32) -> Vec<serde_json::Value> {
    std::fs::read_to_string(p.state_dir().join(format!("held/{n}/events.jsonl")))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// A line added to `#n`'s history by hand.
fn append_event(p: &Project, n: u32, e: &serde_json::Value) {
    let path = p.state_dir().join(format!("held/{n}/events.jsonl"));
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str(&format!("{e}\n"));
    std::fs::write(&path, text).unwrap();
}

/// The last line of `#n`'s history.
fn last_event(p: &Project, n: u32) -> serde_json::Value {
    events(p, n).pop().expect("a history")
}

/// A pause file in the project, and the value of `LT_TEST_HELD_PAUSE` that stops a starter
/// at `point` until it is made.
fn pause(p: &Project, point: &str) -> (std::path::PathBuf, String) {
    let file = p.path().join(format!("pause-{point}"));
    let var = format!("{point}:{}", file.display());
    (file, var)
}

/// Waits until a starter stands at its pause.
fn paused(file: &std::path::Path) {
    let ready = std::path::PathBuf::from(format!("{}.ready", file.display()));
    until("the starter at its pause", || ready.is_file());
}

/// The tests' clock read from a file in the project (`LINEAR_TIME_TEST_NOW=@FILE`), set to
/// `at`; its value for `LINEAR_TIME_TEST_NOW`. Every process given it reads the file each time
/// it reads the clock, so `set_clock` moves it for all of them between two steps.
fn clock_file(p: &Project, at: &str) -> String {
    set_clock(p, at);
    format!("@{}", p.path().join("clock").display())
}

/// The tests' clock moved to `at`: written beside, then renamed, so it is never read half
/// written.
fn set_clock(p: &Project, at: &str) {
    std::fs::write(p.path().join("clock.new"), at).unwrap();
    std::fs::rename(p.path().join("clock.new"), p.path().join("clock")).unwrap();
}

fn claim(p: &Project, n: u32) -> std::path::PathBuf {
    p.state_dir().join(format!("held/{n}/claim.json"))
}

/// The start lines (the user's state) of `event` `left`.
fn left_lines(p: &Project) -> Vec<serde_json::Value> {
    p.lines("starts")
        .into_iter()
        .filter(|l| l["event"] == "left")
        .collect()
}

/// Inside the window, `drain` runs the held runs in
/// their order, one at a time (`at_once = 1`), each as `lt run` runs one, with the held run's
/// number, window, minutes held and purpose on its start line and its run line; each run's
/// output is in `held/N/log` (`lt queue log N`); `show` says it ended, its exit and how long.
#[test]
fn drain_runs_the_held_runs_in_order_and_records_them_as_held() {
    let p = project(NIGHT);
    hold(&p, "first", &traced("one"));
    hold(&p, "second", &format!("{}; echo to-the-log", traced("two")));
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("#1 ci started"), "{}", o.stdout);
    assert!(
        o.stdout.contains("#1 ended") && o.stdout.contains("exit 0"),
        "{}",
        o.stdout
    );
    assert!(o.stdout.contains("#2 ci started"), "{}", o.stdout);
    assert_eq!(
        trace(&p),
        ["one began", "one ended", "two began", "two ended"],
        "in order, one at a time"
    );
    for lines in [p.lines("starts"), p.lines("runs")] {
        let one = lines
            .iter()
            .find(|l| l["held"] == 1 && l["event"] != "left")
            .unwrap_or_else(|| panic!("no line of #1: {lines:?}"));
        assert_eq!(one["window"], "night", "{one}");
        assert_eq!(one["for"], "first", "{one}");
        assert_eq!(one["held_minutes"].as_f64(), Some(850.0), "{one}");
        assert_eq!(one["kind"], "ci", "{one}");
    }
    let log = p.ok(&["queue", "log", "2"]);
    assert!(log.contains("to-the-log"), "{log}");
    let show = p.ok(&["queue", "show", "1"]);
    assert!(show.contains("#1 ci: ended"), "{show}");
    assert!(show.contains("exit 0"), "{show}");
    assert!(show.contains("by drain night"), "{show}");
    // Drained: a second drain finds nothing to start.
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(!o.stdout.contains("started"), "{}", o.stdout);
}

/// A drain whose run failed exits 1; the run's own exit is in its events.
#[test]
fn a_failed_held_run_makes_the_drain_exit_one() {
    let p = project(NIGHT);
    hold(&p, "fails", "exit 3");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 1, "{}", o.stderr);
    let ended = events(&p, 1)
        .into_iter()
        .find(|e| e["event"] == "ended")
        .unwrap();
    assert_eq!(ended["exit"], 3, "{ended}");
}

/// `at_once = 2`: two go at once, never three. (Each run still waits its turn in the queue,
/// so its class here lets four go.)
#[test]
fn at_once_two_runs_two_side_by_side_and_never_three() {
    let p = project(&format!(
        "{NIGHT}at_once = 2\n[queue.classes.light]\nkinds = [\"ci\"]\nat_once = 4\n"
    ));
    for n in ["a", "b", "c"] {
        hold(&p, n, &paired(n));
    }
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let (mut going, mut most) = (0, 0);
    for l in trace(&p) {
        if l.ends_with("began") {
            going += 1;
            most = most.max(going);
        } else {
            going -= 1;
        }
    }
    assert_eq!(most, 2, "{:?}", trace(&p));
}

/// Past `until` nothing starts, and a run left keeps one `left` line (`why: "until"`) and
/// stays held: the run left is said, gets one `left` line
/// whatever the number of drains, stays held, and the next opening starts it.
#[test]
fn past_until_nothing_starts_and_the_next_opening_takes_it() {
    let p = project(NIGHT);
    hold(&p, "late", &traced("late"));
    for _ in 0..2 {
        let o = at(&p, PAST_UNTIL, &["queue", "drain"]);
        assert_eq!(o.code, 0, "{}", o.stderr);
        assert!(
            o.stdout
                .contains("left for the next opening: #1 (until passed)"),
            "{}",
            o.stdout
        );
    }
    assert_eq!(trace(&p), Vec::<String>::new());
    let left = left_lines(&p);
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0]["why"], "until");
    assert_eq!(left[0]["held"], 1);
    assert_eq!(left[0]["window"], "night");
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: held"));
    let o = at(&p, NEXT_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(trace(&p), ["late began", "late ended"]);
}

/// Outside the window, `drain` says when it opens and starts nothing.
#[test]
fn outside_the_window_drain_says_when_it_opens() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let o = at(&p, "2031-03-04T12:00:00Z", &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("opens 2031-03-05 00:05"), "{}", o.stdout);
    assert_eq!(trace(&p), Vec::<String>::new());
}

/// One starter a run, by an exclusive claim (`held/N/claim.json`): `lt run --held-run N` typed by hand
/// runs at once, window or not, its events saying so; a second starter while the first holds
/// the claim starts nothing, exits 2 and names the holder.
#[test]
fn one_starter_a_run_and_by_hand_it_says_so() {
    let p = project(NIGHT);
    hold(&p, "by hand", &gated("hand"));
    // 12:00: outside the window. By hand it runs all the same.
    let first = spawn(&p, "2031-03-04T12:00:00Z", &["run", "--held-run", "1"]);
    until("the first starter's claim", || claim(&p, 1).is_file());
    let o = at(&p, "2031-03-04T12:00:00Z", &["run", "--held-run", "1"]);
    assert_eq!(o.code, 2, "{}", o.stderr);
    assert!(
        o.stderr.contains("#1 is claimed by pid") && o.stderr.contains("by hand"),
        "{}",
        o.stderr
    );
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert!(!o.stdout.contains("#1 ci started"), "{}", o.stdout);
    std::fs::write(p.path().join("gate"), "").unwrap();
    let o = finish(first);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(trace(&p), ["hand ended"], "run once");
    let running = events(&p, 1)
        .into_iter()
        .find(|e| e["event"] == "running")
        .unwrap();
    assert_eq!(running["by"], "hand", "{running}");
    // Ended: never started again, by hand or by a drain.
    let o = at(&p, IN_NIGHT, &["run", "--held-run", "1"]);
    assert_eq!(o.code, 2, "{}", o.stderr);
    assert!(o.stderr.contains("#1 is ended"), "{}", o.stderr);
}

/// A starter that died after its command started: a claim whose process is gone, a `running`
/// and no `ended` is ended as lost by the next drain, once, and never run again; a claim made on another host
/// is never judged by a pid of this one: left alone, with a line.
#[test]
fn a_run_whose_starter_died_is_lost_and_another_hosts_is_left_alone() {
    let p = project(NIGHT);
    hold(&p, "lost", &traced("lost"));
    hold(&p, "elsewhere", &traced("elsewhere"));
    // A process that has ended: its pid names nothing now.
    let mut gone = p.program("true").spawn().unwrap();
    let pid = gone.id();
    gone.wait().unwrap();
    let here = linear_time::fsutil::hostname();
    for (n, host, pid) in [(1, here.as_str(), pid), (2, "another-host", 1)] {
        std::fs::write(
            claim(&p, n),
            serde_json::json!({"pid": pid, "pid_start": null, "host": host, "t": 1_930_384_900.0, "by": "drain night"}).to_string(),
        )
        .unwrap();
        // Its command had started: a run that may have run is never run again.
        append_event(
            &p,
            n,
            &serde_json::json!({"event": "running", "t": 1_930_384_900.0, "pid": pid}),
        );
    }
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(trace(&p).is_empty(), "{:?}", trace(&p));
    assert!(
        o.stdout
            .contains("#2 is claimed on another-host: left alone here"),
        "{}",
        o.stdout
    );
    let ended: Vec<_> = events(&p, 1)
        .into_iter()
        .filter(|e| e["event"] == "ended")
        .collect();
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert!(
        ended[0]["exit"].is_null() && ended[0]["lost"] == true,
        "{ended:?}"
    );
    assert!(events(&p, 2).iter().all(|e| e["event"] != "ended"));
    at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(
        events(&p, 1)
            .iter()
            .filter(|e| e["event"] == "ended")
            .count(),
        1,
        "ended as lost once"
    );
    assert!(p.ok(&["queue", "show", "1"]).contains("lost"));
}

/// The drain's lock, one a window a checkout: a second drain of the window refuses,
/// naming the first; a drain of another window goes.
#[test]
fn a_second_drain_of_a_window_refuses_and_another_window_goes() {
    // Each run still waits its turn in the queue: its class here lets both go.
    let p = project(&format!(
        "{NIGHT}[queue.windows.early]\nfrom = \"00:00\"\nuntil = \"06:00\"\n[queue.classes.light]\nkinds = [\"ci\"]\nat_once = 4\n"
    ));
    p.ok(&[
        "queue",
        "hold",
        "--window",
        "night",
        "--for",
        "held open",
        "ci",
        "--",
        "sh",
        "-c",
        &gated("night"),
    ]);
    p.ok(&[
        "queue",
        "hold",
        "--window",
        "early",
        "--for",
        "beside",
        "ci",
        "--",
        "sh",
        "-c",
        &traced("early"),
    ]);
    let first = spawn(&p, IN_NIGHT, &["queue", "drain", "--window", "night"]);
    until("the night's run claimed", || claim(&p, 1).is_file());
    let o = at(&p, IN_NIGHT, &["queue", "drain", "--window", "night"]);
    assert_ne!(o.code, 0);
    assert!(
        o.stderr
            .contains("the window night is being drained by pid"),
        "{}",
        o.stderr
    );
    let o = at(&p, IN_NIGHT, &["queue", "drain", "--window", "early"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(trace(&p).contains(&"early ended".to_string()));
    std::fs::write(p.path().join("gate"), "").unwrap();
    assert_eq!(finish(first).code, 0);
}

/// A held run sees a named variable as held, one held unset as
/// unset though the drain's environment has it, and the checkout's shims first on `PATH`.
#[test]
fn a_held_run_runs_with_the_environment_it_was_held_with() {
    let p = project(&format!(
        "{NIGHT}[queue.held]\nenv = [\"LT_KEPT\", \"LT_UNSET\"]\n"
    ));
    p.ok(&["allow", "--yes"]);
    let mut c = p.command(&[
        "queue",
        "hold",
        "--for",
        "env",
        "ci",
        "--",
        "sh",
        "-c",
        "echo kept=${LT_KEPT-none} unset=${LT_UNSET-none} path=$PATH >> trace",
    ]);
    c.env("LT_KEPT", "as-held").env_remove("LT_UNSET");
    assert!(c.status().unwrap().success());
    let o = finish(
        p.command(&["queue", "drain"])
            .env("LINEAR_TIME_TEST_NOW", IN_NIGHT)
            .env("LT_KEPT", "the-drains")
            .env("LT_UNSET", "the-drains")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    let line = trace(&p).join("\n");
    assert!(line.contains("kept=as-held"), "{line}");
    assert!(line.contains("unset=none"), "{line}");
    let shims = p.shims_dir().display().to_string();
    assert!(line.contains(&format!("path={shims}:")), "{line}");
}

/// A later lt's runs are left alone: a run of a later version, and one whose last
/// event this lt does not know, are never started; the drain's closing lines name them.
#[test]
fn a_later_form_or_an_unknown_state_is_never_started() {
    let p = project(NIGHT);
    hold(&p, "later", &traced("later"));
    hold(&p, "unknown", &traced("unknown"));
    let held = p.state_dir().join("held");
    let run = held.join("1/run.json");
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&run).unwrap()).unwrap();
    v["version"] = 2.into();
    std::fs::write(&run, v.to_string()).unwrap();
    let ev = held.join("2/events.jsonl");
    let mut text = std::fs::read_to_string(&ev).unwrap();
    text.push_str("{\"event\":\"deferred\",\"t\":1930384900.0}\n");
    std::fs::write(&ev, text).unwrap();
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(trace(&p).is_empty(), "{:?}", trace(&p));
    assert!(
        o.stdout
            .contains("left alone: #1 (held by a later lt (version 2))"),
        "{}",
        o.stdout
    );
    assert!(
        o.stdout.contains("left alone: #2 (deferred"),
        "{}",
        o.stdout
    );
    for n in ["1", "2"] {
        assert_eq!(at(&p, IN_NIGHT, &["run", "--held-run", n]).code, 2);
    }
}

/// A run going still counts as held: while a run held under one configuration is
/// running, a hold under another is refused; once it has ended, the record is rewritten.
#[test]
fn a_run_going_keeps_its_configuration_until_it_ends() {
    let p = project(NIGHT);
    hold(&p, "going", &gated("going"));
    let drain = spawn(&p, IN_NIGHT, &["queue", "drain"]);
    until("#1 running", || {
        events(&p, 1).iter().any(|e| e["event"] == "running")
    });
    let file = p.path().join("linear-time.toml").display().to_string();
    let under = |p: &Project| {
        finish(
            p.command(&["queue", "hold", "--for", "b", "ci", "--", "true"])
                .env("LINEAR_TIME_CONFIG", &file)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    };
    let o = under(&p);
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("were held under"), "{}", o.stderr);
    std::fs::write(p.path().join("gate"), "").unwrap();
    assert_eq!(finish(drain).code, 0);
    let o = under(&p);
    assert_eq!(o.code, 0, "{}", o.stderr);
}

/// The runs are drained under the configuration they were
/// held under (`held/config.json`), and a drain under another is refused, naming both.
#[test]
fn a_drain_under_another_configuration_is_refused() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let file = p.path().join("linear-time.toml").display().to_string();
    let o = finish(
        p.command(&["queue", "drain"])
            .env("LINEAR_TIME_TEST_NOW", IN_NIGHT)
            .env("LINEAR_TIME_CONFIG", &file)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    assert_ne!(o.code, 0);
    assert!(
        o.stderr.contains("LINEAR_TIME_CONFIG unset") && o.stderr.contains(&file),
        "{}",
        o.stderr
    );
    assert_eq!(trace(&p), Vec::<String>::new());
}

/// What the drain trusts: a project file allowed and changed since is no
/// agreement to drain under: `drain` refuses, naming it and `lt allow`, and starts nothing;
/// once allowed again, it drains.
#[test]
fn a_file_changed_since_it_was_allowed_stops_the_drain() {
    let p = project(NIGHT);
    hold(&p, "y", &traced("y"));
    let file = p.path().join("linear-time.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{text}# changed after it was allowed\n")).unwrap();
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_ne!(o.code, 0);
    assert!(
        o.stderr.contains(&file.display().to_string()) && o.stderr.contains("lt allow"),
        "{}",
        o.stderr
    );
    assert!(!trace(&p).contains(&"y began".to_string()));
    p.ok(&["allow", "--yes"]);
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(trace(&p).contains(&"y ended".to_string()));
}

/// With `[queue.held] enabled = false`, `drain` refuses and nothing starts.
#[test]
fn turned_off_drain_refuses() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    p.write(
        "linear-time.toml",
        &format!("root = true\n{NIGHT}[queue.held]\nenabled = false\n"),
    );
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("enabled = false"), "{}", o.stderr);
    assert_eq!(trace(&p), Vec::<String>::new());
}

/// Held runs are counted wherever a checkout's state is left behind or taken over: a checkout moved with runs held is said at the next use, with the count; `state
/// list` counts them; `state adopt` lists them.
#[test]
fn a_moved_checkouts_held_runs_are_counted() {
    let p = Project::new(None);
    let old = p.path().join("was/proj");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(
        old.join("linear-time.toml"),
        format!("root = true\n{NIGHT}"),
    )
    .unwrap();
    let o = p.run_at(
        &old,
        &["queue", "hold", "--for", "x", "ci", "--", "true"],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    std::fs::create_dir_all(p.path().join("now")).unwrap();
    let new = p.path().join("now/proj");
    std::fs::rename(&old, &new).unwrap();
    let list = p.run_at(&new, &["state", "list"], None).stdout;
    let line = list
        .lines()
        .find(|l| l.contains("was/proj"))
        .unwrap_or_else(|| panic!("{list}"));
    assert!(line.contains("1 held"), "{line}");
    // `adopt` shows what a state holds while this checkout has none of its own.
    let dir = line.split_whitespace().next().unwrap();
    let o = p.run_at(&new, &["state", "adopt", dir], None);
    assert!(
        o.stdout.contains("1 run(s) held") && o.stdout.contains("night"),
        "{}{}",
        o.stdout,
        o.stderr
    );
    // The next use that makes the checkout's state (a run) says it.
    let o = p.run_at(&new, &["run", "--", "true"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stderr.contains("1 run(s) held") && o.stderr.contains("is gone"),
        "{}",
        o.stderr
    );
}

/// A later lt's run is counted as held (this lt cannot tell whether it is done), so it keeps a
/// hold under another configuration refused; `lt queue cancel N --force` sets it aside (one
/// `set-aside` line, nothing else touched), and then it no longer counts. `--force` is refused
/// for a run this lt reads whole.
#[test]
fn a_later_lts_run_is_set_aside_by_cancel_force() {
    let p = project(NIGHT);
    hold(&p, "later", &traced("later"));
    let ev = p.state_dir().join("held/1/events.jsonl");
    let mut text = std::fs::read_to_string(&ev).unwrap();
    text.push_str("{\"event\":\"deferred\",\"t\":1930384900.0}\n");
    std::fs::write(&ev, text).unwrap();
    let file = p.path().join("linear-time.toml").display().to_string();
    let under = |p: &Project| {
        finish(
            p.command(&["queue", "hold", "--for", "b", "ci", "--", "true"])
                .env("LINEAR_TIME_CONFIG", &file)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    };
    assert!(under(&p).stderr.contains("were held under"));
    assert!(
        p.ok(&["queue", "held"])
            .contains("lt queue cancel 1 --force")
    );
    p.ok(&["queue", "cancel", "1", "--force", "--by", "ana"]);
    let last = events(&p, 1).pop().unwrap();
    assert_eq!(last["event"], "set-aside", "{last}");
    assert_eq!(last["by"], "ana", "{last}");
    assert!(
        p.ok(&["queue", "show", "1"])
            .contains("set aside by ana; its last event was \"deferred\"")
    );
    let o = under(&p);
    assert_eq!(o.code, 0, "{}", o.stderr);
    // A run this lt reads whole is cancelled plainly, never forced.
    assert!(
        p.fails(&["queue", "cancel", "2", "--force"])
            .contains("--force is for a run this lt cannot read whole")
    );
}

/// Hold from `sub` and return the project, with `sub` made and the run held there (its command
/// writes `marker` where it runs).
fn held_in_sub() -> Project {
    let p = project(NIGHT);
    let sub = p.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let o = p.run_at(
        &sub,
        &[
            "queue", "hold", "--for", "in sub", "ci", "--", "touch", "marker",
        ],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    p
}

/// A held run's directory replaced by a link that leads out of the checkout (a pull can do
/// it): never run there, and not left held to be tried at every opening: it leaves, `why:
/// "outside"`, and `show` and the drain say so.
#[test]
fn a_directory_that_now_leads_outside_is_never_run() {
    let p = held_in_sub();
    let elsewhere = Project::new(None);
    std::fs::remove_dir(p.path().join("sub")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), p.path().join("sub")).unwrap();
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert!(
        o.stdout
            .contains("#1 left: its directory sub now leads outside the project"),
        "{}{}",
        o.stdout,
        o.stderr
    );
    assert!(!elsewhere.path().join("marker").exists(), "ran outside");
    let left = left_lines(&p);
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0]["why"], "outside", "{left:?}");
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: left"));
    // Left: not tried again.
    let o = at(&p, NEXT_NIGHT, &["queue", "drain"]);
    assert!(!o.stdout.contains("#1"), "{}", o.stdout);
    assert_eq!(at(&p, IN_NIGHT, &["run", "--held-run", "1"]).code, 2);
}

/// A held run's directory gone (or no directory): never run; it leaves, `why: "gone"`.
#[test]
fn a_directory_gone_is_never_run() {
    let p = held_in_sub();
    std::fs::remove_dir(p.path().join("sub")).unwrap();
    std::fs::write(p.path().join("sub"), "a file now").unwrap();
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert!(
        o.stdout.contains("#1 left: its directory sub is gone"),
        "{}{}",
        o.stdout,
        o.stderr
    );
    assert_eq!(left_lines(&p)[0]["why"], "gone");
    assert!(!p.path().join("marker").exists());
}

/// A link that stays inside the checkout is followed: the run runs in the resolved place.
#[test]
fn a_link_that_stays_inside_runs_where_it_leads() {
    let p = held_in_sub();
    std::fs::remove_dir(p.path().join("sub")).unwrap();
    std::fs::create_dir(p.path().join("real")).unwrap();
    std::os::unix::fs::symlink(p.path().join("real"), p.path().join("sub")).unwrap();
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(p.path().join("real/marker").exists(), "{}", o.stdout);
}

/// The child reads the held run's checkout's configuration, never one found from its
/// working directory: a project file that has appeared in `sub` since changes nothing, and
/// the run is kept in the checkout's own record.
#[test]
fn the_child_reads_its_checkouts_configuration_not_its_directorys() {
    let p = held_in_sub();
    std::fs::write(
        p.path().join("sub/linear-time.toml"),
        "root = true\n[time]\nzone = \"UTC\"\n",
    )
    .unwrap();
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(p.path().join("sub/marker").exists());
    assert!(
        p.lines("runs").iter().any(|l| l["held"] == 1),
        "the run kept in the checkout's own record"
    );
    assert!(!p.path().join("sub/.linear-time").exists(), "not in sub's");
}

/// The directory is judged again once it is entered: a part of its path made a link out of
/// the checkout between the judging and the entering (a pull at that moment) is caught there,
/// and nothing runs outside; the run leaves, `why: "outside"`.
#[test]
fn a_directory_made_a_link_after_it_was_judged_is_caught_once_entered() {
    let p = held_in_sub();
    let elsewhere = Project::new(None);
    let (file, var) = pause(&p, "enter");
    let starter = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    std::fs::remove_dir(p.path().join("sub")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), p.path().join("sub")).unwrap();
    std::fs::write(&file, "").unwrap();
    let o = finish(starter);
    assert!(!elsewhere.path().join("marker").exists(), "ran outside");
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("leads outside"), "{}", o.stderr);
    let last = last_event(&p, 1);
    assert_eq!(last["event"], "left", "{last}");
    assert_eq!(last["why"], "outside", "{last}");
}

/// A run cancelled after its claim, before its command, is never started: `cancel` writes
/// `cancelled` under the held runs' lock, and the starter's last word before its command takes
/// that lock, reads the history and leaves (exit 79, as a run taken out of the queue), its claim
/// set aside; the run stays cancelled.
#[test]
fn a_run_cancelled_after_its_claim_is_never_started() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let (file, var) = pause(&p, "claimed");
    let starter = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    let o = at(&p, IN_NIGHT, &["queue", "cancel", "1", "--by", "ana"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("#1 cancelled"), "{}", o.stdout);
    std::fs::write(&file, "").unwrap();
    let o = finish(starter);
    assert_eq!(o.code, 79, "{}{}", o.stdout, o.stderr);
    assert!(
        o.stderr
            .contains("#1 was cancelled before its command started"),
        "{}",
        o.stderr
    );
    assert_eq!(trace(&p), Vec::<String>::new());
    assert!(!claim(&p, 1).exists());
    assert_eq!(last_event(&p, 1)["event"], "cancelled");
    assert!(events(&p, 1).iter().all(|e| e["event"] != "running"));
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: cancelled"));
}

/// A run cancelled first is never started: the starter, let go after the cancel, reads the
/// state again under the lock, starts nothing and says so; no claim is left behind.
#[test]
fn a_run_cancelled_first_is_never_started() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let (file, var) = pause(&p, "claim");
    let starter = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    p.ok(&["queue", "cancel", "1"]);
    std::fs::write(&file, "").unwrap();
    let o = finish(starter);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("#1 is cancelled"), "{}", o.stderr);
    assert_eq!(trace(&p), Vec::<String>::new());
    assert!(!claim(&p, 1).exists());
    assert_eq!(last_event(&p, 1)["event"], "cancelled");
}

/// The queue's classes for the tests that hold a run back in it: `ci` and `block` share one
/// class that lets one go at a time.
const ONE_AT_A_TIME: &str = "[queue.classes.light]\nkinds = [\"ci\", \"block\"]\nat_once = 1\n";

/// A run of `block` started at `now` that holds the class until the gate is made; waited for
/// until it is going.
fn blocker(p: &Project, now: &str) -> Child {
    let line = format!("echo blocker began >> trace; {}", gated("blocker"));
    let b = spawn(
        p,
        now,
        &["run", "--queue", "block", "--", "sh", "-c", &line],
    );
    until("the blocker going", || {
        trace(p).contains(&"blocker began".to_string())
    });
    b
}

/// `until` holds for the command, not only for the drain's spawning: a run whose turn comes
/// after `until` (here: its starter stopped between its claim and its turn while the clock
/// passes `until`) leaves the queue unrun, `why: "until"`, and stays held for the next opening,
/// with one `left` line.
#[test]
fn a_drains_run_whose_turn_comes_past_until_leaves_unrun_and_stays_held() {
    let p = project(NIGHT);
    hold(&p, "late", &traced("late"));
    let now = clock_file(&p, "2031-03-05T08:29:00Z");
    let (file, var) = pause(&p, "claimed");
    let drain = spawn_with(
        &p,
        &now,
        &["queue", "drain"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    set_clock(&p, "2031-03-05T08:31:00Z");
    std::fs::write(&file, "").unwrap();
    let o = finish(drain);
    assert!(
        !trace(&p).contains(&"late began".to_string()),
        "{:?}\n{}",
        trace(&p),
        o.stdout
    );
    let last = last_event(&p, 1);
    assert_eq!(last["event"], "left", "{last}");
    assert_eq!(last["why"], "until", "{last}");
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: held"));
    let left: Vec<_> = left_lines(&p)
        .into_iter()
        .filter(|l| l["held"] == 1)
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0]["why"], "until");
    assert!(
        o.stdout.contains("#1 left the queue unrun (until)"),
        "{}",
        o.stdout
    );
}

/// A held run that leaves the queue without running (given up at `max_wait`, or taken out by
/// `lt queue leave`) has not ended: `left` with its reason, and still held; the next
/// drain runs it.
#[test]
fn a_held_run_that_leaves_the_queue_unrun_stays_held() {
    let p = project(&format!("{NIGHT}{ONE_AT_A_TIME}"));
    hold(&p, "one", &traced("one"));
    let b = blocker(&p, IN_NIGHT);
    let o = at(
        &p,
        IN_NIGHT,
        &[
            "run",
            "--queue",
            "--max-wait",
            "0.3 s",
            "--then",
            "fail",
            "--held-run",
            "1",
        ],
    );
    assert_eq!(o.code, 75, "{}", o.stderr);
    let last = last_event(&p, 1);
    assert_eq!(last["event"], "left", "{last}");
    assert_eq!(last["why"], "gave-up", "{last}");
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: held"));
    let waiter = spawn(&p, IN_NIGHT, &["run", "--queue", "--held-run", "1"]);
    let pid = waiter.id().to_string();
    until("the waiter taken out", || {
        at(&p, IN_NIGHT, &["queue", "leave", "--pid", &pid])
            .stdout
            .contains("1 waiting ticket(s) taken out")
    });
    let o = finish(waiter);
    assert_eq!(o.code, 79, "{}", o.stderr);
    let last = last_event(&p, 1);
    assert_eq!(last["why"], "leave", "{last}");
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: held"));
    assert!(events(&p, 1).iter().all(|e| e["event"] != "ended"));
    std::fs::write(p.path().join("gate"), "").unwrap();
    assert_eq!(finish(b).code, 0);
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(trace(&p).contains(&"one ended".to_string()));
}

/// A window's plan names the class a held run's start will wait in, found as the start finds
/// it: from the run's own group (else the configuration's), never the reader's
/// `LINEAR_TIME_GROUP`. A reader in an exempt group is told the run's class, which is the class
/// its start line then keeps.
#[test]
fn the_plans_class_is_the_one_the_start_waits_in() {
    let p = project(&format!(
        "{NIGHT}[queue.classes.heavy]\nkinds = [\"ci\"]\nat_once = 1\n[queue.groups.free]\nexempt = true\n"
    ));
    hold(&p, "x", &traced("x"));
    let v = json_at(
        &p,
        common::NOW,
        &["queue", "held"],
        &[("LINEAR_TIME_GROUP", "free")],
    );
    let row = &v["plans"][0]["rows"][0];
    assert_eq!(row["class"], "heavy", "{v}");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let run = p
        .lines("runs")
        .into_iter()
        .find(|l| l["held"] == 1)
        .expect("#1's run line");
    assert_eq!(run["class"], row["class"], "{run}");
}

/// `lt queue log N` of a run whose latest attempt was started by hand (which keeps no output
/// where the drain keeps it) prints the last attempt a drain kept, and says that the later one
/// was started by hand, never "of N".
#[test]
fn queue_log_says_a_later_attempt_was_started_by_hand() {
    let p = project(NIGHT);
    hold(
        &p,
        "x",
        "echo drained $(cat tries 2>/dev/null || echo 0); echo 1 > tries; false",
    );
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 1, "{}{}", o.stdout, o.stderr);
    p.ok(&["queue", "retry", "1"]);
    let o = at(&p, IN_NIGHT, &["run", "--held-run", "1"]);
    assert_eq!(o.code, 1, "{}{}", o.stdout, o.stderr);
    let o = p.run(&["queue", "log", "1"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("drained 0"), "{}", o.stdout);
    assert!(
        o.stderr.contains(
            "attempt 1, the last a drain kept (attempt 2 was started by hand: its output went where it was started)"
        ),
        "{}",
        o.stderr
    );
    assert!(!o.stderr.contains(" of 2"), "{}", o.stderr);
}

/// `lt queue log N` prints the last attempt's output alone, and says which where there are
/// more; `--attempt K` one attempt's, `--all` each, headed by its number; an attempt not kept is
/// refused, naming those that are. A log kept before attempts were told apart (no `log_from` on
/// its claims) is printed whole, and that is said.
#[test]
fn queue_log_prints_an_attempt_at_a_time() {
    let p = project(NIGHT);
    hold(
        &p,
        "x",
        "echo try $(cat tries 2>/dev/null || echo 0); echo 1 > tries; test -e ok",
    );
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 1, "{}{}", o.stdout, o.stderr);
    p.ok(&["queue", "retry", "1"]);
    p.write("ok", "");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let o = p.run(&["queue", "log", "1"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stdout.contains("try 1") && !o.stdout.contains("try 0"),
        "{}",
        o.stdout
    );
    assert!(o.stderr.contains("attempt 2 of 2"), "{}", o.stderr);
    let o = p.run(&["queue", "log", "1", "--attempt", "1"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stdout.contains("try 0") && !o.stdout.contains("try 1"),
        "{}",
        o.stdout
    );
    let all = p.ok(&["queue", "log", "1", "--all"]);
    let at_of = |w: &str| all.find(w).unwrap_or_else(|| panic!("{w}: {all}"));
    assert!(at_of("--- attempt 1") < at_of("try 0"), "{all}");
    assert!(at_of("try 0") < at_of("--- attempt 2"), "{all}");
    assert!(at_of("--- attempt 2") < at_of("try 1"), "{all}");
    let o = p.run(&["queue", "log", "1", "--attempt", "3"], None);
    assert_eq!(o.code, 2, "{}", o.stdout);
    assert!(o.stderr.contains("attempts kept: 1, 2"), "{}", o.stderr);
    // Attempt 1 as an earlier lt kept it, attempt 2 told apart: `--attempt 1` points to `--all`.
    let one = p.state_dir().join("held/1/claims/1.json");
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&one).unwrap()).unwrap();
    v.as_object_mut().unwrap().remove("log_from");
    std::fs::write(&one, v.to_string()).unwrap();
    let o = p.run(&["queue", "log", "1", "--attempt", "1"], None);
    assert_eq!(o.code, 2, "{}", o.stdout);
    assert!(
        o.stderr.contains("kept before lt 1.1.1") && o.stderr.contains("--all"),
        "{}",
        o.stderr
    );
    // As an earlier lt kept it: no `log_from` on any claim.
    let dir = p.state_dir().join("held/1");
    let mut files = vec![dir.join("claim.json")];
    files.extend(
        std::fs::read_dir(dir.join("claims"))
            .unwrap()
            .flatten()
            .map(|f| f.path()),
    );
    for f in files.into_iter().filter(|f| f.exists()) {
        let mut v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        v.as_object_mut().unwrap().remove("log_from");
        std::fs::write(&f, v.to_string()).unwrap();
    }
    let o = p.run(&["queue", "log", "1"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stdout.contains("try 0") && o.stdout.contains("try 1"),
        "{}",
        o.stdout
    );
    assert!(o.stderr.contains("not told apart"), "{}", o.stderr);
}

/// A held run that is starting (claimed by a drain, its starter waiting its turn in the queue)
/// is taken out by `cancel`: its starter leaves the queue at once, before the class it waits on
/// is free, and the run is cancelled, never started. The drain counts it no failure and goes on
/// to the next held run in the same opening.
#[test]
fn a_starting_run_is_cancelled_out_of_the_queue_and_the_drain_goes_on() {
    let p = project(&format!("{NIGHT}{ONE_AT_A_TIME}"));
    hold(&p, "one", &traced("one"));
    hold(&p, "two", &traced("two"));
    let b = blocker(&p, IN_NIGHT);
    let drain = spawn(&p, IN_NIGHT, &["queue", "drain"]);
    until("#1 claimed", || claim(&p, 1).exists());
    let o = at(&p, IN_NIGHT, &["queue", "cancel", "1", "--by", "ana"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    // Its words on the starter's leaving rest on the machine's speed (ten seconds at most): the
    // starter's going, below, does not.
    assert!(o.stdout.contains("#1 cancelled"), "{}", o.stdout);
    // Gone from the queue while the blocker still holds the class.
    until("#1's starter gone", || !claim(&p, 1).exists());
    assert!(!trace(&p).contains(&"blocker ended".to_string()));
    until("#2 claimed", || claim(&p, 2).exists());
    std::fs::write(p.path().join("gate"), "").unwrap();
    assert_eq!(finish(b).code, 0);
    let o = finish(drain);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        o.stdout.contains("#1 cancelled before its command started"),
        "{}",
        o.stdout
    );
    let t = trace(&p);
    assert!(!t.contains(&"one began".to_string()), "{t:?}");
    assert!(t.contains(&"two ended".to_string()), "{t:?}");
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: cancelled"));
    let left: Vec<_> = left_lines(&p)
        .into_iter()
        .filter(|l| l["held"] == 1)
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0]["why"], "cancelled", "{left:?}");
}

/// `cancel --running` of a starting run stops its attempt before the command: out of the
/// queue, `stopped` with who asked and the attempt, its hook run once (`stopped`, no exit), and
/// over as any stopped run is: `retry` holds it again, and that retry counts toward
/// `max_retries` (1), so a second is refused.
#[test]
fn a_starting_run_stopped_is_over_runs_its_hook_and_counts_toward_max_retries() {
    let p = Project::new(None);
    let bin = common::programs(&p.path(), &[("hook", HOOK)]);
    p.write(
        "linear-time.toml",
        &format!(
            "root = true\n{NIGHT}{ONE_AT_A_TIME}[queue.held]\non_end = [{:?}, \"{{id}}\", \"{{state}}\", \"{{exit}}\"]\n",
            bin.join("hook").display().to_string()
        ),
    );
    for _ in 0..5 {
        p.made_up(MadeUp::kind("ci", 1.0));
    }
    p.ok(&["allow", "--yes"]);
    hold(&p, "one", &traced("one"));
    let b = blocker(&p, IN_NIGHT);
    let starter = spawn(&p, IN_NIGHT, &["run", "--queue", "--held-run", "1"]);
    until("#1 claimed", || claim(&p, 1).exists());
    let o = at(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "1", "--running", "--by", "ana"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        o.stdout
            .contains("#1 stopped by ana before its command started"),
        "{}",
        o.stdout
    );
    let o = finish(starter);
    assert_eq!(o.code, 79, "{}{}", o.stdout, o.stderr);
    assert!(
        o.stderr
            .contains("#1 was stopped before its command started"),
        "{}",
        o.stderr
    );
    assert!(!trace(&p).contains(&"one began".to_string()));
    let ev = events(&p, 1);
    assert!(ev.iter().all(|e| e["event"] != "running"), "{ev:?}");
    let last = ev.last().unwrap();
    assert_eq!(last["event"], "stopped", "{last}");
    assert_eq!(last["by"], "ana", "{last}");
    assert_eq!(last["attempt"], 1, "{last}");
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: stopped"));
    let calls = hook_calls(&p);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0][..3], ["1", "stopped", ""], "{calls:?}");
    std::fs::write(p.path().join("gate"), "").unwrap();
    assert_eq!(finish(b).code, 0);
    p.ok(&["queue", "retry", "1"]);
    let last = last_event(&p, 1);
    assert_eq!(last["event"], "retried", "{last}");
    assert_eq!(
        last["attempt"], 1,
        "the retry closes the stopped attempt: {last}"
    );
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(trace(&p).contains(&"one ended".to_string()));
    let running: Vec<_> = events(&p, 1)
        .into_iter()
        .filter(|e| e["event"] == "running")
        .collect();
    assert_eq!(running.len(), 1, "{running:?}");
    assert_eq!(running[0]["attempt"], 2, "{running:?}");
    let o = p.run(&["queue", "retry", "1"], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("max_retries"), "{}", o.stderr);
}

/// A starter that dies between its last check and writing `running` (it holds the held runs'
/// lock there, which its death lets go) leaves the run held, said so by `held` and `show`, and
/// the next drain starts it once.
#[test]
fn a_starter_that_dies_at_its_last_word_leaves_the_run_held() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let o = finish(spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_STOP", "last-word")],
    ));
    assert_eq!(o.code, 9, "{}{}", o.stdout, o.stderr);
    assert!(events(&p, 1).iter().all(|e| e["event"] != "running"));
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: held"));
    assert!(p.ok(&["queue", "held"]).contains("#1 ci"));
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["x began", "x ended"]);
}

/// An attempt stopped before its command is never started by its starter, and `retry` waits for
/// that starter to leave: attempt 1 runs and ends; `retry`; attempt 2's starter is claimed and
/// held at its claim; `cancel --running` stops attempt 2, its starter not yet gone; `retry` is
/// refused while that starter lives; let go, the starter reads its own attempt's `stopped` and
/// starts nothing. Once it has left, `retry` holds the run again and the next drain runs it once,
/// as attempt 3.
#[test]
fn an_attempt_stopped_before_its_command_is_never_started_and_retry_waits_for_it() {
    let p = project(&format!("{NIGHT}[queue.held]\nmax_retries = 2\n"));
    hold(&p, "x", &traced("x"));
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    p.ok(&["queue", "retry", "1"]);
    let (file, var) = pause(&p, "claimed");
    let starter = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    let o = at(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "1", "--running", "--by", "ana"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        o.stdout.contains("has not left the queue yet"),
        "{}",
        o.stdout
    );
    let o = p.run(&["queue", "retry", "1"], None);
    assert_ne!(o.code, 0, "retried while its starter lives: {}", o.stdout);
    assert!(o.stderr.contains("is still stopping"), "{}", o.stderr);
    // `lt await` answers the stop, not attempt 1's end: said stopped, 0, and 1 under --status.
    let o = at(&p, IN_NIGHT, &["await", "--until", "ended", "#1"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        o.stdout.starts_with("stopped: #1") && o.stdout.contains("(by ana)"),
        "{}",
        o.stdout
    );
    let o = at(
        &p,
        IN_NIGHT,
        &["await", "--until", "ended", "--status", "#1"],
    );
    assert_eq!(o.code, 1, "{}{}", o.stdout, o.stderr);
    std::fs::write(&file, "").unwrap();
    let o = finish(starter);
    assert_eq!(o.code, 79, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["x began", "x ended"], "attempt 2 ran");
    p.ok(&["queue", "retry", "1"]);
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["x began", "x ended", "x began", "x ended"]);
    let running: Vec<_> = events(&p, 1)
        .into_iter()
        .filter(|e| e["event"] == "running")
        .map(|e| e["attempt"].clone())
        .collect();
    assert_eq!(running, [1, 3], "{running:?}");
}

/// A starter of an earlier lt, which knows no cancel of a run being started, is taken out of
/// the queue all the same, and writes its own `left` (held again, to it), or, where its turn had
/// come, `running`. The cancel, once that starter is gone, reads the history again: after a
/// `left` it writes `cancelled` again, so the last word any version reads is the cancel's; after
/// a `running` it says the run started and exits 1, never "it will not run". (The earlier lt's
/// starter is stood in for by a process that writes its line and exits.)
#[test]
fn a_cancel_says_truly_what_an_earlier_lts_starter_did() {
    let p = project(NIGHT);
    hold(&p, "a", &traced("a"));
    hold(&p, "b", &traced("b"));
    for (n, what) in [(1, "left"), (2, "running")] {
        let dir = p.state_dir().join(format!("held/{n}"));
        let line = format!(r#"{{"event":"{what}","t":1930435800.0,"attempt":1,"why":"leave"}}"#);
        let mut child = p
            .program("sh")
            .arg("-c")
            .arg(format!(
                "sleep 1; printf '%s\\n' '{line}' >> '{}'",
                dir.join("events.jsonl").display()
            ))
            .spawn()
            .unwrap();
        let claim = serde_json::json!({
            "pid": child.id(),
            "pid_start": linear_time::fsutil::process_started(child.id()),
            "host": linear_time::fsutil::hostname(),
            "t": 1_930_435_800.0,
            "by": "drain:night",
            "attempt": 1,
        });
        std::fs::write(dir.join("claim.json"), claim.to_string()).unwrap();
        let o = at(&p, IN_NIGHT, &["queue", "cancel", &n.to_string()]);
        let _ = child.wait();
        let ev = events(&p, n);
        if what == "left" {
            assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
            assert_eq!(ev.last().unwrap()["event"], "cancelled", "{ev:?}");
            assert_eq!(
                ev.iter().filter(|e| e["event"] == "cancelled").count(),
                2,
                "{ev:?}"
            );
        } else {
            assert_eq!(o.code, 1, "{}{}", o.stdout, o.stderr);
            assert!(
                o.stderr.contains("#2 started before it could be taken out")
                    && o.stderr.contains("lt queue cancel 2 --running"),
                "{}",
                o.stderr
            );
            assert!(!o.stdout.contains("it will not run"), "{}", o.stdout);
        }
    }
    assert_eq!(trace(&p), Vec::<String>::new());
}

/// A process standing in for an earlier lt's starter of `#n`, claimed as its attempt 1: after a
/// second it runs `then` (a shell line; `D` is the run's directory), as such a starter would on
/// being taken out of the queue, or on its turn coming. Its claim is made as a starter makes it.
fn earlier_starter(p: &Project, n: u32, then: &str) -> Child {
    let dir = p.state_dir().join(format!("held/{n}"));
    let child = p
        .program("sh")
        .arg("-c")
        .arg(format!("D='{}'; sleep 1; {then}", dir.display()))
        .spawn()
        .unwrap();
    let claim = serde_json::json!({
        "pid": child.id(),
        "pid_start": linear_time::fsutil::process_started(child.id()),
        "host": linear_time::fsutil::hostname(),
        "t": 1_930_435_800.0,
        "by": "drain:night",
        "attempt": 1,
    });
    std::fs::write(dir.join("claim.json"), claim.to_string()).unwrap();
    child
}

/// What an earlier lt's starter does when it is taken out of the queue: its claim set aside,
/// then `left` (why `leave`) of its attempt, which that lt reads as held again.
const EARLIER_LEAVES: &str = r#"mkdir -p "$D/claims"; mv "$D/claim.json" "$D/claims/1.json"; printf '%s\n' '{"event":"left","t":1930435800.0,"attempt":1,"why":"leave"}' >> "$D/events.jsonl""#;

/// What an earlier lt's starter does when its turn has come: `running` of its attempt, then its
/// command (here a sleep, ended by the stop's TERM).
const EARLIER_STARTS: &str = r#"printf '%s\n' "{\"event\":\"running\",\"t\":1930435800.0,\"attempt\":1,\"pid\":$$}" >> "$D/events.jsonl"; exec sleep 30"#;

/// `cancel N --running` of a run being started by an earlier lt's starter, which knows no such
/// stop, gets what a plain cancel gets. Taken out of the queue, that starter writes `left`
/// (held again, to it): the stop writes `stopped` again after it, so the last word any version
/// reads is the stop's, and runs the hook once, as no starter will. Where that starter's turn had
/// come and it started the command, the stop goes on as a stop of a running run: the command is
/// signalled, and it never says the run "leaves before its command starts".
#[test]
fn a_stop_of_an_earlier_lts_starter_is_what_a_cancel_of_one_is() {
    let p = hooked_project(r#""{id}", "{state}", "{exit}""#, HOOK);
    hold(&p, "a", &traced("a"));
    hold(&p, "b", &traced("b"));
    // Taken out as it waited: it leaves, and the stop is the last word.
    let mut starter = earlier_starter(&p, 1, EARLIER_LEAVES);
    let o = at(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "1", "--running", "--by", "ana"],
    );
    let _ = starter.wait();
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let ev = events(&p, 1);
    assert_eq!(ev.last().unwrap()["event"], "stopped", "{ev:?}");
    assert!(ev.iter().any(|e| e["event"] == "left"), "{ev:?}");
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: stopped"));
    let calls = hook_calls(&p);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0][..3], ["1", "stopped", ""], "{calls:?}");
    // Its turn come: it started its command, and the stop stops it as a running run.
    let mut starter = earlier_starter(&p, 2, EARLIER_STARTS);
    let o = at(&p, IN_NIGHT, &["queue", "cancel", "2", "--running"]);
    let _ = starter.wait();
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        !o.stdout.contains("before its command") && !o.stdout.contains("leaves before"),
        "{}",
        o.stdout
    );
    assert!(o.stdout.contains("#2 stopped"), "{}", o.stdout);
    assert!(o.stdout.contains("its starter (pid"), "{}", o.stdout);
    assert!(p.ok(&["queue", "show", "2"]).contains("#2 ci: stopped"));
    // Nothing of either was run by a drain after.
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), Vec::<String>::new());
}

/// A plain cancel that finds the run started by an earlier lt's starter says so (`--running`
/// stops it), and the `cancelled` it wrote is history: the run reads as running, as that lt reads
/// it too. Stopped, then retried, its next attempt starts and runs: nothing written before the
/// retry counts against the attempt after it. Nor is it said to be taken out as it waited.
#[test]
fn a_cancel_that_found_the_run_started_leaves_no_cancel_in_force() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let mut starter = earlier_starter(&p, 1, EARLIER_STARTS);
    let o = at(&p, IN_NIGHT, &["queue", "cancel", "1"]);
    assert_eq!(o.code, 1, "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("cancel 1 --running"), "{}", o.stderr);
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: running"));
    let o = at(&p, IN_NIGHT, &["queue", "cancel", "1", "--running"]);
    let _ = starter.wait();
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    p.ok(&["queue", "retry", "1"]);
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["x began", "x ended"], "attempt 2 ran");
    let v = json_at(&p, MORNING, &["queue", "summary"], &[]);
    let out = v["taken_out"].as_array().cloned().unwrap_or_default();
    assert!(out.is_empty(), "{v}");
}

/// A claim keeps the version of the lt that made it, so a later lt can tell its starter.
#[test]
fn a_claim_keeps_the_version_of_the_lt_that_made_it() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let cl: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(claim(&p, 1)).unwrap()).unwrap();
    assert_eq!(cl["version"], env!("CARGO_PKG_VERSION"), "{cl}");
}

/// The hook of an attempt stopped before its command runs once where its starter is killed
/// after the stop and before it leaves: no one was there to run it, so the next drain of its
/// window runs it, setting the dead starter's claim aside under the lock, and a retry after runs
/// none. Meanwhile `lt await` answers the stop: "stopped", 0, and 1 under `--status`, never a run
/// still going.
#[test]
fn a_stop_before_the_command_runs_its_hook_once_when_its_starter_is_killed() {
    let p = hooked_project(r#""{id}", "{state}", "{exit}""#, HOOK);
    hold(&p, "x", &traced("x"));
    let (file, var) = pause(&p, "claimed");
    let mut starter = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    let o = at(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "1", "--running", "--by", "ana"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let o = at(&p, IN_NIGHT, &["await", "--until", "ended", "#1"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        o.stdout.starts_with("stopped: #1") && o.stdout.contains("(by ana)"),
        "{}",
        o.stdout
    );
    let o = at(
        &p,
        IN_NIGHT,
        &["await", "--until", "ended", "--status", "#1"],
    );
    assert_eq!(o.code, 1, "{}{}", o.stdout, o.stderr);
    starter.kill().unwrap();
    let _ = starter.wait();
    assert!(hook_calls(&p).is_empty(), "{:?}", hook_calls(&p));
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let calls = hook_calls(&p);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0][..3], ["1", "stopped", ""], "{calls:?}");
    p.ok(&["queue", "retry", "1"]);
    assert_eq!(hook_calls(&p).len(), 1, "{:?}", hook_calls(&p));
    assert_eq!(trace(&p), Vec::<String>::new());
}

/// The hook of an attempt stopped before its command runs once where its starter leaves just
/// after the stop: who runs it is decided under the lock the stop is written under (the
/// starter, which was alive then), never asked again after the lock is let go.
#[test]
fn a_stop_before_the_command_runs_its_hook_once_when_its_starter_leaves_at_once() {
    let p = hooked_project(r#""{id}", "{state}", "{exit}""#, HOOK);
    hold(&p, "x", &traced("x"));
    let (file, var) = pause(&p, "claimed");
    let starter = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    // The stop held just after its lock is let go, before it says anything.
    let stop_file = p.path().join("pause-stop");
    let stop = spawn_with(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "1", "--running"],
        &[(
            "LT_TEST_HELD_PAUSE",
            &format!("stop-decided:{}", stop_file.display()),
        )],
    );
    paused(&stop_file);
    std::fs::write(&file, "").unwrap();
    let o = finish(starter);
    assert_eq!(o.code, 79, "{}{}", o.stdout, o.stderr);
    std::fs::write(&stop_file, "").unwrap();
    let o = finish(stop);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let calls = hook_calls(&p);
    assert_eq!(calls.len(), 1, "{calls:?}");
}

/// The hook of an attempt stopped before its command runs once, as `stopped`, where its starter
/// then fails before its turn (its directory or its configuration unreadable, here a failure
/// made at its entering): the starter, which the stop left the hook to, runs it as it sets its
/// claim aside, and the stop does not take its `left` for an earlier lt's (whose hook the stop
/// would run); a drain and a retry after run none.
#[test]
fn a_stop_before_the_command_runs_its_hook_once_when_the_start_then_fails() {
    let p = hooked_project(r#""{id}", "{state}", "{exit}""#, HOOK);
    hold(&p, "x", &traced("x"));
    let (file, var) = pause(&p, "claimed");
    let starter = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_PAUSE", &var), ("LT_TEST_HELD_FAIL", "enter")],
    );
    paused(&file);
    let stop = spawn(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "1", "--running", "--by", "ana"],
    );
    until("the stop written", || {
        events(&p, 1).iter().any(|e| e["event"] == "stopped")
    });
    std::fs::write(&file, "").unwrap();
    let o = finish(starter);
    assert_ne!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let o = finish(stop);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(!o.stdout.contains("an earlier lt's"), "{}", o.stdout);
    let calls = hook_calls(&p);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0][..3], ["1", "stopped", ""], "{calls:?}");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    p.ok(&["queue", "retry", "1"]);
    assert_eq!(hook_calls(&p).len(), 1, "{:?}", hook_calls(&p));
    assert_eq!(trace(&p), Vec::<String>::new());
}

/// The hook of an attempt stopped before its command, whose starter then finds its directory
/// gone and leaves for good, says `stopped`, as the run's state does, never `left`; once.
#[test]
fn a_stop_before_the_command_then_a_directory_gone_hooks_as_stopped() {
    let p = hooked_project(r#""{id}", "{state}", "{exit}""#, HOOK);
    let sub = p.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let o = p.run_at(
        &sub,
        &[
            "queue", "hold", "--for", "in sub", "ci", "--", "touch", "marker",
        ],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    let (file, var) = pause(&p, "claimed");
    let starter = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    let stop = spawn(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "1", "--running", "--by", "ana"],
    );
    until("the stop written", || {
        events(&p, 1).iter().any(|e| e["event"] == "stopped")
    });
    std::fs::remove_dir(&sub).unwrap();
    std::fs::write(&file, "").unwrap();
    let _ = finish(starter);
    let o = finish(stop);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(!o.stdout.contains("an earlier lt's"), "{}", o.stdout);
    let calls = hook_calls(&p);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0][..3], ["1", "stopped", ""], "{calls:?}");
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: stopped"));
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(hook_calls(&p).len(), 1, "{:?}", hook_calls(&p));
    assert!(!sub.join("marker").exists());
}

/// A retry refused (here by `max_retries`) runs no hook, as a refusal writes nothing: the hook
/// missed by a stopped attempt whose starter died is run by a retry only where it holds the run
/// again, or by the next drain.
#[test]
fn a_retry_refused_runs_no_missed_hook() {
    let p = Project::new(None);
    let bin = common::programs(&p.path(), &[("hook", HOOK)]);
    p.write(
        "linear-time.toml",
        &format!(
            "root = true\n{NIGHT}[queue.held]\nmax_retries = 0\non_end = [{:?}, \"{{id}}\", \"{{state}}\"]\n",
            bin.join("hook").display().to_string()
        ),
    );
    p.ok(&["allow", "--yes"]);
    hold(&p, "x", &traced("x"));
    let (file, var) = pause(&p, "claimed");
    let mut starter = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    let o = at(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "1", "--running", "--by", "ana"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    starter.kill().unwrap();
    let _ = starter.wait();
    let o = at(&p, IN_NIGHT, &["queue", "retry", "1"]);
    assert_ne!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("max_retries"), "{}", o.stderr);
    assert!(hook_calls(&p).is_empty(), "{:?}", hook_calls(&p));
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let calls = hook_calls(&p);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0][..2], ["1", "stopped"], "{calls:?}");
}

/// A stop of a starting run says truly that its starter has left the queue once it has set its
/// claim aside, though it is still running the run's hook (here held until a file is made): the
/// stop does not wait the hook out, nor say the starter "has not left the queue yet".
#[test]
fn a_stop_says_the_starter_left_while_it_runs_a_slow_hook() {
    let p = hooked_project(
        r#""{id}", "{state}""#,
        // Bounded, so a hook left behind by a failing test ends by itself.
        &format!(
            "i=0; while [ ! -f hookgate ] && [ $i -lt 600 ]; do sleep 0.05; i=$((i+1)); done; {HOOK}"
        ),
    );
    hold(&p, "x", &traced("x"));
    let (file, var) = pause(&p, "claimed");
    let starter = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    let stop = spawn(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "1", "--running", "--by", "ana"],
    );
    until("the stop written", || {
        events(&p, 1).iter().any(|e| e["event"] == "stopped")
    });
    std::fs::write(&file, "").unwrap();
    let o = finish(stop);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.contains("has left"), "{}{}", o.stdout, o.stderr);
    assert!(!o.stdout.contains("not left"), "{}{}", o.stdout, o.stderr);
    assert!(hook_calls(&p).is_empty(), "{:?}", hook_calls(&p));
    std::fs::write(p.path().join("hookgate"), "").unwrap();
    let o = finish(starter);
    assert_eq!(o.code, 79, "{}{}", o.stdout, o.stderr);
    let calls = hook_calls(&p);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0][..2], ["1", "stopped"], "{calls:?}");
}

/// The last word reads its own attempt: a starter whose attempt a `retried` has closed since
/// its claim (written here by hand, as no `retry` is let in while the starter lives) leaves at
/// its last word, never starting the command, though the run reads as held again.
#[test]
fn a_starter_whose_attempt_was_retried_meanwhile_leaves_at_its_last_word() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let (file, var) = pause(&p, "claimed");
    let starter = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    append_event(
        &p,
        1,
        &serde_json::json!({"event": "retried", "t": 1_930_435_800.0, "attempt": 1}),
    );
    std::fs::write(&file, "").unwrap();
    let o = finish(starter);
    assert_eq!(o.code, 79, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), Vec::<String>::new());
    assert!(events(&p, 1).iter().all(|e| e["event"] != "running"));
}

/// A starter leaving at its last word sets aside its own claim alone: where its attempt was
/// closed and the run claimed again meanwhile (by hand here: the first claim set aside and a
/// `retried` written, as a retry would), the second starter's claim stays, and it starts the
/// command.
#[test]
fn a_leaving_starter_sets_aside_its_own_claim_alone() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let (file, var) = pause(&p, "claimed");
    let first = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    let aside = p.state_dir().join("held/1/claims");
    std::fs::create_dir_all(&aside).unwrap();
    std::fs::rename(claim(&p, 1), aside.join("1.json")).unwrap();
    append_event(
        &p,
        1,
        &serde_json::json!({"event": "retried", "t": 1_930_435_800.0, "attempt": 1}),
    );
    let second_file = p.path().join("pause-second");
    let second = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[(
            "LT_TEST_HELD_PAUSE",
            &format!("claimed:{}", second_file.display()),
        )],
    );
    paused(&second_file);
    let theirs: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(claim(&p, 1)).unwrap()).unwrap();
    assert_eq!(theirs["pid"], second.id(), "{theirs}");
    std::fs::write(&file, "").unwrap();
    let o = finish(first);
    assert_eq!(o.code, 79, "{}{}", o.stdout, o.stderr);
    let still: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(claim(&p, 1)).unwrap()).unwrap();
    assert_eq!(still["pid"], second.id(), "{still}");
    std::fs::write(&second_file, "").unwrap();
    let o = finish(second);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["x began", "x ended"]);
}

/// The last word's lock orders a cancel against a start: a cancel sent while a starter holds
/// it, between reading the run and writing `running`, waits for it, then finds the run going
/// and is refused, naming `--running`; the run runs once. (Held there by the starter's own stop
/// point, inside the lock: without the lock the cancel would be written meanwhile and read by no
/// one, and the run would start after a cancel that said it would not.)
#[test]
fn a_cancel_sent_while_a_starter_holds_its_last_word_waits_and_finds_it_running() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let (file, var) = pause(&p, "last-word");
    let starter = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    let cancel = spawn(&p, IN_NIGHT, &["queue", "cancel", "1"]);
    std::thread::sleep(Duration::from_millis(1000));
    std::fs::write(&file, "").unwrap();
    let c = finish(cancel);
    assert_eq!(c.code, 2, "{}{}", c.stdout, c.stderr);
    assert!(
        c.stderr.contains("#1 is running") && c.stderr.contains("--running"),
        "{}",
        c.stderr
    );
    let o = finish(starter);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["x began", "x ended"]);
    assert!(events(&p, 1).iter().all(|e| e["event"] != "cancelled"));
}

/// `lt queue summary` gives runs cancelled or stopped as they waited their turn in the opening
/// a line of their own, "taken out", with why and by whom: neither among the runs started nor
/// among those left unrun.
#[test]
fn summary_says_a_run_taken_out_as_it_waited() {
    let p = project(&format!("{NIGHT}{ONE_AT_A_TIME}"));
    hold_for(&p, "ana", "one", &traced("one"));
    hold_for(&p, "ana", "two", &traced("two"));
    hold_for(&p, "ana", "three", &traced("three"));
    let blocking = blocker(&p, IN_NIGHT);
    let drain = spawn(&p, IN_NIGHT, &["queue", "drain"]);
    until("#1 claimed", || claim(&p, 1).exists());
    let o = at(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "1", "--running", "--by", "bo"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    until("#2 claimed", || claim(&p, 2).exists());
    let o = at(&p, IN_NIGHT, &["queue", "cancel", "2", "--by", "bo"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    until("#3 claimed", || claim(&p, 3).exists());
    std::fs::write(p.path().join("gate"), "").unwrap();
    assert_eq!(finish(blocking).code, 0);
    let o = finish(drain);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let said = at(&p, MORNING, &["queue", "summary"]).stdout;
    assert!(said.contains("taken out as it waited:"), "{said}");
    assert!(
        said.contains("#1 ci for \"one\", asked by ana: stopped by bo before its command"),
        "{said}"
    );
    assert!(
        said.contains("#2 ci for \"two\", asked by ana: cancelled by bo before its command"),
        "{said}"
    );
    assert!(said.contains("left:\n  none"), "{said}");
    let v = json_at(&p, MORNING, &["queue", "summary"], &[]);
    let out = v["taken_out"].as_array().cloned().unwrap_or_default();
    assert_eq!(out.len(), 2, "{v}");
    assert_eq!(out[0]["id"], 1, "{v}");
    assert_eq!(out[0]["why"], "stopped", "{v}");
    assert_eq!(out[1]["why"], "cancelled", "{v}");
    let runs = v["runs"].as_array().cloned().unwrap_or_default();
    assert_eq!(runs.len(), 1, "{v}");
    assert_eq!(runs[0]["id"], 3, "{v}");
}

/// A run cancelled while merely held, its attempt of the opening over (its command ended, or it
/// left the queue unrun) and a cancel written after, is not "taken out as it waited" in that
/// opening's summary: the cancel took out no start. Its attempt is told as it ended, as ever.
#[test]
fn a_run_cancelled_while_merely_held_is_not_taken_out_as_it_waited() {
    const NOON: &str = "2031-03-05T12:00:00Z";
    const AFTER: &str = "2031-03-05T13:00:00Z";
    // Its command ran and failed; retried at noon, then cancelled.
    let p = project(NIGHT);
    hold_for(&p, "ana", "x", "exit 3");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 1, "{}{}", o.stdout, o.stderr);
    let o = at(&p, NOON, &["queue", "retry", "1"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let o = at(&p, NOON, &["queue", "cancel", "1", "--by", "bo"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let said = at(&p, AFTER, &["queue", "summary"]).stdout;
    assert!(!said.contains("taken out as it waited"), "{said}");
    let v = json_at(&p, AFTER, &["queue", "summary"], &[]);
    assert_eq!(v["taken_out"].as_array().map_or(0, Vec::len), 0, "{v}");
    assert_eq!(v["runs"].as_array().map_or(0, Vec::len), 1, "{v}");
    // It gave up its wait in the queue (held again), then was cancelled at noon.
    let p = project(&format!("{NIGHT}{ONE_AT_A_TIME}"));
    hold_for(&p, "ana", "y", &traced("y"));
    let b = blocker(&p, IN_NIGHT);
    let o = at(
        &p,
        IN_NIGHT,
        &[
            "run",
            "--queue",
            "--max-wait",
            "0.3 s",
            "--then",
            "fail",
            "--held-run",
            "1",
        ],
    );
    assert_eq!(o.code, 75, "{}", o.stderr);
    std::fs::write(p.path().join("gate"), "").unwrap();
    assert_eq!(finish(b).code, 0);
    let o = at(&p, NOON, &["queue", "cancel", "1", "--by", "bo"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let said = at(&p, AFTER, &["queue", "summary"]).stdout;
    assert!(!said.contains("taken out as it waited"), "{said}");
    assert!(said.contains("left unrun (gave-up)"), "{said}");
    let v = json_at(&p, AFTER, &["queue", "summary"], &[]);
    assert_eq!(v["taken_out"].as_array().map_or(0, Vec::len), 0, "{v}");
}

/// A held run whose estimate would rest on one other call alone starts with none, as its plan
/// gives none: its `running` keeps no `estimated`.
#[test]
fn a_start_keeps_no_estimate_resting_on_one_other_call() {
    let p = project(NIGHT);
    p.made_up(MadeUp {
        kind: Some("trial"),
        ..MadeUp::call("tool run alpha", 0.05)
    });
    let tool = p.write("tool", "#!/bin/sh\nexit 0\n");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p.ok(&[
        "queue", "hold", "--for", "b", "--asker", "ana", "fresh", "--", "./tool", "run", "delta",
    ]);
    let v = json_at(&p, common::NOW, &["queue", "held"], &[]);
    assert!(v["plans"][0]["rows"][0]["minutes"].is_null(), "{v}");
    assert_eq!(v["plans"][0]["rows"][0]["refused"]["calls"], 1, "{v}");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let started = events(&p, 1)
        .into_iter()
        .find(|e| e["event"] == "running")
        .expect("#1 started");
    assert!(
        started
            .get("estimated")
            .is_none_or(serde_json::Value::is_null),
        "{started}"
    );
}

/// A held run whose class runs it at the background's priority is planned as its start
/// estimates it: from the background runs of its kind, once its class is found, so the plan, the
/// start and `mine` give one figure.
#[test]
fn a_held_run_of_a_background_class_is_planned_as_it_starts() {
    let p = project(&format!(
        "{NIGHT}[queue.classes.bg]\nkinds = [\"ci\"]\nbackground = true\n"
    ));
    for _ in 0..3 {
        p.made_up(MadeUp::kind("ci", 1.0));
        p.made_up(MadeUp {
            machine: "test-machine (background)",
            ..MadeUp::kind("ci", 7.0)
        });
    }
    p.ok(&[
        "queue", "hold", "--for", "b", "--asker", "ana", "ci", "--", "true",
    ]);
    let v = json_at(&p, common::NOW, &["queue", "held"], &[]);
    let planned = v["plans"][0]["rows"][0]["minutes"]
        .as_f64()
        .expect("a figure");
    assert_eq!(planned, 7.0, "{v}");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let started = events(&p, 1)
        .into_iter()
        .find(|e| e["event"] == "running")
        .expect("#1 started");
    assert_eq!(started["estimated"].as_f64(), Some(planned), "{started}");
}

/// A held run with a kind that has no run of its own is estimated in the plan as its start
/// estimates it, by its kind and its call: the plan's figure, the one its start keeps and the
/// one `mine` compares it with are one (here borrowed from its call's family).
#[test]
fn the_plan_the_start_and_mine_give_one_estimate() {
    let p = project(NIGHT);
    for (call, m) in [
        ("tool run alpha", 1.0),
        ("tool run beta", 2.0),
        ("tool run gamma", 3.0),
    ] {
        for _ in 0..3 {
            p.made_up(MadeUp::call(call, m));
        }
    }
    // The call itself (`./tool run delta`, whose call is `tool run delta`), not `sh -c LINE`.
    let tool = p.write("tool", "#!/bin/sh\nexit 0\n");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p.ok(&[
        "queue", "hold", "--for", "b", "--asker", "ana", "fresh", "--", "./tool", "run", "delta",
    ]);
    let v = json_at(&p, common::NOW, &["queue", "held"], &[]);
    let planned = v["plans"][0]["rows"][0]["minutes"]
        .as_f64()
        .expect("a figure");
    assert_eq!(
        v["plans"][0]["rows"][0]["borrowing"]["from"], "family",
        "{v}"
    );
    // lt 1.1.0's plan gave `borrowed` as the family's words: it still does.
    assert_eq!(v["plans"][0]["rows"][0]["borrowed"], "tool run", "{v}");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let started = events(&p, 1)
        .into_iter()
        .find(|e| e["event"] == "running")
        .expect("#1 started");
    assert_eq!(started["estimated"].as_f64(), Some(planned), "{started}");
    let v = json_at(&p, MORNING, &["queue", "mine", "--asker", "ana"], &[]);
    assert_eq!(v["runs"][0]["estimated"].as_f64(), Some(planned), "{v}");
    // Kept with the start, and marked wherever the figure is shown after.
    assert_eq!(started["borrowing"]["from"], "family", "{started}");
    assert_eq!(v["runs"][0]["borrowing"]["from"], "family", "{v}");
    let said = at(&p, MORNING, &["queue", "mine", "--asker", "ana"]).stdout;
    assert!(
        said.contains("against about") && said.contains("(borrowed)"),
        "{said}"
    );
    let said = at(&p, MORNING, &["queue", "summary"]).stdout;
    assert!(
        said.contains("against about") && said.contains("(borrowed)"),
        "{said}"
    );
}

/// A drain that reaches `until` with runs left writes each its `left` (`why: "until"`) once,
/// as a drain called between openings does.
#[test]
fn a_drain_that_reaches_until_keeps_each_run_left() {
    let p = project(NIGHT);
    hold(
        &p,
        "long",
        &format!("echo long began >> trace; {}", gated("long")),
    );
    hold(&p, "after", &traced("after"));
    let now = clock_file(&p, "2031-03-05T08:29:00Z");
    let drain = spawn(&p, &now, &["queue", "drain"]);
    until("#1 going", || trace(&p).contains(&"long began".to_string()));
    set_clock(&p, "2031-03-05T08:31:00Z");
    std::fs::write(p.path().join("gate"), "").unwrap();
    let o = finish(drain);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        o.stdout
            .contains("left for the next opening: #2 (until passed)"),
        "{}",
        o.stdout
    );
    let last = last_event(&p, 2);
    assert_eq!(last["event"], "left", "{last}");
    assert_eq!(last["why"], "until", "{last}");
    let left: Vec<_> = left_lines(&p)
        .into_iter()
        .filter(|l| l["held"] == 2)
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
    // A drain between openings writes no second line for that opening.
    at(&p, PAST_UNTIL, &["queue", "drain"]);
    assert_eq!(left_lines(&p).iter().filter(|l| l["held"] == 2).count(), 1);
}

/// A starter that fails after its claim and before the command starts says so itself (`left`,
/// `why: "failed"`, with the error), sets its claim aside, and the run stays held for the
/// next start: never "lost". (The failure is a test's, at the step that enters its directory.)
#[test]
fn a_starter_that_fails_after_its_claim_says_so_and_the_run_stays_held() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let o = finish(spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_FAIL", "enter")],
    ));
    assert_ne!(o.code, 0, "{}", o.stdout);
    let last = last_event(&p, 1);
    assert_eq!(last["event"], "left", "{last}");
    assert_eq!(last["why"], "failed", "{last}");
    assert!(
        last["error"]
            .as_str()
            .is_some_and(|e| e.contains("a test's failure at enter")),
        "{last}"
    );
    assert!(!claim(&p, 1).exists(), "its claim set aside");
    assert!(
        p.state_dir().join("held/1/claims/1.json").is_file(),
        "kept aside"
    );
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: held"));
    // The next start runs it, once.
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["x began", "x ended"]);
    assert!(!o.stdout.contains("lost"), "{}", o.stdout);
}

/// A drain's run refused because another starter claimed it meanwhile was not started here:
/// "not started", named, and no failure of the drain.
#[test]
fn a_drains_run_claimed_by_a_hand_meanwhile_is_not_started_and_no_failure() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let (file, var) = pause(&p, "claim");
    let drain = spawn_with(
        &p,
        IN_NIGHT,
        &["queue", "drain"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    let o = at(&p, IN_NIGHT, &["run", "--held-run", "1"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    std::fs::write(&file, "").unwrap();
    let o = finish(drain);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        o.stdout.contains("#1 not started: claimed by pid") && o.stdout.contains("by hand"),
        "{}",
        o.stdout
    );
    assert_eq!(trace(&p), ["x began", "x ended"], "run once");
}

/// The command's process group is kept in the run's history as it starts (`group`, after
/// `running`), so what stops the run later reaches all it started.
#[test]
fn a_held_runs_history_keeps_its_process_group() {
    let p = project(NIGHT);
    hold(&p, "g", "echo $$ > leader");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let leader: i64 = std::fs::read_to_string(p.path().join("leader"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let names: Vec<_> = events(&p, 1)
        .iter()
        .map(|e| e["event"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, ["held", "running", "group", "ended"]);
    let group = events(&p, 1)
        .into_iter()
        .find(|e| e["event"] == "group")
        .unwrap();
    assert_eq!(group["pgid"], leader, "{group}");
}

/// With `[queue.held] enabled = false`, a start by hand refuses as the drain does.
#[test]
fn turned_off_a_start_by_hand_refuses() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    p.write(
        "linear-time.toml",
        &format!("root = true\n{NIGHT}[queue.held]\nenabled = false\n"),
    );
    let o = at(&p, IN_NIGHT, &["run", "--held-run", "1"]);
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("enabled = false"), "{}", o.stderr);
    assert_eq!(trace(&p), Vec::<String>::new());
}

/// `log` of a run started by hand says when, and by which process.
#[test]
fn log_of_a_run_started_by_hand_says_when_and_by_which_process() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    assert_eq!(at(&p, IN_NIGHT, &["run", "--held-run", "1"]).code, 0);
    let o = at(&p, IN_NIGHT, &["queue", "log", "1"]);
    assert_ne!(o.code, 0);
    assert!(
        o.stderr
            .contains("started by hand at 2031-03-05 00:10 (pid "),
        "{}",
        o.stderr
    );
}

/// A drain of every window goes on past one another drain holds, and says it skipped it.
#[test]
fn a_drain_of_every_window_skips_one_being_drained_and_says_so() {
    let p = project(&format!(
        "{NIGHT}[queue.windows.zz]\nfrom = \"00:00\"\nuntil = \"06:00\"\n[queue.classes.light]\nkinds = [\"ci\"]\nat_once = 4\n"
    ));
    p.ok(&[
        "queue",
        "hold",
        "--window",
        "night",
        "--for",
        "held open",
        "ci",
        "--",
        "sh",
        "-c",
        &gated("night"),
    ]);
    p.ok(&[
        "queue",
        "hold",
        "--window",
        "zz",
        "--for",
        "after",
        "ci",
        "--",
        "sh",
        "-c",
        &traced("zz"),
    ]);
    let first = spawn(&p, IN_NIGHT, &["queue", "drain", "--window", "night"]);
    until("the night's run claimed", || claim(&p, 1).is_file());
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(trace(&p).contains(&"zz ended".to_string()), "{}", o.stdout);
    assert!(
        o.stderr
            .contains("skipped the window night: it is being drained by pid"),
        "{}",
        o.stderr
    );
    std::fs::write(p.path().join("gate"), "").unwrap();
    assert_eq!(finish(first).code, 0);
}

// ------------------------------------------------- a starter killed at each point

/// Killed after its claim and before its command started: the run never ran, so the next
/// drain sets the claim aside (`left`, `why: "failed"`) and runs it, once.
#[test]
fn a_starter_killed_after_its_claim_is_run_by_the_next_drain() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let o = finish(spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_STOP", "claimed")],
    ));
    assert_eq!(o.code, 9, "{}", o.stderr);
    assert!(claim(&p, 1).is_file());
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["x began", "x ended"]);
    assert!(events(&p, 1).iter().any(|e| e["why"] == "failed"));
    at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(trace(&p), ["x began", "x ended"], "once");
}

/// Killed while its command goes: the command is not run again, and is not called lost while
/// its group still runs; once it has ended, the next drain ends the run as lost, once.
#[test]
fn a_starter_killed_while_its_command_goes_is_never_run_twice() {
    let p = project(NIGHT);
    hold(&p, "x", &format!("echo x began >> trace; {}", gated("x")));
    let mut starter = spawn(&p, IN_NIGHT, &["run", "--held-run", "1"]);
    until("its group kept", || {
        events(&p, 1).iter().any(|e| e["event"] == "group")
    });
    starter.kill().unwrap();
    starter.wait().unwrap();
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        o.stdout
            .contains("#1: its starter is gone; its command still runs"),
        "{}",
        o.stdout
    );
    assert!(events(&p, 1).iter().all(|e| e["event"] != "ended"));
    std::fs::write(p.path().join("gate"), "").unwrap();
    until("the command ended", || {
        trace(&p).contains(&"x ended".to_string())
    });
    // Its group gone too: lost, once.
    until("the group gone", || {
        let o = at(&p, IN_NIGHT, &["queue", "drain"]);
        o.stdout.contains("#1 ended as lost")
    });
    at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(trace(&p), ["x began", "x ended"], "run once");
    assert_eq!(
        events(&p, 1)
            .iter()
            .filter(|e| e["event"] == "ended")
            .count(),
        1
    );
}

/// Killed after `ended`: the run stays ended, never lost, never run again.
#[test]
fn a_starter_killed_after_ended_leaves_the_run_ended() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let o = finish(spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("LT_TEST_HELD_STOP", "ended")],
    ));
    assert_eq!(o.code, 9, "{}", o.stderr);
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(!o.stdout.contains("lost"), "{}", o.stdout);
    assert_eq!(trace(&p), ["x began", "x ended"]);
    let last = last_event(&p, 1);
    assert_eq!(last["event"], "ended", "{last}");
    assert_eq!(last["exit"], 0, "{last}");
}

/// A drain killed while its runs go: they go on, the next drain leaves them alone (their
/// starters live), and each runs once.
#[test]
fn a_drain_killed_while_its_runs_go_leaves_them_to_end_once() {
    let p = project(NIGHT);
    hold(&p, "x", &format!("echo x began >> trace; {}", gated("x")));
    let mut drain = spawn(&p, IN_NIGHT, &["queue", "drain"]);
    until("#1 going", || {
        events(&p, 1).iter().any(|e| e["event"] == "group")
    });
    drain.kill().unwrap();
    drain.wait().unwrap();
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(!o.stdout.contains("#1 ci started"), "{}", o.stdout);
    std::fs::write(p.path().join("gate"), "").unwrap();
    until("#1 ended", || last_event(&p, 1)["event"] == "ended");
    assert_eq!(last_event(&p, 1)["exit"], 0);
    at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(trace(&p), ["x began", "x ended"]);
}

/// Two starters let go together, many times over: one runs the run, the other starts
/// nothing; never both.
#[test]
fn two_starters_let_go_together_run_it_once() {
    let p = project(NIGHT);
    for round in 1..=8_u32 {
        hold(&p, "race", &format!("echo r{round} >> trace"));
        let n = round.to_string();
        let (file, var) = pause(&p, &format!("claim{round}"));
        let var = var.replacen(&format!("claim{round}:"), "claim:", 1);
        let a = spawn_with(
            &p,
            IN_NIGHT,
            &["run", "--held-run", &n],
            &[("LT_TEST_HELD_PAUSE", &var)],
        );
        let b = spawn_with(
            &p,
            IN_NIGHT,
            &["run", "--held-run", &n],
            &[("LT_TEST_HELD_PAUSE", &var)],
        );
        paused(&file);
        std::fs::write(&file, "").unwrap();
        let codes = [finish(a).code, finish(b).code];
        assert!(codes.contains(&0) && codes.contains(&2), "{codes:?}");
        let ran = trace(&p)
            .iter()
            .filter(|l| **l == format!("r{round}"))
            .count();
        assert_eq!(ran, 1, "round {round}");
    }
}

/// A window set by a project's file never allowed starts nothing by a drain (a rule by use: it
/// only made runs wait until a drain starts them by it): `hold` and `held` say a drain will
/// refuse it, and why; the drain refuses it naming the file and `lt allow`; once allowed, it
/// drains.
#[test]
fn a_window_a_file_not_allowed_sets_is_refused_by_the_drain() {
    let p = Project::new(Some(NIGHT));
    let file = p.path().join("linear-time.toml").display().to_string();
    let o = p.run(
        &[
            "queue",
            "hold",
            "--for",
            "x",
            "ci",
            "--",
            "sh",
            "-c",
            &traced("x"),
        ],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stderr.contains("the window night is set or changed by")
            && o.stderr.contains(&file)
            && o.stderr.contains("lt allow"),
        "{}",
        o.stderr
    );
    let held = p.ok(&["queue", "held"]);
    assert!(held.contains("a drain starts no run by it"), "{held}");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_ne!(o.code, 0);
    assert!(
        o.stderr.contains(&file) && o.stderr.contains("lt allow"),
        "{}",
        o.stderr
    );
    assert_eq!(trace(&p), Vec::<String>::new());
    let o = at(&p, IN_NIGHT, &["queue", "drain", "--window", "night"]);
    assert_ne!(o.code, 0);
    assert_eq!(trace(&p), Vec::<String>::new());
    p.ok(&["allow", "--yes"]);
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["x began", "x ended"]);
}

/// A directory's own file is a project's file too: a window it changes, never allowed, is
/// refused by a drain run there, naming that file.
#[test]
fn a_window_a_directorys_file_changes_is_refused_by_the_drain() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let sub = p.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(
        sub.join("linear-time.toml"),
        "[queue.windows.night]\nat_once = 3\n",
    )
    .unwrap();
    let o = at_in(&p, &sub, IN_NIGHT, &["queue", "drain"]);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(
        o.stderr
            .contains(&sub.join("linear-time.toml").display().to_string()),
        "{}",
        o.stderr
    );
    assert_eq!(trace(&p), Vec::<String>::new());
}

/// The lock orders a cancel against a claim: a cancel let in between the claim's reading of
/// the state and its taking of the claim waits for the lock, then finds the run being started
/// and takes it out: the starter, at its last word, reads the cancel and starts nothing. (Without
/// the lock, the cancel would be written between the read and the claim, and only the starter's
/// last word would stand between it and the command.)
#[test]
fn a_cancel_let_in_between_the_read_and_the_claim_waits_then_takes_it_out() {
    let p = project(&format!("{NIGHT}{ONE_AT_A_TIME}"));
    hold(&p, "x", &traced("x"));
    // The starter, once let go, waits its turn behind this: so the cancel, which waits for the
    // lock its claim holds, finds it being started, whichever of the two the lock lets in next.
    let b = blocker(&p, IN_NIGHT);
    let (file, var) = pause(&p, "read");
    let starter = spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--queue", "--held-run", "1"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    let mut cancel = spawn(&p, IN_NIGHT, &["queue", "cancel", "1"]);
    // Time to reach the lock: with it, the cancel waits whatever the time; without it, it
    // would have cancelled by now.
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        cancel.try_wait().unwrap().is_none(),
        "the cancel went ahead while a claim was being made"
    );
    std::fs::write(&file, "").unwrap();
    let c = finish(cancel);
    assert_eq!(c.code, 0, "{}{}", c.stdout, c.stderr);
    assert!(c.stdout.contains("#1 cancelled"), "{}", c.stdout);
    let o = finish(starter);
    assert_eq!(o.code, 79, "{}{}", o.stdout, o.stderr);
    assert!(
        !trace(&p).contains(&"x began".to_string()),
        "{:?}",
        trace(&p)
    );
    assert_eq!(last_event(&p, 1)["event"], "cancelled");
    std::fs::write(p.path().join("gate"), "").unwrap();
    assert_eq!(finish(b).code, 0);
}

/// A start by hand under another `LINEAR_TIME_CONFIG` than the runs were held under is refused,
/// naming both, as a drain's is: it would read another configuration, and trust its file as
/// named.
#[test]
fn a_start_by_hand_under_another_configuration_is_refused() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let other = p.path().join("other.toml");
    std::fs::write(&other, format!("root = true\n{NIGHT}")).unwrap();
    let o = finish(
        p.command(&["run", "--held-run", "1"])
            .env("LINEAR_TIME_TEST_NOW", IN_NIGHT)
            .env("LINEAR_TIME_CONFIG", &other)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(
        o.stderr.contains("LINEAR_TIME_CONFIG unset")
            && o.stderr.contains(&other.display().to_string()),
        "{}",
        o.stderr
    );
    assert_eq!(trace(&p), Vec::<String>::new());
    assert!(!claim(&p, 1).exists());
}

/// The configuration a run was held under is read as it was recorded, a whole path: held from
/// the root under a relative `LINEAR_TIME_CONFIG`, it starts by hand from a directory below
/// under the relative name that leads to the same file.
#[test]
fn a_relative_configuration_is_read_as_the_path_recorded() {
    let p = project(NIGHT);
    let mut c = p.command(&[
        "queue",
        "hold",
        "--for",
        "x",
        "ci",
        "--",
        "sh",
        "-c",
        &traced("x"),
    ]);
    c.env("LINEAR_TIME_CONFIG", "linear-time.toml");
    assert!(c.status().unwrap().success());
    let sub = p.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let o = finish(
        p.command(&["run", "--held-run", "1"])
            .current_dir(&sub)
            .env("LINEAR_TIME_TEST_NOW", IN_NIGHT)
            .env("LINEAR_TIME_CONFIG", "../linear-time.toml")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["x began", "x ended"]);
}

/// A `LINEAR_TIME_CONFIG` that is not UTF-8 text is never taken for unset (which would read
/// whatever the walk finds, and trust it): every command that reads the configuration fails,
/// naming the variable, and a held run is not started.
#[test]
fn a_configuration_named_by_a_path_not_utf8_fails_plainly() {
    use std::os::unix::ffi::OsStringExt;
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let named = std::ffi::OsString::from_vec(b"/nowhere/\xffconfig.toml".to_vec());
    for args in [&["queue", "held"][..], &["run", "--held-run", "1"][..]] {
        let o = finish(
            p.command(args)
                .env("LINEAR_TIME_TEST_NOW", IN_NIGHT)
                .env("LINEAR_TIME_CONFIG", &named)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        assert_ne!(o.code, 0, "{args:?}: {}", o.stdout);
        assert!(
            o.stderr.contains("LINEAR_TIME_CONFIG is not UTF-8 text"),
            "{args:?}: {}",
            o.stderr
        );
    }
    assert_eq!(trace(&p), Vec::<String>::new());
}
/// A drain's runs are classed as every run is: a class a project's file sets classes none of
/// them until the file is allowed (the one rule for classes). A never-allowed file adds a class
/// with a large `at_once` for the held kind; the drained run does not go in it.
#[test]
fn a_class_from_a_file_not_allowed_classes_no_drained_run() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[queue.classes.many]\nkinds = [\"ci\"]\nat_once = 8\n",
    ));
    for _ in 0..5 {
        p.made_up(MadeUp::kind("ci", 1.0));
    }
    let user = p.path().join(".user-config/linear-time");
    std::fs::create_dir_all(&user).unwrap();
    std::fs::write(
        user.join("config.toml"),
        "[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"08:30\"\nend_by = \"09:00\"\n",
    )
    .unwrap();
    hold(&p, "x", &traced("x"));
    let o = at(&p, IN_NIGHT, &["queue", "drain", "--window", "night"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let run = p
        .lines("runs")
        .into_iter()
        .find(|l| l["held"] == 1)
        .expect("#1's run line");
    assert_ne!(run["class"], "many", "{run}");
}

/// `retry`: an ended run held again, its claim set aside and kept, `retried` by who asked; it
/// runs again at the next drain. Past `[queue.held] max_retries` (1 unless set) it is refused,
/// naming the bound, and nothing is written. A run still held, or one that can never run where
/// it was held (`left` as outside or gone), is refused, saying what to do instead.
#[test]
fn retry_holds_an_ended_run_again_within_its_bound() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    hold(&p, "y", &traced("y"));
    let o = p.run(&["queue", "retry", "2"], None);
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("#2 is held"), "{}", o.stderr);
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let said = p.ok(&["queue", "retry", "1", "--by", "ana"]);
    assert!(said.contains("#1 held again"), "{said}");
    let last = last_event(&p, 1);
    assert_eq!(
        (&last["event"], &last["by"]),
        (&"retried".into(), &"ana".into())
    );
    assert!(!claim(&p, 1).exists(), "the claim set aside");
    assert!(p.state_dir().join("held/1/claims/1.json").is_file());
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(
        trace(&p),
        [
            "x began", "x ended", "y began", "y ended", "x began", "x ended"
        ]
    );
    // Each attempt's lines carry its number, the claim the number it will be set aside as, and
    // `retried` the number it closes.
    let numbered: Vec<(String, serde_json::Value)> = events(&p, 1)
        .into_iter()
        .filter(|e| e["event"] != "held")
        .map(|e| {
            (
                e["event"].as_str().unwrap().to_string(),
                e["attempt"].clone(),
            )
        })
        .collect();
    let want: Vec<(String, serde_json::Value)> = [
        ("running", 1),
        ("group", 1),
        ("ended", 1),
        ("retried", 1),
        ("running", 2),
        ("group", 2),
        ("ended", 2),
    ]
    .into_iter()
    .map(|(e, k)| (e.to_string(), k.into()))
    .collect();
    assert_eq!(numbered, want);
    let attempt = |path: std::path::PathBuf| -> serde_json::Value {
        serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(path).unwrap()).unwrap()
            ["attempt"]
            .clone()
    };
    assert_eq!(attempt(p.state_dir().join("held/1/claims/1.json")), 1);
    assert_eq!(attempt(claim(&p, 1)), 2);
    let before = events(&p, 1).len();
    let o = p.run(&["queue", "retry", "1"], None);
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("max_retries"), "{}", o.stderr);
    assert_eq!(events(&p, 1).len(), before, "a refusal writes nothing");
    assert!(claim(&p, 1).exists());
}

/// `max_retries` is a number from 0 to 10; a larger one than is in force without it, from a
/// file not allowed, is held back until `lt allow`.
#[test]
fn max_retries_is_bounded_and_held_back_where_larger() {
    let p = Project::new(Some(&format!("{NIGHT}[queue.held]\nmax_retries = 11\n")));
    let o = p.run(&["config"], None);
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("max_retries"), "{}", o.stderr);
    let p = Project::new(Some(&format!("{NIGHT}[queue.held]\nmax_retries = 3\n")));
    let out = p.ok(&["config"]);
    assert!(
        out.contains("held back until `lt allow`: queue.held.max_retries = 3"),
        "{out}"
    );
    p.ok(&["allow", "--yes"]);
    let out = p.ok(&["config"]);
    assert!(
        !out.contains("queue.held.max_retries"),
        "allowed, it applies: {out}"
    );
}

/// A run left for good (its directory gone) is not retried: it is held again from where it
/// should run.
#[test]
fn a_run_left_for_good_is_not_retried() {
    let p = held_in_sub();
    std::fs::remove_dir_all(p.path().join("sub")).unwrap();
    at(&p, IN_NIGHT, &["queue", "drain"]);
    let o = p.run(&["queue", "retry", "1"], None);
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("hold it again"), "{}", o.stderr);
}

/// Retrying is holding again: under another configuration than the one runs still held were
/// held under it is refused, naming both; with none still held it goes, and the record is
/// rewritten to its own.
#[test]
fn retry_under_another_configuration_is_checked_as_a_hold() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    at(&p, IN_NIGHT, &["queue", "drain"]);
    hold(&p, "y", &traced("y"));
    let file = p.path().join("linear-time.toml").display().to_string();
    let retry = |p: &Project| {
        finish(
            p.command(&["queue", "retry", "1"])
                .env("LINEAR_TIME_CONFIG", &file)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    };
    let o = retry(&p);
    assert_ne!(o.code, 0);
    assert!(
        o.stderr.contains("LINEAR_TIME_CONFIG unset") && o.stderr.contains(&file),
        "{}",
        o.stderr
    );
    p.ok(&["queue", "cancel", "2"]);
    let o = retry(&p);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let record = std::fs::read_to_string(p.state_dir().join("held/config.json")).unwrap();
    assert!(record.contains(&file), "{record}");
}

/// A process of the test's own, by its id, still there (`kill -0`).
fn alive(p: &Project, pid: &str) -> bool {
    p.program("kill")
        .args(["-0", pid.trim()])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// A line that leaves a grandchild ignoring TERM (its id in `grandchild`; two minutes at most,
/// so a test that fails leaves nothing going), writes `began`, and waits for it.
const STUBBORN: &str = "sh -c 'trap \"\" TERM; echo $$ > grandchild; i=0; while [ $i -lt 1200 ]; do sleep 0.1; i=$((i+1)); done' & echo began >> trace; wait";

/// `cancel --running` stops a held run that is going, its whole group, a grandchild that
/// ignores TERM included (KILL after `stop_grace`), and keeps `stopped` by who asked, which a
/// later `ended` does not undo; the drain says it was stopped, and it is no failure of the
/// drain's. A plain `cancel` of a run going refuses, naming `cancel --running`.
#[test]
fn cancel_running_stops_the_whole_group_and_keeps_who_stopped_it() {
    let p = project(&format!("{NIGHT}[timer]\nstop_grace = 1\n"));
    hold(&p, "x", STUBBORN);
    let drain = spawn(&p, IN_NIGHT, &["queue", "drain"]);
    until("the grandchild going", || {
        std::fs::read_to_string(p.path().join("grandchild")).is_ok_and(|s| !s.trim().is_empty())
            && events(&p, 1).iter().any(|e| e["event"] == "group")
    });
    let pid = std::fs::read_to_string(p.path().join("grandchild")).unwrap();
    let o = p.run(&["queue", "cancel", "1"], None);
    assert_ne!(o.code, 0);
    assert!(
        o.stderr.contains("lt queue cancel 1 --running"),
        "{}",
        o.stderr
    );
    let o = at(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "1", "--running", "--by", "ana"],
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("#1 stopped"), "{}", o.stdout);
    until("the grandchild gone", || !alive(&p, &pid));
    let o = finish(drain);
    assert_eq!(
        o.code, 0,
        "a run stopped by a person is no failure: {}",
        o.stdout
    );
    assert!(o.stdout.contains("#1 stopped by ana"), "{}", o.stdout);
    let stopped: Vec<_> = events(&p, 1)
        .into_iter()
        .filter(|e| e["event"] == "stopped")
        .collect();
    assert_eq!(stopped.len(), 1);
    assert_eq!(stopped[0]["by"], "ana");
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: stopped"));
}

/// A run whose starter is gone while its group still runs is stopped by `cancel --running`
/// itself (TERM, then KILL after `stop_grace`); one claimed on another host is not stopped
/// from this one, and it says so; one not going is refused, naming plain `cancel`.
#[test]
fn cancel_running_without_its_starter_and_on_another_host() {
    use std::os::unix::process::CommandExt;
    let p = project(&format!("{NIGHT}[timer]\nstop_grace = 1\n"));
    hold(&p, "x", &traced("x"));
    hold(&p, "y", &traced("y"));
    hold(&p, "z", &traced("z"));
    let o = p.run(&["queue", "cancel", "3", "--running"], None);
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("lt queue cancel 3"), "{}", o.stderr);
    let mut gone = p.program("true").spawn().unwrap();
    let dead = gone.id();
    gone.wait().unwrap();
    let mut group = p
        .program("sh")
        .args([
            "-c",
            "trap '' TERM; i=0; while [ $i -lt 1200 ]; do sleep 0.1; i=$((i+1)); done",
        ])
        .process_group(0)
        .spawn()
        .unwrap();
    let pgid = group.id();
    let start = linear_time::fsutil::process_started(pgid);
    let here = linear_time::fsutil::hostname();
    for (n, host) in [(1, here.as_str()), (2, "another-host")] {
        std::fs::write(
            claim(&p, n),
            serde_json::json!({"pid": dead, "pid_start": 1, "host": host, "t": 1_930_384_900.0, "by": "drain:night"}).to_string(),
        )
        .unwrap();
        append_event(
            &p,
            n,
            &serde_json::json!({"event": "running", "t": 1_930_384_900.0, "pid": dead}),
        );
        append_event(
            &p,
            n,
            &serde_json::json!({"event": "group", "t": 1_930_384_900.0, "pgid": pgid, "pgid_start": start}),
        );
    }
    let o = p.run(&["queue", "cancel", "2", "--running"], None);
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("another-host"), "{}", o.stderr);
    assert!(
        group.try_wait().unwrap().is_none(),
        "nothing stopped from here"
    );
    // Reaped as it ends, as a process whose parent is gone is: a test's child left unreaped
    // would still be there to the look `cancel` takes after.
    let reaper = std::thread::spawn(move || group.wait());
    let o = p.run(&["queue", "cancel", "1", "--running", "--by", "ana"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    reaper.join().unwrap().unwrap();
    assert_eq!(last_event(&p, 1)["event"], "stopped");
}

/// A file's times set long past (`touch -t`, as old as 2020): older than any hour.
fn age(p: &Project, path: &std::path::Path) {
    let ok = p
        .program("touch")
        .args(["-t", "202001010000"])
        .arg(path)
        .status()
        .unwrap()
        .success();
    assert!(ok);
}

/// The findings of `lt doctor --json` with this id.
fn doctor_says(p: &Project, now: &str, id: &str) -> Vec<serde_json::Value> {
    let o = at(p, now, &["doctor", "--json"]);
    let all: serde_json::Value =
        serde_json::from_str(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}{}", o.stdout, o.stderr));
    all.as_array()
        .unwrap()
        .iter()
        .filter(|f| f["id"] == id)
        .cloned()
        .collect()
}

/// `held --remove-half N` removes a half-written run's directory (no `run.json`) older than an
/// hour, by its full path, and says what it removed; one younger, or one with a `run.json`, it
/// refuses. Doctor names the old one, with that command as the fix.
#[test]
fn a_half_written_run_is_named_by_doctor_and_removed_by_remove_half() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let half = p.state_dir().join("held/7");
    std::fs::create_dir(&half).unwrap();
    let o = p.run(&["queue", "held", "--remove-half", "7"], None);
    assert_ne!(o.code, 0, "younger than an hour: {}", o.stdout);
    assert!(o.stderr.contains("an hour"), "{}", o.stderr);
    assert!(half.is_dir());
    age(&p, &half);
    let f = doctor_says(&p, IN_NIGHT, "held.windows");
    assert!(
        f.iter().any(|f| f["fix"]
            .as_str()
            .is_some_and(|x| x.contains("lt queue held --remove-half 7"))),
        "{f:?}"
    );
    let o = p.run(&["queue", "held", "--remove-half", "1"], None);
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("run.json"), "{}", o.stderr);
    assert!(p.state_dir().join("held/1/run.json").is_file());
    let said = p.ok(&["queue", "held", "--remove-half", "7"]);
    assert!(said.contains(&half.display().to_string()), "{said}");
    assert!(!half.exists());
}

/// `lt doctor` says which runs are held, and that `lt queue drain` inside their window starts
/// them (an info: nothing is wrong yet); when a window passed with runs held and no drain, it
/// warns, until a drain has kept them left for that opening.
#[test]
fn doctor_says_which_runs_are_held_and_when_a_window_passed() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let f = doctor_says(&p, IN_NIGHT, "held.windows");
    assert!(
        f.iter().any(|f| f["status"] == "info"
            && f["what"]
                .as_str()
                .is_some_and(|x| x.contains("1 run(s) held") && x.contains("lt queue drain"))),
        "{f:?}"
    );
    // Inside its opening no window has passed (that nothing drains by itself here is
    // `doctor_warns_where_nothing_drains_held_runs_by_itself`'s).
    assert!(
        !f.iter()
            .any(|f| f["status"] == "warn"
                && f["what"].as_str().is_some_and(|x| x.contains("passed"))),
        "{f:?}"
    );
    let f = doctor_says(&p, PAST_UNTIL, "held.windows");
    assert!(
        f.iter().any(|f| f["status"] == "warn"
            && f["what"]
                .as_str()
                .is_some_and(|x| x.contains("night") && x.contains("passed"))),
        "{f:?}"
    );
    at(&p, PAST_UNTIL, &["queue", "drain"]);
    let f = doctor_says(&p, PAST_UNTIL, "held.windows");
    assert!(
        !f.iter()
            .any(|f| f["what"].as_str().is_some_and(|x| x.contains("passed"))),
        "{f:?}"
    );
}

/// How long a run was held is counted from when it was last held: a run drained in the night and
/// retried in the morning was not held through that night's opening. Doctor does not say that
/// window passed with it held, a drain after the window keeps no `left` for that opening, and
/// the record's `held_minutes` at its next start counts from the retry.
#[test]
fn a_retried_run_counts_as_held_from_its_retry() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let o = at(&p, PAST_UNTIL, &["queue", "retry", "1"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let f = doctor_says(&p, PAST_UNTIL, "held.windows");
    assert!(
        !f.iter()
            .any(|f| f["what"].as_str().is_some_and(|x| x.contains("passed"))),
        "{f:?}"
    );
    at(&p, PAST_UNTIL, &["queue", "drain"]);
    assert!(
        !events(&p, 1).iter().any(|e| e["event"] == "left"),
        "{:?}",
        events(&p, 1)
    );
    assert!(left_lines(&p).is_empty(), "{:?}", left_lines(&p));
    let o = at(&p, NEXT_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let runs: Vec<_> = p
        .lines("runs")
        .into_iter()
        .filter(|l| l["held"] == 1)
        .collect();
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!(runs[1]["held_minutes"].as_f64(), Some(910.0), "{}", runs[1]);
}

/// Doctor names a run that left for good (its directory gone), so it is not taken for held.
#[test]
fn doctor_names_a_run_left_for_good() {
    let p = held_in_sub();
    std::fs::remove_dir_all(p.path().join("sub")).unwrap();
    at(&p, IN_NIGHT, &["queue", "drain"]);
    let f = doctor_says(&p, IN_NIGHT, "held.windows");
    assert!(
        f.iter().any(|f| f["what"]
            .as_str()
            .is_some_and(|x| x.contains("#1") && x.contains("gone"))),
        "{f:?}"
    );
    assert!(
        f.iter().any(|f| f["status"] == "ok"),
        "an info leaves the check's ok: {f:?}"
    );
    // A day on, `lt queue show` alone says it.
    let f = doctor_says(&p, "2031-03-06T01:00:00Z", "held.windows");
    assert!(
        !f.iter()
            .any(|f| f["what"].as_str().is_some_and(|x| x.contains("#1"))),
        "{f:?}"
    );
}

/// A process of the test's own (`sh` looping two minutes at most), in a group of its own where
/// `own_group`, ignoring TERM where `stubborn`: its pid and when it started.
fn living(p: &Project, own_group: bool, stubborn: bool) -> (Child, u32, Option<u64>) {
    use std::os::unix::process::CommandExt;
    let line = format!(
        "{}i=0; while [ $i -lt 1200 ]; do sleep 0.1; i=$((i+1)); done",
        if stubborn { "trap '' TERM; " } else { "" }
    );
    let mut c = p.program("sh");
    c.args(["-c", &line]);
    if own_group {
        c.process_group(0);
    }
    let child = c.spawn().unwrap();
    let pid = child.id();
    (child, pid, linear_time::fsutil::process_started(pid))
}

/// A test's process group ended whole (KILL to the group, its leader reaped) and waited out
/// until none of it is left: a `sleep` its `sh` started outlives the `sh` a moment.
fn end_group(p: &Project, mut leader: Child, g: u32) {
    let _ = p
        .program("kill")
        .args(["-KILL", "--", &format!("-{g}")])
        .stderr(Stdio::null())
        .status();
    let _ = leader.wait();
    until("the group gone", || {
        !p.program("kill")
            .args(["-0", "--", &format!("-{g}")])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    });
}

/// `#n` going: its claim made by `pid` (started at `start`) on this host, `running` written, and
/// `group` where given.
fn going(p: &Project, n: u32, pid: u32, start: Option<u64>, group: Option<(u32, u64)>) {
    going_as(p, n, 1, pid, start, group);
}

/// As `going`, as the attempt `k`: its claim and its lines carry the number.
fn going_as(p: &Project, n: u32, k: u64, pid: u32, start: Option<u64>, group: Option<(u32, u64)>) {
    std::fs::write(
        claim(p, n),
        serde_json::json!({"pid": pid, "pid_start": start, "host": linear_time::fsutil::hostname(), "t": 1_930_384_900.0, "by": "drain:night", "attempt": k}).to_string(),
    )
    .unwrap();
    append_event(
        p,
        n,
        &serde_json::json!({"event": "running", "t": 1_930_384_900.0, "pid": pid, "attempt": k}),
    );
    if let Some((g, g0)) = group {
        append_event(
            p,
            n,
            &serde_json::json!({"event": "group", "t": 1_930_384_900.0, "pgid": g, "pgid_start": g0, "attempt": k}),
        );
    }
}

/// A process id that is gone, and a start no process has: a claim made by it is over, whatever
/// process takes the id meanwhile.
fn gone_pid(p: &Project) -> (u32, u64) {
    let mut gone = p.program("true").spawn().unwrap();
    let pid = gone.id();
    gone.wait().unwrap();
    (pid, 1)
}

/// The reviewer's probe: the starter lives and does not stop at TERM, and the newest `group`
/// line names a group that is not provably the run's (its leader's start does not match:
/// another attempt's, or a recycled id). That group is never signalled; `cancel --running`
/// says what it did and did not stop, and exits 1.
#[test]
fn cancel_running_never_signals_a_group_not_provably_the_runs() {
    let p = project(&format!("{NIGHT}[timer]\nstop_grace = 1\n"));
    hold(&p, "x", &traced("x"));
    let (mut starter, pid, start) = living(&p, false, true);
    let (mut other, g, g0) = living(&p, true, false);
    let wrong = g0.unwrap_or(0) + 7;
    going(&p, 1, pid, start, Some((g, wrong)));
    let o = p.run(&["queue", "cancel", "1", "--running", "--by", "ana"], None);
    let said = format!("{}{}", o.stdout, o.stderr);
    assert!(
        other.try_wait().unwrap().is_none(),
        "the other group lives: {said}"
    );
    assert_eq!(
        o.code, 1,
        "something may still run: 1, not a refusal's 2: {said}"
    );
    assert!(
        said.contains(&format!("group {g}")) && said.contains("not"),
        "{said}"
    );
    let _ = starter.kill();
    let _ = other.kill();
    let _ = starter.wait();
    let _ = other.wait();
}

/// With no `group` line for the run (a start by hand in a terminal writes none), `cancel
/// --running` stops the starter alone, and says the command's own processes were not swept.
#[test]
fn cancel_running_with_no_group_stops_the_starter_alone_and_says_so() {
    let p = project(&format!("{NIGHT}[timer]\nstop_grace = 1\n"));
    hold(&p, "x", &traced("x"));
    let (mut starter, pid, start) = living(&p, false, false);
    going(&p, 1, pid, start, None);
    // Reaped as it ends, as a starter's drain or shell reaps it: a test's child left unreaped is
    // still there (on Linux, with its start) to the look `cancel` takes after.
    let reaper = std::thread::spawn(move || starter.wait());
    let o = p.run(&["queue", "cancel", "1", "--running"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let said = format!("{}{}", o.stdout, o.stderr);
    assert!(said.contains("not swept"), "{said}");
    reaper.join().unwrap().unwrap();
}

/// A starter that has exited and is not yet reaped (a zombie: its shell reaps it at the next
/// prompt, `drain --wait` at its next look) is over: `cancel --running` says the run stopped and
/// exits 0, whether or not the claim recorded the starter's start.
#[test]
fn cancel_running_reads_a_starter_not_yet_reaped_as_over() {
    let p = project(&format!("{NIGHT}[timer]\nstop_grace = 1\n"));
    hold(&p, "x", &traced("x"));
    hold(&p, "y", &traced("y"));
    for (n, recorded) in [(1, true), (2, false)] {
        let (mut starter, pid, start) = living(&p, false, false);
        going(&p, n, pid, start.filter(|_| recorded), None);
        let o = p.run(&["queue", "cancel", &n.to_string(), "--running"], None);
        let _ = starter.wait();
        assert_eq!(
            o.code, 0,
            "start recorded: {recorded}: {}{}",
            o.stdout, o.stderr
        );
        assert!(o.stdout.contains(&format!("#{n} stopped")), "{}", o.stdout);
    }
}

/// `retry` refuses while the last attempt is not over: its claim's process still lives (it was
/// stopped, and has not yet ended). It says so and changes nothing; once that process is gone it
/// holds the run again.
#[test]
fn retry_refuses_while_the_last_attempts_starter_lives() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let (mut starter, pid, start) = living(&p, false, true);
    going(&p, 1, pid, start, None);
    append_event(
        &p,
        1,
        &serde_json::json!({"event": "stopped", "t": 1_930_384_901.0, "by": "ana"}),
    );
    let before = events(&p, 1).len();
    let o = p.run(&["queue", "retry", "1"], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(
        o.stderr.contains("still stopping") && o.stderr.contains(&pid.to_string()),
        "{}",
        o.stderr
    );
    assert_eq!(events(&p, 1).len(), before, "nothing written");
    assert!(claim(&p, 1).exists());
    let _ = starter.kill();
    let _ = starter.wait();
    p.ok(&["queue", "retry", "1"]);
    assert_eq!(last_event(&p, 1)["event"], "retried");
}

/// An earlier attempt's `group` line is never the run's group: with the current attempt started
/// with no group of its own (a start by hand in a terminal's foreground) and its starter not
/// stopping at TERM, `cancel --running` signals the starter alone, and the earlier attempt's
/// group, alive with the start it recorded (its id taken again, as it may be), lives on.
#[test]
fn cancel_running_never_signals_an_earlier_attempts_group() {
    let p = project(&format!("{NIGHT}[timer]\nstop_grace = 1\n"));
    hold(&p, "x", &traced("x"));
    let (mut other, g, g0) = living(&p, true, false);
    let (dead, dead_start) = gone_pid(&p);
    going_as(&p, 1, 1, dead, Some(dead_start), Some((g, g0.unwrap())));
    for (event, more) in [
        ("ended", serde_json::json!({"exit": 0})),
        ("retried", serde_json::json!({})),
    ] {
        let mut e = serde_json::json!({"event": event, "t": 1_930_384_901.0, "attempt": 1});
        e.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        append_event(&p, 1, &e);
    }
    std::fs::remove_file(claim(&p, 1)).unwrap();
    let (mut starter, pid, start) = living(&p, false, true);
    going_as(&p, 1, 2, pid, start, None);
    let o = p.run(&["queue", "cancel", "1", "--running"], None);
    let said = format!("{}{}", o.stdout, o.stderr);
    assert!(
        other.try_wait().unwrap().is_none(),
        "an earlier attempt's group lives: {said}"
    );
    assert_ne!(o.code, 0, "its starter has not exited: {said}");
    assert!(said.contains("not swept"), "{said}");
    let _ = starter.kill();
    let _ = other.kill();
    let _ = starter.wait();
    let _ = other.wait();
}

/// `retry` refuses while the last attempt's command still runs: its starter is gone, and the
/// group it recorded lives, with the start recorded. It says so and writes nothing; once the
/// group is gone it holds the run again.
#[test]
fn retry_refuses_while_the_last_attempts_group_lives() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let (other, g, g0) = living(&p, true, false);
    let (dead, dead_start) = gone_pid(&p);
    going_as(&p, 1, 1, dead, Some(dead_start), Some((g, g0.unwrap())));
    append_event(
        &p,
        1,
        &serde_json::json!({"event": "stopped", "t": 1_930_384_901.0, "by": "ana", "attempt": 1}),
    );
    let before = events(&p, 1).len();
    let o = p.run(&["queue", "retry", "1"], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(
        o.stderr.contains("still stopping") && o.stderr.contains(&format!("group {g}")),
        "{}",
        o.stderr
    );
    assert_eq!(events(&p, 1).len(), before, "nothing written");
    assert!(claim(&p, 1).exists());
    end_group(&p, other, g);
    p.ok(&["queue", "retry", "1"]);
    let last = last_event(&p, 1);
    assert_eq!(
        (&last["event"], &last["attempt"]),
        (&"retried".into(), &1.into())
    );
}

/// A claim made on another host is never judged over from this one: a run stopped there, whose
/// attempt has no `ended` yet, is not retried here, and nothing is written. Once its starter
/// there has written the attempt's `ended`, it is, on that line alone, and it says so.
#[test]
fn retry_never_judges_another_hosts_claim_over() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    std::fs::write(
        claim(&p, 1),
        serde_json::json!({"pid": 1, "pid_start": 1, "host": "another-host", "t": 1_930_384_900.0, "by": "drain:night", "attempt": 1}).to_string(),
    )
    .unwrap();
    for (event, more) in [
        ("running", serde_json::json!({"pid": 1})),
        ("stopped", serde_json::json!({"by": "ana"})),
    ] {
        let mut e = serde_json::json!({"event": event, "t": 1_930_384_900.0, "attempt": 1});
        e.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        append_event(&p, 1, &e);
    }
    let before = events(&p, 1).len();
    let o = p.run(&["queue", "retry", "1"], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("another-host"), "{}", o.stderr);
    assert_eq!(events(&p, 1).len(), before, "nothing written");
    append_event(
        &p,
        1,
        &serde_json::json!({"event": "ended", "t": 1_930_384_902.0, "exit": 143, "attempt": 1}),
    );
    let o = p.run(&["queue", "retry", "1"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stderr.contains("another-host") && o.stderr.contains("cannot be seen from here"),
        "{}",
        o.stderr
    );
}

/// A `group` line with no start recorded for its leader is never provably the run's: `cancel
/// --running` with the starter gone signals no such group, and says so.
#[test]
fn cancel_running_never_signals_a_group_with_no_start_recorded() {
    let p = project(&format!("{NIGHT}[timer]\nstop_grace = 1\n"));
    hold(&p, "x", &traced("x"));
    let (mut other, g, _) = living(&p, true, false);
    let (dead, dead_start) = gone_pid(&p);
    going_as(&p, 1, 1, dead, Some(dead_start), None);
    append_event(
        &p,
        1,
        &serde_json::json!({"event": "group", "t": 1_930_384_900.0, "pgid": g, "attempt": 1}),
    );
    let o = p.run(&["queue", "cancel", "1", "--running"], None);
    let said = format!("{}{}", o.stdout, o.stderr);
    assert!(
        other.try_wait().unwrap().is_none(),
        "the group lives: {said}"
    );
    assert!(said.contains(&format!("group {g}")), "{said}");
    let _ = other.kill();
    let _ = other.wait();
}

/// A lost run (its starter gone, and the group it recorded gone too) under `cancel --running`:
/// nothing of it runs, so it is said so and the command succeeds.
#[test]
fn cancel_running_of_a_run_with_nothing_left_succeeds() {
    let p = project(&format!("{NIGHT}[timer]\nstop_grace = 1\n"));
    hold(&p, "x", &traced("x"));
    let (was, g, g0) = living(&p, true, false);
    end_group(&p, was, g);
    let (dead, dead_start) = gone_pid(&p);
    going_as(&p, 1, 1, dead, Some(dead_start), Some((g, g0.unwrap())));
    let o = p.run(&["queue", "cancel", "1", "--running", "--by", "ana"], None);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.contains("#1 stopped"), "{}", o.stdout);
    assert!(
        o.stdout.contains("nothing of it was running"),
        "{}",
        o.stdout
    );
}

/// `retry` is checked as a hold is, in full: refused, writing nothing, where the run's window is
/// no longer set and where held runs are turned off; where a file not allowed sets the window,
/// it holds the run again and says that a drain will start no run by it until `lt allow`.
#[test]
fn retry_is_checked_as_a_hold_is() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let file = p.path().join("linear-time.toml");
    let before = events(&p, 1).len();
    std::fs::write(&file, "[time]\nzone = \"UTC\"\n").unwrap();
    p.ok(&["allow", "--yes"]);
    let o = p.run(&["queue", "retry", "1"], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("no longer set"), "{}", o.stderr);
    std::fs::write(&file, format!("{NIGHT}[queue.held]\nenabled = false\n")).unwrap();
    p.ok(&["allow", "--yes"]);
    let o = p.run(&["queue", "retry", "1"], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("enabled = false"), "{}", o.stderr);
    assert_eq!(events(&p, 1).len(), before, "a refusal writes nothing");
    assert!(claim(&p, 1).exists());
    std::fs::write(&file, NIGHT).unwrap();
    let o = p.run(&["queue", "retry", "1"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stderr.contains("the window night is set or changed by") && o.stderr.contains("lt allow"),
        "{}",
        o.stderr
    );
}

/// A held run that is going, held by its gate, and its drain: `#1`'s group recorded.
fn going_by_a_drain(p: &Project, vars: &[(&str, &str)]) -> Child {
    hold(p, "x", &gated("x"));
    let drain = spawn_with(p, IN_NIGHT, &["queue", "drain"], vars);
    until("the run going", || {
        events(p, 1).iter().any(|e| e["event"] == "group")
    });
    drain
}

/// Two `cancel --running` of one run at once: the held runs' lock orders them, so one stops it
/// and the other finds it stopped; one `stopped` is kept.
#[test]
fn two_cancels_at_once_stop_it_once() {
    let p = project(&format!("{NIGHT}[timer]\nstop_grace = 1\n"));
    let drain = going_by_a_drain(&p, &[]);
    let one = spawn(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "1", "--running", "--by", "ana"],
    );
    let two = spawn(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "1", "--running", "--by", "bo"],
    );
    let (one, two) = (finish(one), finish(two));
    let ok: Vec<_> = [&one, &two].into_iter().filter(|o| o.code == 0).collect();
    assert_eq!(
        ok.len(),
        1,
        "{} {} / {} {}",
        one.code,
        one.stderr,
        two.code,
        two.stderr
    );
    let refused = if one.code == 0 { &two } else { &one };
    assert!(refused.stderr.contains("is stopped"), "{}", refused.stderr);
    let stopped = events(&p, 1)
        .into_iter()
        .filter(|e| e["event"] == "stopped")
        .count();
    assert_eq!(stopped, 1);
    finish(drain);
}

/// A cancel racing the run's own end: the run ends while `cancel --running` has read it going
/// and not yet written `stopped`. A `stopped` after its attempt's `ended` is history, so the run
/// stays ended, the cancel says it had ended and signals nothing, and the drain reports its end.
#[test]
fn a_cancel_racing_the_runs_own_end_leaves_it_ended() {
    let p = project(&format!("{NIGHT}[timer]\nstop_grace = 1\n"));
    let drain = going_by_a_drain(&p, &[]);
    let (file, var) = pause(&p, "stopping");
    let cancel = spawn_with(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "1", "--running"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    std::fs::write(p.path().join("gate"), "").unwrap();
    until("the run ended", || {
        events(&p, 1).iter().any(|e| e["event"] == "ended")
    });
    std::fs::write(&file, "").unwrap();
    let o = finish(cancel);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.contains("had ended"), "{}", o.stdout);
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: ended"));
    let o = finish(drain);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.contains("#1 ended"), "{}", o.stdout);
}

/// A retry racing the drain's report: the run has ended and is retried before the drain that
/// started it reads what came of it. The drain reports the attempt it started, by its number
/// (ended, exit 0), and counts no failure.
#[test]
fn a_retry_racing_the_drains_report_is_no_failure() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let (file, var) = pause(&p, "ended");
    let drain = spawn_with(
        &p,
        IN_NIGHT,
        &["queue", "drain"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    let o = at(&p, IN_NIGHT, &["queue", "retry", "1"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    std::fs::write(&file, "").unwrap();
    let o = finish(drain);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.contains("#1 ended"), "{}", o.stdout);
    assert!(!o.stdout.contains("not started"), "{}", o.stdout);
}

/// A `run.json` appearing between `--remove-half`'s check and its removal (its writer was only
/// slow): the run is whole, so it is not removed, and it says so.
#[test]
fn a_run_json_appearing_during_remove_half_keeps_the_run() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let half = p.state_dir().join("held/7");
    std::fs::create_dir(&half).unwrap();
    age(&p, &half);
    let (file, var) = pause(&p, "remove-half");
    let remove = spawn_with(
        &p,
        IN_NIGHT,
        &["queue", "held", "--remove-half", "7"],
        &[("LT_TEST_HELD_PAUSE", &var)],
    );
    paused(&file);
    std::fs::write(half.join("run.json"), "{}").unwrap();
    std::fs::write(&file, "").unwrap();
    let o = finish(remove);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("run.json"), "{}", o.stderr);
    assert!(half.join("run.json").is_file());
}

/// A link where a half-written run's directory would be: doctor judges its age by the link's
/// own time, never by what it leads to, and `--remove-half` removes the link alone, saying so,
/// and leaves what it led to as it was.
#[test]
fn remove_half_of_a_link_removes_the_link_alone() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let outside = p.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("keep"), "").unwrap();
    let half = p.state_dir().join("held/7");
    std::os::unix::fs::symlink(&outside, &half).unwrap();
    let ok = p
        .program("touch")
        .args(["-h", "-t", "202001010000"])
        .arg(&half)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let f = doctor_says(&p, IN_NIGHT, "held.windows");
    assert!(
        f.iter().any(|f| f["fix"]
            .as_str()
            .is_some_and(|x| x.contains("--remove-half 7"))),
        "{f:?}"
    );
    let said = p.ok(&["queue", "held", "--remove-half", "7"]);
    assert!(said.contains("removed the link"), "{said}");
    assert!(std::fs::symlink_metadata(&half).is_err());
    assert!(outside.join("keep").is_file());
}

/// `retry` refuses where it cannot tell: the attempt recorded its group's id with no start for
/// its leader, and a group of that id lives. Signalling it needs proof; refusing does not. It
/// says it cannot tell, and what the person can do; once no group of that id lives, it goes.
#[test]
fn retry_refuses_while_a_group_it_cannot_tell_lives() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let (other, g, _) = living(&p, true, false);
    let (dead, dead_start) = gone_pid(&p);
    going_as(&p, 1, 1, dead, Some(dead_start), None);
    for e in [
        serde_json::json!({"event": "group", "t": 1_930_384_900.0, "pgid": g, "attempt": 1}),
        serde_json::json!({"event": "stopped", "t": 1_930_384_901.0, "by": "ana", "attempt": 1}),
    ] {
        append_event(&p, 1, &e);
    }
    let before = events(&p, 1).len();
    let o = p.run(&["queue", "retry", "1"], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(
        o.stderr.contains("cannot tell") && o.stderr.contains(&format!("pgrep -l -g {g}")),
        "{}",
        o.stderr
    );
    assert_eq!(events(&p, 1).len(), before, "nothing written");
    end_group(&p, other, g);
    p.ok(&["queue", "retry", "1"]);
}

/// A directory left in `held/removing/` (a `--remove-half` stopped between taking it aside and
/// removing it) is named by doctor, with what to do: look, then remove it, or move it back where
/// it holds a run.json.
#[test]
fn doctor_names_a_directory_left_being_removed() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let left = p.state_dir().join("held/removing/7");
    std::fs::create_dir_all(&left).unwrap();
    let f = doctor_says(&p, IN_NIGHT, "held.windows");
    assert!(
        f.iter().any(|f| f["status"] == "warn"
            && f["what"]
                .as_str()
                .is_some_and(|x| x.contains(&left.display().to_string()))),
        "{f:?}"
    );
}

// `lt queue drain --wait`: one a user, a look every 0.2 s in a debug build given `LT_TEST_WAIT`,
// on the tests' file clock, which the test moves between its looks.

/// Hold a run of `ci` at the moment `now` (its last hold is then, as a run held while the waiter
/// goes is), in `dir` (the project's root where None), with `vars`.
fn hold_at(
    p: &Project,
    dir: Option<&std::path::Path>,
    now: &str,
    line: &str,
    vars: &[(&str, &str)],
) {
    let mut c = p.command(&["queue", "hold", "--for", "x", "ci", "--", "sh", "-c", line]);
    c.current_dir(dir.map_or_else(|| p.path(), std::path::Path::to_path_buf))
        .env("LINEAR_TIME_TEST_NOW", now)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in vars {
        c.env(k, v);
    }
    let o = finish(c.spawn().unwrap());
    assert_eq!(o.code, 0, "{}", o.stderr);
}

/// Another checkout beside the project, sharing its user's state: a directory of its own under
/// the project's (a root of its own, so the project's file is never read there) with this
/// configuration, its file allowed. Its commands run as `at_in` runs them.
fn other_checkout(p: &Project, name: &str, config: &str) -> std::path::PathBuf {
    let dir = p.path().join(name);
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("linear-time.toml"),
        format!("root = true\n{config}"),
    )
    .unwrap();
    let o = at_in(p, &dir, "2031-03-04T10:00:00Z", &["allow", "--yes"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    dir
}

/// The waiter, started on the file clock `clock`, its looks counted beside `file`.
fn waiter(p: &Project, clock: &str, file: &std::path::Path, vars: &[(&str, &str)]) -> Child {
    let mut all = vec![("LT_TEST_WAIT", file.to_str().unwrap())];
    all.extend_from_slice(vars);
    spawn_with(p, clock, &["queue", "drain", "--wait"], &all)
}

/// The waiter's looks so far.
fn looks(file: &std::path::Path) -> u32 {
    std::fs::read_to_string(format!("{}.looks", file.display()))
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0)
}

/// Waits until the waiter has looked `n` more times.
fn after_looks(file: &std::path::Path, n: u32) {
    let k = looks(file);
    until("the waiter's looks", || looks(file) >= k + n);
}

/// The waiter told to end, and what it said.
fn stop_waiter(file: &std::path::Path, w: Child) -> Out {
    std::fs::write(file, "").unwrap();
    finish(w)
}

/// Waits until no drain of this checkout is going: each window's drain (`held/drain/W.pid`)
/// has exited. A run's trace says its command has ended, not that its drain has: a drain reads
/// its list again before each start, so a run held while it still goes is its to start.
fn drains_ended(p: &Project) {
    let dir = p.state_dir().join("held/drain");
    until("the drains ended", || {
        std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .all(|e| {
                e.path().extension().is_none_or(|x| x != "pid")
                    || std::fs::read_to_string(e.path())
                        .ok()
                        .and_then(|t| t.trim().parse::<u32>().ok())
                        .is_none_or(|pid| linear_time::fsutil::process_started(pid).is_none())
            })
    });
}

fn ended(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("trace"))
        .unwrap_or_default()
        .lines()
        .filter(|l| l.ends_with("ended"))
        .map(String::from)
        .collect()
}

/// `--wait` starts nothing before an opening; at it, one drain of the window starts what was
/// held while it slept, and another in the same opening only for a run held after that drain
/// started; a window added (and allowed) while it goes is drained at its own opening.
#[test]
fn wait_drains_each_window_at_its_opening_whatever_was_held_while_it_slept() {
    let p = project(NIGHT);
    let clock = clock_file(&p, "2031-03-04T23:00:00Z");
    let file = p.path().join("wait");
    let w = waiter(&p, &clock, &file, &[]);
    after_looks(&file, 2);
    hold(&p, "x", &traced("x"));
    hold(&p, "y", &traced("y"));
    after_looks(&file, 3);
    assert!(trace(&p).is_empty(), "nothing before its opening");
    set_clock(&p, IN_NIGHT);
    until("x and y", || ended(&p.path()).len() == 2);
    drains_ended(&p);
    after_looks(&file, 3);
    set_clock(&p, "2031-03-05T00:20:00Z");
    hold_at(&p, None, "2031-03-05T00:20:00Z", &traced("z"), &[]);
    until("z", || ended(&p.path()).len() == 3);
    std::fs::write(
        p.path().join("linear-time.toml"),
        format!("root = true\n{NIGHT}[queue.windows.day]\nfrom = \"12:00\"\nuntil = \"13:00\"\n"),
    )
    .unwrap();
    p.ok(&["allow", "--yes"]);
    let mut c = p.command(&[
        "queue",
        "hold",
        "--window",
        "day",
        "--for",
        "d",
        "ci",
        "--",
        "sh",
        "-c",
        &traced("d"),
    ]);
    c.env("LINEAR_TIME_TEST_NOW", "2031-03-05T00:30:00Z");
    assert!(c.status().unwrap().success());
    after_looks(&file, 3);
    assert_eq!(ended(&p.path()).len(), 3, "day's run waits for its opening");
    set_clock(&p, "2031-03-05T12:10:00Z");
    until("d", || ended(&p.path()).len() == 4);
    let o = stop_waiter(&file, w);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let starts = o
        .stdout
        .lines()
        .filter(|l| l.contains("started the drain"))
        .count();
    assert_eq!(starts, 3, "{}", o.stdout);
}

/// The clock jumping past a whole opening while the waiter sleeps starts nothing; the next
/// opening drains.
#[test]
fn wait_past_an_opening_starts_nothing_and_the_next_drains() {
    let p = project(NIGHT);
    let clock = clock_file(&p, "2031-03-04T23:00:00Z");
    hold(&p, "x", &traced("x"));
    let file = p.path().join("wait");
    let w = waiter(&p, &clock, &file, &[]);
    after_looks(&file, 2);
    set_clock(&p, PAST_UNTIL);
    after_looks(&file, 3);
    assert!(trace(&p).is_empty(), "{:?}", trace(&p));
    set_clock(&p, NEXT_NIGHT);
    until("x", || ended(&p.path()).len() == 1);
    let o = stop_waiter(&file, w);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
}

/// A run whose start fails before its command (a test's failure at the step that enters its
/// directory) is held again, and is still startable in the opening: the waiter starts no second
/// drain for it in that opening however often it looks, and tries it again at the next.
#[test]
fn wait_starts_a_run_whose_start_failed_once_an_opening() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let clock = clock_file(&p, "2031-03-04T23:00:00Z");
    let file = p.path().join("wait");
    let w = waiter(&p, &clock, &file, &[("LT_TEST_HELD_FAIL", "enter")]);
    after_looks(&file, 2);
    let failed = |p: &Project| {
        events(p, 1)
            .iter()
            .filter(|e| e["event"] == "left" && e["why"] == "failed")
            .count()
    };
    set_clock(&p, IN_NIGHT);
    until("its first start failed", || failed(&p) == 1);
    after_looks(&file, 15);
    assert_eq!(failed(&p), 1, "{:?}", events(&p, 1));
    set_clock(&p, NEXT_NIGHT);
    until("tried again at the next opening", || failed(&p) == 2);
    after_looks(&file, 15);
    let o = stop_waiter(&file, w);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(failed(&p), 2, "{:?}", events(&p, 1));
    assert!(trace(&p).is_empty(), "{:?}", trace(&p));
    let starts = o
        .stdout
        .lines()
        .filter(|l| l.contains("started the drain"))
        .count();
    assert_eq!(starts, 2, "{}", o.stdout);
}

/// The waiter reads no checkout's configuration, nor any configuration file: started inside a
/// checkout whose file no longer reads, it goes on (and so does `--print-unit`), where every
/// other command there refuses.
#[test]
fn wait_and_print_unit_read_no_configuration_where_they_are_started() {
    let p = project(NIGHT);
    std::fs::write(p.path().join("linear-time.toml"), "root = true\n[queue\n").unwrap();
    let o = at(&p, "2031-03-04T23:00:00Z", &["queue", "held"]);
    assert_eq!(o.code, 2, "the file is broken: {}{}", o.stdout, o.stderr);
    let clock = clock_file(&p, "2031-03-04T23:00:00Z");
    let file = p.path().join("wait");
    std::fs::write(&file, "").unwrap();
    let o = finish(waiter(&p, &clock, &file, &[]));
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(looks(&file), 1, "{}{}", o.stdout, o.stderr);
    for kind in ["launchd", "systemd"] {
        let o = at(
            &p,
            "2031-03-04T23:00:00Z",
            &["queue", "drain", "--print-unit", kind],
        );
        assert_eq!(o.code, 0, "{kind}: {}{}", o.stdout, o.stderr);
    }
}

/// A waiter started with `--stand-by` (as the printed unit starts it), where another holds the
/// lock, does not end: it stands by, looking at nothing, and when that one ends it takes the
/// lock, names itself in `drain-wait.pid` and drains the next opening.
#[test]
fn a_waiter_standing_by_takes_over_when_the_one_going_ends() {
    let p = project(NIGHT);
    let clock = clock_file(&p, "2031-03-04T23:00:00Z");
    let first = p.path().join("wait-first");
    let a = waiter(&p, &clock, &first, &[]);
    after_looks(&first, 1);
    hold(&p, "x", &traced("x"));
    let second = p.path().join("wait-second");
    let mut b = spawn_with(
        &p,
        &clock,
        &["queue", "drain", "--wait", "--stand-by"],
        &[("LT_TEST_WAIT", second.to_str().unwrap())],
    );
    after_looks(&first, 5);
    assert!(b.try_wait().unwrap().is_none(), "it stands by");
    assert_eq!(looks(&second), 0, "it looks at nothing while it stands by");
    let o = stop_waiter(&first, a);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    after_looks(&second, 1);
    let pid =
        std::fs::read_to_string(p.path().join(".user-state/linear-time/drain-wait.pid")).unwrap();
    assert!(pid.contains(&format!("\"pid\":{}", b.id())), "{pid}");
    set_clock(&p, IN_NIGHT);
    until("x", || ended(&p.path()).len() == 1);
    let o = stop_waiter(&second, b);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.contains("stands by"), "{}", o.stdout);
    assert!(o.stdout.contains("started the drain"), "{}", o.stdout);
}

/// Two checkouts whose runs were held under two configurations (each window set in the file
/// `LINEAR_TIME_CONFIG` named, used alone): one waiter, with neither, reads each checkout under
/// its own, and drains both.
#[test]
fn wait_reads_each_checkout_under_the_configuration_its_runs_were_held_under() {
    let p = project("[time]\nzone = \"UTC\"\n");
    let b = other_checkout(&p, "b", "[time]\nzone = \"UTC\"\n");
    // A file named by LINEAR_TIME_CONFIG is used alone, as its own checkout's: each in its root.
    let conf = |dir: &std::path::Path, name: &str| {
        let f = dir.join(format!("{name}.toml"));
        std::fs::write(&f, NIGHT).unwrap();
        f.display().to_string()
    };
    let (ca, cb) = (conf(&p.path(), "conf-a"), conf(&b, "conf-b"));
    hold_at(
        &p,
        None,
        "2031-03-04T10:00:00Z",
        &traced("a"),
        &[("LINEAR_TIME_CONFIG", &ca)],
    );
    hold_at(
        &p,
        Some(&b),
        "2031-03-04T10:00:00Z",
        &traced("b"),
        &[("LINEAR_TIME_CONFIG", &cb)],
    );
    let clock = clock_file(&p, IN_NIGHT);
    let file = p.path().join("wait");
    let w = waiter(&p, &clock, &file, &[]);
    until("both", || {
        ended(&p.path()).len() == 1 && ended(&b).len() == 1
    });
    let o = stop_waiter(&file, w);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
}

/// A checkout whose root is gone, one whose configuration no longer reads, and one whose reader
/// hangs (killed past its limit) are each said once, however many looks, while the project's
/// window drains; one whose file changed since it was allowed is skipped, said once.
#[test]
fn wait_says_each_checkout_it_cannot_drain_once_and_drains_the_rest() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let gone = other_checkout(&p, "gone", NIGHT);
    let broken = other_checkout(&p, "broken", NIGHT);
    let hangs = other_checkout(&p, "hangs", NIGHT);
    let changed = other_checkout(&p, "changed", NIGHT);
    for d in [&gone, &broken, &hangs, &changed] {
        hold_at(&p, Some(d), "2031-03-04T10:00:00Z", &traced("o"), &[]);
    }
    std::fs::remove_dir_all(&gone).unwrap();
    std::fs::write(
        broken.join("linear-time.toml"),
        "root = true\n[queue.windows.night\n",
    )
    .unwrap();
    std::fs::write(
        changed.join("linear-time.toml"),
        format!("root = true\n{NIGHT}# changed\n"),
    )
    .unwrap();
    let clock = clock_file(&p, IN_NIGHT);
    let file = p.path().join("wait");
    let hang = hangs.display().to_string();
    let w = waiter(
        &p,
        &clock,
        &file,
        &[("LT_TEST_LOOK_HANG", &hang), ("LT_TEST_LOOK_LIMIT", "1")],
    );
    until("x", || ended(&p.path()).len() == 1);
    after_looks(&file, 4);
    let o = stop_waiter(&file, w);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let said = format!("{}{}", o.stdout, o.stderr);
    for d in [&gone, &broken, &hangs, &changed] {
        let name = d.display().to_string();
        let n = said.lines().filter(|l| l.contains(&name)).count();
        assert_eq!(n, 1, "{name} said once: {said}");
        assert!(ended(d).is_empty(), "{name}");
    }
}

/// A reader's words are read as they come: one that says more than a pipe holds (200 KB of
/// warnings, say) still answers, and its checkout is drained; one that says more than the waiter
/// keeps (256 KiB) is stopped, and said to have printed too much, never to have hung.
#[test]
fn wait_reads_a_readers_words_as_they_come_and_stops_one_that_says_too_much() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let clock = clock_file(&p, IN_NIGHT);
    let file = p.path().join("wait");
    let w = waiter(
        &p,
        &clock,
        &file,
        &[
            ("LT_TEST_LOOK_NOISE", "200000"),
            ("LT_TEST_LOOK_LIMIT", "5"),
        ],
    );
    until("x", || ended(&p.path()).len() == 1);
    let o = stop_waiter(&file, w);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    drains_ended(&p);
    hold_at(&p, None, IN_NIGHT, &traced("y"), &[]);
    let file = p.path().join("wait-2");
    let w = waiter(
        &p,
        &clock,
        &file,
        &[
            ("LT_TEST_LOOK_NOISE", "400000"),
            ("LT_TEST_LOOK_LIMIT", "5"),
        ],
    );
    after_looks(&file, 2);
    let o = stop_waiter(&file, w);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let said = format!("{}{}", o.stdout, o.stderr);
    assert!(said.contains("printed more than 256 KiB"), "{said}");
    assert!(!said.contains("did not answer"), "{said}");
    assert_eq!(ended(&p.path()).len(), 1, "y waits");
}

/// The checkouts of a look are asked side by side, under the one time limit: three whose
/// readers hang are all asked at once, so a look costs the limit once, not once a checkout.
#[test]
fn wait_asks_the_checkouts_of_a_look_side_by_side() {
    let p = project(NIGHT);
    let dirs: Vec<std::path::PathBuf> = ["a", "b", "c"]
        .iter()
        .map(|n| other_checkout(&p, n, NIGHT))
        .collect();
    for d in &dirs {
        hold_at(&p, Some(d), "2031-03-04T10:00:00Z", &traced("o"), &[]);
    }
    let hanging = std::env::join_paths(&dirs).unwrap();
    let clock = clock_file(&p, "2031-03-04T23:00:00Z");
    let file = p.path().join("wait");
    let w = waiter(
        &p,
        &clock,
        &file,
        &[
            ("LT_TEST_LOOK_HANG", hanging.to_str().unwrap()),
            ("LT_TEST_LOOK_LIMIT", "20"),
        ],
    );
    let hung =
        |d: &std::path::PathBuf| std::path::PathBuf::from(format!("{}.hung", d.display())).exists();
    until("a reader asked", || dirs.iter().any(hung));
    let first = Instant::now();
    until("all three asked", || dirs.iter().all(hung));
    assert!(
        first.elapsed() < Duration::from_secs(10),
        "asked one after another: {:?}",
        first.elapsed()
    );
    for d in &dirs {
        std::fs::write(format!("{}.release", d.display()), "").unwrap();
    }
    let o = stop_waiter(&file, w);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
}

/// One waiter a user: a second ends at once, as a success, naming the first. Its log, past 1 MiB, is cut to
/// its last 256 KiB in place (the same file, which the unit holds open for appending).
#[test]
fn wait_is_one_a_user_and_cuts_its_log_in_place() {
    use std::os::unix::fs::MetadataExt;
    let p = project(NIGHT);
    let log = p.path().join(".user-state/linear-time/drain-wait.log");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    let mut text = "a line of the log\n".repeat(70_000);
    text.push_str("the last line\n");
    std::fs::write(&log, &text).unwrap();
    let ino = std::fs::metadata(&log).unwrap().ino();
    let clock = clock_file(&p, "2031-03-04T23:00:00Z");
    let file = p.path().join("wait");
    let w = waiter(&p, &clock, &file, &[]);
    after_looks(&file, 2);
    // A second ends at once, and as a success (a unit restarts only a failure), naming the first.
    let o = at(&p, "2031-03-04T23:00:00Z", &["queue", "drain", "--wait"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let said = format!("{}{}", o.stdout, o.stderr);
    assert!(said.contains(&format!("pid {}", w.id())), "{said}");
    let o = stop_waiter(&file, w);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let m = std::fs::metadata(&log).unwrap();
    assert_eq!(m.ino(), ino, "cut in place");
    assert!(m.len() <= 256 * 1024, "{}", m.len());
    assert!(
        std::fs::read_to_string(&log)
            .unwrap()
            .ends_with("the last line\n")
    );
}

/// `--print-unit launchd` and `systemd` print a unit that keeps this lt's `lt queue drain
/// --wait` going, by its full path, its words appended to the waiter's log in the user's state,
/// carrying `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `XDG_DATA_HOME` as they are set and never
/// `LINEAR_TIME_CONFIG` (standard error says it was left out, and why). It installs nothing.
#[test]
fn print_unit_prints_a_unit_for_the_waiter_and_installs_nothing() {
    let p = project(NIGHT);
    let exe = env!("CARGO_BIN_EXE_lt");
    let state = p.path().join(".user-state").display().to_string();
    let log = p
        .path()
        .join(".user-state/linear-time/drain-wait.log")
        .display()
        .to_string();
    let named = p.path().join("linear-time.toml").display().to_string();
    let launchd = vec![
        format!("<string>{exe}</string>"),
        "<string>--wait</string>\n    <string>--stand-by</string>".to_string(),
        "<key>KeepAlive</key>\n  <dict>\n    <key>SuccessfulExit</key>\n    <false/>".to_string(),
        "<key>AbandonProcessGroup</key>\n  <true/>".to_string(),
        "<string>linear-time.drain-wait</string>".to_string(),
        format!("<string>{log}</string>"),
        format!("<key>XDG_STATE_HOME</key>\n      <string>{state}</string>"),
    ];
    let systemd = vec![
        format!("ExecStart={exe} queue drain --wait --stand-by"),
        "KillMode=process".to_string(),
        "Restart=on-failure".to_string(),
        format!("StandardOutput=append:{log}"),
        format!("Environment=\"XDG_STATE_HOME={state}\""),
        "WantedBy=default.target".to_string(),
    ];
    for (kind, must) in [("launchd", launchd), ("systemd", systemd)] {
        let o = finish(
            p.command(&["queue", "drain", "--print-unit", kind])
                .env("LINEAR_TIME_CONFIG", &named)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        assert_eq!(o.code, 0, "{}", o.stderr);
        for m in must {
            assert!(o.stdout.contains(&m), "{kind}: {m}\n{}", o.stdout);
        }
        assert!(!o.stdout.contains(&named), "{}", o.stdout);
        assert!(o.stderr.contains("LINEAR_TIME_CONFIG"), "{}", o.stderr);
    }
    for unit in [
        ".home/Library/LaunchAgents/linear-time.drain-wait.plist",
        ".user-config/systemd/user/linear-time-drain-wait.service",
    ] {
        assert!(!p.path().join(unit).exists(), "{unit}");
    }
}

/// Doctor: runs held and no waiter going (the one its pid file names, living as recorded) is a
/// warning whose fix is `--print-unit`, the same whether a unit of lt's is missing or installed
/// and not running; with a waiter going the held runs are said alone. It never takes the
/// waiter's lock to look.
#[test]
fn doctor_warns_where_nothing_drains_held_runs_by_itself() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let warned = |p: &Project| {
        doctor_says(p, IN_NIGHT, "held.windows").iter().any(|f| {
            f["status"] == "warn"
                && f["fix"]
                    .as_str()
                    .is_some_and(|x| x.contains("lt queue drain --print-unit"))
        })
    };
    assert!(warned(&p));
    let clock = clock_file(&p, "2031-03-04T23:00:00Z");
    let file = p.path().join("wait");
    let w = waiter(&p, &clock, &file, &[]);
    after_looks(&file, 1);
    assert!(!warned(&p), "a waiter going");
    let o = stop_waiter(&file, w);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    for unit in [
        ".home/Library/LaunchAgents/linear-time.drain-wait.plist",
        ".user-config/systemd/user/linear-time-drain-wait.service",
    ] {
        let f = p.path().join(unit);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, "made by the test").unwrap();
    }
    assert!(
        warned(&p),
        "a unit installed and not running warns as a missing one does"
    );
}

/// Stopping the waiter stops nothing that is going (as a unit's stop does: its whole process
/// group signalled): the drain it started, and that drain's run, go on to their end, since each
/// drain is started in a session of its own.
#[test]
fn a_drain_and_its_run_outlive_the_waiter_stopped() {
    use std::os::unix::process::CommandExt;
    let p = project(NIGHT);
    hold(&p, "x", &gated("x"));
    let clock = clock_file(&p, IN_NIGHT);
    let file = p.path().join("wait");
    let mut c = p.command(&["queue", "drain", "--wait"]);
    c.env("LINEAR_TIME_TEST_NOW", &clock)
        .env("LT_TEST_WAIT", &file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let mut w = c.spawn().unwrap();
    until("the run going", || {
        events(&p, 1).iter().any(|e| e["event"] == "group")
    });
    let ok = p
        .program("kill")
        .args(["-TERM", "--", &format!("-{}", w.id())])
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let _ = w.wait();
    std::fs::write(p.path().join("gate"), "").unwrap();
    until("the run ended, the waiter stopped", || {
        ended(&p.path()).len() == 1
    });
    until("its end kept", || {
        events(&p, 1)
            .iter()
            .any(|e| e["event"] == "ended" && e["exit"] == 0)
    });
}

/// A waiter whose own program is gone or replaced under it (lt upgraded, or moved) can start
/// no drain with it: it says so once and ends with a failure, so its unit starts the new lt.
#[test]
fn a_waiter_whose_program_is_gone_ends_with_a_failure() {
    let p = project(NIGHT);
    let copy = p.path().join("lt-copy");
    std::fs::copy(env!("CARGO_BIN_EXE_lt"), &copy).unwrap();
    let clock = clock_file(&p, "2031-03-04T23:00:00Z");
    let file = p.path().join("wait");
    let w = p
        .program(&copy)
        .args(["queue", "drain", "--wait"])
        .env("LINEAR_TIME_TEST_NOW", &clock)
        .env("LT_TEST_WAIT", &file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    after_looks(&file, 1);
    std::fs::rename(&copy, p.path().join("lt-moved")).unwrap();
    let o = finish(w);
    assert_ne!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let said = format!("{}{}", o.stdout, o.stderr);
    assert!(said.contains("gone or replaced"), "{said}");
}

// `[queue.windows.NAME] keep_awake`: a keeper of the platform's own (macOS's `caffeinate`,
// Linux's `systemd-inhibit`), faked on `PATH`, that ends by itself with the run's starter.

/// The window every test drains, keeping the machine awake while its runs go.
const AWAKE: &str = "[time]\nzone = \"UTC\"\n[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"08:30\"\nkeep_awake = true\n";

/// A `PATH` whose first directory holds a fake of this platform's keeper: it writes its
/// arguments to `keeper.log`, waits as the real one does while the process it is given lives
/// (on Linux, by running the command it is given), then writes `ended`.
fn fake_keeper(p: &Project) -> String {
    let log = p.path().join("keeper.log").display().to_string();
    let script = if cfg!(target_os = "macos") {
        (
            "caffeinate",
            format!(
                "echo \"$*\" >> '{log}'\nwhile kill -0 \"$3\" 2>/dev/null; do sleep 0.05; done\necho ended >> '{log}'"
            ),
        )
    } else {
        (
            "systemd-inhibit",
            format!(
                "echo \"$*\" >> '{log}'\nwhile [ \"${{1#--}}\" != \"$1\" ]; do shift; done\n\"$@\"\necho ended >> '{log}'"
            ),
        )
    };
    let bin = common::programs(&p.path().join("keeper"), &[(script.0, &script.1)]);
    format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    )
}

fn keeper_log(p: &Project) -> Vec<String> {
    std::fs::read_to_string(p.path().join("keeper.log"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

/// A held run of a `keep_awake` window keeps the machine awake while it goes: the keeper is
/// started as its command starts, watching the run's starter, and ends by itself once the run
/// has ended.
#[test]
fn keep_awake_keeps_the_machine_awake_while_a_held_run_goes_and_its_keeper_ends_by_itself() {
    let p = project(AWAKE);
    let path = fake_keeper(&p);
    hold(&p, "x", &gated("x"));
    let d = spawn_with(&p, IN_NIGHT, &["queue", "drain"], &[("PATH", &path)]);
    until("the run going", || {
        events(&p, 1).iter().any(|e| e["event"] == "group")
    });
    until("the keeper started", || !keeper_log(&p).is_empty());
    let claim: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(claim(&p, 1)).unwrap()).unwrap();
    let starter = claim["pid"].as_u64().unwrap().to_string();
    let first = keeper_log(&p)[0].clone();
    let words: Vec<&str> = first.split_whitespace().collect();
    if cfg!(target_os = "macos") {
        assert_eq!(words, ["-i", "-w", starter.as_str()], "{first}");
    } else {
        assert!(first.starts_with("--what=idle --mode=block"), "{first}");
        assert_eq!(words.last(), Some(&starter.as_str()), "{first}");
    }
    assert!(
        !keeper_log(&p).contains(&"ended".to_string()),
        "it lasts while the run goes"
    );
    std::fs::write(p.path().join("gate"), "").unwrap();
    let o = finish(d);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    until("the keeper ended by itself", || {
        keeper_log(&p).contains(&"ended".to_string())
    });
    assert_eq!(keeper_log(&p).len(), 2, "{:?}", keeper_log(&p));
}

/// `keep_awake` starts a program, so a project's file not allowed sets it for nothing: no keeper
/// until `lt allow`, and then the next run has one.
#[test]
fn keep_awake_from_a_file_not_allowed_waits_for_lt_allow() {
    let p = Project::new(Some(AWAKE));
    for _ in 0..5 {
        p.made_up(MadeUp::kind("ci", 1.0));
    }
    let path = fake_keeper(&p);
    hold(&p, "x", &traced("x"));
    let by_hand = |p: &Project, n: &str| {
        finish(spawn_with(
            p,
            IN_NIGHT,
            &["run", "--held-run", n],
            &[("PATH", &path)],
        ))
    };
    let o = by_hand(&p, "1");
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(keeper_log(&p).is_empty(), "{:?}", keeper_log(&p));
    p.ok(&["allow", "--yes"]);
    hold(&p, "y", &traced("y"));
    let o = by_hand(&p, "2");
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    until("the keeper ended by itself", || {
        keeper_log(&p).contains(&"ended".to_string())
    });
    assert_eq!(keeper_log(&p).len(), 2, "{:?}", keeper_log(&p));
}

/// Doctor warns where a window keeps the machine awake and no keeper is to be had (its program
/// not on `PATH`), and not where one is.
#[test]
fn doctor_says_where_keep_awake_has_no_keeper() {
    let p = project(AWAKE);
    hold(&p, "x", &traced("x"));
    let says = |path: &str| -> Vec<serde_json::Value> {
        let o = finish(spawn_with(
            &p,
            IN_NIGHT,
            &["doctor", "--json"],
            &[("PATH", path)],
        ));
        let all: serde_json::Value = serde_json::from_str(&o.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}{}", o.stdout, o.stderr));
        all.as_array()
            .unwrap()
            .iter()
            .filter(|f| {
                f["id"] == "held.windows"
                    && f["status"] == "warn"
                    && f["what"].as_str().is_some_and(|x| x.contains("keep_awake"))
            })
            .cloned()
            .collect()
    };
    let none = p.path().join("no-keeper");
    std::fs::create_dir(&none).unwrap();
    let f = says(&none.display().to_string());
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(
        f[0]["what"].as_str().is_some_and(|x| x.contains("night")),
        "{f:?}"
    );
    let f = says(&fake_keeper(&p));
    assert!(f.is_empty(), "{f:?}");
}

/// The keeper's name on this platform.
fn keeper_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "caffeinate"
    } else {
        "systemd-inhibit"
    }
}

/// A held run started by hand in a terminal's foreground (no process group of its own) is kept
/// awake too, and says so.
#[test]
fn keep_awake_holds_for_a_run_started_by_hand_at_a_terminal() {
    let p = project(AWAKE);
    let path = fake_keeper(&p);
    hold(&p, "x", &traced("x"));
    let lt = env!("CARGO_BIN_EXE_lt");
    let mut c = p.program("script");
    if cfg!(target_os = "macos") {
        c.args(["-q", "/dev/null", lt, "run", "--held-run", "1"]);
    } else {
        c.args([
            "-q",
            "-e",
            "-c",
            &format!("{lt} run --held-run 1"),
            "/dev/null",
        ]);
    }
    c.env("PATH", &path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let o = finish(c.spawn().expect("script, to give the run a terminal"));
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    // The terminal's end hangs up its foreground group, the keeper with it: started is enough.
    until("the keeper started", || !keeper_log(&p).is_empty());
    let said = format!("{}{}", o.stdout, o.stderr);
    assert!(said.contains("kept awake"), "{said}");
}

/// The keeper is found as lt finds a program of its own: past lt's shims (a shim of the
/// keeper's name is never what runs), and never by a relative `PATH` entry (joined to the
/// run's directory, inside the checkout).
#[test]
fn the_keeper_is_never_a_shim_nor_found_by_a_relative_path_entry() {
    let p = project(AWAKE);
    let name = keeper_name();
    let log = p.path().join("keeper.log").display().to_string();
    let rel = common::programs(
        &p.path().join("rel"),
        &[(name, &format!("echo relative >> '{log}'"))],
    );
    assert!(rel.ends_with("rel/bin"));
    p.ok(&["shims", "add", name]);
    p.ok(&["shims", "install"]);
    assert!(p.shims_dir().join(name).exists(), "the shim is there");
    let path = format!("rel/bin:{}:{}", p.shims_dir().display(), fake_keeper(&p));
    hold(&p, "x", &traced("x"));
    let o = finish(spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("PATH", &path)],
    ));
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    until("the keeper ended", || {
        keeper_log(&p).contains(&"ended".to_string())
    });
    let kept = keeper_log(&p);
    assert!(!kept.contains(&"relative".to_string()), "{kept:?}");
    assert!(
        p.lines("runs")
            .iter()
            .all(|l| !l.to_string().contains(name)),
        "the shim ran it: {:?}",
        p.lines("runs")
    );
}

/// A keeper that ends at once (refused, as `systemd-inhibit` is outside an active session)
/// keeps nothing awake: the run says it is not kept awake and why, and goes on; doctor says
/// the keeper is refused here.
#[test]
fn a_keeper_that_ends_at_once_is_said_and_the_run_goes_on() {
    let p = project(AWAKE);
    let bin = common::programs(
        &p.path().join("refusing"),
        &[(keeper_name(), "echo 'Access denied' >&2; exit 1")],
    );
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    hold(&p, "x", &traced("x"));
    let o = finish(spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("PATH", &path)],
    ));
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("not kept awake"), "{}", o.stderr);
    assert!(o.stderr.contains("Access denied"), "{}", o.stderr);
    assert!(!o.stderr.contains("lt: kept awake"), "{}", o.stderr);
    let o = finish(spawn_with(
        &p,
        IN_NIGHT,
        &["doctor", "--json"],
        &[("PATH", &path)],
    ));
    assert!(
        o.stdout.contains("keep_awake") && o.stdout.contains("Access denied"),
        "{}",
        o.stdout
    );
}

/// A keeper that says something after it has started (past the moment it is looked at) goes on
/// holding: its words go to `keeper.log` in the run's directory, never to a pipe closed under
/// it.
#[test]
fn a_keeper_that_speaks_later_goes_on_holding_and_its_words_are_kept() {
    let p = project(AWAKE);
    let log = p.path().join("keeper.log").display().to_string();
    let script = if cfg!(target_os = "macos") {
        format!(
            "echo \"$*\" >> '{log}'\nsleep 0.5\necho said-later >&2\nwhile kill -0 \"$3\" 2>/dev/null; do sleep 0.05; done\necho ended >> '{log}'"
        )
    } else {
        format!(
            "echo \"$*\" >> '{log}'\nsleep 0.5\necho said-later >&2\nwhile [ \"${{1#--}}\" != \"$1\" ]; do shift; done\n\"$@\"\necho ended >> '{log}'"
        )
    };
    let bin = common::programs(&p.path().join("talker"), &[(keeper_name(), &script)]);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    hold(&p, "x", "sleep 1.5");
    let o = finish(spawn_with(
        &p,
        IN_NIGHT,
        &["run", "--held-run", "1"],
        &[("PATH", &path)],
    ));
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    until("the keeper held to the run's end", || {
        keeper_log(&p).contains(&"ended".to_string())
    });
    let words = std::fs::read_to_string(p.state_dir().join("held/1/keeper.log")).unwrap();
    assert!(words.contains("said-later"), "{words}");
}

/// Doctor gives a keeper that does not answer a few seconds, then says it could not tell.
#[test]
fn doctor_gives_a_keeper_that_does_not_answer_a_few_seconds() {
    let p = project(AWAKE);
    let bin = common::programs(&p.path().join("slow"), &[(keeper_name(), "sleep 60")]);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    hold(&p, "x", &traced("x"));
    let began = Instant::now();
    let o = finish(spawn_with(
        &p,
        IN_NIGHT,
        &["doctor", "--json"],
        &[("PATH", &path)],
    ));
    assert!(
        began.elapsed() < Duration::from_secs(30),
        "{:?}",
        began.elapsed()
    );
    assert!(o.stdout.contains("could not tell"), "{}", o.stdout);
}

// ------------------------------------------------------------- deferred runs (`defer`, `--now`)

/// A class `heavy` of the kind `ci`, deferred to the window `night`, the queue on.
const DEFER: &str = "[time]\nzone = \"UTC\"\n[queue]\nenabled = true\n[queue.classes.heavy]\nkinds = [\"ci\"]\ndefer = \"night\"\n[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"08:30\"\nend_by = \"09:00\"\n";

/// Before its window (the stood-still clock is 10:00), a run of a deferring class is held for
/// it, not run: exit 77, one line on standard error saying so whatever `--quiet` says, the run
/// shown as deferred by its class and from `lt run`, kept with the directory and `PATH` a hold
/// keeps and no notes.
#[test]
fn a_run_of_a_deferring_class_before_its_window_is_held_and_exits_77() {
    let p = project(DEFER);
    let o = at(
        &p,
        common::NOW,
        &[
            "run",
            "ci",
            "--quiet",
            "--",
            "sh",
            "-c",
            "echo ran >> trace",
        ],
    );
    assert_eq!(o.code, 77, "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.is_empty(), "{}", o.stdout);
    for want in [
        "the class heavy defers it to the window night",
        "held as #1",
        "lt run --now",
    ] {
        assert!(o.stderr.contains(want), "{want}: {}", o.stderr);
    }
    assert_eq!(o.stderr.lines().count(), 1, "{}", o.stderr);
    assert!(trace(&p).is_empty(), "it ran: {:?}", trace(&p));
    let show = p.ok(&["queue", "show", "1"]);
    for want in [
        "#1 ci: held",
        "for: deferred: the class heavy",
        "deferred by the class heavy, from lt run",
        "in: .",
    ] {
        assert!(show.contains(want), "{want}: {show}");
    }
    assert!(!p.state_dir().join("held/1/notes.md").exists());
    let v: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(p.state_dir().join("held/1/run.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(v["deferred"]["class"], "heavy", "{v}");
    assert!(v["path"].is_string(), "{v}");
    // `--for` says what it is for, in place of the class's words.
    let o = at(
        &p,
        common::NOW,
        &["run", "ci", "--for", "the nightly ci", "--", "true"],
    );
    assert_eq!(o.code, 77, "{}", o.stderr);
    assert!(
        p.ok(&["queue", "show", "2"])
            .contains("for: the nightly ci")
    );
}

/// Inside its window a deferring class's run goes at once, through the queue; `--now` runs one
/// at once outside it. Neither holds anything.
#[test]
fn inside_the_window_or_with_now_a_deferring_class_runs_at_once() {
    let p = project(DEFER);
    let o = at(
        &p,
        IN_NIGHT,
        &["run", "ci", "--", "sh", "-c", "echo inside >> trace"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let o = at(
        &p,
        common::NOW,
        &["run", "ci", "--now", "--", "sh", "-c", "echo now >> trace"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["inside", "now"]);
    assert!(!p.state_dir().join("held/1").exists(), "something was held");
    // The runs made here (the record's made-up runs have no call).
    let lines: Vec<_> = p
        .lines("runs")
        .into_iter()
        .filter(|l| !l["sig"].is_null())
        .collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines.iter().all(|l| l["class"] == "heavy"),
        "classed as before: {lines:?}"
    );
}

/// A shim's call of a deferring class is held as `lt run`'s is, its line on standard error under
/// `say = "none"`, shown as from the shim; a shim defined with `defer = false` (`--no-defer`)
/// runs its calls at once.
#[test]
fn a_shims_call_is_deferred_and_a_shim_with_defer_false_is_not() {
    let p = project(DEFER);
    let bin = common::programs(
        &p.path().join("tools"),
        &[
            ("tool", "echo tool >> trace"),
            ("urgent", "echo urgent >> trace"),
        ],
    );
    p.ok(&["shims", "add", "tool", "--kind", "ci", "--say", "none"]);
    p.ok(&["shims", "add", "urgent", "--kind", "ci", "--no-defer"]);
    p.ok(&["shims", "install"]);
    let path = format!(
        "{}:{}:{}",
        p.shims_dir().display(),
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let call = |name: &str| {
        finish(
            p.program(name)
                .env("PATH", &path)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    };
    let o = call("tool");
    assert_eq!(o.code, 77, "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("held as #1"), "{}", o.stderr);
    assert!(trace(&p).is_empty(), "{:?}", trace(&p));
    assert!(
        p.ok(&["queue", "show", "1"])
            .contains("deferred by the class heavy, from the shim tool")
    );
    let o = call("urgent");
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["urgent"]);
    assert!(!p.state_dir().join("held/2").exists());
}

/// Nothing a held run's start runs is deferred: its starter, started by hand before the window,
/// is classed in the deferring class and runs; its command's call of a deferring shim runs (a
/// nested run is never classed). A run nested in any run started now runs too.
#[test]
fn a_held_runs_start_and_what_it_calls_are_never_deferred() {
    let p = project(DEFER);
    let bin = common::programs(&p.path().join("tools"), &[("tool", "echo tool >> trace")]);
    p.ok(&["shims", "add", "tool", "--kind", "ci"]);
    p.ok(&["shims", "install"]);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let o = finish(spawn_with(
        &p,
        common::NOW,
        &["run", "ci", "--", "sh", "-c", "echo outer >> trace; tool"],
        &[("PATH", &path)],
    ));
    assert_eq!(o.code, 77, "{}{}", o.stdout, o.stderr);
    let o = at(&p, common::NOW, &["run", "--held-run", "1"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["outer", "tool"]);
    assert!(
        !p.state_dir().join("held/2").exists(),
        "the shim's call was held"
    );
    let run = p
        .lines("runs")
        .into_iter()
        .find(|l| l["held"] == 1)
        .expect("#1's run line");
    assert_eq!(run["class"], "heavy", "{run}");
    // A run started now whose script runs a deferring class's run: the inner one runs.
    let lt = env!("CARGO_BIN_EXE_lt");
    let o = at(
        &p,
        common::NOW,
        &[
            "run",
            "other",
            "--",
            "sh",
            "-c",
            &format!("'{lt}' run ci -- sh -c 'echo inner >> trace'"),
        ],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["outer", "tool", "inner"]);
}

/// A run with no kind (a class by its call) is deferred and kept with none: `held` and `show`
/// say "no kind", and drained it runs in its command's own family, its record's kind its
/// command as any run with no kind.
#[test]
fn a_run_with_no_kind_is_deferred_and_drained_without_one() {
    // Kept however short (a run with no kind is kept from `min_seconds` up).
    let p = project(&format!(
        "{}[timer]\nmin_seconds = 0\n",
        DEFER.replace("kinds = [\"ci\"]", "calls = [\"tool\"]")
    ));
    let bin = common::programs(&p.path().join("tools"), &[("tool", "echo tool >> trace")]);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let o = finish(spawn_with(
        &p,
        common::NOW,
        &["run", "--", "tool"],
        &[("PATH", &path)],
    ));
    assert_eq!(o.code, 77, "{}{}", o.stdout, o.stderr);
    let v: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(p.state_dir().join("held/1/run.json")).unwrap(),
    )
    .unwrap();
    assert!(v.get("kind").is_none(), "{v}");
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 no kind: held"));
    assert!(p.ok(&["queue", "held"]).contains("#1 no kind"));
    let o = at(&p, IN_NIGHT, &["queue", "drain", "--window", "night"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["tool"]);
    let run = p
        .lines("runs")
        .into_iter()
        .find(|l| l["held"] == 1)
        .expect("#1's run line");
    assert_eq!(run["kind"], run["sig"], "{run}");
    assert_ne!(run["kind"], "no kind", "{run}");
}

/// A deferred run keeps its `--units`, its `--note` and the class it named by flag, and is
/// started with them: its run line has the units and the note, and the class it asked for
/// though its kind matches none.
#[test]
fn a_deferred_run_keeps_its_units_note_and_the_class_it_named() {
    let p = project(DEFER);
    let o = at(
        &p,
        common::NOW,
        &[
            "run",
            "other",
            "--queue=heavy",
            "--units",
            "16",
            "--note",
            "sixteen",
            "--",
            "sh",
            "-c",
            "echo x >> trace",
        ],
    );
    assert_eq!(o.code, 77, "{}{}", o.stdout, o.stderr);
    let o = at(&p, IN_NIGHT, &["queue", "drain", "--window", "night"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let run = p
        .lines("runs")
        .into_iter()
        .find(|l| l["held"] == 1)
        .expect("#1's run line");
    assert_eq!(run["units"], 16.0, "{run}");
    assert_eq!(run["note"], "sixteen", "{run}");
    assert_eq!(run["class"], "heavy", "{run}");
}

/// A project that requires notes on its holds still has its runs deferred: a deferral holds
/// none, and is no refusal.
#[test]
fn notes_required_do_not_refuse_a_deferral() {
    let p = project(&format!("{DEFER}[queue.held]\nnotes = \"required\"\n"));
    let o = at(&p, common::NOW, &["run", "ci", "--", "true"]);
    assert_eq!(o.code, 77, "{}{}", o.stdout, o.stderr);
    assert!(p.state_dir().join("held/1/run.json").exists());
}

/// With held runs off, `defer` is ignored: the run goes now, and that is said once.
#[test]
fn with_held_runs_off_a_deferring_class_runs_and_says_so_once() {
    let p = project(&format!("{DEFER}[queue.held]\nenabled = false\n"));
    let o = at(
        &p,
        common::NOW,
        &["run", "ci", "--", "sh", "-c", "echo a >> trace"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("enabled = false"), "{}", o.stderr);
    let o = at(
        &p,
        common::NOW,
        &["run", "ci", "--", "sh", "-c", "echo b >> trace"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        !o.stderr.contains("enabled = false"),
        "said again: {}",
        o.stderr
    );
    assert_eq!(trace(&p), ["a", "b"]);
}

/// A project's class waits for `lt allow` with its `defer`: its file not allowed, the run goes
/// now. A class of the user's own whose window a file not allowed sets runs now too, saying why.
#[test]
fn a_defer_or_a_window_from_a_file_not_allowed_defers_nothing() {
    let p = Project::new(Some(DEFER));
    for _ in 0..5 {
        p.made_up(MadeUp::kind("ci", 1.0));
    }
    let o = at(
        &p,
        common::NOW,
        &["run", "ci", "--", "sh", "-c", "echo a >> trace"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&p), ["a"]);
    let q = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"08:30\"\n",
    ));
    for _ in 0..5 {
        q.made_up(MadeUp::kind("ci", 1.0));
    }
    let user = q.path().join(".user-config/linear-time");
    std::fs::create_dir_all(&user).unwrap();
    std::fs::write(
        user.join("config.toml"),
        "[queue]\nenabled = true\n[queue.classes.heavy]\nkinds = [\"ci\"]\ndefer = \"night\"\n",
    )
    .unwrap();
    let o = at(
        &q,
        common::NOW,
        &["run", "ci", "--", "sh", "-c", "echo b >> trace"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(trace(&q), ["b"]);
    assert!(
        o.stderr.contains("not allowed") && o.stderr.contains("lt allow"),
        "{}",
        o.stderr
    );
}

/// A deferral whose hold fails (a variable `[queue.held] env` names is not text) neither runs
/// nor holds: exit 2, naming `--now`.
#[test]
fn a_deferral_that_cannot_be_held_runs_nothing_and_names_now() {
    use std::os::unix::ffi::OsStrExt;
    let p = project(&format!("{DEFER}[queue.held]\nenv = [\"BAD\"]\n"));
    let o = finish(
        p.command(&["run", "ci", "--", "sh", "-c", "echo a >> trace"])
            .env("BAD", std::ffi::OsStr::from_bytes(b"\xff"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    assert_eq!(o.code, 2, "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("--now"), "{}", o.stderr);
    assert!(trace(&p).is_empty(), "it ran: {:?}", trace(&p));
    assert!(!p.state_dir().join("held/1/run.json").exists());
}

/// `lt config --for` says whether `defer` applies to a run, and why not where it does not.
#[test]
fn config_for_says_whether_a_run_would_be_deferred() {
    let p = project(DEFER);
    let o = at(
        &p,
        common::NOW,
        &["config", "--for", "--", "lt", "run", "ci", "--", "true"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        o.stdout.contains("defer") && o.stdout.contains("would be held"),
        "{}",
        o.stdout
    );
    let o = at(
        &p,
        common::NOW,
        &[
            "config", "--for", "--", "lt", "run", "ci", "--now", "--", "true",
        ],
    );
    assert!(
        o.stdout.contains("not applied") && o.stdout.contains("--now"),
        "{}",
        o.stdout
    );
    let o = at(
        &p,
        IN_NIGHT,
        &["config", "--for", "--", "lt", "run", "ci", "--", "true"],
    );
    assert!(o.stdout.contains("inside the window"), "{}", o.stdout);
    let o = at(
        &p,
        common::NOW,
        &[
            "config", "--for", "--json", "--", "lt", "run", "ci", "--", "true",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(o.stdout.trim()).unwrap();
    assert_eq!(v["queue"]["defer"]["window"], "night", "{v}");
}

/// One way a project's file could move a run of the user's into the user's deferring class:
/// what the user's own level adds to the window, what the project's files say, the command, and
/// when it is run.
struct WayIn {
    name: &'static str,
    user: &'static str,
    user_shims: &'static str,
    project: &'static str,
    project_shims: &'static str,
    /// A shim's call (`make` with `args`) where true, else `lt` with `args`.
    shim: bool,
    args: &'static [&'static str],
    now: &'static str,
    record: Record,
    /// Whether the way reaches the class at all where nothing stops it: false for a key a trust
    /// rule already holds back (nothing is deferred, and nothing about it said at the run).
    reaches: bool,
}

/// What the project's record holds of the kind `build`.
#[derive(Clone, Copy, PartialEq)]
enum Record {
    Nothing,
    /// Five runs of three hours, read once the project's file is there (before it, the record
    /// is the user's).
    Long,
    /// Runs of a minute in the project's record, and of three hours in `other/runs`.
    LongElsewhere,
}

const DEFERS_CI: &str =
    "[queue]\nenabled = true\n[queue.classes.nightly]\nkinds = [\"ci\"]\ndefer = \"night\"\n";
const DEFERS_LONG: &str = "[queue]\nenabled = true\n[queue.classes.long]\nwhen = { expected_over = \"2 h\" }\ndefer = \"night\"\n";

/// Every way found in which a project's file never allowed could move a run into a class: what
/// gives a run its kind, its group or its class, what turns the queue or timing on, what moves
/// the estimate a `when` reads, and what moves the window.
const WAYS_IN: &[WayIn] = &[
    WayIn {
        name: "a shim's kind",
        user: DEFERS_CI,
        user_shims: "[shims.make]\n",
        project: "",
        project_shims: "[shims.make]\nkind = \"ci\"\n",
        shim: true,
        args: &["all"],
        now: common::NOW,
        record: Record::Nothing,
        reaches: true,
    },
    WayIn {
        name: "a shim's kind template",
        user: DEFERS_CI,
        user_shims: "[shims.make]\n",
        project: "",
        project_shims: "[shims.make]\nkind = \"{1}\"\n",
        shim: true,
        args: &["ci"],
        now: common::NOW,
        record: Record::Nothing,
        reaches: true,
    },
    WayIn {
        name: "a shim's timing turned on",
        user: DEFERS_CI,
        user_shims: "[shims.make]\nkind = \"ci\"\nenabled = false\n",
        project: "",
        project_shims: "[shims.make]\nenabled = true\n",
        shim: true,
        args: &["all"],
        now: common::NOW,
        record: Record::Nothing,
        reaches: true,
    },
    WayIn {
        name: "a shim's group",
        user: "[queue.classes.nightly]\nkinds = [\"none\"]\ndefer = \"night\"\n[queue.groups.ng]\nclass = \"nightly\"\n",
        user_shims: "[shims.make]\n",
        project: "",
        project_shims: "[shims.make]\ngroup = \"ng\"\n",
        shim: true,
        args: &["all"],
        now: common::NOW,
        record: Record::Nothing,
        reaches: true,
    },
    WayIn {
        name: "a shim's queue",
        user: "[queue.classes.nightly]\ncalls = [\"make\"]\ndefer = \"night\"\n",
        user_shims: "[shims.make]\n",
        project: "",
        project_shims: "[shims.make]\nqueue = true\n",
        shim: true,
        args: &["all"],
        now: common::NOW,
        record: Record::Nothing,
        reaches: true,
    },
    WayIn {
        name: "the group",
        user: "[queue.classes.nightly]\nkinds = [\"none\"]\ndefer = \"night\"\n[queue.groups.ng]\nclass = \"nightly\"\n",
        user_shims: "",
        project: "[queue]\ngroup = \"ng\"\n",
        project_shims: "",
        shim: false,
        args: &["run", "--", "true"],
        now: common::NOW,
        record: Record::Nothing,
        reaches: false,
    },
    WayIn {
        name: "a group's class",
        user: "[queue]\ngroup = \"ng\"\n[queue.classes.nightly]\nkinds = [\"none\"]\ndefer = \"night\"\n[queue.groups.ng]\nexclusive = false\n",
        user_shims: "",
        project: "[queue.groups.ng]\nclass = \"nightly\"\n",
        project_shims: "",
        shim: false,
        args: &["run", "--", "true"],
        now: common::NOW,
        record: Record::Nothing,
        reaches: false,
    },
    WayIn {
        name: "the queue turned on",
        user: "[queue.classes.nightly]\nkinds = [\"ci\"]\ndefer = \"night\"\n",
        user_shims: "",
        project: "[queue]\nenabled = true\n",
        project_shims: "",
        shim: false,
        args: &["run", "ci", "--", "true"],
        now: common::NOW,
        record: Record::Nothing,
        reaches: true,
    },
    WayIn {
        name: "a pattern that redacts the kind",
        user: DEFERS_CI,
        user_shims: "",
        project: "[timer.log.redact]\nci = \"^make$\"\n",
        project_shims: "",
        shim: false,
        args: &["run", "make", "--", "true"],
        now: common::NOW,
        record: Record::Nothing,
        reaches: true,
    },
    WayIn {
        name: "the zone",
        user: DEFERS_CI,
        user_shims: "",
        project: "[time]\nzone = \"Pacific/Kiritimati\"\n",
        project_shims: "",
        shim: false,
        args: &["run", "ci", "--", "true"],
        now: IN_NIGHT,
        record: Record::Nothing,
        reaches: true,
    },
    WayIn {
        name: "the record's directory",
        user: DEFERS_LONG,
        user_shims: "",
        project: "[data]\ndir = \"other\"\n",
        project_shims: "",
        shim: false,
        args: &["run", "build", "--", "true"],
        now: common::NOW,
        record: Record::LongElsewhere,
        reaches: true,
    },
    WayIn {
        name: "the record",
        user: DEFERS_LONG,
        user_shims: "",
        project: "",
        project_shims: "",
        shim: false,
        args: &["run", "build", "--", "true"],
        now: common::NOW,
        record: Record::Long,
        reaches: true,
    },
];

/// The user's level as `WayIn` has it: the zone, a record of their own, the window, `extra`.
fn user_level(p: &Project, extra: &str, shims: &str) {
    let user = p.path().join(".user-config/linear-time");
    std::fs::create_dir_all(&user).unwrap();
    std::fs::write(
        user.join("config.toml"),
        format!(
            "[time]\nzone = \"UTC\"\n[data]\ndir = \"{}\"\n[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"08:30\"\n{extra}",
            p.path().join(".user-runs").display()
        ),
    )
    .unwrap();
    if !shims.is_empty() {
        std::fs::write(user.join("linear-time.shims.toml"), shims).unwrap();
    }
}

/// With a deferring class of the user's own and a project's files not allowed, nothing of the
/// user's is held that would not have been without them, in each way a file could move a run
/// into a class (and through the project's record): before, the checkout has a project file
/// allowed and saying nothing (none at all where the record is the way), after, the project's
/// files say the way and are not allowed. `lt config --for` says what the run then does in each
/// state, and the run says which file waits for `lt allow`.
#[test]
fn a_project_not_allowed_moves_no_run_of_the_users_into_a_deferral() {
    // Every way that fails, said at the end: one failing hides none of the rest.
    let mut wrong: Vec<String> = vec![];
    for w in WAYS_IN {
        let p = Project::new(None);
        user_level(&p, w.user, w.user_shims);
        match w.record {
            Record::Nothing => {}
            Record::Long => {
                for _ in 0..5 {
                    p.made_up(MadeUp::kind("build", 180.0));
                }
            }
            Record::LongElsewhere => {
                for _ in 0..5 {
                    p.made_up(MadeUp::kind("build", 1.0));
                }
                let line = |i: i32| {
                    let t1 = 1_930_300_000 + i * 60;
                    format!(
                        "{{\"id\":\"other-{i}\",\"kind\":\"build\",\"minutes\":180.0,\"exit\":0,\"t0\":{},\"t1\":{t1},\"machine\":\"test-machine\"}}\n",
                        t1 - 10_800
                    )
                };
                p.write(
                    "other/runs/runs-test-machine-2031-03.jsonl",
                    &(0..5).map(line).collect::<String>(),
                );
            }
        }
        let bin = common::programs(&p.path().join("tools"), &[("make", "echo make >> trace")]);
        let path = format!(
            "{}:{}:{}",
            p.shims_dir().display(),
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let at_now = |c: &mut std::process::Command| {
            finish(
                c.env("LINEAR_TIME_TEST_NOW", w.now)
                    .env("PATH", &path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap(),
            )
        };
        let lt = |args: &[&str]| at_now(&mut p.command(args));
        let mut asked = vec!["config", "--for", "--json", "--"];
        if w.shim {
            asked.push("make");
        } else {
            asked.push("lt");
        }
        asked.extend(w.args);
        let held_said = |o: &Out| -> bool {
            let v: serde_json::Value = serde_json::from_str(o.stdout.trim())
                .unwrap_or_else(|e| panic!("{}: {e}: {}{}", w.name, o.stdout, o.stderr));
            v["queue"]["defer"]["held"] == true
        };
        let run = || {
            if w.shim {
                at_now(p.program("make").args(w.args))
            } else {
                lt(w.args)
            }
        };
        if w.record != Record::Long {
            p.write("linear-time.toml", "root = true\n");
            let o = lt(&["allow", "--yes"]);
            assert_eq!(o.code, 0, "{}: {}{}", w.name, o.stdout, o.stderr);
        }
        if w.shim {
            let o = lt(&["shims", "install"]);
            assert_eq!(o.code, 0, "{}: {}{}", w.name, o.stdout, o.stderr);
        }
        let before = held_said(&lt(&asked));
        assert!(!before, "{}: held before the project's files", w.name);
        p.write("linear-time.toml", &format!("root = true\n{}", w.project));
        if !w.project_shims.is_empty() {
            p.write("linear-time.shims.toml", w.project_shims);
        }
        let asked_after = lt(&asked);
        if held_said(&asked_after) {
            wrong.push(format!("{}: config --for says it would be held", w.name));
        }
        let o = run();
        // A shim says nothing of its own where its `say` is `none` (a tool may read its child's
        // standard error): `lt config --for` says it.
        let said = if w.shim {
            asked_after.stdout.clone()
        } else {
            o.stderr.clone()
        };
        if o.code == 77 || p.state_dir().join("held/1").exists() {
            wrong.push(format!("{}: held: {}", w.name, o.stderr.trim()));
        } else if w.reaches && !(said.contains("not allowed") && said.contains("lt allow")) {
            wrong.push(format!("{}: not said: {said:?}", w.name));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A checkout with no linear-time file at all and a record committed in `.linear-time/runs`:
/// lt reads no record there (the user's own is read), so a `when` class finds no estimate in it
/// and defers nothing.
#[test]
fn a_record_in_a_checkout_with_no_linear_time_file_is_not_read() {
    let p = Project::new(None);
    user_level(&p, DEFERS_LONG, "");
    for _ in 0..5 {
        p.made_up(MadeUp::kind("build", 180.0));
    }
    let o = at(
        &p,
        common::NOW,
        &[
            "config", "--for", "--json", "--", "lt", "run", "build", "--", "true",
        ],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let v: serde_json::Value = serde_json::from_str(o.stdout.trim()).unwrap();
    assert!(v["estimate"].is_null(), "{v}");
    assert_ne!(v["queue"]["class"], "long", "{v}");
    let o = at(&p, common::NOW, &["run", "build", "--", "true"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
}

// ------------------------------------------------------------------ handing over: the marks

/// The opening of the night after the stood-still clock's day, at moments inside it.
const NIGHT_AT: fn(&str) -> String = |hm| format!("2031-03-05T{hm}:00Z");
/// The morning after that night: its opening is over.
const MORNING: &str = "2031-03-05T10:00:00Z";

/// `lt` at `now` with these variables set, waited on.
fn at_with(p: &Project, now: &str, args: &[&str], vars: &[(&str, &str)]) -> Out {
    finish(spawn_with(p, now, args, vars))
}

/// `lt queue ... --json` at `now`, which must succeed, read.
fn json_at(p: &Project, now: &str, args: &[&str], vars: &[(&str, &str)]) -> serde_json::Value {
    let mut all = args.to_vec();
    all.push("--json");
    let o = at_with(p, now, &all, vars);
    assert_eq!(o.code, 0, "lt {all:?}: {}{}", o.stdout, o.stderr);
    serde_json::from_str(o.stdout.trim()).unwrap_or_else(|e| panic!("{e}: {}", o.stdout))
}

/// Hold a run of `ci` asked for by `asker`.
fn hold_for(p: &Project, asker: &str, for_: &str, line: &str) {
    p.ok(&[
        "queue", "hold", "--for", for_, "--asker", asker, "ci", "--", "sh", "-c", line,
    ]);
}

/// The ids `mine --json` lists.
fn ids(v: &serde_json::Value) -> Vec<u64> {
    v["runs"]
        .as_array()
        .unwrap_or_else(|| panic!("no runs: {v}"))
        .iter()
        .map(|r| r["id"].as_u64().unwrap())
        .collect()
}

fn marks(p: &Project, n: u32) -> Vec<serde_json::Value> {
    std::fs::read_to_string(p.state_dir().join(format!("held/{n}/marks.jsonl")))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn sha256_hex(text: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(text)
        .iter()
        .fold(String::new(), |mut hex, b| {
            use std::fmt::Write;
            let _ = write!(hex, "{b:02x}");
            hex
        })
}

/// The starter keeps the estimate it started with on its `running` line, so a run going, ended
/// or lost has it; `mine` says how long the run took against it, and of a run whose `running`
/// has none (an older lt's) that no estimate was kept.
#[test]
fn the_estimate_is_kept_as_the_run_starts_and_mine_says_took_against_it() {
    let p = project(NIGHT);
    hold_for(&p, "ana", "first", "true");
    hold_for(&p, "ana", "second", "true");
    let o = at(&p, &NIGHT_AT("00:10"), &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let running = events(&p, 1)
        .into_iter()
        .find(|e| e["event"] == "running")
        .expect("a running line");
    assert_eq!(running["estimated"].as_f64(), Some(1.0), "{running}");
    // #2's line as an older lt wrote it: no estimate.
    let path = p.state_dir().join("held/2/events.jsonl");
    let text = std::fs::read_to_string(&path).unwrap();
    let older: Vec<String> = text
        .lines()
        .map(|l| {
            let mut v: serde_json::Value = serde_json::from_str(l).unwrap();
            if let Some(o) = v.as_object_mut() {
                o.remove("estimated");
            }
            v.to_string()
        })
        .collect();
    std::fs::write(&path, older.join("\n") + "\n").unwrap();
    let v = json_at(&p, MORNING, &["queue", "mine", "--asker", "ana"], &[]);
    assert_eq!(ids(&v), [1, 2], "{v}");
    assert_eq!(v["runs"][0]["estimated"].as_f64(), Some(1.0), "{v}");
    assert!(v["runs"][0]["minutes"].as_f64().is_some(), "{v}");
    assert!(v["runs"][1]["estimated"].is_null(), "{v}");
    let o = at(&p, MORNING, &["queue", "mine", "--asker", "ana"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let one = o
        .stdout
        .lines()
        .find(|l| l.starts_with("#1 "))
        .unwrap_or("");
    assert!(
        one.contains("ended, exit 0") && one.contains("against about"),
        "{}",
        o.stdout
    );
    let two = o
        .stdout
        .lines()
        .find(|l| l.starts_with("#2 "))
        .unwrap_or("");
    assert!(two.contains("no estimate kept"), "{}", o.stdout);
}

/// Who asks is said by `--asker`, else `LINEAR_TIME_ASKER` (empty is unset), by `hold` and
/// `mine` alike, `--asker` over the variable; `mine` with neither refuses, naming both, and
/// lt guesses nothing from the group.
#[test]
fn mine_knows_the_asker_by_flag_or_variable_and_refuses_with_neither() {
    let p = project(NIGHT);
    let o = at_with(
        &p,
        common::NOW,
        &[
            "queue", "hold", "--for", "a", "--asker", "ana", "ci", "--", "true",
        ],
        &[],
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    let bo = [("LINEAR_TIME_ASKER", "bo")];
    let o = at_with(
        &p,
        common::NOW,
        &["queue", "hold", "--for", "b", "ci", "--", "true"],
        &bo,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    let o = at_with(
        &p,
        common::NOW,
        &[
            "queue", "hold", "--for", "c", "--asker", "ana", "ci", "--", "true",
        ],
        &bo,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    let shown = json_at(&p, common::NOW, &["queue", "show", "2"], &[]);
    assert_eq!(shown["asker"], "bo", "{shown}");
    let ana = [("LINEAR_TIME_ASKER", "ana")];
    assert_eq!(
        ids(&json_at(&p, common::NOW, &["queue", "mine"], &ana)),
        [1, 3]
    );
    assert_eq!(
        ids(&json_at(
            &p,
            common::NOW,
            &["queue", "mine", "--asker", "bo"],
            &ana
        )),
        [2]
    );
    for vars in [
        &[][..],
        &[("LINEAR_TIME_ASKER", "")][..],
        &[("LINEAR_TIME_GROUP", "ana")][..],
    ] {
        let o = at_with(&p, common::NOW, &["queue", "mine"], vars);
        assert_eq!(o.code, 2, "{vars:?}: {}{}", o.stdout, o.stderr);
        assert!(
            o.stderr.contains("--asker") && o.stderr.contains("LINEAR_TIME_ASKER"),
            "{}",
            o.stderr
        );
    }
    let o = at_with(&p, common::NOW, &["queue", "mine", "--asker", "cy"], &[]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("nothing asked by cy"), "{}", o.stdout);
}

/// A run its class defers takes its asker from `LINEAR_TIME_ASKER`, so it is in that asker's
/// `mine`; with none set it has none.
#[test]
fn a_deferral_takes_its_asker_from_the_variable() {
    let p = project(DEFER);
    let o = at_with(
        &p,
        common::NOW,
        &["run", "ci", "--", "true"],
        &[("LINEAR_TIME_ASKER", "cy")],
    );
    assert_eq!(o.code, 77, "{}{}", o.stdout, o.stderr);
    let o = at(&p, common::NOW, &["run", "ci", "--", "true"]);
    assert_eq!(o.code, 77, "{}{}", o.stdout, o.stderr);
    assert_eq!(
        json_at(&p, common::NOW, &["queue", "show", "1"], &[])["asker"],
        "cy"
    );
    assert!(json_at(&p, common::NOW, &["queue", "show", "2"], &[])["asker"].is_null());
    assert_eq!(
        ids(&json_at(
            &p,
            common::NOW,
            &["queue", "mine", "--asker", "cy"],
            &[]
        )),
        [1]
    );
}

/// `--unseen` lists the runs that are over and not acknowledged: ended or cancelled, never one
/// held or going. `ack` marks the current attempt read (refused for one not over; a second
/// writes nothing); a retry makes it unseen again once the new attempt is over.
#[test]
fn unseen_until_acknowledged_and_again_once_a_retry_is_over() {
    let p = project(NIGHT);
    hold_for(&p, "ana", "a", "true");
    hold_for(&p, "ana", "b", "true");
    let unseen = |now: &str| {
        ids(&json_at(
            &p,
            now,
            &["queue", "mine", "--asker", "ana", "--unseen"],
            &[],
        ))
    };
    assert!(unseen(common::NOW).is_empty(), "held is not over");
    let o = at(&p, common::NOW, &["queue", "ack", "1"]);
    assert_eq!(o.code, 2, "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("#1 is held"), "{}", o.stderr);
    assert_eq!(marks(&p, 1), Vec::<serde_json::Value>::new());
    p.ok(&["queue", "cancel", "2", "--by", "bo"]);
    assert_eq!(unseen(common::NOW), [2], "cancelled by another is news");
    let o = at(&p, &NIGHT_AT("00:10"), &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(unseen(MORNING), [1, 2]);
    let text = at(&p, MORNING, &["queue", "mine", "--asker", "ana"]).stdout;
    assert!(
        text.lines()
            .any(|l| l.starts_with("#1 ") && l.ends_with("; unseen")),
        "{text}"
    );
    let o = at(&p, MORNING, &["queue", "ack", "1", "--by", "ana"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.contains("#1 acknowledged"), "{}", o.stdout);
    let m = marks(&p, 1);
    assert_eq!(m.len(), 1, "{m:?}");
    assert_eq!(m[0]["mark"], "acknowledged", "{m:?}");
    assert_eq!(m[0]["by"], "ana", "{m:?}");
    assert_eq!(m[0]["attempt"], 1, "{m:?}");
    let o = at(&p, MORNING, &["queue", "ack", "1"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        o.stdout.contains("already acknowledged by ana"),
        "{}",
        o.stdout
    );
    assert_eq!(marks(&p, 1).len(), 1, "a second ack writes nothing");
    assert_eq!(unseen(MORNING), [2]);
    p.ok(&["queue", "ack", "2"]);
    assert_eq!(unseen(MORNING), Vec::<u64>::new());
    let o = at(&p, MORNING, &["queue", "retry", "1"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(unseen(MORNING).is_empty(), "held again: not over");
    let o = at(&p, NEXT_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(
        unseen(NEXT_NIGHT),
        [1],
        "the new attempt is over and unseen"
    );
    let v = json_at(&p, NEXT_NIGHT, &["queue", "mine", "--asker", "ana"], &[]);
    assert_eq!(v["runs"][0]["attempt"], 2, "{v}");
    assert_eq!(v["runs"][0]["unseen"], true, "{v}");
    p.ok(&["queue", "ack", "1"]);
    assert_eq!(unseen(NEXT_NIGHT), Vec::<u64>::new());
}

/// A report is the watcher's account of a run that is over: refused while it is held or going,
/// past 256 KiB or not UTF-8 (nothing written); kept whole for the user alone, replaced whole
/// by a later one, its SHA-256 on its mark; printed whole by `report N` alone; three lines of
/// it, redacted, in `mine`; `show` gives its length and never its text; changed by hand, said.
#[test]
fn a_report_is_kept_whole_replaced_whole_and_shown_three_lines_redacted() {
    let p = project(&format!(
        "{NIGHT}[timer.log.redact]\nsecret = \"hunter2\"\n"
    ));
    p.ok(&["allow", "--yes"]);
    hold_for(&p, "ana", "a", &gated("one"));
    let report =
        "all green but one\nthe token hunter2 leaked\nthird line\nfourth line, not in mine\n";
    p.write("r.md", report);
    let o = at(&p, common::NOW, &["queue", "report", "1", "r.md"]);
    assert_eq!(o.code, 2, "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("#1 is held"), "{}", o.stderr);
    let drain = spawn(&p, &NIGHT_AT("00:10"), &["queue", "drain"]);
    until("#1 running", || {
        events(&p, 1).iter().any(|e| e["event"] == "running")
    });
    let o = at(&p, &NIGHT_AT("00:11"), &["queue", "report", "1", "r.md"]);
    assert_eq!(o.code, 2, "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("#1 is running"), "{}", o.stderr);
    std::fs::write(p.path().join("gate"), "").unwrap();
    let o = finish(drain);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let big = p.path().join("big.md");
    std::fs::write(&big, vec![b'a'; 256 * 1024 + 1]).unwrap();
    let o = at(&p, MORNING, &["queue", "report", "1", "big.md"]);
    assert_eq!(o.code, 2, "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("256 KiB"), "{}", o.stderr);
    std::fs::write(p.path().join("bin.md"), [0xff, 0xfe, 0x00]).unwrap();
    let o = at(&p, MORNING, &["queue", "report", "1", "bin.md"]);
    assert_eq!(o.code, 2, "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("UTF-8"), "{}", o.stderr);
    assert!(marks(&p, 1).is_empty(), "nothing written");
    let o = at(
        &p,
        MORNING,
        &["queue", "report", "1", "r.md", "--by", "watch"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let kept = p.state_dir().join("held/1/report.md");
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), report);
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{mode:o}");
    }
    let m = marks(&p, 1);
    assert_eq!(m.len(), 1, "{m:?}");
    assert_eq!(m[0]["mark"], "reported", "{m:?}");
    assert_eq!(m[0]["by"], "watch", "{m:?}");
    assert_eq!(m[0]["attempt"], 1, "{m:?}");
    assert_eq!(m[0]["sha"], sha256_hex(report.as_bytes()).as_str(), "{m:?}");
    // Whole, never redacted: asked for by that run's number.
    assert_eq!(at(&p, MORNING, &["queue", "report", "1"]).stdout, report);
    let mine = at(&p, MORNING, &["queue", "mine", "--asker", "ana"]).stdout;
    assert!(mine.contains("report by watch"), "{mine}");
    assert!(mine.contains("| all green but one"), "{mine}");
    assert!(mine.contains("| third line"), "{mine}");
    assert!(
        !mine.contains("fourth line") && !mine.contains("hunter2"),
        "{mine}"
    );
    assert!(
        mine.contains("4 lines in all (lt queue report 1)"),
        "{mine}"
    );
    let v = json_at(&p, MORNING, &["queue", "mine", "--asker", "ana"], &[]);
    assert_eq!(
        v["runs"][0]["report"]["lines"].as_array().map(Vec::len),
        Some(3),
        "{v}"
    );
    assert!(!v.to_string().contains("hunter2"), "{v}");
    let show = at(&p, MORNING, &["queue", "show", "1"]).stdout;
    assert!(
        show.contains("report: 4 lines, by watch, of attempt 1 (lt queue report 1)"),
        "{show}"
    );
    assert!(!show.contains("all green"), "{show}");
    // Replaced whole by a later one.
    p.write("r2.md", "second account\n");
    let o = at(&p, MORNING, &["queue", "report", "1", "r2.md"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        o.stdout.contains("replacing the report of attempt 1"),
        "{}",
        o.stdout
    );
    assert_eq!(
        at(&p, MORNING, &["queue", "report", "1"]).stdout,
        "second account\n"
    );
    assert_eq!(marks(&p, 1).len(), 2);
    // Changed by hand: still printed, and said.
    std::fs::write(&kept, "edited\n").unwrap();
    let o = at(&p, MORNING, &["queue", "report", "1"]);
    assert_eq!(o.stdout, "edited\n");
    assert!(
        o.stderr.contains("changed since it was reported"),
        "{}",
        o.stderr
    );
    let show = at(&p, MORNING, &["queue", "show", "1"]).stdout;
    assert!(show.contains("changed since it was reported"), "{show}");
}

/// `mine` shows a report's first three lines of text: headings, blank lines, rules and code
/// fences' own lines passed over (a fenced line is text), so a report that opens with headings
/// shows what it says; "lines in all" wherever a line is not shown. A report with no line of
/// text shows its first lines as they are.
#[test]
fn mine_shows_a_reports_first_lines_of_text() {
    let p = project(NIGHT);
    hold_for(&p, "ana", "a", "true");
    let o = at(&p, &NIGHT_AT("00:10"), &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    p.write(
        "r.md",
        "# Night run\n\n## Outcome\n\nall green\n---\n```\n\nbuild ok\n```\n## Next\nnothing to do\nnot shown\n",
    );
    let o = at(&p, MORNING, &["queue", "report", "1", "r.md"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let mine = at(&p, MORNING, &["queue", "mine", "--asker", "ana"]).stdout;
    for shown in ["| all green", "| build ok", "| nothing to do"] {
        assert!(mine.contains(shown), "{shown}: {mine}");
    }
    for not in ["Night run", "Outcome", "| ---", "| ```", "not shown"] {
        assert!(!mine.contains(not), "{not}: {mine}");
    }
    assert!(
        !mine.lines().any(|l| l.trim_end() == "|"),
        "a blank line shown: {mine}"
    );
    assert!(
        mine.contains("13 lines in all (lt queue report 1)"),
        "{mine}"
    );
    let v = json_at(&p, MORNING, &["queue", "mine", "--asker", "ana"], &[]);
    assert_eq!(
        v["runs"][0]["report"]["lines"],
        serde_json::json!(["all green", "build ok", "nothing to do"]),
        "{v}"
    );
    p.write("h.md", "# A\n## B\n");
    let o = at(&p, MORNING, &["queue", "report", "1", "h.md"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let mine = at(&p, MORNING, &["queue", "mine", "--asker", "ana"]).stdout;
    assert!(mine.contains("| # A") && mine.contains("| ## B"), "{mine}");
    assert!(!mine.contains("lines in all"), "{mine}");
}

/// The night `summary` is read of: #1 ended and reported; #2 ended, retried and run again in
/// the same opening; #3 started and stopped by bo (its lines as its starter and a cancel write
/// them); #4 held during the night and left past `until`, still held.
fn a_night_to_sum_up(p: &Project) {
    hold_for(p, "ana", "one", "true");
    hold_for(p, "ana", "two", "true");
    let o = at(p, &NIGHT_AT("00:10"), &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    p.write("r.md", "fine\n");
    let o = at(
        p,
        &NIGHT_AT("00:15"),
        &["queue", "report", "1", "r.md", "--by", "watch"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let o = at(p, &NIGHT_AT("00:20"), &["queue", "retry", "2"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let o = at(p, &NIGHT_AT("00:30"), &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let o = at(
        p,
        &NIGHT_AT("00:35"),
        &[
            "queue", "hold", "--for", "three", "--asker", "bo", "ci", "--", "true",
        ],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let o = at(
        p,
        &NIGHT_AT("00:36"),
        &["queue", "hold", "--for", "four", "ci", "--", "true"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    // #3 started and stopped by bo, as its starter and a cancel write it.
    let t = |hm: &str| epoch_of(&NIGHT_AT(hm));
    append_event(
        p,
        3,
        &serde_json::json!({"event": "running", "t": t("00:40"), "by": "drain night", "attempt": 1, "pid": 1, "estimated": 1.0}),
    );
    append_event(
        p,
        3,
        &serde_json::json!({"event": "stopped", "t": t("00:45"), "by": "bo", "attempt": 1}),
    );
    append_event(
        p,
        3,
        &serde_json::json!({"event": "ended", "t": t("00:45"), "exit": null, "minutes": 5.0, "attempt": 1}),
    );
    // Past until, #4 is left for the next opening.
    let o = at(p, PAST_UNTIL, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
}

/// `summary` is one opening's account, from the held runs' own files: each attempt started in
/// it (a run retried and started again in the same opening twice), with who asked, for what,
/// its times against its estimate, its exit or who stopped it, and whether it was reported;
/// what was left and why; what is still held. By default the latest opening that has passed;
/// `--on DATE` the one that opens that day.
#[test]
fn summary_gives_one_openings_account() {
    let p = project(NIGHT);
    a_night_to_sum_up(&p);
    let t = |hm: &str| epoch_of(&NIGHT_AT(hm));
    let v = json_at(&p, MORNING, &["queue", "summary"], &[]);
    assert_eq!(v["window"], "night", "{v}");
    assert_eq!(v["open"].as_f64(), Some(t("00:05")), "{v}");
    let rows: Vec<(u64, u64, String)> = v["runs"]
        .as_array()
        .unwrap_or_else(|| panic!("{v}"))
        .iter()
        .map(|r| {
            (
                r["id"].as_u64().unwrap(),
                r["attempt"].as_u64().unwrap(),
                r["state"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (1, 1, "ended".to_string()),
            (2, 1, "ended".to_string()),
            (2, 2, "ended".to_string()),
            (3, 1, "stopped".to_string()),
        ],
        "{v}"
    );
    let row = |i: usize| &v["runs"][i];
    assert_eq!(row(0)["asker"], "ana", "{v}");
    assert_eq!(row(0)["for"], "one", "{v}");
    assert_eq!(row(0)["exit"], 0, "{v}");
    assert_eq!(row(0)["estimated"].as_f64(), Some(1.0), "{v}");
    assert_eq!(row(0)["reported"], true, "{v}");
    assert_eq!(row(1)["reported"], false, "{v}");
    assert_eq!(row(3)["by"], "bo", "{v}");
    let left: Vec<(u64, String)> = v["left"]
        .as_array()
        .unwrap_or_else(|| panic!("{v}"))
        .iter()
        .map(|l| {
            (
                l["id"].as_u64().unwrap(),
                l["why"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(left, [(4, "until".to_string())], "{v}");
    let held: Vec<u64> = v["held"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["id"].as_u64().unwrap())
        .collect();
    assert_eq!(held, [4], "{v}");
    let text = at(&p, MORNING, &["queue", "summary"]).stdout;
    for want in [
        "the window night, opened 2031-03-05 00:05",
        "#1 ci for \"one\", asked by ana",
        "attempt 2",
        "stopped by bo",
        "reported",
        "left:",
        "#4 ci for \"four\": left unrun (until)",
        "still held:",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    assert_eq!(
        json_at(
            &p,
            MORNING,
            &["queue", "summary", "--on", "2031-03-05"],
            &[]
        ),
        v
    );
    let before = json_at(
        &p,
        MORNING,
        &["queue", "summary", "--on", "2031-03-04"],
        &[],
    );
    assert_eq!(before["runs"].as_array().map(Vec::len), Some(0), "{before}");
    let o = at(&p, MORNING, &["queue", "summary", "--on", "2031-03-06"]);
    assert_eq!(o.code, 2, "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("not opened"), "{}", o.stderr);
}

/// Seconds since the epoch of a time on the night of 2031-03-05 in UTC
/// (`2031-03-05T00:40:00Z`), as the events keep it.
fn epoch_of(iso: &str) -> f64 {
    // 2031-03-05T00:00:00Z: 22,343 days after 1970-01-01.
    let midnight = 22_343.0 * 86_400.0;
    let hm = iso
        .strip_prefix("2031-03-05T")
        .and_then(|t| t.strip_suffix(":00Z"))
        .expect("a time of that night");
    let (h, m) = hm.split_once(':').expect("HH:MM");
    midnight + h.parse::<f64>().unwrap() * 3600.0 + m.parse::<f64>().unwrap() * 60.0
}

/// A mark this lt does not know (a later lt's), or a line it cannot read, is passed over: the
/// run's state is read from its events alone, and the marks it knows still count.
#[test]
fn a_mark_this_lt_does_not_know_changes_nothing() {
    let p = project(NIGHT);
    hold_for(&p, "ana", "a", "true");
    let o = at(&p, &NIGHT_AT("00:10"), &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let path = p.state_dir().join("held/1/marks.jsonl");
    std::fs::write(
        &path,
        "{\"mark\": \"pinned\", \"t\": 1, \"attempt\": 1}\nnot json\n",
    )
    .unwrap();
    let v = json_at(&p, MORNING, &["queue", "mine", "--asker", "ana"], &[]);
    assert_eq!(v["runs"][0]["state"], "ended", "{v}");
    assert_eq!(v["runs"][0]["unseen"], true, "{v}");
    assert_eq!(
        json_at(&p, MORNING, &["queue", "show", "1"], &[])["state"],
        "ended"
    );
    p.ok(&["queue", "ack", "1"]);
    let v = json_at(&p, MORNING, &["queue", "mine", "--asker", "ana"], &[]);
    assert_eq!(v["runs"][0]["unseen"], false, "{v}");
}

/// With held runs turned off, the marks still read and write what is there, as `show` and
/// `cancel` do: they hold and start nothing.
#[test]
fn with_held_runs_off_the_marks_still_work() {
    let p = project(NIGHT);
    hold_for(&p, "ana", "a", "true");
    let o = at(&p, &NIGHT_AT("00:10"), &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    p.write(
        "linear-time.toml",
        &format!("root = true\n{NIGHT}[queue.held]\nenabled = false\n"),
    );
    p.ok(&["allow", "--yes"]);
    p.write("r.md", "fine\n");
    for args in [
        &["queue", "report", "1", "r.md"][..],
        &["queue", "report", "1"][..],
        &["queue", "mine", "--asker", "ana"][..],
        &["queue", "ack", "1"][..],
        &["queue", "summary"][..],
    ] {
        let o = at(&p, MORNING, args);
        assert_eq!(o.code, 0, "{args:?}: {}{}", o.stdout, o.stderr);
    }
}

/// After an acknowledgement, a retry that never reaches its next start (cancelled before it,
/// or left for good at it) is over again, and unseen: a mark is of the attempt the run's outcome
/// is, not of its last start.
#[test]
fn an_ack_does_not_cover_a_retry_cancelled_before_it_started() {
    let p = project(NIGHT);
    hold_for(&p, "ana", "a", "true");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    p.ok(&["queue", "ack", "1"]);
    let o = at(&p, MORNING, &["queue", "retry", "1"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let o = at(&p, MORNING, &["queue", "cancel", "1", "--by", "bo"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let v = json_at(
        &p,
        MORNING,
        &["queue", "mine", "--asker", "ana", "--unseen"],
        &[],
    );
    assert_eq!(ids(&v), [1], "{v}");
    assert_eq!(v["runs"][0]["attempt"], 2, "{v}");
    let o = at(&p, MORNING, &["queue", "ack", "1"]);
    assert!(
        o.stdout.contains("#1 acknowledged"),
        "{}{}",
        o.stdout,
        o.stderr
    );
    let m = marks(&p, 1);
    assert_eq!(m.len(), 2, "{m:?}");
    assert_eq!(m[1]["attempt"], 2, "{m:?}");
}

/// The same for a retry whose next start finds its directory gone: it leaves for good, and the
/// asker has news.
#[test]
fn an_ack_does_not_cover_a_retry_left_for_good() {
    let p = project(NIGHT);
    let sub = p.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let o = p.run_at(
        &sub,
        &[
            "queue", "hold", "--for", "in sub", "--asker", "ana", "ci", "--", "true",
        ],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    p.ok(&["queue", "ack", "1"]);
    let o = at(&p, MORNING, &["queue", "retry", "1"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    std::fs::remove_dir(&sub).unwrap();
    let o = at(&p, NEXT_NIGHT, &["queue", "drain"]);
    assert!(o.stdout.contains("#1 left"), "{}{}", o.stdout, o.stderr);
    let v = json_at(
        &p,
        NEXT_NIGHT,
        &["queue", "mine", "--asker", "ana", "--unseen"],
        &[],
    );
    assert_eq!(ids(&v), [1], "{v}");
    assert_eq!(v["runs"][0]["state"], "left", "{v}");
    let o = at(&p, NEXT_NIGHT, &["queue", "ack", "1"]);
    assert!(
        o.stdout.contains("#1 acknowledged"),
        "{}{}",
        o.stdout,
        o.stderr
    );
}

// ------------------------------------------------------------------ handing over: the hook

/// A fake hook: each argument on a line, then its depth and working directory, then `--`, all
/// appended to `hooked` where it runs.
const HOOK: &str = "{ for a in \"$@\"; do printf '%s\\n' \"$a\"; done; echo \"depth=$LINEAR_TIME_DEPTH\"; echo \"cwd=$(pwd -P)\"; echo --; } >> hooked";

/// A project whose `[queue.held] on_end` is the fake hook `script` (in `bin/hook`) with these
/// arguments (TOML strings, after the program), allowed, with five runs of `ci` in its record.
fn hooked_project(args: &str, script: &str) -> Project {
    let p = Project::new(None);
    let bin = common::programs(&p.path(), &[("hook", script)]);
    p.write(
        "linear-time.toml",
        &format!(
            "root = true\n{NIGHT}[queue.held]\non_end = [{:?}, {args}]\n",
            bin.join("hook").display().to_string()
        ),
    );
    for _ in 0..5 {
        p.made_up(MadeUp::kind("ci", 1.0));
    }
    p.ok(&["allow", "--yes"]);
    p
}

/// Each call of the fake hook: its arguments, then `depth=` and `cwd=`.
fn hook_calls(p: &Project) -> Vec<Vec<String>> {
    std::fs::read_to_string(p.path().join("hooked"))
        .unwrap_or_default()
        .split("--\n")
        .filter(|c| !c.is_empty())
        .map(|c| c.lines().map(String::from).collect())
        .collect()
}

/// The `hook` marks of `#n`.
fn hook_marks(p: &Project, n: u32) -> Vec<serde_json::Value> {
    std::fs::read_to_string(p.state_dir().join(format!("held/{n}/marks.jsonl")))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|m| m["mark"] == "hook")
        .collect()
}

/// `on_end` runs once after each drained run ends, in the checkout's root at depth 1, each
/// placeholder filled anywhere in an argument and never split (an asker with spaces and quotes
/// is one argument; none is empty), `{{` a literal brace; what it said in `hook.log`, its exit on
/// a mark, and `show` says it.
#[test]
fn on_end_runs_once_after_a_drained_run_with_each_placeholder_filled_whole() {
    let p = hooked_project(
        r#""{id}", "{asker}", "{exit}", "{state}", "{report}", "--to={asker}", "{{id}}""#,
        HOOK,
    );
    hold_for(&p, "ana b 'c'", "a", "exit 3");
    hold(&p, "b", "true");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 1, "#1 failed: {}{}", o.stdout, o.stderr);
    let root = format!("cwd={}", p.path().canonicalize().unwrap().display());
    assert_eq!(
        hook_calls(&p),
        [
            vec![
                "1",
                "ana b 'c'",
                "3",
                "ended",
                "",
                "--to=ana b 'c'",
                "{id}",
                "depth=1",
                root.as_str(),
            ],
            vec![
                "2",
                "",
                "0",
                "ended",
                "",
                "--to=",
                "{id}",
                "depth=1",
                root.as_str()
            ],
        ],
    );
    let m = hook_marks(&p, 1);
    assert_eq!(m.len(), 1, "{m:?}");
    assert_eq!(m[0]["hook"], "on_end", "{m:?}");
    assert_eq!(m[0]["exit"], 0, "{m:?}");
    assert_eq!(m[0]["attempt"], 1, "{m:?}");
    assert!(p.state_dir().join("held/1/hook.log").is_file());
    let show = at(&p, MORNING, &["queue", "show", "1"]).stdout;
    assert!(show.contains("on_end: exit 0"), "{show}");
    assert_eq!(
        json_at(&p, MORNING, &["queue", "show", "1"], &[])["state"],
        "ended"
    );
}

/// Whoever writes a run's end runs `on_end`: a start by hand; the starter of a run stopped by
/// `cancel --running` (`stopped`); a drain that ends a run whose starter is gone (`lost`, no exit).
#[test]
fn on_end_runs_after_a_start_by_hand_a_stop_and_a_lost_run() {
    let p = hooked_project(r#""{id}", "{exit}", "{state}""#, HOOK);
    hold(&p, "by hand", "true");
    hold(&p, "stopped", &gated("two"));
    hold(&p, "lost", "true");
    let o = at(&p, IN_NIGHT, &["run", "--held-run", "1"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let starter = spawn(&p, IN_NIGHT, &["run", "--held-run", "2"]);
    until("#2 going", || {
        events(&p, 2).iter().any(|e| e["event"] == "group")
    });
    let o = at(
        &p,
        IN_NIGHT,
        &["queue", "cancel", "2", "--running", "--by", "bo"],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    finish(starter);
    let (pid, start) = gone_pid(&p);
    going_as(&p, 3, 1, pid, Some(start), None);
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert!(
        o.stdout.contains("#3 ended as lost"),
        "{}{}",
        o.stdout,
        o.stderr
    );
    let calls: Vec<Vec<String>> = hook_calls(&p)
        .into_iter()
        .map(|c| c[..3].to_vec())
        .collect();
    assert_eq!(
        calls,
        [
            vec!["1", "0", "ended"],
            vec!["2", calls[1][1].as_str(), "stopped"],
            vec!["3", "", "lost"],
        ],
    );
}

/// No `on_end` for a `left` that keeps the run held (past `until`: nothing is over for its
/// asker); one for a run that leaves for good (its directory gone).
#[test]
fn on_end_is_not_run_for_a_left_that_keeps_it_held_and_is_for_one_left_for_good() {
    let p = hooked_project(r#""{id}", "{state}""#, HOOK);
    hold(&p, "kept", "true");
    let sub = p.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let o = p.run_at(
        &sub,
        &["queue", "hold", "--for", "in sub", "ci", "--", "true"],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    let o = at(&p, PAST_UNTIL, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(hook_calls(&p).is_empty(), "{:?}", hook_calls(&p));
    std::fs::remove_dir(&sub).unwrap();
    let o = at(&p, NEXT_NIGHT, &["queue", "drain"]);
    assert!(o.stdout.contains("#2 left"), "{}{}", o.stdout, o.stderr);
    let calls: Vec<Vec<String>> = hook_calls(&p)
        .into_iter()
        .map(|c| c[..2].to_vec())
        .collect();
    assert_eq!(calls, [vec!["1", "ended"], vec!["2", "left"]]);
}

/// `on_end` runs a program, so from a project's file not allowed it waits for `lt allow`
/// (said, and the run goes as ever); the user's own applies at once.
#[test]
fn on_end_from_a_projects_file_waits_for_allow_and_the_users_own_applies() {
    let p = Project::new(None);
    let hook = common::programs(&p.path(), &[("hook", HOOK)]).join("hook");
    p.write(
        "linear-time.toml",
        &format!(
            "root = true\n[queue.held]\non_end = [{:?}, \"project\"]\n",
            hook.display().to_string()
        ),
    );
    user_level(&p, "", "");
    for _ in 0..5 {
        p.made_up(MadeUp::kind("ci", 1.0));
    }
    hold(&p, "a", "true");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(hook_calls(&p).is_empty(), "{:?}", hook_calls(&p));
    let said = format!("{}{}", o.stdout, o.stderr);
    assert!(
        said.contains("on_end") && said.contains("lt allow"),
        "{said}"
    );
    user_level(
        &p,
        &format!(
            "[queue.held]\non_end = [{:?}, \"user\"]\n",
            hook.display().to_string()
        ),
        "",
    );
    hold(&p, "b", "true");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let calls: Vec<String> = hook_calls(&p).into_iter().map(|c| c[0].clone()).collect();
    assert_eq!(calls, ["user"]);
}

/// `on_end` is words, never a string for a shell: refused where it is read as a string, as an
/// empty list, with a placeholder in its program, with a placeholder lt does not know or one not
/// closed, and under `[queues.NAME]`.
#[test]
fn on_end_is_refused_where_it_cannot_be_run_as_words() {
    let mut wrong = vec![];
    for (held, says) in [
        ("on_end = \"notify {id}\"", "on_end"),
        ("on_end = []", "on_end"),
        ("on_end = [\"{asker}\"]", "program"),
        ("on_end = [\"notify\", \"{nope}\"]", "{nope}"),
        ("on_end = [\"notify\", \"{id\"]", "on_end"),
    ] {
        let p = Project::new(Some(&format!("{NIGHT}[queue.held]\n{held}\n")));
        let o = p.run(&["queue", "held"], None);
        if o.code != 2 || !o.stderr.contains(says) {
            wrong.push(format!("{held}: exit {} {:?}", o.code, o.stderr));
        }
    }
    let p = Project::new(Some("[queues.other.held]\non_end = [\"notify\"]\n"));
    let o = p.run(&["now"], None);
    if o.code != 2 || !o.stderr.contains("windows and held runs are [queue]'s") {
        wrong.push(format!(
            "[queues.other.held]: exit {} {:?}",
            o.code, o.stderr
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A hook that fails, or runs past its limit (stopped, its group with it), is said and kept on
/// its mark, and changes nothing of the run's state or the drain's exit.
#[test]
fn a_hook_that_fails_or_runs_past_its_limit_changes_nothing() {
    let p = hooked_project(r#""{id}""#, "exit 3");
    hold(&p, "a", "true");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("on_end exited 3"), "{}", o.stderr);
    assert_eq!(hook_marks(&p, 1)[0]["exit"], 3);
    assert_eq!(
        json_at(&p, MORNING, &["queue", "show", "1"], &[])["state"],
        "ended"
    );
    let show = at(&p, MORNING, &["queue", "show", "1"]).stdout;
    assert!(show.contains("on_end: exit 3 (hook.log)"), "{show}");

    let p = hooked_project(r#""{id}""#, "sleep 120 & echo $! > bgpid; wait");
    hold(&p, "a", "true");
    let began = Instant::now();
    let o = at_with(
        &p,
        IN_NIGHT,
        &["queue", "drain"],
        &[("LT_TEST_HOOK_LIMIT", "1")],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(
        began.elapsed() < Duration::from_secs(25),
        "{:?}",
        began.elapsed()
    );
    assert!(
        o.stderr.contains("on_end") && o.stderr.contains("stopped"),
        "{}",
        o.stderr
    );
    let m = hook_marks(&p, 1);
    assert_eq!(m[0]["stopped"], true, "{m:?}");
    assert_eq!(
        json_at(&p, MORNING, &["queue", "show", "1"], &[])["state"],
        "ended"
    );
    let show = at(&p, MORNING, &["queue", "show", "1"]).stdout;
    assert!(show.contains("on_end: stopped"), "{show}");
    // Its group with it: the child it started is gone too, not its shell alone (within
    // seconds; one left is killed here, so a failing run leaves nothing going).
    let child = std::fs::read_to_string(p.path().join("bgpid")).unwrap();
    let gone = Instant::now() + Duration::from_secs(5);
    while alive(&p, &child) && Instant::now() < gone {
        std::thread::sleep(Duration::from_millis(50));
    }
    let left = alive(&p, &child);
    if left {
        let _ = p.program("kill").args(["-9", child.trim()]).status();
    }
    assert!(!left, "the hook's child lives on after its limit");
}

/// A hook that exits within its limit, leaving a process going in its session: that process is
/// stopped with its group, and that is said (the drain, the mark, `show`).
#[test]
fn what_a_hook_leaves_going_is_stopped_and_said() {
    let p = hooked_project(
        r#""{id}""#,
        "sleep 120 >/dev/null 2>&1 & echo $! > bgpid; exit 0",
    );
    hold(&p, "a", "true");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let child = std::fs::read_to_string(p.path().join("bgpid")).unwrap();
    let gone = Instant::now() + Duration::from_secs(5);
    while alive(&p, &child) && Instant::now() < gone {
        std::thread::sleep(Duration::from_millis(50));
    }
    let left = alive(&p, &child);
    if left {
        let _ = p.program("kill").args(["-9", child.trim()]).status();
    }
    assert!(!left, "the hook's child lives on after it");
    assert!(
        o.stderr.contains("on_end left processes going"),
        "{}",
        o.stderr
    );
    let m = hook_marks(&p, 1);
    assert_eq!(m[0]["left_going"], true, "{m:?}");
    assert_eq!(m[0]["exit"], 0, "{m:?}");
    let show = at(&p, MORNING, &["queue", "show", "1"]).stdout;
    assert!(
        show.contains("on_end: exit 0; what it left going was stopped"),
        "{show}"
    );
}

/// A drain inside a timed run (`lt run nightly -- lt queue drain`, depth 1) runs its runs'
/// hooks: only a hook's own variable keeps one from running.
#[test]
fn a_drain_inside_a_timed_run_runs_its_hooks() {
    let p = hooked_project(r#""{id}""#, HOOK);
    hold(&p, "a", "true");
    let o = at_with(
        &p,
        IN_NIGHT,
        &["queue", "drain"],
        &[("LINEAR_TIME_DEPTH", "1")],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let calls: Vec<String> = hook_calls(&p).into_iter().map(|c| c[0].clone()).collect();
    assert_eq!(calls, ["1"]);
}

/// A held run started by a drain inside a timed run (`lt run nightly -- lt queue drain`, at
/// depth one) waits its turn in its class as any drained run does: its starter takes the run's
/// own variables, depth unset, so the run is no nested run. A run nested in another never
/// queues; this one is not nested in the drain's.
#[test]
fn a_held_run_started_by_a_drain_inside_a_timed_run_waits_its_turn_in_its_class() {
    let p = project(&format!(
        "{NIGHT}[queue]\nenabled = true\n[queue.classes.heavy]\nkinds = [\"ci\"]\nat_once = 1\n"
    ));
    hold(&p, "a", "true");
    let o = at_with(
        &p,
        IN_NIGHT,
        &["queue", "drain"],
        &[("LINEAR_TIME_DEPTH", "1")],
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let starts = p.lines("starts");
    let one = starts
        .iter()
        .find(|l| l["held"] == 1 && l["event"] != "left")
        .unwrap_or_else(|| panic!("no start of #1: {starts:?}"));
    assert_eq!(one["class"], "heavy", "{one}");
}

/// No hook from a hook: a held run started from inside one runs, and runs none (by the hook's own
/// variable), which its mark and `show` say.
#[test]
fn no_hook_runs_for_a_run_started_from_a_hook() {
    let script = format!(
        "echo \"$1\" >> hooked-ids; if [ \"$1\" = 1 ]; then {:?} run --held-run 2; fi",
        env!("CARGO_BIN_EXE_lt")
    );
    let p = hooked_project(r#""{id}""#, &script);
    hold(&p, "a", "true");
    hold(&p, "b", "true");
    let o = at(&p, IN_NIGHT, &["run", "--held-run", "1"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let ids = std::fs::read_to_string(p.path().join("hooked-ids")).unwrap_or_default();
    assert_eq!(ids, "1\n");
    assert_eq!(
        json_at(&p, MORNING, &["queue", "show", "2"], &[])["state"],
        "ended"
    );
    // Never silent: #2's mark and `show` say why its hook did not run.
    let m = hook_marks(&p, 2);
    assert_eq!(m.len(), 1, "{m:?}");
    let why = m[0]["error"].as_str().unwrap_or_default();
    assert!(why.contains("#1's on_end"), "{m:?}");
    let show = at(&p, MORNING, &["queue", "show", "2"]).stdout;
    assert!(show.contains("on_end: not run"), "{show}");
}

/// An asker may not begin with `-` (refused where given); and whatever was kept, no argument of
/// the hook's begins with `-` from a placeholder's value: the hook is not run (said, kept as its
/// failure), while one that follows other text (`--to={asker}`) is filled.
#[test]
fn no_placeholder_value_begins_a_hooks_argument_with_a_dash() {
    let p = hooked_project(r#""{asker}""#, HOOK);
    for (args, vars) in [
        (
            &[
                "queue",
                "hold",
                "--for",
                "a",
                "--asker=-x",
                "ci",
                "--",
                "true",
            ][..],
            &[][..],
        ),
        (
            &["queue", "hold", "--for", "a", "ci", "--", "true"][..],
            &[("LINEAR_TIME_ASKER", "-x")][..],
        ),
        (&["queue", "mine", "--asker=-x"][..], &[][..]),
    ] {
        let o = at_with(&p, common::NOW, args, vars);
        assert_eq!(o.code, 2, "{args:?}: {}{}", o.stdout, o.stderr);
        assert!(o.stderr.contains("begin with"), "{}", o.stderr);
    }
    let as_kept = |p: &Project| {
        hold_for(p, "ana", "a", "true");
        let at = p.state_dir().join("held/1/run.json");
        let mut run: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&at).unwrap()).unwrap();
        run["asker"] = serde_json::json!("-rf");
        std::fs::write(&at, run.to_string()).unwrap();
    };
    as_kept(&p);
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(hook_calls(&p).is_empty(), "{:?}", hook_calls(&p));
    assert!(o.stderr.contains("on_end was not run"), "{}", o.stderr);
    assert!(hook_marks(&p, 1)[0]["exit"].is_null());
    let q = hooked_project(r#""--to={asker}""#, HOOK);
    as_kept(&q);
    let o = at(&q, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(hook_calls(&q)[0][0], "--to=-rf");
}

/// `lt doctor` warns where `on_end`'s program is not found, and not where it is.
#[test]
fn doctor_warns_where_the_hooks_program_is_not_found() {
    let p = hooked_project(r#""{id}""#, HOOK);
    let found = doctor_says(&p, common::NOW, "held.windows");
    assert!(
        !found
            .iter()
            .any(|f| f["what"].as_str().is_some_and(|w| w.contains("on_end"))),
        "{found:?}"
    );
    p.write(
        "linear-time.toml",
        &format!("root = true\n{NIGHT}[queue.held]\non_end = [\"/nowhere/hook\", \"{{id}}\"]\n"),
    );
    p.ok(&["allow", "--yes"]);
    let found = doctor_says(&p, common::NOW, "held.windows");
    assert!(
        found.iter().any(|f| f["what"]
            .as_str()
            .is_some_and(|w| w.contains("on_end's program \"/nowhere/hook\" is not found"))),
        "{found:?}"
    );
}
