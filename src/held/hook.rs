// SPDX-License-Identifier: MIT OR Apache-2.0
//! `[queue.held] on_end`: a program run once after each attempt of a held run ends, by whatever
//! writes that end: the run's starter (`ended`, or `stopped` where a `cancel --running` came
//! first), a drain that ends a run whose starter is gone (`lost`), a starter that finds the run's
//! directory gone or leading outside (`left`), and a `cancel --running` that stopped the run's
//! group itself, its starter gone (`stopped`). Never for a `left` that keeps the run held: nothing
//! is over for its asker.
//!
//! **Words, never a shell:** its program and arguments as given, each placeholder filled as text
//! (`queue::on_end`), none read again, and none able to begin an argument with `-`. It runs in
//! the checkout's root, with the environment the held run got and `LINEAR_TIME_DEPTH=1`, in a
//! session of its own, its input empty; whoever starts it waits for it at most a minute, then
//! stops its group as a run is stopped. **Nothing of the run changes by it:** its words go to
//! `hook.log` in the run's directory, its exit to a mark (`marks.jsonl`, `"mark": "hook"`), and
//! a failure is said. **Its processes end with it:** once its own process has exited, or its
//! limit has passed, its group is stopped as a run's is, and what it left going is said. **No
//! hook from a hook:** one is started with `LINEAR_TIME_HOOK` naming its run, and whoever finds
//! that set runs none, and says so on its mark: a drain inside a timed run runs its hooks.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::Entry;
use crate::config::Config;
use crate::fsutil;

/// How long a hook is waited for before it is stopped.
const LIMIT: Duration = Duration::from_secs(60);
/// The hook's words, in the run's directory.
pub const LOG: &str = "hook.log";

/// How an attempt ended, as the hook is told: its state's word and its exit, where it has one.
pub struct End<'a> {
    pub state: &'a str,
    pub exit: Option<i64>,
}

/// lt's own variable a hook is started with: the number of the held run it is for.
pub const ENV_HOOK: &str = "LINEAR_TIME_HOOK";

/// The held run whose hook this lt runs inside, where it does (`LINEAR_TIME_HOOK`): then it runs
/// no hook of its own.
fn inside_hook() -> Option<String> {
    crate::own_var(ENV_HOOK)
}

/// The file not allowed whose `on_end` waits for `lt allow`, where one does.
pub fn held_back(c: &Config) -> Option<&Path> {
    c.levels
        .held
        .iter()
        .find(|h| h.key == "queue.held.on_end")
        .map(|h| h.path.as_path())
}

/// What is said of a held-back `on_end`.
pub fn held_back_words(file: &Path) -> String {
    format!(
        "[queue.held] on_end in {} waits for `lt allow`: no held run's end runs it until then",
        file.display()
    )
}

/// `on_end` run for the attempt `k` of `e`, which ended as `end`, where it is set and this lt
/// is not nested; its exit kept on a mark, a failure said. Never fails: nothing of the run
/// changes by it.
pub fn on_end(c: &Config, state: &Path, e: &Entry, k: Option<u64>, end: &End) {
    if let Some(f) = held_back(c) {
        eprintln!("lt: {}", held_back_words(f));
    }
    let Some(words) = &c.queue.held_on_end else {
        return;
    };
    let Ok(dir) = super::run_dir(&super::dir_in(state), e.run.id) else {
        return;
    };
    let report = dir.join("report.md");
    let values = [
        ("id", e.run.id.to_string()),
        ("asker", e.run.asker.clone().unwrap_or_default()),
        ("exit", end.exit.map(|x| x.to_string()).unwrap_or_default()),
        ("state", end.state.to_string()),
        (
            "report",
            if report.is_file() {
                report.display().to_string()
            } else {
                String::new()
            },
        ),
    ];
    let now = c.clock().map_or(0.0, |clock| clock.epoch());
    let mut mark = json!({"mark": "hook", "t": now, "attempt": k, "hook": "on_end",
        "exit": Value::Null, "stopped": false});
    let argv = match inside_hook() {
        Some(hooked) => Err(format!(
            "this end was written from inside #{}'s on_end ({ENV_HOOK}), and a hook starts no hook",
            hooked.trim_start_matches('#')
        )),
        None => crate::queue::on_end::filled(words, &values),
    };
    match argv {
        Err(why) => mark["error"] = json!(why),
        Ok(argv) => match run(c, state, e, &dir, &argv) {
            Ok(r) => {
                mark["exit"] = json!(r.exit);
                mark["stopped"] = json!(r.stopped);
                mark["left_going"] = json!(r.left_going);
                if r.unjudged {
                    mark["group"] = json!(
                        "its leader's start could not be read: its group was not judged, and nothing was signalled after it ended"
                    );
                }
            }
            Err(why) => mark["error"] = json!(why),
        },
    }
    let _ = super::marks::append_value(state, e.run.id, &mark);
    if let Some(w) = failure(&mark) {
        eprintln!("lt: {}'s {w}", e.tag());
    }
}

/// What came of a hook: its exit (None where it was stopped), whether it was stopped at its
/// limit, and whether it left processes going, which were stopped.
struct Ran {
    exit: Option<i64>,
    stopped: bool,
    left_going: bool,
    /// Its leader's start could not be read (it ended first), so its group, once the leader was
    /// reaped, was not taken for its, and nothing was signalled.
    unjudged: bool,
}

/// The hook started and waited for, and its group stopped once it has exited or its limit has
/// passed.
fn run(
    c: &Config,
    state: &Path,
    e: &Entry,
    dir: &Path,
    argv: &[String],
) -> std::result::Result<Ran, String> {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    let log = dir.join(LOG);
    let _ = fsutil::cut_to_tail(&log, super::wait::LOG_MAX, super::wait::LOG_MAX / 4);
    let _ = fsutil::append_line(
        &log,
        &format!(
            "--- on_end, attempt {}, {}",
            super::marks::outcome_attempt(&e.events)
                .map_or_else(|| "none".into(), |k| k.to_string()),
            c.clock()
                .map(|k| k.show(k.epoch(), None))
                .unwrap_or_default()
        ),
    );
    let out = fsutil::open_append(&log).map_err(|x| x.to_string())?;
    let err = out.try_clone().map_err(|x| x.to_string())?;
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(&c.root)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    for (k, v) in super::env_for(&e.run, Some(&state.join("shims"))) {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    cmd.env("LINEAR_TIME_DEPTH", "1")
        .env(ENV_HOOK, e.run.id.to_string());
    // SAFETY: setsid is safe between fork and exec, and touches the child alone.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|x| format!("{} could not be started: {x}", argv[0]))?;
    let limit = crate::test_var("LT_TEST_HOOK_LIMIT")
        .and_then(|v| v.to_str().and_then(|s| s.parse::<u64>().ok()))
        .map_or(LIMIT, Duration::from_secs);
    let group = i64::from(child.id());
    let leader = fsutil::process_started(child.id());
    let grace = Duration::from_secs_f64(c.stop_grace.max(0.0));
    if let Some(s) = wait_for(&mut child, limit) {
        // Exited, and reaped: whatever of its group is left (provably its: the group's id is
        // given to no other while it has a member, and a process that took the id since has
        // another start) is stopped, and said.
        let left_going = leader.is_some() && fsutil::group_lives(group, leader);
        if left_going {
            stop_group(group, leader, grace);
        }
        return Ok(Ran {
            exit: Some(i64::from(
                s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
            )),
            stopped: false,
            left_going,
            unjudged: leader.is_none(),
        });
    }
    // Past its limit: its group stopped as a run's is, TERM and then KILL, the leader not yet
    // reaped, so the id is still the group's.
    signal(group, libc::SIGTERM);
    if wait_for(&mut child, grace).is_none() {
        signal(group, libc::SIGKILL);
    }
    let _ = child.wait();
    if leader.is_some() {
        stop_group(group, leader, grace);
    }
    Ok(Ran {
        exit: None,
        stopped: true,
        left_going: false,
        unjudged: leader.is_none(),
    })
}

/// A signal to the hook's group.
fn signal(group: i64, sig: libc::c_int) {
    if let Ok(g) = libc::pid_t::try_from(group)
        && g > 1
    {
        // SAFETY: killpg signals the hook's own group alone: it was started as its leader in a
        // session of its own, and the id is still the group's (its leader unreaped, or a member
        // left, as `group_lives` judged it).
        unsafe { libc::killpg(g, sig) };
    }
}

/// What is left of the hook's group stopped: TERM, then KILL after `grace`, while it lives.
fn stop_group(group: i64, leader: Option<u64>, grace: Duration) {
    if !fsutil::group_lives(group, leader) {
        return;
    }
    signal(group, libc::SIGTERM);
    let deadline = Instant::now() + grace;
    while fsutil::group_lives(group, leader) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    if fsutil::group_lives(group, leader) {
        signal(group, libc::SIGKILL);
    }
}

/// The child's end, waited for `limit` at most.
fn wait_for(child: &mut std::process::Child, limit: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + limit;
    loop {
        if let Ok(Some(s)) = child.try_wait() {
            return Some(s);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// What is said of a hook's mark that did not go well: not run, stopped, or a failing exit.
fn failure(mark: &Value) -> Option<String> {
    if let Some(why) = mark["error"].as_str() {
        return Some(format!("on_end was not run: {why}"));
    }
    if mark["stopped"] == true {
        return Some(format!(
            "on_end ran past its limit and was stopped (its words in {LOG})"
        ));
    }
    let exit = mark["exit"]
        .as_i64()
        .filter(|x| *x != 0)
        .map(|x| format!("on_end exited {x}"));
    let left = (mark["left_going"] == true)
        .then(|| "on_end left processes going, which were stopped".to_string());
    match (exit, left) {
        (None, None) => None,
        (a, b) => Some(format!(
            "{} (its words in {LOG})",
            a.into_iter().chain(b).collect::<Vec<_>>().join("; ")
        )),
    }
}

/// The latest hook mark of `e` that `of` takes.
fn latest(state: &Path, e: &Entry, of: impl Fn(&Value) -> bool) -> Option<Value> {
    super::marks::raw(state, e.run.id)
        .into_iter()
        .rev()
        .find(|m| m["mark"] == "hook" && of(m))
}

/// What a drain says of the hook of the attempt that just ended, where it did not go well (its
/// starter's words went to the run's log).
pub fn said_after(state: &Path, e: &Entry) -> Option<String> {
    let k = super::marks::outcome_attempt(&e.events);
    latest(state, e, |m| m["attempt"].as_u64() == k)
        .as_ref()
        .and_then(failure)
        .map(|w| format!("{}'s {w}", e.tag()))
}

/// What `show` says of the latest hook: `on_end: exit 0`, or how it failed.
pub fn show_line(state: &Path, e: &Entry) -> Option<String> {
    let m = latest(state, e, |_| true)?;
    Some(if let Some(why) = m["error"].as_str() {
        format!("on_end: not run: {why}")
    } else if m["stopped"] == true {
        format!("on_end: stopped past its limit ({LOG})")
    } else {
        let left = if m["left_going"] == true {
            "; what it left going was stopped"
        } else {
            ""
        };
        match m["exit"].as_i64() {
            Some(0) if left.is_empty() => "on_end: exit 0".to_string(),
            Some(x) => format!("on_end: exit {x}{left} ({LOG})"),
            None => format!("on_end: no exit{left} ({LOG})"),
        }
    })
}

/// `lt doctor`'s word on `on_end`: a program it cannot find (an absolute path that is no
/// runnable file, or a bare name in no absolute `PATH` directory, past lt's shims). A path
/// relative to the root is not looked at here.
pub fn doctor(id: &'static str, c: &Config) -> Vec<crate::doctor::Finding> {
    use std::os::unix::fs::PermissionsExt;
    let Some(program) = c.queue.held_on_end.as_ref().and_then(|w| w.first()) else {
        return vec![];
    };
    let runnable = |m: std::io::Result<std::fs::Metadata>| {
        m.is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    let found = if program.starts_with('/') {
        runnable(std::fs::metadata(program))
    } else if program.contains('/') {
        true
    } else {
        let lt = crate::shims::lt_exe().unwrap_or_default();
        std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .filter(|d| d.is_absolute())
            .filter_map(|d| std::fs::read_dir(d).ok())
            .flat_map(Iterator::flatten)
            .filter(|f| f.file_name().to_str() == Some(program.as_str()))
            .any(|f| {
                runnable(std::fs::metadata(f.path())) && !crate::shims::is_shim(&f.path(), &lt)
            })
    };
    if found {
        return vec![];
    }
    vec![
        crate::doctor::Finding::warn(
            id,
            format!(
                "[queue.held] on_end's program {program:?} is not found on this lt's PATH (a held run's hook is looked for on the PATH the run was held with, its shims first)"
            ),
            "each held run's end tries to run it, and says where it could not be started",
        )
        .fix("put the program on PATH, or name it by its absolute path"),
    ]
}
