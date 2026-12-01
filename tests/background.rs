// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs at the background's priority (for 1.0): asked by `lt run
//! --background`, a class's or a shim's `background = true`; the command and what it starts in
//! the platform's low class, read back from the processes themselves (`ps`: macOS's background
//! class shows priority 4 or less; Linux's nice 19); kept on the lines; estimated from a
//! history of their own.
//!
//! On macOS `ps`'s `pri` is the priority a process is scheduled at now, not its base. The
//! background class's base is 4, and a process that has used the processor while others wait
//! is scheduled below its base for a while (a busy CI machine read 3), so the background is 4
//! or less. That bound is not loose: an ordinary process sits near 31, or above it at a
//! negative nice, so the two are still told apart.

mod common;

use common::Project;

/// What a process and its child say of their priority: `pri nice` twice, one line each.
const SAY: &str = "ps -o pri=,nice= -p $$; sh -c 'ps -o pri=,nice= -p $$'";

/// Whether a line of `ps -o pri=,nice=` is the background's (macOS: `pri` 4 or less, as the
/// header says; Linux: nice 19).
fn low(line: &str) -> bool {
    let w: Vec<&str> = line.split_whitespace().collect();
    if cfg!(target_os = "macos") {
        w.first()
            .and_then(|p| p.parse::<u32>().ok())
            .is_some_and(|p| p <= 4)
    } else {
        w.get(1) == Some(&"19")
    }
}

/// The two lines `SAY` prints, through `lt` with these words before the `--`.
fn said(p: &Project, args: &[&str]) -> Vec<String> {
    let mut a = args.to_vec();
    a.extend(["--quiet", "--", "sh", "-c", SAY]);
    let out = p.ok(&a);
    let lines: Vec<String> = out.lines().map(String::from).collect();
    assert_eq!(lines.len(), 2, "{out}");
    lines
}

/// The usual priority here, as the test's own processes have it (the tests may themselves run
/// in the background: what matters is that lt lowers what it was not asked to lower not at all).
fn usual(p: &Project) -> bool {
    let o = p
        .program("sh")
        .args(["-c", "ps -o pri=,nice= -p $$"])
        .output()
        .unwrap();
    low(&String::from_utf8_lossy(&o.stdout))
}

#[test]
fn a_background_run_and_what_it_starts_are_in_the_low_class() {
    let p = Project::utc();
    let lines = said(&p, &["run", "job", "--background"]);
    assert!(
        lines.iter().all(|l| low(l)),
        "the command and its child: {lines:?}"
    );
    let runs = p.lines("runs");
    assert_eq!(runs.last().unwrap()["background"], true, "{runs:?}");
    let starts = p.lines("starts");
    assert!(
        starts
            .iter()
            .any(|l| l["event"] == "start" && l["background"] == true),
        "{starts:?}"
    );
    if !usual(&p) {
        let lines = said(&p, &["run", "job"]);
        assert!(
            lines.iter().all(|l| !low(l)),
            "not asked, not lowered: {lines:?}"
        );
        assert!(
            p.lines("runs").last().unwrap().get("background").is_none(),
            "never written false"
        );
    }
}

#[test]
fn a_class_or_a_shim_asks_for_it_and_the_flag_says_otherwise() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[queue]\nenabled = true\n[queue.classes.bulk]\nkinds = [\"bulk\"]\nbackground = true\n",
    ));
    p.ok(&["allow", "--yes"]);
    let lines = said(&p, &["run", "bulk"]);
    assert!(lines.iter().all(|l| low(l)), "the class's: {lines:?}");
    if !usual(&p) {
        let lines = said(&p, &["run", "bulk", "--no-background"]);
        assert!(
            lines.iter().all(|l| !low(l)),
            "the flag over the class: {lines:?}"
        );
    }
    let o = p.ok(&["config", "--for", "--", "lt", "run", "bulk", "--", "true"]);
    assert!(
        o.contains("at the background's priority (as its queue's class says)"),
        "{o}"
    );
    // A shim's key does the same.
    common::programs(&p.path(), &[("prio", SAY)]);
    p.ok(&["shims", "add", "prio"]);
    let file = p.path().join("linear-time.shims.toml");
    let text = std::fs::read_to_string(&file)
        .unwrap()
        .replace("[shims.prio]\n", "[shims.prio]\nbackground = true\n");
    std::fs::write(&file, text).unwrap();
    p.ok(&["allow", "--yes"]);
    p.ok(&["shims", "install"]);
    let mut c = p.program("prio");
    c.env(
        "PATH",
        format!(
            "{}:{}:/usr/bin:/bin",
            p.shims_dir().display(),
            p.path().join("bin").display()
        ),
    );
    let out = String::from_utf8_lossy(&c.output().unwrap().stdout).into_owned();
    assert!(
        out.lines().count() == 2 && out.lines().all(low),
        "the shim's: {out}"
    );
}

/// One rule for classes: a class of a project's file not yet allowed is held back whole, its
/// `background` too, so its runs go at the usual priority until `lt allow`; allowed, they go in
/// the background.
#[test]
fn an_unallowed_files_class_is_held_back_whole_background_included() {
    let p = Project::utc();
    p.write(
        "linear-time.toml",
        "[time]\nzone = \"UTC\"\n[queue]\nenabled = true\n[queue.classes.bulk]\nkinds = [\"bulk\"]\nbackground = true\n",
    );
    if usual(&p) {
        eprintln!(
            "the test runs at the background's priority already: its held-back half is not checked here"
        );
    } else {
        let lines = said(&p, &["run", "bulk"]);
        assert!(lines.iter().all(|l| !low(l)), "held back: {lines:?}");
    }
    p.ok(&["allow", "--yes"]);
    let lines = said(&p, &["run", "bulk"]);
    assert!(lines.iter().all(|l| low(l)), "allowed: {lines:?}");
}

/// Beside it, where the line is: a shim's own `background`, from a file not yet allowed, still
/// asks for the background at once (lowering a priority grants nothing).
#[test]
fn an_unallowed_files_shim_may_still_ask_for_the_background() {
    let p = Project::utc();
    common::programs(&p.path(), &[("prio", SAY)]);
    p.ok(&["shims", "add", "prio"]);
    let file = p.path().join("linear-time.shims.toml");
    let text = std::fs::read_to_string(&file)
        .unwrap()
        .replace("[shims.prio]\n", "[shims.prio]\nbackground = true\n");
    std::fs::write(&file, text).unwrap();
    let files = p.ok(&["config", "files"]);
    assert!(files.contains("not allowed"), "{files}");
    p.ok(&["shims", "install"]);
    let mut c = p.program("prio");
    c.env(
        "PATH",
        format!(
            "{}:{}:/usr/bin:/bin",
            p.shims_dir().display(),
            p.path().join("bin").display()
        ),
    );
    let out = String::from_utf8_lossy(&c.output().unwrap().stdout).into_owned();
    assert!(
        out.lines().count() == 2 && out.lines().all(low),
        "the shim's: {out}"
    );
}

/// Where the platform has no background class, the run goes on at the usual priority, says so,
/// and is kept as not background.
#[test]
fn where_the_platform_cannot_the_run_goes_on_and_says_so() {
    let p = Project::utc();
    let o = p
        .command(&["run", "job", "--background", "--", "true"])
        .env("LINEAR_TIME_FAKE_NO_BACKGROUND", "1")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("not at the background's priority"), "{err}");
    assert!(p.lines("runs").last().unwrap().get("background").is_none());
    let d = p
        .command(&["doctor", "--only", "data.background"])
        .env("LINEAR_TIME_FAKE_NO_BACKGROUND", "1")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&d.stdout).contains("no background class"));
}

fn kept(p: &Project, kind: &str, minutes: f64, background: bool, n: usize) {
    let path = p.runs_dir().join("runs-test-machine-2031-03.jsonl");
    for i in 0..n {
        let t1 = 1_930_384_800.0 - 3600.0 * (n - i) as f64;
        let mut rec = serde_json::json!({"id": format!("made-{}", linear_time::fsutil::unique()),
            "kind": kind, "minutes": minutes, "exit": 0, "t0": t1 - minutes * 60.0, "t1": t1,
            "machine": "test-machine"});
        if background {
            rec["background"] = serde_json::json!(true);
        }
        linear_time::fsutil::append_line(&path, &rec.to_string()).unwrap();
    }
}

fn minutes(p: &Project, args: &[&str]) -> (f64, String) {
    let mut a = vec!["estimate", "--json"];
    a.extend(args);
    let v: serde_json::Value = serde_json::from_str(&p.ok(&a)).unwrap();
    (
        v["minutes"].as_f64().unwrap(),
        v["basis"].as_str().unwrap_or_default().to_string(),
    )
}

/// Twenty usual runs of a call at a minute and five background runs at three: each is asked of
/// its own history, and `lt stats` shows them apart; with no background history the usual one
/// answers, and says so.
#[test]
fn a_background_run_is_estimated_from_its_own_history() {
    let p = Project::utc();
    kept(&p, "job", 1.0, false, 20);
    kept(&p, "job", 3.0, true, 5);
    kept(&p, "other", 2.0, false, 10);
    let (usual, _) = minutes(&p, &["job"]);
    let (bg, basis) = minutes(&p, &["job", "--background"]);
    assert!((usual - 1.0).abs() < 0.05, "{usual}");
    assert!((bg - 3.0).abs() < 0.05, "{bg} ({basis})");
    let (_, basis) = minutes(&p, &["other", "--background"]);
    assert!(basis.contains("from the usual runs"), "{basis}");
    let fresh = Project::utc();
    kept(&fresh, "other", 2.0, false, 10);
    let (borrowed, basis) = minutes(&fresh, &["other", "--background"]);
    assert!((borrowed - 2.0).abs() < 0.05, "{borrowed}");
    assert!(basis.contains("from the usual runs, unscaled"), "{basis}");
    let stats = p.ok(&["stats"]);
    assert!(stats.contains("job (background)"), "{stats}");
}

/// An older reader takes a line with the field as a run, as the record's shape has it.
#[test]
fn a_line_with_the_field_is_a_run_to_any_reader() {
    let v = serde_json::json!({"id": "a1", "kind": "job", "minutes": 1.0, "exit": 0, "t0": 1.0e9,
        "t1": 1.0e9 + 60.0, "machine": "m", "background": true});
    assert!(matches!(
        linear_time::timer::log::shape(&v),
        linear_time::timer::log::Shape::Run
    ));
}

/// The queue: a background run's ticket carries its background history's estimate (what the
/// waiters behind it are told) and says it is background.
#[test]
fn a_background_runs_ticket_carries_its_own_estimate() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[queue]\nenabled = true\npoll = \"0.05 s\"\n[queue.classes.bulk]\nkinds = [\"bulk\"]\nbackground = true\n",
    ));
    p.ok(&["allow", "--yes"]);
    kept(&p, "bulk", 1.0, false, 20);
    kept(&p, "bulk", 3.0, true, 5);
    let mut run = p
        .command(&["run", "bulk", "--quiet", "--", "sleep", "30"])
        .spawn()
        .unwrap();
    let dir = p.path().join(".user-state/linear-time/queue");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let ticket = loop {
        let found = linear_time::queue::tickets(&dir, 0.0)
            .unwrap()
            .into_iter()
            .find(linear_time::queue::Ticket::running);
        if let Some(t) = found {
            break t;
        }
        assert!(std::time::Instant::now() < deadline, "no ticket");
        std::thread::sleep(std::time::Duration::from_millis(30));
    };
    assert!(ticket.background);
    assert!(
        (ticket.expected.unwrap() - 3.0).abs() < 0.05,
        "{:?}",
        ticket.expected
    );
    let q = p.ok(&["queue"]);
    assert!(q.contains(", background)"), "{q}");
    let _ = run.kill();
    let _ = run.wait();
}

/// The stamps take `--background`: an estimate placeholder answers from the background history.
#[test]
fn lt_stamp_background_estimates_a_background_run() {
    let p = Project::utc();
    kept(&p, "job", 1.0, false, 20);
    kept(&p, "job", 3.0, true, 5);
    let o = p.run(&["stamp", "-"], Some("{{estimate job}}"));
    assert_eq!(o.stdout, "1 min", "{}", o.stderr);
    let o = p.run(&["stamp", "--background", "-"], Some("{{estimate job}}"));
    assert_eq!(o.stdout, "3 min", "{}", o.stderr);
}
