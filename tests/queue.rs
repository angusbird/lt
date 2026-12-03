// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs that wait their turn, through `lt run`, shims and `lt queue`: a holder is a ticket
//! written for a live process of the test's own (a `sleep`), so its end is the test's to
//! choose; the load is stood in for by `LINEAR_TIME_FAKE_LOAD`.

mod common;

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{MadeUp, Project};
use linear_time::queue::Ticket;

const QUEUE: &str = "[queue]\npoll = \"0.05 s\"\nage_step = \"0 s\"\n\
    [queue.classes.heavy]\nkinds = [\"ci\", \"bless\"]\nat_once = 1\n\
    [queue.classes.light]\nkinds = [\"lint\"]\nat_once = 4\n\
    beside = { heavy = { env = { JOBS_BESIDE = \"2\" } } }\n";

fn project(extra: &str) -> Project {
    Project::new(Some(&format!("[time]\nzone = \"UTC\"\n{QUEUE}{extra}")))
}

/// As `project`, its file allowed: a project's classes apply only once it is.
fn allowed(extra: &str) -> Project {
    let p = project(extra);
    p.ok(&["allow", "--yes"]);
    p
}

fn queue_dir(p: &Project, name: Option<&str>) -> PathBuf {
    let base = p.path().join(".user-state/linear-time");
    name.map_or_else(|| base.join("queue"), |n| base.join("queues").join(n))
}

/// A holder's process, ended (killed and reaped) when dropped or by `end`.
struct Holder(Child);

impl Holder {
    fn end(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        self.end();
    }
}

/// A run of `class` going now: a ticket for a `sleep` of the test's own.
fn hold(p: &Project, queue: Option<&str>, class: &str, label: &str) -> Holder {
    hold_fit(p, queue, class, label, (1_930_384_800.0, 20.0), None)
}

/// As `hold`, started at `since` with its estimate (epoch seconds, minutes) and the slowdown
/// by load its own record gave it.
fn hold_fit(
    p: &Project,
    queue: Option<&str>,
    class: &str,
    label: &str,
    (since, expected): (f64, f64),
    fit: Option<linear_time::queue::LoadFit>,
) -> Holder {
    let child = Command::new("sleep").arg("60").spawn().unwrap();
    let dir = queue_dir(p, queue);
    std::fs::create_dir_all(&dir).unwrap();
    let t = Ticket {
        id: format!("{:024}-{}", 1, child.id()),
        pid: child.id(),
        host: linear_time::fsutil::hostname(),
        class: class.into(),
        label: label.into(),
        expected: Some(expected),
        came: since,
        started: Some(since),
        exclusive: false,
        priority: 0,
        group: None,
        tier: String::new(),
        arrived: 0.0,
        cwd: String::new(),
        fit,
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
    Holder(child)
}

/// A running ticket whose pid is alive but whose process started at another time (the
/// number taken again by another process) is dead, and frees its class.
#[test]
fn a_pid_used_again_does_not_keep_a_ticket() {
    let p = project("");
    let holder = hold(&p, None, "heavy", "checks");
    assert_eq!(tickets(&p, None).len(), 1, "a live holder is kept");
    let dir = queue_dir(&p, None);
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|f| f.extension().is_some_and(|x| x == "json"))
        .unwrap();
    let mut t: Ticket = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_ne!(t.pid_start, 0, "the start is kept");
    t.pid_start += 1;
    std::fs::write(&file, serde_json::to_string(&t).unwrap()).unwrap();
    assert_eq!(tickets(&p, None).len(), 0, "its process is another now");
    drop(holder);
}

fn tickets(p: &Project, queue: Option<&str>) -> Vec<Ticket> {
    linear_time::queue::tickets(&queue_dir(p, queue), 0.0).unwrap()
}

fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(180);
    while !ready() {
        assert!(Instant::now() < deadline, "waited three minutes: {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// `lt` started in the background: its standard output piped, its standard error to a file,
/// so a test can wait on what it has said (a ticket shows before its first decision).
struct Started {
    child: Child,
    err: PathBuf,
}

impl Started {
    /// What it has said on standard error so far.
    fn said(&self) -> String {
        std::fs::read_to_string(&self.err).unwrap_or_default()
    }

    /// Until it has said that it is queued.
    fn queued(&self, what: &str) {
        until(what, || self.said().contains("lt: queued"));
    }
}

fn start(p: &Project, args: &[&str], env: &[(&str, &str)]) -> Started {
    let mut c = p.command(args);
    for (k, v) in env {
        c.env(k, v);
    }
    let err = p
        .path()
        .join(format!(".stderr-{}", linear_time::fsutil::unique()));
    let file = std::fs::File::create(&err).unwrap();
    let child = c.stdout(Stdio::piped()).stderr(file).spawn().unwrap();
    Started { child, err }
}

fn finish(s: Started) -> (i32, String, String) {
    let o = s.child.wait_with_output().unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        std::fs::read_to_string(&s.err).unwrap_or_default(),
    )
}

fn waiting(p: &Project, queue: Option<&str>) -> usize {
    tickets(p, queue).iter().filter(|t| !t.running()).count()
}

/// A run asked to queue (`--queue`) inside another timed run does not wait its turn (it could
/// wait on the run it is inside), and says so on standard error once, the first time inside
/// that run; a nested run that asked for no queue is silent, as is a run that waits at depth 0.
/// A second outer run says it again.
#[test]
fn a_nested_queued_run_says_once_that_it_does_not_wait() {
    let p = allowed("");
    let lt = env!("CARGO_BIN_EXE_lt");
    let line = format!(
        "{lt} run --queue ci -- true; {lt} run --queue lint -- true; {lt} run other -- true"
    );
    for _ in 0..2 {
        let o = p.run(&["run", "outer", "--", "sh", "-c", &line], None);
        assert_eq!(o.code, 0, "{}", o.stderr);
        assert_eq!(
            o.stderr.matches("does not wait its turn").count(),
            1,
            "{}",
            o.stderr
        );
        assert!(
            o.stderr
                .contains("lt: ci does not wait its turn: it is inside another timed run"),
            "{}",
            o.stderr
        );
    }
    let o = p.run(&["run", "--queue", "ci", "--", "true"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(!o.stderr.contains("does not wait its turn"), "{}", o.stderr);
}

/// Two outer runs going at once in one checkout, their nested queued runs taking turns (A, B,
/// A, B): each outer run is told once, so the line is said twice in all, not at each turn.
#[test]
fn two_outer_runs_at_once_are_each_told_once() {
    let p = allowed("");
    let lt = env!("CARGO_BIN_EXE_lt");
    let script = |me: &str| {
        format!(
            "{lt} run --queue ci -- true; touch {me}1; i=0; while [ ! -e go-{me} ] && [ $i -lt 2400 ]; do sleep 0.05; i=$((i+1)); done; {lt} run --queue ci -- true"
        )
    };
    let spawn = |me: &str| {
        p.command(&["run", "outer", "--", "sh", "-c", &script(me)])
            .current_dir(p.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let a = spawn("a");
    until("a's first", || p.path().join("a1").exists());
    let b = spawn("b");
    until("b's first", || p.path().join("b1").exists());
    std::fs::write(p.path().join("go-a"), "").unwrap();
    let a = a.wait_with_output().unwrap();
    std::fs::write(p.path().join("go-b"), "").unwrap();
    let b = b.wait_with_output().unwrap();
    let (ea, eb) = (
        String::from_utf8_lossy(&a.stderr).into_owned(),
        String::from_utf8_lossy(&b.stderr).into_owned(),
    );
    assert!(a.status.success() && b.status.success(), "{ea}\n{eb}");
    assert_eq!(ea.matches("does not wait its turn").count(), 1, "{ea}");
    assert_eq!(eb.matches("does not wait its turn").count(), 1, "{eb}");
}

/// A waiter whose estimate is borrowed says so where `lt queue` gives how long it will take, and
/// `--json` gives what it is borrowed from.
#[test]
fn the_queue_says_a_waiters_estimate_is_borrowed() {
    let p = allowed("");
    for (call, m) in [
        ("tool run alpha", 1.0),
        ("tool run beta", 2.0),
        ("tool run gamma", 3.0),
    ] {
        for _ in 0..3 {
            p.made_up(MadeUp::call(call, m));
        }
    }
    let _holder = hold(&p, None, "heavy", "checks");
    let waiter = start(
        &p,
        &["run", "--queue", "bless", "--", "tool", "run", "delta"],
        &[],
    );
    waiter.queued("the waiter's first word");
    let o = p.ok(&["queue"]);
    let line = o
        .lines()
        .find(|l| l.contains("waiting heavy `bless`"))
        .unwrap_or_else(|| panic!("{o}"));
    assert!(
        line.contains("once started (borrowed from the family `tool run`)"),
        "{line}"
    );
    let v: serde_json::Value = serde_json::from_str(&p.ok(&["queue", "--json"])).unwrap();
    // The same object, of the same key, as `lt estimate --json` and a window's plan give.
    let all = v.to_string();
    assert!(
        all.contains(
            "\"borrowing\":{\"calls\":3,\"from\":\"family\",\"runs\":9,\"words\":\"tool run\"}"
        ),
        "{v}"
    );
    assert!(!all.contains("\"borrowed\""), "{v}");
}

#[test]
fn a_run_waits_for_its_class_and_goes_when_the_holder_ends() {
    let p = allowed("");
    let mut holder = hold(&p, None, "heavy", "checks");
    let waiter = start(&p, &["run", "--queue", "ci", "--", "echo", "ran"], &[]);
    waiter.queued("the waiter's first word");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(waiting(&p, None), 1, "still waiting while the holder runs");
    holder.end();
    let (code, out, err) = finish(waiter);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("ran"), "{out}");
    assert!(
        err.contains("lt: queued behind 1 (heavy): `checks`"),
        "{err}"
    );
    assert!(err.contains("lt: started"), "{err}");
    // Said once on queueing, not at every look.
    assert_eq!(err.matches("queued behind").count(), 1, "{err}");
    assert_eq!(tickets(&p, None).len(), 0, "the ticket goes with the run");
}

/// `lt queue leave` takes out the waiters its caller started (or the one named by
/// `--pid`), and a waiter taken out runs nothing and exits with its own status.
#[test]
fn leave_takes_out_the_callers_waiters_and_they_do_not_run() {
    let p = allowed("");
    let _holder = hold(&p, None, "heavy", "checks");
    // This test starts the waiter and `lt queue leave` both: they share a parent.
    let waiter = start(&p, &["run", "--queue", "ci", "--", "echo", "B-RAN"], &[]);
    waiter.queued("the waiter's first word");
    let out = p.ok(&["queue", "leave"]);
    assert!(out.contains("1 waiting ticket(s) taken out"), "{out}");
    let (code, out, err) = finish(waiter);
    assert_eq!(code, linear_time::queue::TAKEN_OUT, "{err}");
    // lt's own status, outside sysexits.h's 64 to 78 (76 is EX_PROTOCOL there).
    assert!(!(64..=78).contains(&code), "{code}");
    assert!(!out.contains("B-RAN"), "{out}");
    assert!(err.contains("taken out of the queue"), "{err}");
    // By --pid: that waiter.
    let waiter = start(&p, &["run", "--queue", "ci", "--", "echo", "C-RAN"], &[]);
    waiter.queued("the second waiter's first word");
    let pid = waiter.child.id().to_string();
    let out = p.ok(&["queue", "leave", "--pid", &pid]);
    assert!(out.contains("1 waiting ticket(s) taken out"), "{out}");
    let (code, out, _) = finish(waiter);
    assert_eq!(code, linear_time::queue::TAKEN_OUT);
    assert!(!out.contains("C-RAN"), "{out}");
    // By --session: every waiter of this session, this test's among them.
    let waiter = start(&p, &["run", "--queue", "ci", "--", "echo", "D-RAN"], &[]);
    waiter.queued("the third waiter's first word");
    let out = p.ok(&["queue", "leave", "--session"]);
    assert!(out.contains("1 waiting ticket(s) taken out"), "{out}");
    let (code, out, _) = finish(waiter);
    assert_eq!(code, linear_time::queue::TAKEN_OUT);
    assert!(!out.contains("D-RAN"), "{out}");
    // A pid that waits for nothing takes nothing out.
    let out = p.ok(&["queue", "leave", "--pid", "1"]);
    assert!(out.contains("0 waiting ticket(s) taken out"), "{out}");
}

/// `lt queue leave` takes out only this user's tickets, whatever names them (`--pid` too),
/// and never goes on without the queue's lock: held by another, it fails and takes nothing.
#[test]
fn leave_takes_only_this_users_tickets_and_only_under_the_lock() {
    let p = allowed("");
    let _holder = hold(&p, None, "heavy", "checks");
    let waiter = start(&p, &["run", "--queue", "ci", "--", "echo", "E-RAN"], &[]);
    waiter.queued("the waiter's first word");
    let pid = waiter.child.id().to_string();
    // Its ticket made another user's.
    let dir = queue_dir(&p, None);
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|f| {
            f.extension().is_some_and(|x| x == "json")
                && std::fs::read_to_string(f).is_ok_and(|t| t.contains(&format!("\"pid\":{pid}")))
        })
        .expect("the waiter's ticket");
    let mine = std::fs::read_to_string(&file).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&mine).unwrap();
    v["uid"] = serde_json::json!(v["uid"].as_u64().unwrap() + 1);
    std::fs::write(&file, v.to_string()).unwrap();
    let out = p.ok(&["queue", "leave", "--pid", &pid]);
    assert!(
        out.contains("0 waiting ticket(s) taken out"),
        "another's: {out}"
    );
    std::fs::write(&file, &mine).unwrap();
    // The queue's lock held by another: nothing taken out, and said.
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(".lock"))
        .unwrap();
    lock.lock().unwrap();
    let o = p.run(&["queue", "leave", "--pid", &pid], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("lock"), "{}", o.stderr);
    assert!(file.exists(), "nothing taken out without the lock");
    drop(lock);
    let out = p.ok(&["queue", "leave", "--pid", &pid]);
    assert!(out.contains("1 waiting ticket(s) taken out"), "{out}");
    let (code, out, _) = finish(waiter);
    assert_eq!(code, linear_time::queue::TAKEN_OUT);
    assert!(!out.contains("E-RAN"), "{out}");
}

/// An agent whose commands each run in a shell of their own leaves its own
/// waiters by its group, named with `--group`; with `LINEAR_TIME_GROUP` set and no
/// `--group`, `lt queue leave` takes out only what is surely the caller's (its shell's), never
/// the group, which others may share.
#[test]
fn leave_by_group_reaches_a_waiter_started_from_another_shell() {
    let p = allowed("");
    let _holder = hold(&p, None, "heavy", "checks");
    // Started by a shell of its own, so it shares no parent with `lt queue leave`.
    let lt = env!("CARGO_BIN_EXE_lt");
    let mut c = p.program("sh");
    c.args([
        "-c",
        &format!("'{lt}' run --queue ci -- echo G-RAN; exit $?"),
    ])
    .env("LINEAR_TIME_GROUP", "mine");
    let err = p
        .path()
        .join(format!(".stderr-{}", linear_time::fsutil::unique()));
    let file = std::fs::File::create(&err).unwrap();
    let child = c.stdout(Stdio::piped()).stderr(file).spawn().unwrap();
    let waiter = Started { child, err };
    waiter.queued("the waiter's first word");
    // Not this shell's, and not of another group.
    assert!(p.ok(&["queue", "leave"]).contains("0 waiting"));
    assert!(
        p.ok(&["queue", "leave", "--group", "theirs"])
            .contains("0 waiting")
    );
    // The group set in the caller's environment is not taken out by default.
    let mut c = p.command(&["queue", "leave"]);
    c.env("LINEAR_TIME_GROUP", "mine");
    let out = String::from_utf8_lossy(&c.output().unwrap().stdout).into_owned();
    assert!(out.contains("0 waiting ticket(s) taken out"), "{out}");
    let mut c = p.command(&["queue", "leave", "--group", "mine"]);
    c.env("LINEAR_TIME_GROUP", "mine");
    let out = String::from_utf8_lossy(&c.output().unwrap().stdout).into_owned();
    assert!(out.contains("1 waiting ticket(s) taken out"), "{out}");
    let (code, out, _) = finish(waiter);
    assert_eq!(code, linear_time::queue::TAKEN_OUT);
    assert!(!out.contains("G-RAN"), "{out}");
}

#[test]
fn a_light_run_goes_beside_a_heavy_one_with_the_variable_set() {
    let p = project("");
    // `beside` sets a variable: a grant, obeyed once the project is allowed.
    p.ok(&["allow", "--yes"]);
    let mut holder = hold(&p, None, "heavy", "checks");
    let o = p.run(
        &[
            "run",
            "--queue",
            "lint",
            "--",
            "sh",
            "-c",
            "echo jobs=$JOBS_BESIDE",
        ],
        None,
    );
    holder.end();
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("jobs=2"), "{}", o.stdout);
}

#[test]
fn arrival_is_kept_within_a_class() {
    let p = allowed("");
    let mut holder = hold(&p, None, "heavy", "checks");
    let first = start(
        &p,
        &["run", "--queue", "ci", "--", "sh", "-c", "date +%s%N"],
        &[],
    );
    first.queued("the first waiter's first word");
    let second = start(
        &p,
        &["run", "--queue", "bless", "--", "sh", "-c", "date +%s%N"],
        &[],
    );
    second.queued("the second waiter's first word");
    holder.end();
    let (a, b) = (finish(first), finish(second));
    assert_eq!((a.0, b.0), (0, 0), "{} {}", a.2, b.2);
    assert!(
        b.2.contains("queued behind"),
        "the second waits on the first too: {}",
        b.2
    );
}

#[test]
fn a_dead_holder_is_passed_over() {
    let p = project("");
    let mut holder = hold(&p, None, "heavy", "crashed");
    holder.end();
    let o = p.run(&["run", "--queue", "ci", "--", "true"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(!o.stderr.contains("queued behind"), "{}", o.stderr);
}

#[test]
fn max_wait_runs_or_fails_as_then_says() {
    let p = allowed("");
    let mut holder = hold(&p, None, "heavy", "checks");
    let o = p.run(
        &[
            "run",
            "--queue",
            "--max-wait",
            "0.3 s",
            "ci",
            "--",
            "echo",
            "ran",
        ],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stdout.contains("ran") && o.stderr.contains("running now"),
        "{}",
        o.stderr
    );
    let o = p.run(
        &[
            "run",
            "--queue",
            "--max-wait",
            "0.3 s",
            "--then",
            "fail",
            "ci",
            "--",
            "echo",
            "ran",
        ],
        None,
    );
    holder.end();
    assert_eq!(o.code, 75, "{}", o.stderr);
    assert!(
        !o.stdout.contains("ran") && o.stderr.contains("not run"),
        "{}",
        o.stderr
    );
}

/// A run's line keeps the class it ran in, its group and tier, and
/// how long it waited for its turn (`wait_minutes`), as its start line does; one that ran at
/// `max_wait` keeps its class and its wait; one that never queued keeps none of them.
#[test]
fn a_runs_line_keeps_its_class_and_its_wait() {
    let p = project("[queue.groups.fast]\ntiers = [{ priority = 5 }]\n");
    p.ok(&["allow", "--yes"]);
    let mut holder = hold(&p, None, "heavy", "checks");
    let waiter = start(
        &p,
        &["run", "--queue", "--group", "fast", "ci", "--", "true"],
        &[],
    );
    waiter.queued("the waiter's first word");
    std::thread::sleep(Duration::from_millis(600));
    holder.end();
    let (code, _, err) = finish(waiter);
    assert_eq!(code, 0, "{err}");
    let runs = p.lines("runs");
    let start_of = |r: &serde_json::Value| {
        p.lines("starts")
            .into_iter()
            .find(|s| s["event"] == "start" && s["id"] == r["id"])
            .unwrap_or_else(|| panic!("no start for {r}"))
    };
    assert_eq!(runs.len(), 1, "{runs:?}");
    let (run, st) = (&runs[0], start_of(&runs[0]));
    for line in [run, &st] {
        assert_eq!(line["class"], "heavy", "{line}");
        assert_eq!(line["group"], "fast", "{line}");
        assert!(
            line["tier"].as_str().is_some_and(|t| t.contains("tier 1")),
            "{line}"
        );
        let w = line["wait_minutes"].as_f64().unwrap_or(-1.0);
        assert!(
            (0.5 / 60.0..1.0).contains(&w),
            "it waited at least the 0.6 s the holder ran: {line}"
        );
    }
    assert_eq!(run["wait_minutes"], st["wait_minutes"]);

    // Past max_wait: run without its turn, its class and wait still kept.
    let mut holder = hold(&p, None, "heavy", "checks");
    let o = p.run(
        &["run", "--queue", "--max-wait", "0.3 s", "ci", "--", "true"],
        None,
    );
    holder.end();
    assert!(o.stderr.contains("running now"), "{}", o.stderr);
    let runs = p.lines("runs");
    let late = &runs[1];
    assert_eq!(late["class"], "heavy", "{late}");
    let w = late["wait_minutes"].as_f64().unwrap_or(-1.0);
    assert!((0.25 / 60.0..1.0).contains(&w), "{late}");

    // Not queued: none of them.
    p.ok(&["run", "--no-queue", "ci", "--", "true"]);
    let runs = p.lines("runs");
    let bare = &runs[2];
    for k in ["class", "group", "tier", "wait_minutes"] {
        assert!(bare.get(k).is_none(), "{k} on a run never queued: {bare}");
        assert!(start_of(bare).get(k).is_none(), "{k}: {bare}");
    }
    // The reader takes the new fields as a run's.
    let stats = p.ok(&["stats", "ci"]);
    assert!(stats.contains('3'), "{stats}");
}

#[test]
fn a_waiter_killed_holds_nothing() {
    let p = allowed("");
    let mut holder = hold(&p, None, "heavy", "checks");
    let mut waiter = start(&p, &["run", "--queue", "ci", "--", "true"], &[]);
    waiter.queued("the waiter's first word");
    // SAFETY: kill sends a signal to the child started above.
    unsafe { libc::kill(waiter.child.id() as i32, libc::SIGTERM) };
    let status = waiter.child.wait().unwrap();
    assert!(!status.success());
    assert_eq!(
        waiting(&p, None),
        0,
        "a dead waiter's ticket is cleared by the next look"
    );
    holder.end();
}

#[test]
fn an_unusable_queue_runs_at_once_and_says_so() {
    let p = project("");
    let dir = queue_dir(&p, None);
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    std::fs::write(&dir, "a file where the directory would be").unwrap();
    let o = p.run(&["run", "--queue", "ci", "--", "echo", "ran"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stdout.contains("ran") && o.stderr.contains("not queued"),
        "{}",
        o.stderr
    );
}

#[test]
fn a_run_inside_a_timed_run_never_waits() {
    let p = project("");
    let mut holder = hold(&p, None, "heavy", "checks");
    let mut c = p.command(&["run", "--queue", "ci", "--", "echo", "ran"]);
    c.env("LINEAR_TIME_DEPTH", "1");
    let o = c.output().unwrap();
    holder.end();
    assert!(String::from_utf8_lossy(&o.stdout).contains("ran"));
    assert!(!String::from_utf8_lossy(&o.stderr).contains("queued"));
}

#[test]
fn the_flag_beats_the_classes_and_no_queue_exempts() {
    // `[queue] enabled`: a run of kind ci queues with nothing typed; `--no-queue` goes.
    let p = project("");
    std::fs::write(
        p.path().join("linear-time.toml"),
        format!(
            "[time]\nzone = \"UTC\"\n{}",
            QUEUE.replace("[queue]\n", "[queue]\nenabled = true\n")
        ),
    )
    .unwrap();
    p.ok(&["allow", "--yes"]);
    let mut holder = hold(&p, None, "heavy", "checks");
    let o = p.run(&["run", "--max-wait", "0.2 s", "ci", "--", "true"], None);
    assert!(
        o.stderr.contains("queued behind"),
        "by the class: {}",
        o.stderr
    );
    let o = p.run(&["run", "--no-queue", "ci", "--", "true"], None);
    assert!(!o.stderr.contains("queued"), "{}", o.stderr);
    // A class named on the flag beats the class the kind would match.
    let o = p.run(&["run", "--queue=lint", "ci", "--", "true"], None);
    assert!(!o.stderr.contains("queued behind"), "{}", o.stderr);
    holder.end();
}

#[test]
fn groups_rank_by_tier_and_an_exempt_group_never_waits() {
    let p = project(
        "[queue.groups.fast]\ntiers = [{ priority = 5 }]\n[queue.groups.editor]\nexempt = true\n",
    );
    // A priority above the default and an exempt group are grants: allowed here.
    p.ok(&["allow", "--yes"]);
    let mut holder = hold(&p, None, "heavy", "checks");
    let slow = start(
        &p,
        &[
            "run",
            "--queue",
            "ci",
            "--",
            "sh",
            "-c",
            "sleep 0.3; echo slow",
        ],
        &[],
    );
    slow.queued("the first waiter's first word");
    let fast = start(
        &p,
        &[
            "run", "--queue", "--group", "fast", "bless", "--", "echo", "fast",
        ],
        &[],
    );
    fast.queued("the second waiter's first word");
    let ranked = tickets(&p, None);
    let waiters: Vec<&Ticket> = ranked.iter().filter(|t| !t.running()).collect();
    assert_eq!(
        waiters[0].group.as_deref(),
        Some("fast"),
        "the higher tier is first in line"
    );
    assert!(waiters[0].tier.contains("tier 1"), "{}", waiters[0].tier);
    let mut e = p.command(&["run", "--queue", "ci", "--", "echo", "edited"]);
    e.env("LINEAR_TIME_GROUP", "editor");
    let eo = e.output().unwrap();
    assert!(String::from_utf8_lossy(&eo.stdout).contains("edited"));
    assert!(
        !String::from_utf8_lossy(&eo.stderr).contains("queued"),
        "exempt"
    );
    holder.end();
    let (f, s) = (finish(fast), finish(slow));
    assert_eq!((f.0, s.0), (0, 0));
    assert!(f.2.contains("in group fast, priority 5"), "{}", f.2);
}

#[test]
fn a_group_in_a_queue_of_its_own_waits_on_its_own_alone() {
    let p = project(
        "[queues.batch]\npoll = \"0.05 s\"\n[queues.batch.classes.heavy]\nkinds = [\"ci\"]\nat_once = 1\n\
         [queue.groups.night]\nuses_queue = \"batch\"\n",
    );
    p.ok(&["allow", "--yes"]);
    let mut holder = hold(&p, None, "heavy", "checks");
    let o = p.run(
        &[
            "run", "--queue", "--group", "night", "ci", "--", "echo", "ran",
        ],
        None,
    );
    assert!(
        o.stdout.contains("ran") && !o.stderr.contains("queued behind"),
        "{}",
        o.stderr
    );
    let mut other = hold(&p, Some("batch"), "heavy", "nightly");
    let o = p.run(
        &[
            "run",
            "--queue",
            "--group",
            "night",
            "--max-wait",
            "0.3 s",
            "ci",
            "--",
            "true",
        ],
        None,
    );
    assert!(
        o.stderr.contains("queued behind 1 (heavy): `nightly`"),
        "{}",
        o.stderr
    );
    let status = p.ok(&["queue", "--queue", "batch"]);
    assert!(
        status.contains("the queue batch") && status.contains("`nightly`"),
        "{status}"
    );
    holder.end();
    other.end();
}

#[test]
fn what_lets_runs_go_sooner_waits_for_allow() {
    // The classes the user's own; the project's file sets only the group's `exempt`.
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[queue.groups.night]\nexempt = true\n",
    ));
    users(&p, QUEUE);
    let held = p.ok(&["config", "files"]);
    assert!(held.contains("not allowed"), "{held}");
    let mut holder = hold(&p, None, "heavy", "checks");
    // Not yet allowed: the project's `exempt` is held back, so the group's run waits.
    let mut c = p.command(&["run", "--queue", "--max-wait", "0.2 s", "ci", "--", "true"]);
    c.env("LINEAR_TIME_GROUP", "night");
    let o = c.output().unwrap();
    assert!(String::from_utf8_lossy(&o.stderr).contains("queued behind"));
    p.ok(&["allow", "--yes"]);
    let mut c = p.command(&["run", "--queue", "ci", "--", "true"]);
    c.env("LINEAR_TIME_GROUP", "night");
    let o = c.output().unwrap();
    assert!(!String::from_utf8_lossy(&o.stderr).contains("queued"));
    holder.end();
}

#[test]
fn the_load_is_waited_on_and_lt_queue_shows_it() {
    let p = project("[queue.classes.heavy.free_disk]\npath = \".\"\nat_least = \"1 KB\"\n");
    std::fs::write(
        p.path().join("linear-time.toml"),
        std::fs::read_to_string(p.path().join("linear-time.toml"))
            .unwrap()
            .replace("at_once = 1\n", "at_once = 1\nload_under = 1.0\n"),
    )
    .unwrap();
    p.ok(&["allow", "--yes"]);
    let o = {
        let mut c = p.command(&["run", "--queue", "--max-wait", "0.2 s", "ci", "--", "true"]);
        c.env("LINEAR_TIME_FAKE_LOAD", "2.5");
        c.output().unwrap()
    };
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("load is 2.5 per core; heavy waits for under 1.0"),
        "{err}"
    );
    let mut c = p.command(&["queue"]);
    c.env("LINEAR_TIME_FAKE_LOAD", "2.5");
    let out = String::from_utf8_lossy(&c.output().unwrap().stdout).into_owned();
    assert!(
        out.contains("load: 2.50 per core") && out.contains("free at"),
        "{out}"
    );
    let json = p.ok(&["queue", "--json"]);
    assert!(json.contains("\"queue\":\"default\""), "{json}");
}

/// A shimmed program, called by name with the shims first on PATH, as an agent's shell would.
fn call_shim(p: &Project, name: &str, args: &[&str]) -> (i32, String, String) {
    let shims = p.shims_dir();
    let bin = p.path().join("bin");
    let mut c = p.program(name);
    c.args(args).env(
        "PATH",
        format!("{}:{}:/usr/bin:/bin", shims.display(), bin.display()),
    );
    let o = c.output().unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn a_shim_queues_with_no_class_for_it_and_one_is_exempted() {
    let p = project("");
    common::programs(
        &p.path(),
        &[("builder", "echo built"), ("cargo", "echo cargo $*")],
    );
    // `builder` matches no class: `queue = true` puts it in `default`, one at a time.
    p.ok(&["shims", "add", "builder", "--kind", "build"]);
    // `cargo` with kind ci would be heavy by its class: `queue = false` exempts it.
    p.ok(&["shims", "add", "cargo", "--kind", "ci"]);
    let file = p.path().join("linear-time.shims.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text
        .replace(
            "[shims.builder]\n",
            "[shims.builder]\nqueue = true\nmax_wait = \"0.3 s\"\n",
        )
        .replace("[shims.cargo]\n", "[shims.cargo]\nqueue = false\n");
    std::fs::write(&file, text).unwrap();
    p.ok(&["allow", "--yes"]);
    p.ok(&["shims", "install"]);
    let mut holder = hold(&p, None, "default", "another build");
    let (code, out, err) = call_shim(&p, "builder", &[]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("built") && err.contains("queued behind 1 (default)"),
        "{err}"
    );
    holder.end();
    let mut heavy = hold(&p, None, "heavy", "checks");
    let (_, out, err) = call_shim(&p, "cargo", &["test"]);
    assert!(
        out.contains("cargo test") && !err.contains("queued"),
        "exempt: {err}"
    );
    // The flag beats the shim: `lt run --queue` queues what the shim exempts.
    let o = p.run(
        &[
            "run",
            "--queue",
            "--max-wait",
            "0.2 s",
            "ci",
            "--",
            "cargo",
            "x",
        ],
        None,
    );
    assert!(o.stderr.contains("queued behind"), "{}", o.stderr);
    heavy.end();
    let status = p.ok(&["shims", "status"]);
    assert!(status.contains("queue: never queues (set in"), "{status}");
    assert!(
        status.contains("queue: queues, in whatever class matches"),
        "{status}"
    );
}

#[test]
fn a_shims_exemption_waits_for_allow() {
    let p = project("");
    common::programs(&p.path(), &[("cargo", "echo cargo $*")]);
    p.ok(&["shims", "add", "cargo", "--kind", "ci"]);
    let file = p.path().join("linear-time.shims.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        text.replace("[shims.cargo]\n", "[shims.cargo]\nqueue = false\n"),
    )
    .unwrap();
    p.ok(&["shims", "install"]);
    let status = p.ok(&["shims", "status"]);
    assert!(status.contains("queue: held back: queue (from"), "{status}");
}

/// Runs of `kind` kept as `lt run` keeps them, with the load at their start and the processor
/// time they used: `n` runs over loads 0 to 1.5 per core of an 8-core machine, each taking
/// `minutes` × e^(slope × load), using `adds` of the machine.
fn kept_under_load(p: &Project, kind: &str, n: u32, minutes: f64, slope: f64, adds: f64) {
    let path = p.runs_dir().join("runs-test-machine-2031-03.jsonl");
    std::fs::create_dir_all(p.runs_dir()).unwrap();
    for i in 0..n {
        let load = 1.5 * f64::from(i) / f64::from(n.max(2) - 1);
        let m = minutes * (slope * load).exp();
        let t1 = 1_930_380_000.0 + f64::from(i) * 10.0;
        let rec = serde_json::json!({"id": format!("made-{kind}-{i}"), "kind": kind, "sig": "true",
            "minutes": m, "exit": 0, "t0": t1 - m * 60.0, "t1": t1, "machine": "test-machine",
            "cores": 8, "load1": load * 8.0, "cpu_minutes": m * adds * 8.0});
        linear_time::fsutil::append_line(&path, &rec.to_string()).unwrap();
    }
}

fn auto_project() -> Project {
    let p = project("");
    p.ok(&["allow", "--yes"]);
    p
}

fn fit(slope: f64, adds: f64) -> linear_time::queue::LoadFit {
    linear_time::queue::LoadFit {
        slope,
        mean_load: 0.75,
        adds,
        runs: 12,
    }
}

#[test]
fn auto_waits_where_two_heavy_runs_together_take_longer() {
    let p = auto_project();
    kept_under_load(&p, "ci", 12, 10.0, 0.69, 1.0);
    // A heavy run that has the machine, ten minutes of twenty left.
    let mut holder = hold_fit(
        &p,
        None,
        "heavy",
        "checks",
        (1_930_384_800.0 - 600.0, 20.0),
        Some(fit(0.69, 1.0)),
    );
    let mut c = p.command(&[
        "run",
        "--queue=auto",
        "--max-wait",
        "0.3 s",
        "ci",
        "--",
        "true",
    ]);
    c.env("LINEAR_TIME_FAKE_LOAD", "1.0");
    let o = c.output().unwrap();
    holder.end();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("lt: auto: waiting: starting now would slow `checks` by"),
        "{err}"
    );
    assert!(err.contains("past max_slowdown 25%"), "{err}");
}

#[test]
fn auto_starts_a_short_run_beside_a_long_one() {
    let p = auto_project();
    kept_under_load(&p, "bless", 12, 1.0, 0.2, 0.05);
    let mut holder = hold_fit(
        &p,
        None,
        "heavy",
        "checks",
        (1_930_384_800.0 - 300.0, 60.0),
        Some(fit(0.69, 1.0)),
    );
    let mut c = p.command(&["run", "--queue=auto", "bless", "--", "echo", "ran"]);
    c.env("LINEAR_TIME_FAKE_LOAD", "1.0");
    let o = c.output().unwrap();
    holder.end();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(String::from_utf8_lossy(&o.stdout).contains("ran"));
    assert!(
        err.contains("lt: auto: starting now (it ends about"),
        "{err}"
    );
    assert!(err.contains("slows `checks` by 0%"), "{err}");
    assert!(!err.contains("queued behind"), "it never waited: {err}");
}

#[test]
fn auto_with_no_record_of_load_leaves_it_to_the_plain_rule() {
    let p = auto_project();
    // Runs with no load kept: an estimate, but no slowdown by load.
    for _ in 0..3 {
        p.made_up(common::MadeUp::kind("ci", 2.0));
    }
    let mut holder = hold(&p, None, "heavy", "checks");
    let mut c = p.command(&[
        "run",
        "--queue=auto",
        "--max-wait",
        "0.3 s",
        "ci",
        "--",
        "true",
    ]);
    c.env("LINEAR_TIME_FAKE_LOAD", "1.0");
    let o = c.output().unwrap();
    holder.end();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("lt: auto: the class's plain rule decides: no slowdown by load for this run: 0 runs of its family ended well with the load kept; 8 needed"),
        "{err}"
    );
    assert!(err.contains("queued behind 1 (heavy)"), "{err}");
    // And `lt estimate --explain` says the same, with what auto needs.
    let e = p.ok(&["estimate", "ci", "--explain"]);
    assert!(e.contains("under load: not known yet"), "{e}");
    assert!(
        e.contains("from 8 runs ended well whose loads span 0.5 per core"),
        "{e}"
    );
}

#[test]
fn a_class_policy_auto_is_a_grant_and_says_so() {
    // The classes the user's own; the project's file asks for `auto`, which waits for allow.
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[queue.classes.heavy]\npolicy = \"auto\"\nmax_slowdown = 0.1\n",
    ));
    users(&p, QUEUE);
    let cfg = p.read("linear-time.toml");
    let c = p.ok(&["config"]);
    assert!(c.contains("policy plain"), "held back until allowed: {c}");
    p.ok(&["allow", "--yes"]);
    let c = p.ok(&["config"]);
    assert!(c.contains("policy auto (max_slowdown 0.1)"), "{c}");
    p.write(
        "linear-time.toml",
        &cfg.replace("policy = \"auto\"", "policy = \"fast\""),
    );
    let e = p.fails(&["config"]);
    assert!(e.contains("policy is \"plain\" or \"auto\""), "{e}");
}

#[test]
fn the_queue_placeholders_say_when_a_run_would_start_and_end() {
    let p = auto_project();
    for _ in 0..3 {
        p.made_up(common::MadeUp::kind("ci", 30.0));
    }
    // Nothing queued: now, and now plus its estimate.
    let o = p.run(&["stamp", "-"], Some("{{queue start ci}} {{queue end ci}}"));
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(o.stdout.trim(), "10:00 10:30");
    // Behind a heavy run that ends at 10:10.
    let mut holder = hold_fit(
        &p,
        None,
        "heavy",
        "checks",
        (1_930_384_800.0 - 600.0, 20.0),
        None,
    );
    let o = p.run(
        &["stamp", "-"],
        Some("{{queue start ci}} {{queue end ci | datetime}}"),
    );
    holder.end();
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(o.stdout.trim(), "10:10 2031-03-04 10:40");
    assert_eq!(tickets(&p, None).len(), 0, "a placeholder writes no ticket");
    // Mistakes are named.
    for (text, says) in [
        ("{{queue begin ci}}", "queue takes start or end"),
        ("{{queue start}}", "queue takes start or end"),
        ("{{queue}}", "queue takes start or end"),
        ("{{queue start nothing-known}}", "nothing in the record"),
    ] {
        let o = p.run(&["stamp", "-"], Some(text));
        assert_ne!(o.code, 0, "{text}");
        assert!(o.stderr.contains(says), "{text}: {}", o.stderr);
    }
}

#[test]
fn a_queue_placeholder_that_waits_on_the_load_cannot_say() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[queue]\n[queue.classes.heavy]\nkinds = [\"ci\"]\nload_under = 0.5\n",
    ));
    p.ok(&["allow", "--yes"]);
    for _ in 0..3 {
        p.made_up(common::MadeUp::kind("ci", 30.0));
    }
    let mut c = p.command(&["stamp", "-"]);
    c.env("LINEAR_TIME_FAKE_LOAD", "2.0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"{{queue start ci}}")
            .unwrap();
    }
    let o = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_ne!(o.status.code(), Some(0));
    assert!(
        err.contains("when it would start cannot be said: in the class heavy it would wait on the machine's load"),
        "{err}"
    );
}

/// `--queue=NAME` naming no configured class says so at the run, as `lt doctor` says it of
/// a shim's: a misspelt class is a class of its own, one at a time.
#[test]
fn a_class_named_but_not_configured_is_said() {
    let p = allowed("");
    let o = p.run(&["run", "--queue=heavvy", "ci", "--", "true"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stderr.contains("no class \"heavvy\""), "{}", o.stderr);
    let o = p.run(&["run", "--queue=heavy", "ci", "--", "true"], None);
    assert!(!o.stderr.contains("no class"), "{}", o.stderr);
}

/// A waiter's group is said once: its tier's words name the tier alone, not the group
/// again (`lt queue`, and the waiter's own line).
#[test]
fn the_group_is_not_said_again_in_its_tier() {
    let p = project("[queue.groups.fast]\ntiers = [{ priority = 5 }]\n");
    p.ok(&["allow", "--yes"]);
    let mut holder = hold(&p, None, "heavy", "checks");
    let waiter = start(
        &p,
        &["run", "--queue", "ci", "--", "true"],
        &[("LINEAR_TIME_GROUP", "fast")],
    );
    waiter.queued("the waiter's first word");
    let status = p.ok(&["queue"]);
    assert!(status.contains("group fast, priority 5"), "{status}");
    assert!(!status.contains("(group fast,"), "{status}");
    holder.end();
    let (_, _, err) = finish(waiter);
    assert!(!err.contains("(group fast,"), "{err}");
}

/// A ticket's `id` is its file's name, never a word from inside it: a ticket whose `id`
/// names another file (`../victim`) is no ticket of lt's, is named, and `leave` removes nothing
/// by it.
#[test]
fn a_ticket_naming_another_file_is_not_left_by_it() {
    let p = project("");
    let mut holder = hold(&p, None, "heavy", "checks");
    let dir = queue_dir(&p, None);
    let victim = dir.parent().unwrap().join("victim.json");
    std::fs::write(&victim, "precious\n").unwrap();
    // The holder's ticket, waiting (not started), renamed and naming the victim from inside.
    let own = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .next()
        .unwrap()
        .path();
    let mut t: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&own).unwrap()).unwrap();
    t["id"] = serde_json::json!("../victim");
    t["started"] = serde_json::Value::Null;
    // SAFETY: getuid only reads the process's user id.
    t["uid"] = serde_json::json!(unsafe { libc::getuid() });
    std::fs::remove_file(&own).unwrap();
    std::fs::write(dir.join("planted.json"), t.to_string()).unwrap();
    let pid = t["pid"].to_string();
    let o = p.run(&["queue", "leave", "--pid", &pid], None);
    assert!(
        victim.exists(),
        "a file outside the queue was removed: {}",
        o.stderr
    );
    assert!(o.stderr.contains("not its file's name"), "{}", o.stderr);
    holder.end();
}

/// Item 3's addition (2026-11-29): a run past its expected end says by how much in `lt queue`,
/// so one stuck for hours is seen; one within a minute of it says nothing more.
#[test]
fn a_run_past_its_end_says_by_how_much() {
    let p = project("");
    let _late = hold_fit(
        &p,
        None,
        "heavy",
        "stuck",
        (1_930_384_800.0 - 3.0 * 3600.0, 2.0),
        None,
    );
    let _due = hold_fit(
        &p,
        None,
        "light",
        "on time",
        (1_930_384_800.0 - 60.0, 1.5),
        None,
    );
    let o = p.ok(&["queue"]);
    assert!(
        o.contains("expected to end about 07:02, 2 h 58 min past"),
        "{o}"
    );
    let on_time = o.lines().find(|l| l.contains("on time")).unwrap();
    assert!(!on_time.contains("past"), "{on_time}");
}

/// Finding (c)'s queue part (2026-11-29): a run whose lt was killed outright, while processes
/// its command started still run, holds its class (what is left may hold the class's build
/// lock), and `lt queue`, a waiter and doctor say what to do: end them, or let them run without
/// holding the class (`lt queue leave --pid`). Once they have ended, the ticket goes.
#[test]
fn a_run_left_behind_holds_its_class_until_its_processes_end() {
    let p = project("");
    let pid_file = p.path().join("pid");
    let script = format!("sleep 305 & echo $! > '{}'; wait", pid_file.display());
    let mut lt = p
        .command(&["run", "--queue", "ci", "--quiet", "--", "sh", "-c", &script])
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    until("its ticket keeps its command's group", || {
        tickets(&p, None).iter().any(|t| t.pgid.is_some()) && pid_file.exists()
    });
    let group = tickets(&p, None)[0].pgid.unwrap();
    lt.kill().unwrap(); // SIGKILL: lt can forward nothing, and its ticket stays
    lt.wait().unwrap();
    let left = tickets(&p, None);
    assert_eq!(left.len(), 1, "the ticket holds while its processes run");
    assert_eq!(left[0].left(), Some(group));
    let o = p.ok(&["queue"]);
    assert!(o.contains(&format!("kill -TERM -{group}")), "{o}");
    assert!(
        o.contains(&format!("lt queue leave --pid {}", lt.id())),
        "{o}"
    );
    let d = p.run(&["doctor", "--only", "queue.tickets"], None);
    assert!(d.stdout.contains("left behind"), "{}", d.stdout);
    let waiter = start(&p, &["run", "--queue", "ci", "--", "echo", "ran"], &[]);
    waiter.queued("the waiter's first word");
    assert!(waiter.said().contains("left behind"), "{}", waiter.said());
    p.ok(&["queue", "leave", "--pid", &lt.id().to_string()]);
    assert!(
        tickets(&p, None).iter().all(|t| t.pgid != Some(group)),
        "leave took the ticket left behind"
    );
    let (code, out, err) = finish(waiter);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("ran"),
        "the class is free once it is let go: {out}"
    );
    let sleep: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 sends nothing; it asks whether the sleep is still there.
    let alive = unsafe { libc::kill(sleep, 0) } == 0;
    assert!(alive, "let go, not ended: its processes run on");
    // SAFETY: the group the killed run's command was given, ended as `lt queue` says to.
    unsafe { libc::kill(-(group as i32), libc::SIGKILL) };
}

/// Finding (c): once the processes a gone run left have ended, its ticket is dead and goes.
#[test]
fn a_run_left_behind_frees_its_class_once_its_processes_end() {
    let p = project("");
    let pid_file = p.path().join("pid");
    let script = format!("sleep 306 & echo $! > '{}'; wait", pid_file.display());
    let mut lt = p
        .command(&["run", "--queue", "ci", "--quiet", "--", "sh", "-c", &script])
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    until("its ticket keeps its command's group", || {
        tickets(&p, None).iter().any(|t| t.pgid.is_some()) && pid_file.exists()
    });
    let group = tickets(&p, None)[0].pgid.unwrap();
    lt.kill().unwrap();
    lt.wait().unwrap();
    assert_eq!(tickets(&p, None).len(), 1);
    // SAFETY: the group the killed run's command was given.
    unsafe { libc::kill(-(group as i32), libc::SIGKILL) };
    until("the group is gone", || tickets(&p, None).is_empty());
}

/// A run that leaves the queue without running keeps one `left` line among the start lines,
/// with its kind, class, group, why and how long it waited: `leave` where `lt queue leave`
/// took it out (exit 79), `gave-up` where `max_wait` passed with `then = "fail"` (exit 75).
#[test]
fn a_run_that_leaves_without_running_keeps_a_left_line() {
    let p = allowed("");
    let _holder = hold(&p, None, "heavy", "checks");
    let waiter = start(&p, &["run", "--queue", "ci", "--", "echo", "L-RAN"], &[]);
    waiter.queued("the waiter's first word");
    p.ok(&["queue", "leave"]);
    let (code, _, err) = finish(waiter);
    assert_eq!(code, linear_time::queue::TAKEN_OUT, "{err}");
    let o = p.run(
        &[
            "run",
            "--queue",
            "--max-wait",
            "0.3 s",
            "--then",
            "fail",
            "ci",
            "--",
            "echo",
            "ran",
        ],
        None,
    );
    assert_eq!(o.code, 75, "{}", o.stderr);
    let left: Vec<_> = p
        .lines("starts")
        .into_iter()
        .filter(|l| l["event"] == "left")
        .collect();
    assert_eq!(left.len(), 2, "{left:?}");
    for (l, why) in left.iter().zip(["leave", "gave-up"]) {
        assert_eq!(l["why"], why, "{l}");
        assert_eq!(l["kind"], "ci", "{l}");
        assert!(
            l["class"].is_string() && l["waited_minutes"].is_number(),
            "{l}"
        );
        assert!(l["t"].is_number(), "{l}");
        assert!(l.get("held").is_none(), "not a held run: {l}");
    }
}

/// The class `lt config --for` says a queued run of `kind` would go in, from `dir`.
fn class_for(p: &Project, dir: &std::path::Path, kind: &str) -> String {
    let o = p.run_at(
        dir,
        &[
            "config", "--for", "--", "lt", "run", kind, "--queue", "--", "true",
        ],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    o.stdout
        .lines()
        .find(|l| l.starts_with("class"))
        .unwrap_or_else(|| panic!("no class line: {}", o.stdout))
        .to_string()
}

/// A class set by a project's file that is not allowed: `many`, for `ci`, eight at once.
const MANY: &str = "[time]\nzone = \"UTC\"\n[queue.classes.many]\nkinds = [\"ci\"]\nat_once = 8\n";

/// The user's own file, written.
fn users(p: &Project, text: &str) {
    let dir = p.path().join(".user-config/linear-time");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.toml"), text).unwrap();
}

/// One rule for classes: a project's file not allowed sets no class, whatever the user's own
/// levels set: none, another class, or the same class. Every key of its classes is held back
/// until `lt allow`, and said; allowed, its classes apply.
#[test]
fn a_class_from_a_file_not_allowed_waits_for_allow_whatever_the_users_levels_set() {
    for user in [
        None,
        Some("[queue.classes.slow]\nkinds = [\"build\"]\nat_once = 1\n"),
        Some("[queue.classes.many]\nkinds = [\"x\"]\nat_once = 1\n"),
    ] {
        let p = Project::new(Some(MANY));
        if let Some(u) = user {
            users(&p, u);
        }
        let class = class_for(&p, &p.path(), "ci");
        assert!(!class.contains("many"), "{user:?}: {class}");
        let config = p.ok(&["config"]);
        for key in ["queue.classes.many.kinds", "queue.classes.many.at_once"] {
            assert!(
                config.contains(&format!("held back until `lt allow`: {key} =")),
                "{user:?}: {key}: {config}"
            );
        }
        p.ok(&["allow", "--yes"]);
        let class = class_for(&p, &p.path(), "ci");
        assert!(class.contains("many"), "{user:?}, allowed: {class}");
    }
}

/// A directory's own file is a project's file too: its classes, not allowed, class no run.
#[test]
fn a_class_from_a_directorys_file_not_allowed_waits_for_allow() {
    let p = Project::new(Some("[time]\nzone = \"UTC\"\n"));
    p.ok(&["allow", "--yes"]);
    let sub = p.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(
        sub.join("linear-time.toml"),
        "[queue.classes.many]\nkinds = [\"ci\"]\nat_once = 8\n",
    )
    .unwrap();
    let class = class_for(&p, &sub, "ci");
    assert!(!class.contains("many"), "{class}");
}

/// A run queued while classes of a file not allowed are held back says so once, on standard
/// error, naming the file and `lt allow`: whoever finds runs no longer classed after an upgrade
/// learns why at the first run. Allowed, it says nothing of it.
#[test]
fn a_queued_run_says_once_that_classes_wait_for_allow() {
    let p = Project::new(Some(&format!(
        "{MANY}[queue.classes.other]\nkinds = [\"y\"]\nat_once = 2\n"
    )));
    let file = p.path().join("linear-time.toml").display().to_string();
    let o = p.run(&["run", "ci", "--queue", "--", "true"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let said: Vec<&str> = o
        .stderr
        .lines()
        .filter(|l| l.contains("classes") && l.contains("lt allow"))
        .collect();
    assert_eq!(said.len(), 1, "once: {}", o.stderr);
    assert!(said[0].contains(&file), "{}", said[0]);
    let o = p.run(&["run", "ci", "--", "true"], None);
    assert!(
        !o.stderr.contains("lt allow"),
        "a run not queued is not told: {}",
        o.stderr
    );
    p.ok(&["allow", "--yes"]);
    let o = p.run(&["run", "ci", "--queue", "--", "true"], None);
    assert!(!o.stderr.contains("lt allow"), "{}", o.stderr);
}

/// The notice is quiet where the run is: `--quiet` silences it, and a shim prints it only where
/// its `say` is not `none` (a tool may read its child's standard error). So that it is found,
/// `lt queue` says it in one line and `lt doctor` warns of each class key held back.
#[test]
fn classes_held_back_are_said_where_a_run_is_not_quiet_and_by_queue_and_doctor() {
    let p = Project::new(Some(MANY));
    let file = p.path().join("linear-time.toml").display().to_string();
    let o = p.run(&["run", "ci", "--queue", "--quiet", "--", "true"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(!o.stderr.contains("lt allow"), "--quiet: {}", o.stderr);
    common::programs(&p.path(), &[("tool", "echo ran")]);
    p.ok(&["shims", "add", "tool", "--kind", "ci"]);
    let shims = p.path().join("linear-time.shims.toml");
    let text = std::fs::read_to_string(&shims)
        .unwrap()
        .replace("[shims.tool]\n", "[shims.tool]\nqueue = true\n");
    std::fs::write(&shims, text).unwrap();
    p.ok(&["shims", "install"]);
    let mut c = p.program("tool");
    c.env(
        "PATH",
        format!(
            "{}:{}:/usr/bin:/bin",
            p.shims_dir().display(),
            p.path().join("bin").display()
        ),
    );
    let o = c.output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(String::from_utf8_lossy(&o.stdout).contains("ran"));
    assert!(!err.contains("lt allow"), "a shim saying none: {err}");
    let listing = p.ok(&["queue"]);
    assert!(
        listing.contains(&file) && listing.contains("lt allow"),
        "{listing}"
    );
    let doctor = p.ok(&["doctor", "--only", "trust.held"]);
    assert!(doctor.contains("queue.classes.many.kinds"), "{doctor}");
}

/// A user's own class `beside` a class only a file not allowed defines: that entry is passed
/// over and said where held-back classes are said, naming the user's file and the project's;
/// every command still runs (1.0 ran it). A `beside` naming a class no file defines is refused,
/// naming the file it is written in.
#[test]
fn beside_a_class_held_back_is_passed_over_and_beside_none_is_refused_where_written() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[queue.classes.mine]\nkinds = [\"ci\"]\n",
    ));
    users(
        &p,
        "[queue.classes.heavy]\nkinds = [\"build\"]\nbeside = { mine = {} }\n",
    );
    let user = p.path().join(".user-config/linear-time/config.toml");
    let project = p.path().join("linear-time.toml");
    let o = p.run(&["run", "build", "--queue", "--", "true"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let listing = p.ok(&["queue"]);
    assert!(
        listing.contains("beside")
            && listing.contains(&user.display().to_string())
            && listing.contains(&project.display().to_string()),
        "{listing}"
    );
    users(
        &p,
        "[queue.classes.heavy]\nkinds = [\"build\"]\nbeside = { nowhere = {} }\n",
    );
    let o = p.run(&["queue"], None);
    assert_ne!(o.code, 0);
    assert!(
        o.stderr.contains(&user.display().to_string()) && o.stderr.contains("nowhere"),
        "{}",
        o.stderr
    );
}

/// The notice is said once a file and its content (a mark in the user's state), so a person who
/// read the file and chose not to allow it is not told at every run; changed, it is said again.
/// `lt queue` says it every time, in its JSON too.
#[test]
fn the_notice_is_said_once_a_file_and_content_and_lt_queue_says_it_each_time() {
    let p = Project::new(Some(MANY));
    let told = |p: &Project| {
        let o = p.run(&["run", "ci", "--queue", "--", "true"], None);
        assert_eq!(o.code, 0, "{}", o.stderr);
        o.stderr.contains("wait for `lt allow`")
    };
    assert!(told(&p), "the first run is told");
    assert!(!told(&p), "the second is not");
    p.write("linear-time.toml", &format!("{MANY}# changed\n"));
    assert!(told(&p), "a changed file is told again");
    assert!(!told(&p));
    for _ in 0..2 {
        assert!(p.ok(&["queue"]).contains("wait for `lt allow`"));
        let json = p.ok(&["queue", "--json"]);
        assert!(json.contains("classes_held"), "{json}");
    }
}

/// A class named on the command line that only a file not allowed defines is said to wait for
/// `lt allow`, naming the file, not taken for a misspelling. (It is not a class meanwhile: the
/// classes such a file set are taken out whole, so the name finds none.)
#[test]
fn a_class_named_that_waits_for_allow_is_said_so() {
    let p = Project::new(Some(MANY));
    let file = p.path().join("linear-time.toml").display().to_string();
    let o = p.run(&["run", "ci", "--queue=many", "--", "true"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stderr.contains("the class many waits for `lt allow`") && o.stderr.contains(&file),
        "{}",
        o.stderr
    );
    assert!(!o.stderr.contains("no class \"many\""), "{}", o.stderr);
}
