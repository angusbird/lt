// SPDX-License-Identifier: MIT OR Apache-2.0
//! The timer, through `lt`: estimates on a made-up record, runs, and several writers at once.

mod common;

use std::path::Path;

use common::{MadeUp, Project};

fn estimate(p: &Project, args: &[&str]) -> serde_json::Value {
    let mut a = vec!["estimate", "--json"];
    a.extend(args);
    serde_json::from_str(&p.ok(&a)).unwrap()
}

#[test]
fn a_kind_alone() {
    let p = Project::utc();
    for m in [10.0, 12.0, 11.0, 13.0] {
        p.made_up(MadeUp::kind("ci", m));
    }
    let e = estimate(&p, &["ci"]);
    let m = e["minutes"].as_f64().unwrap();
    assert!((11.0..=13.0).contains(&m), "{e}");
    assert_eq!(e["runs"], 4);
    assert!(e["basis"].as_str().unwrap().contains("runs of `ci`"));
    assert!(e["low"].as_f64().unwrap() <= m && e["high"].as_f64().unwrap() >= m);
    assert_eq!(e["zone"], "UTC");
    assert_eq!(e["machine"], "test-machine");
}

#[test]
fn nothing_known() {
    let p = Project::utc();
    assert_eq!(p.ok(&["estimate", "--json", "ci"]).trim(), "null");
    assert!(
        p.fails(&["estimate", "--bare", "ci"])
            .contains("nothing in the record")
    );
    assert!(
        p.ok(&["estimate", "ci"])
            .contains("no earlier run of this or a similar call")
    );
}

#[test]
fn a_new_call_leans_on_its_family() {
    let p = Project::utc();
    for _ in 0..4 {
        p.made_up(MadeUp::call("make test-unit", 10.0));
    }
    let e = estimate(&p, &["--", "make", "test-e2e"]);
    assert_eq!(e["basis"], "similar calls (`make`)");
    assert_eq!(e["minutes"], 10.0);
    p.made_up(MadeUp::call("make test-e2e", 40.0));
    let e = estimate(&p, &["--", "make", "test-e2e"]);
    let basis = e["basis"].as_str().unwrap();
    assert!(
        basis.contains("runs of the same call") && basis.contains("drawn toward"),
        "{basis}"
    );
    let m = e["minutes"].as_f64().unwrap();
    assert!(m > 10.0 && m < 40.0, "{e}");
}

/// Runs of three calls that share two words, three each: the family a new call or kind may
/// borrow from (the shape of a new long-running kind whose call shares its first words with many
/// short ones).
fn family_of_three(p: &Project) {
    for (call, m) in [
        ("tool run alpha", 1.0),
        ("tool run beta", 2.0),
        ("tool run gamma", 3.0),
    ] {
        for _ in 0..3 {
            p.made_up(MadeUp::call(call, m));
        }
    }
}

/// A kind with no run of its own, answered by its call's family, is borrowed: `--json` says from
/// what (`family`), its words, its runs and how many calls they are of, and the line says
/// `borrowed:` and whose own it is not. The numbers are as before.
#[test]
fn a_new_kind_answered_by_its_calls_family_is_borrowed() {
    let p = Project::utc();
    family_of_three(&p);
    let e = estimate(&p, &["fresh", "--", "tool", "run", "delta"]);
    let b = &e["borrowing"];
    assert_eq!(b["from"], "family", "{e}");
    assert_eq!(b["words"], "tool run", "{e}");
    assert_eq!(b["runs"], 9, "{e}");
    assert_eq!(b["calls"], 3, "{e}");
    assert!(
        e["basis"]
            .as_str()
            .unwrap()
            .starts_with("similar calls (`tool run`)"),
        "{e}"
    );
    let line = p.ok(&["estimate", "fresh", "--", "tool", "run", "delta"]);
    assert!(
        line.contains("(borrowed: from 9 similar calls (`tool run`)")
            && line.contains(", none of `fresh`'s own"),
        "{line}"
    );
    // A call alone, answered by a prefix: borrowed, none of this call's own.
    let line = p.ok(&["estimate", "--", "tool", "run", "delta"]);
    assert!(
        line.contains("borrowed:") && line.contains("none of this call's own"),
        "{line}"
    );
    // Its own: nothing said, and `borrowed` null.
    let e = estimate(&p, &["--", "tool", "run", "alpha"]);
    assert!(e["borrowing"].is_null(), "{e}");
    assert!(
        !p.ok(&["estimate", "--", "tool", "run", "alpha"])
            .contains("borrowed")
    );
}

/// A kind with no run of its own whose very call has runs under other kinds is answered by those
/// runs: borrowed `from: call`, one call, said as the call's runs under other kinds (the shape of
/// a wrapper script many kinds share).
#[test]
fn a_new_kind_answered_by_its_call_under_other_kinds_is_borrowed() {
    let p = Project::utc();
    for _ in 0..4 {
        p.made_up(MadeUp {
            kind: Some("older"),
            ..MadeUp::call("wrap.sh go", 0.5)
        });
    }
    let e = estimate(&p, &["newer", "--", "wrap.sh", "go"]);
    let b = &e["borrowing"];
    assert_eq!(b["from"], "call", "{e}");
    assert_eq!(b["words"], "wrap.sh go", "{e}");
    assert_eq!(b["runs"], 4, "{e}");
    assert_eq!(b["calls"], 1, "{e}");
    let line = p.ok(&["estimate", "newer", "--", "wrap.sh", "go"]);
    assert!(
        line.contains("(borrowed: from 4 runs of the call `wrap.sh go` under other kinds")
            && line.contains(", none of `newer`'s own"),
        "{line}"
    );
    // The kind's own runs, once it has them, answer as its own.
    for _ in 0..3 {
        p.made_up(MadeUp {
            kind: Some("newer"),
            ..MadeUp::call("wrap.sh go", 30.0)
        });
    }
    let e = estimate(&p, &["newer", "--", "wrap.sh", "go"]);
    assert!(e["borrowing"].is_null(), "{e}");
}

/// A call whose own runs all failed teaches nothing, so its family answers: borrowed (the shape
/// of a long scenario whose earlier runs had all failed).
#[test]
fn a_call_whose_runs_all_failed_borrows_from_its_family() {
    let p = Project::utc();
    family_of_three(&p);
    for _ in 0..3 {
        p.made_up(MadeUp {
            exit: 1,
            ..MadeUp::call("tool run slow", 240.0)
        });
    }
    let e = estimate(&p, &["--", "tool", "run", "slow"]);
    assert_eq!(e["borrowing"]["from"], "family", "{e}");
    assert_eq!(e["borrowing"]["calls"], 3, "{e}");
}

/// `--explain` says whose runs a borrowed answer rests on: the newest five, each with its kind or
/// call and how long it took, and how many more; an own answer says it rests on its own.
#[test]
fn explain_says_whose_runs_a_borrowed_estimate_rests_on() {
    let p = Project::utc();
    family_of_three(&p);
    let words = p.ok(&[
        "estimate",
        "--explain",
        "fresh",
        "--",
        "tool",
        "run",
        "delta",
    ]);
    assert!(
        words.contains("borrowed: rests on 9 runs of 3 calls, none of `fresh`'s own"),
        "{words}"
    );
    assert_eq!(words.matches("    tool run ").count(), 5, "{words}");
    assert!(words.contains("and 4 more"), "{words}");
    let v = estimate(&p, &["--explain", "fresh", "--", "tool", "run", "delta"]);
    assert_eq!(
        v["explain"]["rests_on"].as_array().map(Vec::len),
        Some(5),
        "{v}"
    );
    let words = p.ok(&["estimate", "--explain", "--", "tool", "run", "alpha"]);
    assert!(
        words.contains("own: rests on 3 runs of this call"),
        "{words}"
    );
}

/// A borrowed figure counts and lists the runs of the history that answered alone: a family
/// whose runs here are of one call, beside another call's runs on another machine, rests on that
/// one call (`calls` 1, so too thin to plan by), and `--explain` names its runs, none of the
/// other machine's.
#[test]
fn a_borrowed_estimate_counts_and_lists_only_the_runs_it_rests_on() {
    let p = Project::utc();
    for _ in 0..3 {
        p.made_up(MadeUp::call("tool run alpha", 1.0));
        p.made_up(MadeUp {
            machine: "far-away",
            ..MadeUp::call("tool run beta", 9.0)
        });
    }
    let e = estimate(&p, &["fresh", "--", "tool", "run", "delta"]);
    let b = &e["borrowing"];
    assert_eq!(b["from"], "family", "{e}");
    assert_eq!(b["runs"], 3, "{e}");
    assert_eq!(b["calls"], 1, "{e}");
    assert_eq!(b["call"], "tool run alpha", "{e}");
    let words = p.ok(&[
        "estimate",
        "--explain",
        "fresh",
        "--",
        "tool",
        "run",
        "delta",
    ]);
    assert!(
        words.contains("borrowed: rests on 3 runs of 1 call,"),
        "{words}"
    );
    assert_eq!(words.matches("    tool run alpha").count(), 3, "{words}");
    assert!(!words.contains("tool run beta"), "{words}");
    assert!(!words.contains("more"), "{words}");
}

/// A kind whose own runs are on another machine, answered here by its call under other kinds, is
/// not said to have none of its own: its own are named as elsewhere.
#[test]
fn a_kind_whose_own_runs_are_elsewhere_is_not_said_to_have_none() {
    let p = Project::utc();
    for _ in 0..3 {
        p.made_up(MadeUp {
            kind: Some("fresh"),
            machine: "far-away",
            ..MadeUp::call("tool run delta", 50.0)
        });
        p.made_up(MadeUp {
            kind: Some("other"),
            ..MadeUp::call("tool run delta", 1.0)
        });
    }
    let line = p.ok(&["estimate", "fresh", "--", "tool", "run", "delta"]);
    assert!(
        line.contains("none of `fresh`'s own here: its own are on far-away"),
        "{line}"
    );
    let words = p.ok(&[
        "estimate",
        "--explain",
        "fresh",
        "--",
        "tool",
        "run",
        "delta",
    ]);
    assert!(words.contains("its own are on far-away"), "{words}");
}

#[test]
fn per_unit() {
    let p = Project::utc();
    for _ in 0..4 {
        p.made_up(MadeUp {
            units: Some(2.0),
            ..MadeUp::kind("trace", 6.0)
        });
    }
    let e = estimate(&p, &["trace", "--units", "5"]);
    assert_eq!(e["minutes"], 15.0);
    assert!(e["basis"].as_str().unwrap().contains("per unit × 5"));
}

/// An estimate is the middle of the runs, not corrected for how the estimates
/// before them fell: on every made-up log of the sweep the correction made it worse.
#[test]
fn not_corrected_for_how_its_estimates_have_fallen() {
    let p = Project::utc();
    for _ in 0..5 {
        p.made_up(MadeUp {
            estimated: Some(7.0),
            ..MadeUp::kind("ci", 10.0)
        });
    }
    let e = estimate(&p, &["ci"]);
    assert!(!e["basis"].as_str().unwrap().contains("corrected"), "{e}");
    assert_eq!(e["minutes"].as_f64().unwrap(), 10.0, "{e}");
}

#[test]
fn failed_runs_teach_nothing() {
    let p = Project::utc();
    p.made_up(MadeUp::kind("ci", 10.0));
    p.made_up(MadeUp {
        exit: 1,
        ..MadeUp::kind("ci", 99.0)
    });
    assert_eq!(estimate(&p, &["ci"])["minutes"], 10.0);
}

#[test]
fn borrowed_from_another_machine_and_scaled() {
    let p = Project::utc();
    for name in ["a", "b", "c"] {
        for _ in 0..2 {
            p.made_up(MadeUp {
                machine: "fast",
                ..MadeUp::kind(name, 10.0)
            });
            p.made_up(MadeUp::kind(name, 20.0));
        }
    }
    p.made_up(MadeUp {
        machine: "fast",
        ..MadeUp::kind("only-fast", 5.0)
    });
    let e = estimate(&p, &["only-fast"]);
    assert!(
        e["basis"]
            .as_str()
            .unwrap()
            .contains("on fast, scaled ×2.00"),
        "{e}"
    );
    assert_eq!(e["minutes"], 10.0);
}

#[test]
fn borrowed_unscaled_when_little_is_shared() {
    let p = Project::utc();
    p.made_up(MadeUp {
        machine: "other",
        ..MadeUp::kind("x", 5.0)
    });
    let e = estimate(&p, &["x"]);
    assert!(e["basis"].as_str().unwrap().contains("unscaled"), "{e}");
    assert_eq!(e["minutes"], 5.0);
}

#[test]
fn the_model_is_kept_and_made_again_when_runs_change() {
    let p = Project::utc();
    p.made_up(MadeUp::kind("ci", 10.0));
    estimate(&p, &["ci"]);
    let model = p.cache_dir().join("model.json");
    let kept = std::fs::read_to_string(&model).unwrap();
    p.made_up(MadeUp::kind("ci", 30.0));
    assert!(estimate(&p, &["ci"])["minutes"].as_f64().unwrap() > 10.0);
    assert_ne!(std::fs::read_to_string(&model).unwrap(), kept);
}

#[test]
fn the_commands() {
    let p = Project::utc();
    for m in [10.0, 12.0, 11.0] {
        p.made_up(MadeUp::kind("ci", m));
    }
    let out = p.ok(&["estimate", "ci"]);
    assert!(
        out.starts_with("ci: now 10:00, about 11 min, ending about 10:11 UTC (from 3 runs of `ci`"),
        "{out}"
    );
    let bare = p.ok(&["estimate", "ci", "--bare"]);
    assert!(bare.trim().starts_with('1'), "{bare}");
    assert_eq!(
        &estimate(&p, &["ci"])["ends"].as_str().unwrap()[..16],
        "2031-03-04T10:11"
    );
    assert!(p.ok(&["stats"]).contains("| ci | 3 (0) | 11 min |"));
    assert!(p.ok(&["backtest"]).contains(
        "the tree (each call's weighted median of its newest runs; a new call its family's): off by"
    ));
    p.ok(&["add", "deploy", "12", "--note", "by hand"]);
    assert!(
        p.ok(&["stats", "deploy"])
            .contains("| deploy | 1 (0) | 12 min |")
    );
    assert!(p.fails(&["add", "two words", "3"]).contains("one word"));
    p.fails(&["add", "deploy", "soon"]);
    p.fails(&["add", "deploy", "0"]);
    assert!(p.ok(&["rebuild"]).contains("from 4 runs"));
}

#[test]
fn a_run_passes_its_exit_and_is_kept_with_its_start() {
    let p = Project::utc();
    let o = p.run(&["run", "job", "--", "sh", "-c", "echo hi; exit 7"], None);
    assert_eq!(o.code, 7);
    assert!(
        o.stdout.contains("hi\n") && o.stdout.contains("job: took"),
        "{}",
        o.stdout
    );
    let runs = p.lines("runs");
    // The start, and (away from a terminal) the group its command was given, beside it.
    let starts: Vec<_> = p
        .lines("starts")
        .into_iter()
        .filter(|l| l["event"] == "start")
        .collect();
    assert_eq!((runs.len(), starts.len()), (1, 1));
    assert_eq!(runs[0]["id"], starts[0]["id"]);
    assert_eq!(
        (runs[0]["kind"].as_str(), runs[0]["exit"].as_i64()),
        (Some("job"), Some(7))
    );
    assert_eq!(runs[0]["sig"], "sh -c echo hi; exit N");
}

#[test]
fn quiet_prints_nothing_of_its_own() {
    let p = Project::utc();
    let o = p.run(&["run", "job", "--quiet", "--", "echo", "only this"], None);
    assert_eq!((o.stdout.as_str(), o.stderr.as_str()), ("only this\n", ""));
}

#[test]
fn no_such_program() {
    let p = Project::utc();
    let o = p.run(&["run", "--", "/no/such/program"], None);
    assert_eq!(o.code, 127);
    assert!(o.stderr.contains("no such command"));
}

#[test]
fn a_short_unnamed_call_is_not_kept() {
    let p = Project::utc();
    p.ok(&["run", "--", "true"]);
    assert_eq!(p.lines("runs").len(), 0);
}

#[test]
fn without_a_configuration_the_command_runs_untimed() {
    let p = Project::new(None);
    let o = p.run(&["run", "x", "--", "echo", "5"], None);
    assert_eq!((o.code, o.stdout.as_str()), (0, "5\n"));
    assert!(o.stderr.contains("not timed"));
}

/// Waits, for a minute at most, for `ready` to hold; a test of a run in progress must not
/// guess how long the machine takes to start one.
fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !ready() {
        assert!(
            std::time::Instant::now() < deadline,
            "waited a minute: {what}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Whether the process `pid` has a child of this name yet (`pgrep -P`, on macOS and Linux
/// alike). By name: lt has other children before its command (git, reading the tree).
fn has_a_child(pid: u32, name: &str) -> bool {
    std::process::Command::new("pgrep")
        .args(["-x", "-P", &pid.to_string(), name])
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Whether a process is there (a signal 0 reaches it).
fn alive(pid: i32) -> bool {
    // SAFETY: kill with signal 0 sends nothing; it only asks whether the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Finding (c), 2026-11-28: a stop sent to `lt run` stops its command's whole tree, as a
/// build's is (a script, its cargo, cargo's rustc), not only the command: a grandchild, and one
/// that ignores SIGTERM (taken by the sweep after the grace). Standard input is no terminal, as
/// an agent's or CI's is.
#[test]
fn a_stop_takes_the_commands_whole_tree() {
    let p = Project::utc();
    let pids = p.path().join("pids");
    let script = format!(
        "sleep 300 & echo $! >> '{0}'; (trap '' TERM; exec sleep 301) & echo $! >> '{0}'; wait",
        pids.display()
    );
    let mut child = p
        .command(&["run", "build", "--quiet", "--", "sh", "-c", &script])
        .stdin(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let read = || -> Vec<i32> {
        std::fs::read_to_string(&pids)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .collect()
    };
    until("both grandchildren have started", || read().len() == 2);
    // SAFETY: kill sends a signal to the child started above.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(128 + libc::SIGTERM));
    for pid in read() {
        until(&format!("the grandchild {pid} is gone"), || !alive(pid));
    }
}

/// Finding (c): a stop of a nested `lt run` sweeps the inner command's group alone; the outer
/// run's other children are left, as is lt's own group.
#[test]
fn a_nested_stop_sweeps_the_inner_group_alone() {
    let p = Project::utc();
    let pids = p.path().join("pids");
    let inner_lt = p.path().join("inner-lt");
    let lt = env!("CARGO_BIN_EXE_lt");
    let script = format!(
        "sleep 302 & echo $! >> '{pids}'; '{lt}' run inner --quiet -- sh -c 'sleep 303 & echo $! >> {pids}; wait' & echo $! > '{inner}'; wait",
        pids = pids.display(),
        inner = inner_lt.display()
    );
    let mut outer = p
        .command(&["run", "outer", "--quiet", "--", "sh", "-c", &script])
        .stdin(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let read = |f: &std::path::Path| -> Vec<i32> {
        std::fs::read_to_string(f)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .collect()
    };
    until("both sleeps have started", || read(&pids).len() == 2);
    let inner = read(&inner_lt)[0];
    // SAFETY: kill sends a signal to the inner lt the script started.
    unsafe { libc::kill(inner, libc::SIGTERM) };
    // The outer script writes its own sleep's number before it starts the inner lt.
    let sleeps = read(&pids);
    let (sibling, nested) = (sleeps[0], sleeps[1]);
    until("the inner command's sleep is gone", || !alive(nested));
    assert!(alive(sibling), "the outer run's other child was swept");
    assert!(alive(outer.id() as i32), "the outer lt was stopped");
    // SAFETY: the outer lt, stopped in its turn: its whole tree goes.
    unsafe { libc::kill(outer.id() as i32, libc::SIGTERM) };
    outer.wait().unwrap();
    until("the outer run's child is gone", || !alive(sibling));
}

/// Finding (c): an lt killed outright (SIGKILL) forwards nothing, and its command's processes
/// go on in the group it gave them: doctor names that group and how to stop it.
#[test]
fn what_a_killed_lt_left_running_is_named() {
    let p = Project::utc();
    let pid_file = p.path().join("pid");
    let script = format!("sleep 304 & echo $! > '{}'; wait", pid_file.display());
    let mut child = p
        .command(&["run", "left", "--quiet", "--", "sh", "-c", &script])
        .stdin(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // lt keeps the command's group only once the command has started, so the sleep may be
    // running before it is kept: lt is killed once both are there.
    let group = || {
        p.lines("starts")
            .iter()
            .find_map(|l| (l["event"] == "group").then(|| l["pgid"].as_i64().unwrap()))
    };
    until("the sleep has started and lt has kept its group", || {
        std::fs::read_to_string(&pid_file).is_ok_and(|t| !t.trim().is_empty()) && group().is_some()
    });
    let sleep: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    child.kill().unwrap(); // SIGKILL: lt can forward nothing
    child.wait().unwrap();
    assert!(alive(sleep), "the command's processes outlive a killed lt");
    let d = p.run(&["doctor", "--only", "data"], None);
    let group = group().expect("the group is kept beside the start");
    assert!(
        d.stdout
            .contains(&format!("still running (process group {group})")),
        "{}",
        d.stdout
    );
    // SAFETY: the group the run's command was given, stopped as doctor says to.
    unsafe { libc::kill(-(group as i32), libc::SIGKILL) };
    until("the group is gone", || !alive(sleep));
}

#[test]
fn a_signal_reaches_the_command() {
    let p = Project::utc();
    let mut child = p
        .command(&["run", "slow", "--quiet", "--", "sleep", "30"])
        .spawn()
        .unwrap();
    // Waited for by what is seen, not for a fixed time: on a loaded machine lt may take
    // seconds to reach its command.
    let lt = child.id();
    until("lt has started its command", || has_a_child(lt, "sleep"));
    // SAFETY: kill sends a signal to the child started above.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(128 + libc::SIGTERM));
}

/// A call over in fewer than `min_seconds` is not kept, and its start is closed with it,
/// so neither `lt doctor` nor `{{due}}` takes it for a run started and gone. A run killed is
/// still said (above).
#[test]
fn a_short_call_not_kept_leaves_no_run_in_flight() {
    let p = Project::utc();
    p.ok(&["run", "--quiet", "--", "true"]);
    assert_eq!(p.lines("runs").len(), 0, "a short call is not kept");
    let events: Vec<String> = p
        .lines("starts")
        .iter()
        .filter_map(|l| l["event"].as_str().map(String::from))
        .filter(|e| e != "group")
        .collect();
    assert_eq!(events, ["start", "end"], "its start, and its end beside it");
    let d = p.run(&["doctor", "--only", "data"], None);
    assert!(!d.stdout.contains("started and gone"), "{}", d.stdout);
    assert!(!d.stdout.contains("going now"), "{}", d.stdout);
}

#[test]
fn a_run_in_progress_is_due_and_a_dead_one_is_said() {
    let p = Project::utc();
    for _ in 0..3 {
        p.made_up(MadeUp::kind("long", 20.0));
    }
    let mut child = p
        .command(&["run", "long", "--quiet", "--", "sleep", "30"])
        .spawn()
        .unwrap();
    until("the run's start is kept", || !p.lines("starts").is_empty());
    let o = p.run(&["stamp", "-"], Some("due {{due long}}"));
    assert_eq!(o.stdout, "due 10:20", "{}", o.stderr);
    child.kill().unwrap(); // SIGKILL: lt cannot keep its end, as after a crash
    child.wait().unwrap();
    let o = p.run(&["stamp", "-"], Some("{{due long}}"));
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("process is gone"), "{}", o.stderr);
}

#[test]
fn many_writers_at_once_neither_tear_nor_lose_a_line() {
    let p = Project::utc();
    let pad = "x".repeat(600);
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let mut cmds = vec![];
            for _ in 0..20 {
                cmds.push(p.command(&["add", "load", "1", "--note", &pad]));
            }
            std::thread::spawn(move || {
                // Every call's failure with what it said, not the first's bare status (on
                // Linux, one of these once failed and said nothing the test kept).
                let mut failed = vec![];
                for mut c in cmds {
                    let o = c.output().unwrap();
                    if !o.status.success() {
                        failed.push(format!(
                            "{:?}: {}",
                            o.status.code(),
                            String::from_utf8_lossy(&o.stderr).trim()
                        ));
                    }
                }
                failed
            })
        })
        .collect();
    let failed: Vec<String> = threads
        .into_iter()
        .flat_map(|t| t.join().unwrap())
        .collect();
    assert!(failed.is_empty(), "lt add failed:\n{}", failed.join("\n"));
    let lines = p.lines("runs"); // each parses whole, or this panics
    assert_eq!(lines.len(), 160);
    let ids: std::collections::BTreeSet<_> = lines
        .iter()
        .map(|l| l["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), 160);
}

#[test]
fn completions_and_version() {
    let p = Project::utc();
    assert!(p.ok(&["completions", "bash"]).contains("lt"));
    assert!(p.ok(&["--version"]).starts_with("lt "));
}

/// `lt` with its standard output (or error) a pipe whose reader is gone, as in `lt config | head`
/// once `head` has read enough: its exit status and what it said on the other stream.
fn into_a_closed_pipe(
    p: &Project,
    args: &[&str],
    stream: &str,
) -> (std::process::ExitStatus, String) {
    use std::process::Stdio;
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut c = p.command(args);
    c.stdin(Stdio::null());
    let other = if stream == "stdout" {
        c.stdout(writer).stderr(Stdio::piped());
        |o: &std::process::Output| o.stderr.clone()
    } else {
        c.stderr(writer).stdout(Stdio::piped());
        |o: &std::process::Output| o.stdout.clone()
    };
    let o = c.output().unwrap();
    (o.status, String::from_utf8_lossy(&other(&o)).into_owned())
}

#[test]
fn a_closed_pipe_ends_lt_quietly() {
    use std::os::unix::process::ExitStatusExt;
    let p = Project::utc();
    for args in [&["completions", "bash"][..], &["config"], &["now"]] {
        let (status, stderr) = into_a_closed_pipe(&p, args, "stdout");
        assert!(!stderr.contains("panicked"), "lt {args:?}: {stderr}");
        assert!(
            status.signal() == Some(libc::SIGPIPE) || status.success(),
            "lt {args:?}: {status:?}"
        );
    }
}

#[test]
fn a_timed_run_keeps_its_commands_exit_whatever_becomes_of_its_lines() {
    let p = Project::utc();
    // `lt run` says its lines on standard output; the command here writes only to its error.
    let (status, stderr) = into_a_closed_pipe(
        &p,
        &["run", "ci", "--", "sh", "-c", "echo err >&2; exit 3"],
        "stdout",
    );
    assert_eq!(status.code(), Some(3), "{stderr}");
    assert_eq!(stderr, "err\n");
    assert_eq!(p.lines("runs").len(), 1, "the run is kept");
}

#[test]
fn a_run_of_seconds_is_estimated_in_seconds() {
    // Two seconds is 0.033 of a minute: rounded to tenths, it was estimated as none.
    let p = Project::utc();
    p.made_up(MadeUp::kind("quick", 0.034));
    let e = estimate(&p, &["quick"]);
    let m = e["minutes"].as_f64().unwrap();
    assert!((m - 0.034).abs() < 0.0015, "{e}");
    assert!(p.ok(&["estimate", "quick"]).contains("about 2 s"));
}

#[test]
fn what_init_says_to_ignore_keeps_the_record_alone() {
    let p = Project::new(None);
    let git = |args: &[&str]| common::git(&p.path()).args(args).output().unwrap();
    git(&["init", "-q"]);
    let said = p.ok(&["init"]);
    assert!(said.contains(linear_time::cli::GITIGNORE), "{said}");
    p.write(".gitignore", &format!("{}\n", linear_time::cli::GITIGNORE));
    for f in [
        "runs/runs-m-2031-03.jsonl",
        "runs/machines.json",
        "runs/starts-m-2031-03.jsonl",
        "runs/model.json",
        "runs/neighbours.bin",
        "runs/.compact.lock",
        "issues/main/1.md",
        "shims/_timed",
    ] {
        p.write(&format!(".linear-time/{f}"), "x");
    }
    let out = git(&["status", "--porcelain", "--untracked-files=all"]);
    let shown = String::from_utf8_lossy(&out.stdout);
    let mut kept: Vec<&str> = shown
        .lines()
        .filter_map(|l| l.strip_prefix("?? .linear-time/"))
        .collect();
    kept.sort_unstable();
    assert_eq!(
        kept,
        ["runs/machines.json", "runs/runs-m-2031-03.jsonl"],
        "{shown}"
    );
}

/// The mend itself: `lt` sets nothing in its own environment, so what it runs for itself
/// (its git, asked of the tree before and after the command) is never told it is inside a
/// timed run; only the command is. A `git` first on `PATH` (not a directory of shims, so lt's
/// own git reaches it) notes the depth each call is given.
#[test]
fn lts_own_programs_are_never_told_a_depth() {
    let p = Project::utc();
    let o = common::git(&p.path())
        .args(["init", "-q"])
        .output()
        .unwrap();
    assert!(o.status.success());
    let log = p.path().join("git-depths.log");
    let real = String::from_utf8_lossy(
        &std::process::Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap()
            .stdout,
    )
    .trim()
    .to_string();
    let bin = common::programs(
        &p.path(),
        &[(
            "git",
            &format!(
                "echo \"depth=${{LINEAR_TIME_DEPTH:-none}}\" >> {}\nexec {real} \"$@\"",
                log.display()
            ),
        )],
    );
    let mut c = p.command(&[
        "run",
        "probe",
        "--",
        "sh",
        "-c",
        "echo inside=$LINEAR_TIME_DEPTH",
    ]);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    c.env("PATH", path);
    let o = c.output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("inside=1"), "{out}");
    let depths = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        !depths.is_empty(),
        "lt asked its git nothing: the test reaches nothing"
    );
    assert!(
        depths.lines().all(|l| l == "depth=none"),
        "lt's own git was told a depth: {depths}"
    );
}

/// The command is told how deep in timed runs it is (by its own environment: `lt` sets
/// nothing in its own).
#[test]
fn a_timed_command_is_told_its_depth() {
    let p = Project::utc();
    let out = p.ok(&[
        "run",
        "depth",
        "--",
        "sh",
        "-c",
        "echo depth=$LINEAR_TIME_DEPTH",
    ]);
    assert!(out.contains("depth=1"), "{out}");
    let mut c = p.command(&[
        "run",
        "depth",
        "--",
        "sh",
        "-c",
        "echo depth=$LINEAR_TIME_DEPTH",
    ]);
    c.env("LINEAR_TIME_DEPTH", "1");
    let out = String::from_utf8_lossy(&c.output().unwrap().stdout).into_owned();
    assert!(out.contains("depth=2"), "{out}");
}

/// `LINEAR_TIME_MACHINE` becomes a file's name, so one with a separator (or beginning with
/// `.`) is refused, said, and the run is kept under the machine's own name: nothing is written
/// outside the record's directory and the user's state.
#[test]
fn a_machine_name_that_is_no_files_name_is_refused_and_the_run_kept() {
    let p = Project::new(Some("[time]\nzone = \"UTC\"\n[timer]\nmin_seconds = 0\n"));
    for name in ["../../../../../escaped", "a/b", ".."] {
        let mut c = p.command(&["run", "probe", "--", "true"]);
        c.env("LINEAR_TIME_MACHINE", name);
        let o = c.output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "{name}: {err}");
        assert!(err.contains("LINEAR_TIME_MACHINE"), "{name}: {err}");
    }
    let kept: Vec<String> = std::fs::read_dir(p.runs_dir())
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(!kept[0].contains("escaped"), "{kept:?}");
    assert!(
        p.ok(&["stats"]).contains("| probe | 3 (0)"),
        "{}",
        p.ok(&["stats"])
    );
    assert!(!p.path().parent().unwrap().join("escaped").exists());
}

/// Under a hook's environment naming another repository (`GIT_DIR`, `GIT_INDEX_FILE` and
/// `GIT_WORK_TREE`, as git exports them to every hook), lt's own git reads answer for the
/// directory lt stands in: a run's commit and `dirty`, the checkout's identity and `{{commit}}`.
#[test]
fn lts_git_reads_ask_about_its_own_directory_under_a_hooks_environment() {
    // The working tree's reading given all the time it needs: under load the default budget
    // (50 ms) cuts it short, and `dirty` is then not kept at all.
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log]\ntree_budget_ms = 10000\n",
    ));
    let made = |dir: &Path, file: &str, date: &str| {
        let git = |args: &[&str]| {
            let o = common::git(dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.org")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.org")
                .env("GIT_AUTHOR_DATE", date)
                .env("GIT_COMMITTER_DATE", date)
                .output()
                .unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        git(&["init", "-q"]);
        std::fs::write(dir.join(file), "one\n").unwrap();
        git(&["add", file]);
        git(&["commit", "-qm", "first"]);
        (
            git(&["rev-parse", "--short=10", "HEAD"]),
            git(&["rev-list", "--max-parents=0", "HEAD"]),
        )
    };
    let here = p.path();
    let (mine, my_root) = made(&here, "a.txt", "2031-03-01T08:00:00Z");
    let decoy = here.join("decoy");
    std::fs::create_dir(&decoy).unwrap();
    let (theirs, _) = made(&decoy, "b.txt", "2031-02-01T08:00:00Z");
    assert_ne!(mine, theirs);
    std::fs::write(here.join("a.txt"), "one\ntwo\n").unwrap();
    let hook = [
        ("GIT_DIR", decoy.join(".git")),
        ("GIT_INDEX_FILE", decoy.join(".git/index")),
        ("GIT_WORK_TREE", decoy.clone()),
    ];
    let under_hook = |args: &[&str]| {
        let mut c = p.command(args);
        for (k, v) in &hook {
            c.env(k, v);
        }
        let o = c.output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    under_hook(&["run", "k", "--", "true"]);
    let run = p.lines("runs").pop().unwrap();
    assert_eq!(
        run["commit"],
        mine.as_str(),
        "the hook's repository's commit: {run}"
    );
    assert!(
        run["dirty"].as_f64().is_some_and(|d| d > 0.0),
        "this checkout is dirty (the hook's is clean): {run}"
    );
    let record = std::fs::read_to_string(p.state_dir().join("project.json")).unwrap();
    assert!(
        record.contains(&format!("git:{my_root}")),
        "the checkout's identity: {record}"
    );
    p.write("t.md", "{{commit | date}}\n");
    under_hook(&["stamp", "t.md"]);
    assert_eq!(
        p.read("t.md"),
        "2031-03-01\n",
        "{{{{commit}}}}: this checkout's"
    );
    let doctor = under_hook(&["doctor", "--only", "data.git_env"]);
    assert!(
        doctor.contains("GIT_DIR, GIT_WORK_TREE, GIT_INDEX_FILE set"),
        "{doctor}"
    );
}

/// lt's list of git's repository-local variables holds every one the local git lists. A name
/// it holds that this git does not list was listed by another git (2.39 lists
/// `GIT_INTERNAL_SUPER_PREFIX`, 2.50 does not), and clearing it is harmless, so it is only held
/// to be written as git's variables are: a git release that drops a name keeps this passing.
#[test]
fn the_git_variables_lt_passes_over_are_gits_own_list() {
    let p = Project::utc();
    let o = common::git(&p.path())
        .args(["rev-parse", "--local-env-vars"])
        .output()
        .expect("git, which the suite needs");
    let gits: std::collections::BTreeSet<String> = String::from_utf8_lossy(&o.stdout)
        .lines()
        .map(str::to_string)
        .collect();
    let ours: std::collections::BTreeSet<String> = linear_time::fsutil::GIT_LOCAL
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let missing: Vec<&String> = gits.difference(&ours).collect();
    assert!(
        missing.is_empty(),
        "fsutil::GIT_LOCAL lacks what `git rev-parse --local-env-vars` lists: {missing:?}"
    );
    let unlike: Vec<&String> = ours
        .difference(&gits)
        .filter(|n| {
            !(n.starts_with("GIT_") && n.chars().all(|c| c.is_ascii_uppercase() || c == '_'))
        })
        .collect();
    assert!(
        unlike.is_empty(),
        "fsutil::GIT_LOCAL holds names this git does not list that are no git variable's: {unlike:?}"
    );
}

// ---------------------------------------------------------------- runs started and gone

/// The tests' now (`common::NOW`) in epoch seconds.
const NOW_EPOCH: f64 = 1_930_384_800.0;

/// A pid no process holds: a child's, once it has ended and been reaped.
fn a_dead_pid(p: &Project) -> u32 {
    let mut c = p.program("true").spawn().unwrap();
    let pid = c.id();
    c.wait().unwrap();
    pid
}

/// Made-up start lines, appended to the file of starts lt itself made in this project (one short
/// call first, so the file, its machine and its host are lt's own).
fn made_up_starts(p: &Project, lines: &[serde_json::Value]) -> String {
    p.ok(&["run", "--quiet", "--", "true"]);
    let host = p.lines("starts")[0]["host"].as_str().unwrap().to_string();
    let dir = p.state_dir().join("runs");
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|f| {
            f.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("starts-")
        })
        .unwrap();
    let mut text = std::fs::read_to_string(&file).unwrap();
    for l in lines {
        let mut l = l.clone();
        if l["host"].is_null() {
            l["host"] = serde_json::json!(host);
        }
        text.push_str(&format!("{l}\n"));
    }
    std::fs::write(&file, text).unwrap();
    host
}

fn start_line(id: &str, kind: &str, pid: u32, hours_ago: f64) -> serde_json::Value {
    serde_json::json!({"event": "start", "id": id, "kind": kind, "pid": pid,
        "t0": NOW_EPOCH - hours_ago * 3600.0, "machine": "m"})
}

/// Item 3 (2026-11-29): doctor said every gone run's kind in one line, thousands of characters
/// with a query's newlines in it, on the record of an older lt whose short calls were never
/// closed. Now counted by kind, at most eight named, each short and on one line, with those
/// older than a day counted and the command that closes them named.
#[test]
fn doctor_counts_runs_gone_by_kind_on_one_line() {
    let p = Project::utc();
    let dead = a_dead_pid(&p);
    let mut lines = vec![];
    for i in 0..3 {
        lines.push(start_line(&format!("fmt{i}"), "cargo fmt", dead, 30.0));
    }
    lines.push(start_line(
        "sql",
        "simtrace sql t SELECT a,\n  b\nFROM t",
        dead,
        30.0,
    ));
    lines.push(start_line("long", &"x".repeat(100), dead, 30.0));
    for i in 0..9 {
        lines.push(start_line(&format!("k{i}"), &format!("kind{i}"), dead, 0.5));
    }
    made_up_starts(&p, &lines);
    let d = p.run(&["doctor", "--only", "data.runs"], None);
    let gone: Vec<&str> = d
        .stdout
        .lines()
        .filter(|l| l.contains("started and gone"))
        .collect();
    assert_eq!(gone.len(), 1, "{}", d.stdout);
    let g = gone[0];
    assert!(g.contains("14 run(s) started and gone"), "{g}");
    assert!(
        g.contains("cargo fmt (3)"),
        "the commonest first, counted: {g}"
    );
    assert!(g.contains("and 4 more kinds"), "eight of twelve named: {g}");
    assert!(g.contains("5 of them begun more than a day ago"), "{g}");
    assert!(!g.contains(&"x".repeat(41)), "a kind is cut short: {g}");
    assert!(g.len() < 400, "one short line: {g}");
    assert!(
        d.stdout.contains("lt log close-gone"),
        "the fix named: {}",
        d.stdout
    );
}

/// Item 3: `lt log close-gone` closes a start older than asked, of this machine, whose lt is
/// gone and whose command left nothing; it leaves one of another machine, one whose lt is
/// there, one whose command's group still runs and one too new, and says each and why.
/// `--dry-run` closes nothing; a second run closes nothing more.
#[test]
fn close_gone_closes_only_what_it_can_be_sure_of() {
    let p = Project::utc();
    let dead = a_dead_pid(&p);
    let me = std::process::id();
    let mut sleeper = p.program("sleep");
    std::os::unix::process::CommandExt::process_group(&mut sleeper, 0);
    let mut sleeper = sleeper.arg("300").spawn().unwrap();
    let g = sleeper.id();
    let mut elsewhere = start_line("elsewhere", "far", dead, 30.0);
    elsewhere["host"] = serde_json::json!("another-machine");
    // The test's own pid, taken again by another process since: its start time is not ours.
    let mut reused = start_line("reused", "taken again", me, 30.0);
    reused["pid_start"] = serde_json::json!(1);
    made_up_starts(
        &p,
        &[
            start_line("old1", "cargo fmt", dead, 30.0),
            start_line("old2", "cargo fmt", dead, 48.0),
            reused,
            start_line("young", "new", dead, 2.0),
            elsewhere,
            start_line("living", "here", me, 30.0),
            start_line("grouped", "left behind", dead, 30.0),
            serde_json::json!({"event": "group", "id": "grouped", "pgid": g}),
        ],
    );
    let ends = |p: &Project| -> Vec<String> {
        p.lines("starts")
            .iter()
            .filter(|l| l["event"] == "end" && l["closed"] == "gone")
            .map(|l| l["id"].as_str().unwrap().to_string())
            .collect()
    };
    let o = p.ok(&["log", "close-gone", "--dry-run"]);
    assert!(o.contains("would close 3 of 7"), "{o}");
    assert!(ends(&p).is_empty(), "a dry run closes nothing");
    let o = p.ok(&["log", "close-gone"]);
    assert!(o.contains("closed 3 of 7"), "{o}");
    assert!(
        o.contains("left 1 (begun on another machine): far (1)"),
        "{o}"
    );
    assert!(o.contains("left 1 (its process is there): here (1)"), "{o}");
    assert!(o.contains("left 1 (newer than asked): new (1)"), "{o}");
    assert!(o.contains(&format!("kill -TERM -{g}")), "{o}");
    let mut closed = ends(&p);
    closed.sort();
    assert_eq!(closed, ["old1", "old2", "reused"]);
    let o = p.ok(&["log", "close-gone"]);
    assert!(o.contains("closed 0 of 4"), "nothing closed twice: {o}");
    let d = p.run(&["doctor", "--only", "data.runs"], None).stdout;
    assert!(
        d.contains("2 run(s) started and gone"),
        "the young and the grouped: {d}"
    );
    let _ = sleeper.kill();
    let _ = sleeper.wait();
    let o = p.ok(&["log", "close-gone", "--older", "0"]);
    assert!(
        o.contains("closed 2 of 4"),
        "once its group is gone, and with no age asked: {o}"
    );
}

/// Item 3's addition: a run going three times its estimate and a quarter of an hour past it is
/// warned of; one a little past is not.
#[test]
fn doctor_warns_of_a_run_far_past_its_estimate() {
    let p = Project::utc();
    let me = std::process::id();
    let mut stuck = start_line("stuck", "scenario", me, 1.0);
    stuck["estimated"] = serde_json::json!(2.0);
    let mut slow = start_line("slow", "build", me, 1.0);
    slow["estimated"] = serde_json::json!(50.0);
    made_up_starts(&p, &[stuck, slow]);
    let d = p.run(&["doctor", "--only", "data.runs"], None);
    assert!(
        d.stdout.contains("the run scenario (pid ")
            && d.stdout
                .contains("has run 1 h 00 min, 30 times its estimate of 2 min (since 09:00)"),
        "{}",
        d.stdout
    );
    assert!(!d.stdout.contains("the run build"), "{}", d.stdout);
}

// ---------------------------------------------------------------- the median

/// A node answers the weighted median of its newest runs: one run far off
/// moves the answer not at all, where a moving average would move a quarter of the way.
#[test]
fn one_run_far_off_does_not_move_the_answer() {
    let p = Project::utc();
    for m in [10.0, 10.0, 10.0, 10.0, 40.0] {
        p.made_up(MadeUp::kind("ci", m));
    }
    let e = estimate(&p, &["ci"]);
    assert_eq!(e["minutes"].as_f64().unwrap(), 10.0, "{e}");
}

/// A history of two humps (warm and cold): the range says both, not a band round one.
#[test]
fn a_two_humped_history_has_a_range_that_spans_both() {
    let p = Project::utc();
    // Mostly warm, now and then cold: an average's deviation either side stops short of the cold.
    for m in [5.0, 5.0, 5.0, 40.0, 5.0, 5.0, 5.0, 5.0, 40.0, 5.0] {
        p.made_up(MadeUp::kind("build", m));
    }
    let e = estimate(&p, &["build"]);
    let (low, high) = (e["low"].as_f64().unwrap(), e["high"].as_f64().unwrap());
    assert!(low <= 5.0 && high >= 40.0, "{e}");
}

/// A call never run is answered from its family: the family's median, with the family's spread.
#[test]
fn a_new_call_takes_its_familys_median_and_spread() {
    let p = Project::utc();
    for (call, m) in [
        ("runner -p alpha", 2.0),
        ("runner -p beta", 4.0),
        ("runner -p gamma", 6.0),
        ("runner -p delta", 40.0),
        ("runner -p eps", 5.0),
    ] {
        p.made_up(MadeUp::call(call, m));
    }
    let e = estimate(&p, &["--", "runner", "-p", "zeta"]);
    let (mid, low, high) = (
        e["minutes"].as_f64().unwrap(),
        e["low"].as_f64().unwrap(),
        e["high"].as_f64().unwrap(),
    );
    assert!((4.0..=6.0).contains(&mid), "the family's middle: {e}");
    assert!(low <= 2.5 && high >= 30.0, "the family's spread: {e}");
    assert!(
        e["basis"].as_str().unwrap().contains("similar calls"),
        "{e}"
    );
}

/// Backtest's rows say how many runs each is over, and one line weighs the tree and the middle
/// over the same runs.
#[test]
fn backtest_weighs_the_tree_and_the_middle_over_the_same_runs() {
    let p = Project::utc();
    for m in [10.0, 11.0, 9.0, 10.0, 12.0, 10.0] {
        p.made_up(MadeUp::kind("ci", m));
    }
    let out = p.ok(&["backtest"]);
    assert!(
        out.contains("on the same 5 runs, both could estimate"),
        "{out}"
    );
}
