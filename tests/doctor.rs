// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt doctor`: a clean made-up project is all well; each fault made one at a time and several
//! at once is found, with its exit status; `--json`, `--explain`, `--only`, `--skip`; and the
//! property that for any configuration made up it ends, never panics, and reports what `lt
//! config` refuses rather than dying on it.

mod common;

use common::{Out, Project};
use proptest::prelude::*;
use serde_json::Value;

/// A project as a person has it: the clock is the system's (no `LINEAR_TIME_TEST_NOW`).
fn project(config: &str) -> Project {
    let mut p = Project::new(Some(&format!(
        "root = true\n[time]\nzone = \"UTC\"\n{config}"
    )));
    p.env.retain(|(k, _)| k != "LINEAR_TIME_TEST_NOW");
    p
}

fn doctor(p: &Project, args: &[&str], env: &[(&str, &str)]) -> Out {
    let mut all = vec!["doctor"];
    all.extend(args);
    let mut c = p.command(&all);
    for (k, v) in env {
        c.env(k, v);
    }
    let o = c.output().unwrap();
    Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

/// The findings, as `--json` gives them.
fn found(p: &Project, args: &[&str], env: &[(&str, &str)]) -> (i32, Vec<Value>) {
    let mut a = vec!["--json"];
    a.extend(args);
    let o = doctor(p, &a, env);
    let v: Value =
        serde_json::from_str(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}{}", o.stdout, o.stderr));
    (o.code, v.as_array().unwrap().clone())
}

fn has(f: &[Value], id: &str, status: &str) -> bool {
    f.iter().any(|x| x["id"] == id && x["status"] == status)
}

#[test]
fn a_clean_project_is_all_well() {
    let p = project("");
    let o = doctor(&p, &[], &[]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.contains("all is well."), "{}", o.stdout);
    assert!(
        !o.stdout.contains("\nwarn") && !o.stdout.contains("\nfail"),
        "{}",
        o.stdout
    );
    for id in [
        "config.levels",
        "config.parse",
        "config.combined",
        "time.zone",
        "time.fake_now",
        "data.dir",
        "shims.path",
        "queue.dir",
        "build.version",
    ] {
        assert!(o.stdout.contains(&format!(" {id}: ")), "{id}: {}", o.stdout);
    }
}

#[test]
fn json_carries_every_field_and_says_where() {
    let p = project("[timer\n");
    let (code, f) = found(&p, &[], &[]);
    assert_eq!(code, 2);
    for x in &f {
        assert!(
            x["id"].is_string() && x["status"].is_string() && x["what"].is_string(),
            "{x}"
        );
    }
    let parse = f
        .iter()
        .find(|x| x["id"] == "config.parse" && x["status"] == "fail")
        .expect("the file named");
    assert!(
        parse["file"]
            .as_str()
            .unwrap()
            .ends_with("linear-time.toml"),
        "{parse}"
    );
    assert_eq!(parse["line"], 5, "{parse}"); // the harness writes `root = true` first
    assert!(
        parse["why"].is_string() && parse["fix"].is_string(),
        "{parse}"
    );
    assert!(has(&f, "config.combined", "fail"));
    // The checks that need the configuration are said to have been left, once.
    assert!(f.iter().any(|x| x["id"] == "doctor.skipped"), "{f:?}");
}

#[test]
fn each_fault_alone_is_found_with_its_status() {
    // A clock stood still: what stops lt working (2).
    let p = project("");
    let (code, f) = found(&p, &[], &[("LINEAR_TIME_FAKE_NOW", "2031-03-04T10:00:00Z")]);
    assert_eq!(code, 2);
    assert!(has(&f, "time.fake_now", "fail"));
    // The tests' own clock, in this (debug) build: named as such.
    let (code, f) = found(&p, &[], &[("LINEAR_TIME_TEST_NOW", "2031-03-04T10:00:00Z")]);
    assert_eq!(code, 2);
    assert!(
        f.iter().any(|x| x["id"] == "time.fake_now"
            && x["what"].to_string().contains("LINEAR_TIME_TEST_NOW")),
        "{f:?}"
    );
    // A depth left set: a warning (1).
    let (code, f) = found(&p, &["--strict"], &[("LINEAR_TIME_DEPTH", "2")]);
    assert_eq!(code, 1, "{f:?}");
    assert!(has(&f, "data.depth", "warn"));
    // A group the environment names that no level defines.
    let (code, f) = found(&p, &["--strict"], &[("LINEAR_TIME_GROUP", "nobody")]);
    assert_eq!(code, 1);
    assert!(has(&f, "queue.rules", "warn"));
    // A shim defined and not installed.
    p.write("linear-time.shims.toml", "[shims.sh]\n");
    let (code, f) = found(&p, &["--strict"], &[]);
    assert_eq!(code, 1, "{f:?}");
    assert!(has(&f, "shims.path", "warn"));
    std::fs::remove_file(p.path().join("linear-time.shims.toml")).unwrap();
    // A line of the record that does not parse, named by its line.
    p.write(
        ".linear-time/runs/runs-test-machine-2031-03.jsonl",
        "{\"id\": \"a\", \"kind\": \"x\", \"minutes\": 1}\nnot json\n",
    );
    let (code, f) = found(&p, &["--strict"], &[]);
    assert_eq!(code, 1);
    let bad = f
        .iter()
        .find(|x| x["id"] == "data.log" && x["status"] == "warn")
        .expect("found");
    assert_eq!(bad["line"], 2);
    std::fs::remove_file(
        p.path()
            .join(".linear-time/runs/runs-test-machine-2031-03.jsonl"),
    )
    .unwrap();
    // A tier that can never be reached.
    let q = project(
        "[queue.groups.g]\ntiers = [{ priority = 1 }, { priority = 2, when = { expected_under = \"1 min\" } }]\n",
    );
    // Its priorities are a grant from a project's file: allowed, as a person would.
    assert!(q.command(&["allow", "--yes"]).status().unwrap().success());
    let (code, f) = found(&q, &["--strict"], &[]);
    assert_eq!(code, 1);
    assert!(
        f.iter()
            .any(|x| x["id"] == "queue.rules"
                && x["what"].as_str().unwrap().contains("never reached"))
    );
}

/// `lt doctor --json` from a subdirectory of the project.
fn found_in(p: &Project, sub: &str, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["doctor", "--json"];
    all.extend(args);
    let mut c = p.command(&all);
    c.current_dir(p.path().join(sub));
    let o = c.output().unwrap();
    serde_json::from_slice::<Value>(&o.stdout)
        .unwrap()
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn trust_held_back_and_changed_since_are_said_with_the_allow_that_mends() {
    let p = project("");
    // A directory's file that would move where runs queue: a grant, held back (one that
    // only switches off a queue nothing farther enabled changes nothing, and is not held).
    p.write("sub/linear-time.toml", "[queue]\ndir = \"elsewhere\"\n");
    let f = found_in(&p, "sub", &[]);
    let held = f
        .iter()
        .find(|x| x["id"] == "trust.held" && x["status"] == "warn")
        .expect("held");
    assert!(
        held["fix"]
            .as_str()
            .unwrap()
            .starts_with("read it, then: lt allow "),
        "{held}"
    );
    // Allowed, then one byte changed: asked again.
    let mut a = p.command(&["allow", "--yes"]);
    a.current_dir(p.path().join("sub"));
    assert!(a.status().unwrap().success());
    assert!(!has(
        &found_in(&p, "sub", &["--only", "trust"]),
        "trust.changed",
        "warn"
    ));
    p.write("sub/linear-time.toml", "[queue]\nenabled = false \n");
    let f = found_in(&p, "sub", &["--only", "trust"]);
    assert!(has(&f, "trust.changed", "warn"), "{f:?}");
    assert!(
        f.iter()
            .all(|x| x["id"].as_str().unwrap().starts_with("trust.")),
        "--only: {f:?}"
    );
}

#[test]
fn several_faults_at_once_are_each_found_and_the_worst_decides() {
    let p = project("");
    let (code, f) = found(
        &p,
        &[],
        &[
            ("LINEAR_TIME_FAKE_NOW", "2031-03-04T10:00:00Z"),
            ("LINEAR_TIME_DEPTH", "1"),
            ("LINEAR_TIME_SHIMS", "off"),
        ],
    );
    assert_eq!(code, 2);
    assert!(
        has(&f, "time.fake_now", "fail")
            && has(&f, "data.depth", "warn")
            && has(&f, "shims.off", "warn")
    );
    // Skipped, it is not looked at, and the rest decide.
    let (code, f) = found(
        &p,
        &["--strict", "--skip", "time.fake_now"],
        &[
            ("LINEAR_TIME_FAKE_NOW", "2031-03-04T10:00:00Z"),
            ("LINEAR_TIME_DEPTH", "1"),
        ],
    );
    assert_eq!(code, 1);
    assert!(!f.iter().any(|x| x["id"] == "time.fake_now"));
    // An id no check has is refused, naming it.
    let o = doctor(&p, &["--only", "nothing.here"], &[]);
    assert_ne!(o.code, 0);
    assert!(
        o.stderr.contains("nothing.here: no check of that id"),
        "{}",
        o.stderr
    );
}

#[test]
fn every_check_explains_itself() {
    let p = project("");
    let list = doctor(&p, &["--explain"], &[]);
    assert_eq!(list.code, 0);
    let ids: Vec<&str> = list
        .stdout
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    assert!(ids.len() >= 20, "{}", list.stdout);
    for id in ids {
        let o = doctor(&p, &["--explain", id], &[]);
        assert_eq!(o.code, 0, "{id}: {}", o.stderr);
        assert!(
            o.stdout.starts_with(&format!("{id}: ")),
            "{id}: {}",
            o.stdout
        );
    }
    let o = doctor(&p, &["--explain", "time.fake_now"], &[]);
    assert!(
        o.stdout.contains("mend: unset LINEAR_TIME_FAKE_NOW"),
        "{}",
        o.stdout
    );
}

#[cfg(feature = "issues")]
#[test]
fn a_tracker_s_waiting_writes_are_said_with_their_last_failure() {
    let p = project(
        "[trackers.notes]\nkind = \"files\"\ndir = \"notes\"\n[issues.requests]\nwrites = \"queue\"\nretry = { times = 0 }\n",
    );
    let mut c = p.command(&["issue", "create", "A first one", "-"]);
    c.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null());
    let mut child = c.spawn().unwrap();
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"its body\n")
            .unwrap();
    }
    assert!(child.wait().unwrap().success());
    std::fs::rename(p.path().join("notes"), p.path().join("notes-away")).unwrap();
    let mut c = p.command(&["issue", "comment", "1", "-"]);
    c.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = c.spawn().unwrap();
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"a comment\n")
            .unwrap();
    }
    assert!(child.wait().unwrap().success(), "a queued write exits 0");
    let (code, f) = found(&p, &["--strict", "--only", "tracker"], &[]);
    assert_eq!(code, 1, "{f:?}");
    let w = f
        .iter()
        .find(|x| x["id"] == "tracker.notes.waiting")
        .expect("said");
    assert!(
        w["what"].as_str().unwrap().contains("1 write(s) waiting"),
        "{w}"
    );
    assert!(
        w["what"].as_str().unwrap().contains("not tried since"),
        "{w}"
    );
}

#[cfg(feature = "github")]
#[test]
fn a_github_tracker_without_gh_is_a_problem_and_offline_asks_nothing() {
    let p = project("[trackers.gh]\nkind = \"github\"\nrepo = \"someone/somewhere\"\n");
    assert!(p.command(&["allow", "--yes"]).status().unwrap().success());
    let empty = p.path().join("empty-bin");
    std::fs::create_dir_all(&empty).unwrap();
    let path = empty.display().to_string();
    let (code, f) = found(&p, &["--all", "--offline"], &[("PATH", &path)]);
    assert_eq!(code, 2, "{f:?}");
    assert!(has(&f, "tracker.gh.program", "fail"));
    assert!(
        !f.iter().any(|x| x["id"].as_str().unwrap().contains("auth")),
        "offline asks nothing: {f:?}"
    );
}

fn line() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        "[time]\nzone = \"UTC\"",
        "[time]\nzone = \"Nowhere/Never\"",
        "[timer]\nmin_seconds = -1",
        "[timer]\nmin_seconds = 3",
        "[queue]\nenabled = true",
        "[queue]\nsay = \"sometimes\"",
        "[queue.classes.heavy]\nat_once = 1\nkinds = [\"ci\"]",
        "[queue.classes.heavy]\npolicy = \"magic\"",
        "[queue.groups.g]\ntiers = [{ priority = 1 }, { priority = 2 }]",
        "[queue.groups.g]\nuses_queue = \"elsewhere\"",
        "[github]\nrepo = \"a/b\"",
        "[trackers.t]\nkind = \"files\"\ndir = \"t\"",
        "[trackers.u]\nkind = \"gitlab\"",
        "[issues.requests]\nbatch = 0",
        "[issues.requests]\nbatch = 500",
        "[unknown]\nkey = 1",
        "[timer.log]\nover = \"maybe\"",
        "nonsense = ",
        "[data]\ndir = \"elsewhere\"",
    ])
    .prop_map(String::from)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(
        std::env::var("PROPTEST_CASES").ok().and_then(|s| s.parse().ok()).unwrap_or(16)
    ))]

    /// For any configuration made of these pieces, doctor ends with 0, 1 or 2, never panics,
    /// and where `lt config` refuses the configuration, doctor says so as a problem (2).
    #[test]
    fn it_ends_never_panics_and_reports_what_config_refuses(
        pieces in prop::collection::vec(line(), 0..5),
        sub in prop::option::of(prop::collection::vec(line(), 1..3)),
    ) {
        let p = project("");
        let mut text = String::from("root = true\n");
        for (i, piece) in pieces.iter().enumerate() {
            // The same table twice is a TOML error of its own; keep the first.
            if pieces[..i].iter().any(|q| q.lines().next() == piece.lines().next()) {
                continue;
            }
            text.push_str(piece);
            text.push('\n');
        }
        p.write("linear-time.toml", &text);
        if let Some(s) = &sub {
            p.write("sub/linear-time.toml", &s.join("\n"));
        }
        let at = if sub.is_some() { "sub" } else { "." };
        let mut c = p.command(&["doctor", "--json", "--all", "--offline"]);
        c.current_dir(p.path().join(at)).env_remove("LINEAR_TIME_TEST_NOW");
        let o = c.output().unwrap();
        let stderr = String::from_utf8_lossy(&o.stderr).into_owned();
        prop_assert!(!stderr.contains("panicked"), "{}", stderr);
        let code = o.status.code().unwrap_or(-1);
        prop_assert!((0..=2).contains(&code), "exit {} {}", code, stderr);
        let f: Value = serde_json::from_slice(&o.stdout).map_err(|e| TestCaseError::fail(format!("{e}: {stderr}")))?;
        prop_assert!(!f.to_string().contains("the check itself failed"), "{}", f);
        let mut cc = p.command(&["config"]);
        cc.current_dir(p.path().join(at));
        let refused = !cc.output().unwrap().status.success();
        if refused {
            prop_assert_eq!(code, 2, "config refuses it, doctor must say so: {}", f);
        }
    }
}

/// A torn line in the record costs only itself: the runs after it are kept whole, and
/// doctor names the torn line without calling a run that ended well killed.
#[test]
fn a_torn_line_costs_only_itself() {
    let p = project("");
    p.ok(&["run", "first", "--", "true"]);
    let runs = std::fs::read_dir(p.runs_dir())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|f| {
            f.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("runs-")
        })
        .expect("the record's file");
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(&runs)
        .unwrap();
    std::io::Write::write_all(&mut f, br#"{"id":"torn","minu"#).unwrap();
    drop(f);
    // Two appenders at once after the torn line: a blank line between them is fine; neither
    // is lost.
    let both: Vec<_> = ["second", "third"]
        .iter()
        .map(|k| p.command(&["run", k, "--", "true"]).spawn().unwrap())
        .collect();
    for mut c in both {
        assert!(c.wait().unwrap().success());
    }
    let stats = p.ok(&["stats"]);
    for k in ["first", "second", "third"] {
        assert!(stats.contains(&format!("| {k} |")), "{k}: {stats}");
    }
    let o = doctor(&p, &["--only", "data"], &[]);
    assert!(
        o.stdout.contains("is not a whole JSON object"),
        "{}",
        o.stdout
    );
    assert!(!o.stdout.contains("gone before their end"), "{}", o.stdout);
}

/// A temporary file a write left behind (named as `fsutil` names them) is found.
#[test]
fn a_temporary_file_left_behind_is_found() {
    let p = project("");
    p.ok(&["run", "a", "--", "true"]);
    let path = p.path().join(".linear-time/runs/.model.json.AbC123.tmp");
    std::fs::write(&path, "half").unwrap();
    let two_hours_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(two_hours_ago)
        .unwrap();
    let (_, f) = found(&p, &["--all"], &[]);
    assert!(has(&f, "data.temp", "info"), "{f:?}");
    assert!(
        f.iter()
            .any(|x| x["id"] == "data.temp" && x["what"].as_str().unwrap().contains("AbC123")),
        "{f:?}"
    );
}

/// A shim with no real program says why that matters for it (a call ends 127), not the
/// sentence the other shim checks share.
#[test]
fn a_shim_with_no_real_program_says_what_a_call_does() {
    let p = project("");
    p.ok(&["shims", "add", "no-such-program-anywhere"]);
    let (_, f) = found(&p, &["--only", "shims"], &[]);
    let real = f
        .iter()
        .find(|x| x["id"] == "shims.real" && x["status"] == "warn")
        .unwrap_or_else(|| panic!("{f:?}"));
    assert!(real["why"].as_str().unwrap().contains("127"), "{real}");
}

/// A warning alone ends 0, so a script that asks whether lt works is not failed by advice; with
/// `--strict` it ends 1; what stops something working ends 2 either way.
#[test]
fn a_warning_alone_ends_0_and_1_only_when_strict() {
    let p = project("");
    let (code, f) = found(&p, &[], &[("LINEAR_TIME_DEPTH", "2")]);
    assert!(has(&f, "data.depth", "warn"));
    assert_eq!(code, 0, "{f:?}");
    let (code, _) = found(&p, &["--strict"], &[("LINEAR_TIME_DEPTH", "2")]);
    assert_eq!(code, 1);
    let (code, _) = found(&p, &[], &[("LINEAR_TIME_FAKE_NOW", "2031-03-04T10:00:00Z")]);
    assert_eq!(code, 2);
    let (code, _) = found(
        &p,
        &["--strict"],
        &[("LINEAR_TIME_FAKE_NOW", "2031-03-04T10:00:00Z")],
    );
    assert_eq!(code, 2);
}

/// A run that ended while processes of its command still run (a daemon it left, a build server,
/// often by design) is said by `data.runs` as an info, with the group to stop, and never killed.
#[test]
fn a_run_ended_with_its_group_still_living_is_reported_not_killed() {
    let p = project("");
    p.ok(&[
        "run",
        "leaves",
        "--",
        "sh",
        "-c",
        "sh -c 'echo $$ > left; i=0; while [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done' >/dev/null 2>&1 & exit 0",
    ]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let left = loop {
        let s = std::fs::read_to_string(p.path().join("left")).unwrap_or_default();
        if !s.trim().is_empty() {
            break s.trim().to_string();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the process it left never wrote"
        );
        std::thread::sleep(std::time::Duration::from_millis(30));
    };
    let left = left.as_str();
    let (_, f) = found(&p, &[], &[]);
    let alive = || {
        p.program("kill")
            .args(["-0", left])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    assert!(alive(), "doctor kills nothing");
    let _ = p.program("kill").args([left]).status();
    assert!(
        f.iter().any(|x| x["id"] == "data.runs"
            && x["status"] == "info"
            && x["what"]
                .as_str()
                .is_some_and(|w| w.contains("leaves") && w.contains("ended"))),
        "{f:?}"
    );
}
