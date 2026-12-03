// SPDX-License-Identifier: MIT OR Apache-2.0
//! A run: `lt run`'s path, and the world outside it (the child's signals, its CPU time, the machine's load and spec).

use super::background;
use std::process::Command;
use std::sync::atomic::{AtomicI32, Ordering};

use serde_json::{Value, json};

use super::{Leave, Plan, Speech, Timer, path_marks, round1, round2, tidy_paths};
use crate::clock::duration;
use crate::fsutil::{self, git};

impl Timer {
    /// Run a command, timed; its exit status. Nothing here stops it running or changes how it exits.
    pub fn run(
        &mut self,
        kind: Option<&str>,
        command: &[String],
        units: Option<f64>,
        note: Option<&str>,
        speech: Speech,
    ) -> i32 {
        self.run_kept_over(kind, command, units, note, speech, None)
    }

    /// As `run`, with the shortest run kept (where it names no kind) set for this run alone.
    #[expect(
        clippy::too_many_lines,
        reason = "a run from its start to its kept line: the child, its signals and its end share one process's state"
    )]
    pub fn run_kept_over(
        &mut self,
        kind: Option<&str>,
        command: &[String],
        units: Option<f64>,
        note: Option<&str>,
        speech: Speech,
        min_seconds: Option<f64>,
    ) -> i32 {
        let quiet = speech == Speech::Quiet;
        // A record made with the public fake clock holds its time, not the run's.
        if let Some(at) = crate::clock::faked()
            && !quiet
        {
            speak(
                false,
                &format!(
                    "lt run: {} is set ({at}): the clock is faked, and this run's record is written with that time",
                    crate::clock::FAKE
                ),
            );
        }
        let depth: u32 = crate::own_var("LINEAR_TIME_DEPTH")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let id = fsutil::unique();
        // As asked, kept where its class's `defer` holds it in place of running.
        #[cfg(feature = "held")]
        let asked = (kind, note);
        let ask = std::mem::take(&mut self.queue_ask);
        // Asked to wait its turn (a flag, or its shim's key) where it never does: inside a run.
        let queue_asked = depth > 0
            && ask
                .sel
                .as_ref()
                .is_some_and(|s| *s != crate::queue::Sel::Off);
        let Plan {
            shown,
            sig,
            family,
            kind,
            label,
            note,
            estimate: e,
            mut queue,
            background,
            ..
        } = self.plan(kind, command, units, note, ask, depth);
        let kind = kind.as_deref();
        // Its ticket names the run and its checkout, so `lt await` finds it while it waits.
        if let Some(crate::queue::Prep::Queued(p)) = &mut queue {
            p.me.run = Some(id.clone());
            p.me.root = Some(
                crate::state::real_root(&self.config.root)
                    .display()
                    .to_string(),
            );
        }
        // What a run that leaves without running keeps of itself (its `left` line).
        let waiting = match &queue {
            Some(crate::queue::Prep::Queued(p)) => {
                Some((p.class.clone(), p.me.group.clone(), self.clock.epoch()))
            }
            _ => None,
        };
        // Classed without the classes of a project's file not allowed: said once, so a run no
        // longer classed as it was (1.0 applied such a class where no farther level set one)
        // says why at its first run, not only in `lt config`.
        // Only where the run speaks: never with `--quiet`, nor from a shim whose `say` is `none`
        // (a tool may read its child's standard error); `lt queue` and `lt doctor` say it too.
        let speaks = !matches!(
            speech,
            Speech::Quiet
                | Speech::Stderr {
                    before: false,
                    after: false
                }
        );
        #[cfg(feature = "held")]
        if let Some(crate::queue::Prep::Queued(p)) = &queue
            && let Some(code) = crate::held::defer::at_start(
                &self.config,
                &self.clock,
                p,
                &std::mem::take(&mut self.defer),
                &crate::held::defer::Run {
                    id: &id,
                    kind: asked.0,
                    argv: command,
                    units,
                    note: asked.1,
                },
                speaks,
            )
        {
            return code;
        }
        if queue_asked && speaks && nested_not_yet_said(&self.config) {
            speak(
                false,
                &format!(
                    "lt: {label} does not wait its turn: it is inside another timed run, and a run inside one never queues (it could wait on the run it is inside); it runs now, timed and kept (said once inside that run)"
                ),
            );
        }
        if waiting.is_some()
            && speaks
            && let Some(words) = crate::levels::classes_held(&self.config.levels)
            && classes_not_yet_said(&self.config)
        {
            speak(
                false,
                &format!("lt: {words}, so this run is classed without them"),
            );
        }
        let held = std::mem::take(&mut self.held);
        let turn = match queue.map(|p| crate::queue::turn_prepared(p, &self.clock, false)) {
            Some(crate::queue::Outcome::Refused(code)) => {
                let why = match code {
                    crate::queue::TAKEN_OUT => Some(
                        self.starter
                            .taken_out
                            .as_mut()
                            .and_then(|f| f())
                            .unwrap_or("leave"),
                    ),
                    crate::queue::GAVE_UP => Some("gave-up"),
                    _ => None,
                };
                if let Some(why) = why {
                    self.starter.left = Some(Leave {
                        why,
                        code,
                        error: None,
                    });
                }
                if let (Some(why), Some((class, group, since))) = (why, waiting) {
                    let now = self.clock.epoch();
                    let mut left = json!({"event": "left", "id": id, "kind": label, "class": class, "group": group,
                        "why": why, "waited_minutes": round2((now - since) / 60.0), "t": round1(now)});
                    if let Some(o) = left.as_object_mut() {
                        o.extend(held.clone());
                    }
                    let _ = self.append(&left, "starts");
                }
                return code;
            }
            Some(crate::queue::Outcome::Go(t)) => Some(t),
            Some(crate::queue::Outcome::NotQueued) | None => None,
        };
        // Its turn come, a held run's starter has the last word before the command starts.
        if let Some(mut before) = self.starter.before.take()
            && let Some(leave) = before(
                // The estimate it keeps is the one its window's plan takes: none where it would
                // rest on one other call alone.
                e.as_ref().filter(|e| {
                    !e.borrowed
                        .as_ref()
                        .is_some_and(super::Borrowed::too_thin_to_plan_by)
                }),
            )
        {
            let now = self.clock.epoch();
            let (class, group, since) = match waiting {
                Some((class, group, since)) => (json!(class), group, since),
                None => (Value::Null, None, now),
            };
            let mut left = json!({"event": "left", "id": id, "kind": label, "class": class, "group": group,
                "why": leave.why, "waited_minutes": round2((now - since) / 60.0), "t": round1(now)});
            if let Some(o) = left.as_object_mut() {
                o.extend(held.clone());
            }
            let _ = self.append(&left, "starts");
            drop(turn);
            let code = leave.code;
            self.starter.left = Some(leave);
            return code;
        }
        // Its first line says a run is at the background's priority.
        let said_as = if background {
            format!("{label} (background)")
        } else {
            label.clone()
        };
        match speech {
            Speech::Stdout => speak(
                true,
                &format!("{} (run {id})", self.say(&said_as, e.as_ref())),
            ),
            Speech::Stderr { before: true, .. } => speak(
                false,
                &format!("{} (run {id})", self.say(&said_as, e.as_ref())),
            ),
            _ => {}
        }
        let seen = self.features(&shown, &sig, kind);
        let machine = self.machine();
        // The user's state for the checkout made (its record asks git once) before the clock
        // starts, so none of lt's own work is counted as the command's; a failure here is
        // said when the start line is not kept.
        let _ = crate::state::ensure(&self.config.root);
        // Its time is from now: neither a wait nor lt's own reading of the tree is part of how
        // long it took, and `t1 - t0` is the `minutes` kept.
        let t0 = self.clock.epoch();
        let began = std::time::Instant::now();
        let mut start = json!({"event": "start", "id": id, "kind": label, "sig": sig, "pid": std::process::id(),
                           "pid_start": fsutil::process_started(std::process::id()), "host": fsutil::hostname(), "t0": round1(t0), "estimated": e.as_ref().map(|e| e.minutes), "machine": machine});
        // Where it waited its turn: its class, group and tier (what `lt config --for` foretold)
        // and how long it waited, on its start line and its run line alike.
        let queued: Vec<(&str, Value)> = turn.as_ref().map_or_else(Vec::new, |t| {
            let mut q = vec![("class", json!(t.class))];
            if let Some(g) = &t.group {
                q.push(("group", json!(g)));
            }
            if !t.tier.is_empty() {
                q.push(("tier", json!(t.tier)));
            }
            q.push(("wait_minutes", json!(t.wait_minutes)));
            q
        });
        // Background as asked, where the platform has the class (whether the child's own call
        // held is known only once it has started, and is what its run line keeps).
        let can = background && background::available().is_ok();
        if let Some(o) = start.as_object_mut() {
            o.extend(held.clone());
            o.extend(queued.iter().map(|(k, v)| ((*k).to_string(), v.clone())));
            if can {
                o.insert("background".into(), json!(true));
            }
        }
        if let Err(why) = self.append(&start, "starts")
            && !quiet
        {
            speak(false, &format!("lt run: the start not kept ({why})"));
        }
        // The command is told how deep in timed runs it is; lt's own environment is left as
        // it is.
        // A held run's own environment first, then the queue's variables for its turn.
        let mut env: Vec<(String, Option<String>)> = std::mem::take(&mut self.starter.env);
        env.extend(
            turn.as_ref()
                .map(|t| t.env.clone())
                .unwrap_or_default()
                .into_iter()
                .map(|(k, v)| (k, Some(v))),
        );
        env.push(("LINEAR_TIME_DEPTH".into(), Some((depth + 1).to_string())));
        // The children's processor time so far is lt's own (git, sysctl): taken off.
        let cpu_before = child_cpu_minutes();
        let grace = self.config.stop_grace;
        let mut told = self.starter.group.take();
        let mut group_of = |group: i32| {
            // The command's group kept beside its start, so what reads the runs in flight can
            // name what is left of one whose lt is gone (killed, so it could forward nothing).
            let leader = u32::try_from(group).ok().and_then(fsutil::process_started);
            let _ = self.append(
                &json!({"event": "group", "id": id, "pgid": group, "pgid_start": leader}),
                "starts",
            );
            // And in its ticket, so the queue holds its class while what it left still runs.
            if let Some(t) = &turn {
                t.keep_group(i64::from(group), leader);
            }
            if let Some(tell) = told.as_mut() {
                tell(group, leader);
            }
        };
        let mut lowered = can;
        let code = run_bare_with(command, &env, grace, &mut lowered, &mut group_of);
        if background && !lowered && !quiet {
            speak(
                false,
                &format!(
                    "lt run: not at the background's priority ({}): it ran at the usual one, and is kept so",
                    background::available()
                        .err()
                        .unwrap_or("the platform refused it")
                ),
            );
        }
        let cpu = (child_cpu_minutes() - cpu_before).max(0.0);
        drop(turn);
        let minutes = (began.elapsed().as_secs_f64() / 60.0 * 1000.0).round() / 1000.0;
        if kind.is_some() || minutes * 60.0 >= min_seconds.unwrap_or(self.config.min_seconds) {
            let t1 = if self.clock.is_fixed() {
                t0 + minutes * 60.0
            } else {
                self.clock.epoch()
            };
            let cwd = std::env::current_dir().unwrap_or_default();
            let mut rec = json!({"id": id, "kind": label, "units": units, "minutes": minutes, "exit": code,
                "estimated": e.as_ref().map(|e| e.minutes), "t0": round1(t0), "t1": round1(t1),
                "start": self.clock.show(t0, Some(crate::clock::Form::Iso)), "cwd": fsutil::relative(&cwd, &self.config.root),
                "commit": git(&cwd, &["rev-parse", "--short=10", "HEAD"]), "note": note, "sig": sig, "family": family,
                "nested": depth, "machine": machine, "cpu_minutes": round2(cpu)});
            if let Some(obj) = rec.as_object_mut() {
                if self.config.log.has(crate::config::Feature::Call) && self.config.log.argv > 0 {
                    let marks = path_marks(&self.config.root, fsutil::home().as_deref());
                    let argv: Vec<String> = shown
                        .iter()
                        .take(self.config.log.argv)
                        .map(|w| tidy_paths(w, &marks))
                        .map(|w| {
                            if w.chars().count() <= 80 {
                                w.clone()
                            } else {
                                format!("{}...", w.chars().take(77).collect::<String>())
                            }
                        })
                        .collect();
                    obj.insert("argv".into(), json!(argv));
                }
                obj.extend(seen);
                obj.extend(held);
                obj.extend(queued.into_iter().map(|(k, v)| (k.to_string(), v)));
                if lowered {
                    obj.insert("background".into(), json!(true));
                }
            }
            match self.append(&rec, "runs") {
                Err(why) if !quiet => speak(false, &format!("lt run: not kept ({why})")),
                Err(_) => {}
                Ok(()) => {
                    // Its end beside its start too, with its exit: what `lt await` reads.
                    let _ = self.append(
                        &json!({"event": "end", "id": id, "exit": code, "t1": round1(t1)}),
                        "starts",
                    );
                    self.after_kept(quiet);
                    if !matches!(speech, Speech::Stderr { .. }) {
                        self.records = None;
                        self.rebuild_if_due(false);
                    }
                }
            }
        } else if let Err(why) = self.append(
            &json!({"event": "end", "id": id, "exit": code, "t1": round1(self.clock.epoch())}),
            "starts",
        ) && !quiet
        {
            // Not kept for being short (under `min_seconds`): its start closed, so no reader takes it for a run
            // started and gone.
            speak(false, &format!("lt run: the start not closed ({why})"));
        }
        let after = matches!(speech, Speech::Stdout | Speech::Stderr { after: true, .. });
        if after {
            let was = e
                .as_ref()
                .map(|e| format!(" (expected {})", duration(e.minutes, false)))
                .unwrap_or_default();
            let line = format!(
                "{label}: took {}{was}, exit {code}, ended {} {}",
                duration(minutes, false),
                self.clock.show(self.clock.epoch(), None),
                self.clock.zone_name()
            );
            speak(speech == Speech::Stdout, &line);
        }
        code
    }
}

// ---------------------------------------------------------------------- the world outside

static CHILD: AtomicI32 = AtomicI32::new(0);
/// The command's own process group, where it was given one: a stop goes to it whole.
pub(super) static GROUP: AtomicI32 = AtomicI32::new(0);
/// The stop forwarded to the command, where one was: its group is swept after it ends.
static STOPPED: AtomicI32 = AtomicI32::new(0);
/// A signal that came while the command was being started, before its process number was
/// known: passed to it as soon as it is.
pub(super) static PENDING: AtomicI32 = AtomicI32::new(0);

extern "C" fn forward(sig: libc::c_int) {
    let pid = CHILD.load(Ordering::SeqCst);
    if pid > 0 {
        STOPPED.store(sig, Ordering::SeqCst);
        let group = GROUP.load(Ordering::SeqCst);
        let to = if group > 0 { -group } else { pid };
        // SAFETY: kill is safe to call from a signal handler.
        unsafe { libc::kill(to, sig) };
    } else {
        PENDING.store(sig, Ordering::SeqCst);
    }
}

/// A line of a timed run's own, to standard output or error. A run's lines never stop it: a
/// closed pipe or a full disk loses the line, and the command's exit status is still the
/// one `lt run` returns (`println!` would panic, and exit 101).
fn speak(to_stdout: bool, line: &str) {
    use std::io::Write;
    let _ = if to_stdout {
        writeln!(std::io::stdout(), "{line}")
    } else {
        writeln!(std::io::stderr(), "{line}")
    };
}

/// The command run with its output untouched; its exit status (128 + n for a signal n, 127 for
/// no such program, 126 for one that cannot be run). The signals that stop this process (a
/// timeout's, a session's kill, ^C) are passed to the command while it runs, and stop `lt`
/// again as before once it has ended.
pub fn run_bare(command: &[String]) -> i32 {
    run_bare_with(
        command,
        &[],
        crate::config::STOP_GRACE,
        &mut false,
        &mut |_| {},
    )
}

/// Whether this process is the terminal's foreground job: its standard input a terminal whose
/// foreground group is this process's. There the command stays in lt's group, so the terminal's
/// ^C and ^Z reach it as they reach lt, and an editor it opens has the terminal.
fn foreground() -> bool {
    // SAFETY: isatty, tcgetpgrp and getpgrp only read the process's and the terminal's state.
    unsafe { libc::isatty(0) == 1 && libc::tcgetpgrp(0) == libc::getpgrp() }
}

/// The mark in the checkout's state of what was last said at a run of classes held back.
const CLASSES_SAID: &str = "classes-said";

/// Where the runs whose nested runs were last told they do not queue are kept: each by its
/// process group and when that group's leader started, one a line, the newest last.
const NESTED_SAID: &str = "nested-said";

/// How many outer runs `nested-said` remembers: more than run at once in one checkout.
const NESTED_KEPT: usize = 16;

/// Whether a nested run asked to queue is the first inside its outer run to say it does not:
/// the outer run is known by the process group its command was given (lt gives it one of its own
/// off a terminal; at a terminal's foreground it is the job's), with when its leader started, so
/// a group number used again is another run. The last `NESTED_KEPT` outer runs told are kept in
/// the checkout's state, so runs going at once are each told once. Where the leader's start
/// cannot be read, nothing is kept and it is said each time: a group number alone could be
/// another run's later. A race may say it twice; it is never left unsaid.
fn nested_not_yet_said(c: &crate::config::Config) -> bool {
    // SAFETY: getpgrp only reads this process's group.
    let group = unsafe { libc::getpgrp() };
    let Some(started) = u32::try_from(group).ok().and_then(fsutil::process_started) else {
        return true;
    };
    let key = format!("{group}:{started}");
    let at = c.state_dir.join(NESTED_SAID);
    let text = std::fs::read_to_string(&at).unwrap_or_default();
    let mut kept: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    if kept.contains(&key.as_str()) {
        return false;
    }
    kept.push(&key);
    let from = kept.len().saturating_sub(NESTED_KEPT);
    let _ = fsutil::write_by_rename(&at, kept[from..].join("\n").as_bytes());
    true
}

/// Whether the classes held back now (their files, by path and content) are not yet said at a
/// run; marked said if so. Said once a file and content, as a moved checkout is: a person who
/// read the file and chose not to allow it is not told at every run (`lt queue`, `lt doctor` and
/// `lt config` say it each time).
fn classes_not_yet_said(c: &crate::config::Config) -> bool {
    let mut seen = String::new();
    for f in crate::levels::held_class_files(&c.levels) {
        let bytes = std::fs::read(&f).unwrap_or_default();
        seen.push_str(&format!(
            "{}\0{}\n",
            f.display(),
            fsutil::sha256_hex(&bytes)
        ));
    }
    let key = fsutil::sha256_hex(seen.as_bytes());
    let at = c.state_dir.join(CLASSES_SAID);
    if std::fs::read_to_string(&at).is_ok_and(|s| s.trim() == key) {
        return false;
    }
    let _ = fsutil::write_by_rename(&at, key.as_bytes());
    true
}

/// Whether a group may be signalled by `sweep`: never 1 or less (`kill(-1, ...)` reaches every
/// process the user has; 0, this process's own group) and never lt's own. lt's own callers pass
/// the group lt made for its child (the child's own pid), so never one of those; a caller with a
/// group read from a file is held to it all the same.
pub(crate) fn sweepable(group: i32) -> bool {
    // SAFETY: getpgrp only reads this process's group.
    group > 1 && group != unsafe { libc::getpgrp() }
}

/// After a stop: what is left of the command's group is stopped too, a SIGTERM
/// and then, past `grace` seconds, a SIGKILL. Never lt's own group, and only the group lt made.
pub(crate) fn sweep(group: i32, grace: f64) {
    if !sweepable(group) {
        return;
    }
    // SAFETY: kill with signal 0 sends nothing; it only asks whether any of the group is there.
    let there = || unsafe { libc::kill(-group, 0) } == 0;
    if !there() {
        return;
    }
    // SAFETY: kill sends a signal to the group lt made for its command.
    unsafe { libc::kill(-group, libc::SIGTERM) };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs_f64(grace);
    while there() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    if there() {
        // SAFETY: as above, past the grace.
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
}

/// As `run_bare`, with these variables set (or, None, unset) for the command (a held run's
/// own, a queue's `beside`), `grace`
/// seconds for a stopped run's processes (`[timer] stop_grace`), and `started` told the
/// command's own process group where it has one (to be kept with the run's start).
pub fn run_bare_with(
    command: &[String],
    env: &[(String, Option<String>)],
    grace: f64,
    background: &mut bool,
    started: &mut dyn FnMut(i32),
) -> i32 {
    use std::os::unix::process::CommandExt;
    use std::os::unix::process::ExitStatusExt;
    // The handlers go in before the command starts, so no signal falls between its start and
    // their being there (one that comes before its number is known waits in PENDING).
    // A handled signal goes back to its default in the child at exec, as POSIX has it.
    let before: Vec<(libc::c_int, libc::sighandler_t)> =
        [libc::SIGTERM, libc::SIGINT, libc::SIGHUP]
            .into_iter()
            .map(|sig| {
                // SAFETY: the handler only reads and writes atomics and calls kill, all safe
                // in a handler.
                let was = unsafe { libc::signal(sig, forward as *const () as libc::sighandler_t) };
                (sig, was)
            })
            .collect();
    // Put back as they were (ignored stays ignored) once the command has ended.
    let restore = || {
        for (sig, h) in &before {
            if *h != libc::SIG_ERR {
                // SAFETY: a handler this process had before, given back.
                unsafe { libc::signal(*sig, *h) };
            }
        }
    };
    // Away from a terminal's foreground (an agent's shell, CI, a script), the command has a
    // process group of its own, so a stop reaches all it started (a script's cargo, its rustc).
    let own_group = !foreground();
    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..]);
    for (k, v) in env {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    if own_group {
        cmd.process_group(0);
    }
    // At the background's priority, set in the child before its exec (`background`); whether it
    // held is read once the spawn has returned, and given back in `background`.
    let lowered = background::available()
        .is_ok()
        .then_some(())
        .filter(|()| *background)
        .map(|()| background::lower(&mut cmd));
    let spawned = cmd.spawn();
    *background = match lowered {
        Some((asked, writer)) => {
            drop(writer);
            spawned.is_ok() && asked.held()
        }
        None => false,
    };
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            if e.kind() == std::io::ErrorKind::NotFound {
                eprintln!("lt run: no such command: {}", command[0]);
            } else {
                eprintln!("lt run: cannot run {}: {e}", command[0]);
            }
            restore();
            // A signal meant to stop the run still stops it.
            let sig = PENDING.swap(0, Ordering::SeqCst);
            if sig != 0 {
                return 128 + sig;
            }
            return if e.kind() == std::io::ErrorKind::NotFound {
                127
            } else {
                126
            };
        }
    };
    let pid = child.id() as i32;
    if own_group {
        GROUP.store(pid, Ordering::SeqCst);
    }
    CHILD.store(pid, Ordering::SeqCst);
    let early = PENDING.swap(0, Ordering::SeqCst);
    if early != 0 {
        STOPPED.store(early, Ordering::SeqCst);
        // SAFETY: kill sends a signal to the child started above, or to its group.
        unsafe { libc::kill(if own_group { -pid } else { pid }, early) };
    }
    if own_group {
        started(pid);
    }
    let status = child.wait();
    CHILD.store(0, Ordering::SeqCst);
    let group = GROUP.swap(0, Ordering::SeqCst);
    if STOPPED.swap(0, Ordering::SeqCst) != 0 {
        sweep(group, grace);
    }
    restore();
    match status {
        Ok(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
        Err(e) => {
            eprintln!("lt run: lost the command: {e}");
            1
        }
    }
}

pub(crate) fn loadavg() -> Option<[f64; 3]> {
    let mut l = [0f64; 3];
    // SAFETY: the buffer holds the three numbers asked for.
    let n = unsafe { libc::getloadavg(l.as_mut_ptr(), 3) };
    (n == 3).then_some(l)
}

fn child_cpu_minutes() -> f64 {
    // SAFETY: getrusage fills the struct given; zeroed is a valid starting value.
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: getrusage writes into the struct it is given, which lives until the call returns.
    if unsafe { libc::getrusage(libc::RUSAGE_CHILDREN, &raw mut ru) } != 0 {
        return 0.0;
    }
    // `tv_usec` is an i32 on macOS and an i64 on Linux: `as` is the one cast that is right on
    // both (a lossless one on macOS, which pedantic would have written `f64::from`).
    #[allow(
        clippy::cast_lossless,
        reason = "lossless on macOS, and no `From<i64>` on Linux"
    )]
    let secs = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    (secs(ru.ru_utime) + secs(ru.ru_stime)) / 60.0
}

/// What this machine is: model, processor, cores, memory, system.
pub(super) fn machine_spec() -> Value {
    /// A string the system holds by this name, asked of it in this process: no `sysctl`
    /// program started at every shimmed call.
    #[cfg(target_os = "macos")]
    pub(super) fn sysctl(key: &str) -> String {
        let Ok(name) = std::ffi::CString::new(key) else {
            return String::new();
        };
        let mut len: libc::size_t = 0;
        // SAFETY: a null buffer asks only the length, written into `len`.
        let asked = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                std::ptr::null_mut(),
                &raw mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if asked != 0 || len == 0 {
            return String::new();
        }
        let mut buf = vec![0u8; len];
        // SAFETY: the buffer is `len` bytes long, as `len` says; the system writes no more.
        let got = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                &raw mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if got != 0 {
            return String::new();
        }
        buf.truncate(len);
        String::from_utf8_lossy(&buf)
            .trim_end_matches('\0')
            .trim()
            .to_string()
    }
    #[cfg(not(target_os = "macos"))]
    pub(super) fn sysctl(_key: &str) -> String {
        String::new()
    }
    fn first_line(path: &str) -> String {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| t.lines().next().map(|l| l.trim().to_string()))
            .unwrap_or_default()
    }
    let mac = cfg!(target_os = "macos");
    // SAFETY: sysconf only reads.
    let mem = unsafe {
        libc::sysconf(libc::_SC_PHYS_PAGES) as f64 * libc::sysconf(libc::_SC_PAGESIZE) as f64
    };
    let mut cpu = if mac {
        sysctl("machdep.cpu.brand_string")
    } else {
        String::new()
    };
    if cpu.is_empty() {
        cpu = std::fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|t| {
                t.lines()
                    .find(|l| l.starts_with("model name"))
                    .and_then(|l| l.split_once(':'))
                    .map(|(_, v)| v.trim().to_string())
            })
            .unwrap_or_default();
    }
    let mut model = if mac {
        sysctl("hw.model")
    } else {
        first_line("/sys/devices/virtual/dmi/id/product_name")
    };
    if model.is_empty() {
        model = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    }
    json!({"model": model, "cpu": cpu, "cores": std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
           "memory_gb": (mem / (1u64 << 30) as f64).round() as u64, "os": std::env::consts::OS})
}
