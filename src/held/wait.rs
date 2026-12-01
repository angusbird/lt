// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt queue drain --wait`: one a user, the clock and the starter of every checkout's drains.
//! It reads no configuration itself: at each look it asks each checkout with runs held, by a
//! short-lived `lt queue drain --look` started in its root under the configuration its runs
//! were held under (`held/config.json`), all side by side under one time limit, their output
//! read as it comes and capped, so a checkout whose configuration fails, hangs a reader or
//! makes it say too much is said and passed over and never takes the waiter, or another
//! checkout, with it. Where a window is open with runs to start, it starts `lt queue drain --window W`
//! there and goes on: at most one a window a checkout an opening, and another in the same
//! opening only for a run held (or retried) after the last one started. Its children are
//! reaped at each look. It sleeps on the wall clock to the next opening, never past
//! [`WAIT_LOOK`], and reads everything again on waking: a run held, a window added, a checkout
//! new to the user's state, the clock moved. What it cannot drain is said once (an opening,
//! where it has one), never by exiting.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::{Entry, State};
use crate::bail;
use crate::clock::Clock;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::fsutil;

/// The longest the waiter sleeps between two looks (seconds).
pub const WAIT_LOOK: f64 = 300.0;
/// The longest a checkout's reader may take to answer (seconds).
pub const LOOK_LIMIT: f64 = 30.0;
/// The waiter's log is cut, in place, once past this many bytes ...
pub const LOG_MAX: u64 = 1024 * 1024;
/// ... to its last this many.
pub const LOG_KEEP: u64 = 256 * 1024;

/// One window of a checkout, as `--look` answers.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct WindowLook {
    pub name: String,
    /// Why a drain of it would refuse (a file not allowed sets it), where one would.
    pub refused: Option<String>,
    /// The opening going now: when it opened and its `until` (None: none is going).
    pub open: Option<f64>,
    pub until: Option<f64>,
    /// When it next opens (after the one going, where one is).
    pub next: Option<f64>,
    /// Its runs a drain would start now: held, unclaimed, not left in this opening.
    pub startable: usize,
    /// When the newest of them was last held (a hold, or a retry).
    pub newest: Option<f64>,
}

/// A checkout, as `--look` answers.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Look {
    pub version: u32,
    /// Why no drain would go here (held runs turned off, another configuration, a file changed
    /// since it was allowed), where none would.
    pub refused: Option<String>,
    pub windows: Vec<WindowLook>,
}

/// `lt queue drain --look`: this checkout as a drain would see it now, as one JSON object,
/// for the waiter. Writes nothing, starts nothing.
pub fn cmd_look(c: &Config) -> Result<i32> {
    if let Some(v) = crate::test_var("LT_TEST_LOOK_HANG")
        && std::env::split_paths(&v)
            .any(|r| std::fs::canonicalize(r).ok() == std::fs::canonicalize(&c.root).ok())
    {
        // write: a test's own file, named by the test, in a debug build alone
        let _ = std::fs::write(format!("{}.hung", c.root.display()), "");
        let release = PathBuf::from(format!("{}.release", c.root.display()));
        let deadline = Instant::now() + Duration::from_secs(120);
        while !release.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    if let Some(n) = crate::test_var("LT_TEST_LOOK_NOISE")
        .and_then(|v| v.to_string_lossy().parse::<usize>().ok())
    {
        let line = "a test's warning, said again and again\n";
        let mut err = std::io::stderr().lock();
        for _ in 0..n.div_ceil(line.len()) {
            let _ = err.write_all(line.as_bytes());
        }
    }
    let clock = c.clock()?;
    let now = clock.epoch();
    let state = &c.state_dir;
    let refused = if c.queue.held_off {
        Some("held runs are turned off here ([queue.held] enabled = false)".to_string())
    } else if let Err(e) = super::drain_under(state, super::config_here().as_deref()) {
        Some(e.0)
    } else if let Err(e) = super::drain::changed_since_allowed(c) {
        Some(e.0)
    } else {
        None
    };
    let all = super::list(state)?;
    let windows = c
        .queue
        .windows
        .values()
        .map(|w| {
            let going = w.opening(&clock, now).filter(|o| o.open <= now);
            let next = match going {
                Some(o) => w.opening(&clock, o.until + 1.0).map(|n| n.open),
                None => w.opening(&clock, now).map(|n| n.open),
            };
            let startable: Vec<&Entry> = all
                .iter()
                .filter(|e| e.run.window == w.name && e.state == State::Held)
                .filter(|e| super::drain::claim_of(state, e.run.id).is_none())
                .filter(|e| !going.is_some_and(|o| super::drain::left_in(e, o)))
                .collect();
            WindowLook {
                name: w.name.clone(),
                refused: super::window_not_allowed(c, &w.name)
                    .map(|f| super::not_allowed_words(&w.name, &f)),
                open: going.map(|o| o.open),
                until: going.map(|o| o.until),
                next,
                startable: startable.len(),
                newest: startable.iter().map(|e| e.held_since()).reduce(f64::max),
            }
        })
        .collect();
    let look = Look {
        version: 1,
        refused,
        windows,
    };
    println!(
        "{}",
        serde_json::to_string(&look).map_err(|e| Error(e.to_string()))?
    );
    Ok(0)
}

/// A drain the waiter started, by checkout and window.
struct Going {
    child: Option<Child>,
    /// The opening it was started in (its start, in whole seconds), and when.
    open: f64,
    started: f64,
}

/// The most of a reader's output, and of its words, the waiter keeps: one that prints more is
/// stopped, and said to have printed too much.
pub const READER_MAX: usize = 256 * 1024;

/// A checkout's reader, asked: its output and its words each read as they come on a thread of
/// its own, and capped, so a reader is never left blocked on a full pipe.
struct Reader {
    child: Child,
    /// How it exited, once it has.
    status: Option<std::process::ExitStatus>,
    pipes: [Pipe; 2],
}

impl Reader {
    /// Whether it is still going: not exited, and neither pipe past [`READER_MAX`].
    fn going(&mut self) -> bool {
        for p in &mut self.pipes {
            p.poll(Duration::ZERO);
        }
        if self.pipes.iter().any(Pipe::over) {
            return false;
        }
        if self.status.is_none() {
            match self.child.try_wait() {
                Ok(Some(s)) => self.status = Some(s),
                Ok(None) => return true,
                Err(_) => return false,
            }
        }
        false
    }

    /// Its answer, the time limit spent: one still going, or past [`READER_MAX`], is stopped
    /// (its process group, so nothing it started is left), and said to be so.
    fn answer(mut self, limit: f64) -> std::result::Result<Look, String> {
        let too_much = || {
            format!(
                "its reader printed more than {} KiB, and was stopped",
                READER_MAX / 1024
            )
        };
        if self.status.is_none() {
            match self.child.try_wait() {
                Ok(Some(s)) => self.status = Some(s),
                other => {
                    // Its group, and so whatever it started, stopped with it.
                    if let Ok(g) = libc::pid_t::try_from(self.child.id()) {
                        // SAFETY: killpg signals the reader's own group alone: it was started
                        // as its leader, and is not yet reaped, so the group is still its.
                        unsafe {
                            libc::killpg(g, libc::SIGKILL);
                        }
                    }
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    return Err(match other {
                        Err(e) => format!("its reader could not be waited on: {e}"),
                        _ if self.pipes.iter().any(Pipe::over) => too_much(),
                        _ => format!("its reader did not answer in {limit} s, and was stopped"),
                    });
                }
            }
        }
        // Exited: its pipes end with it (a second at most for their threads to say so).
        for p in &mut self.pipes {
            p.poll(Duration::from_secs(1));
        }
        if self.pipes.iter().any(Pipe::over) {
            return Err(too_much());
        }
        let [out, err] = self.pipes.map(|p| p.got.map(|g| g.0));
        if !self.status.is_some_and(|s| s.success()) {
            let err = String::from_utf8_lossy(err.as_deref().unwrap_or_default());
            return Err(err.trim().lines().last().unwrap_or("it failed").to_string());
        }
        let Some(out) = out else {
            return Err("its reader's answer was not had in time".to_string());
        };
        serde_json::from_slice(&out).map_err(|e| format!("its reader's answer: {e}"))
    }
}

/// One of a reader's pipes, read on a thread of its own: what it gave once the thread is done,
/// and whether it gave more than [`READER_MAX`].
struct Pipe {
    rx: mpsc::Receiver<(Vec<u8>, bool)>,
    got: Option<(Vec<u8>, bool)>,
}

impl Pipe {
    fn new(from: impl Read + Send + 'static) -> Pipe {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(read_capped(from, READER_MAX));
        });
        Pipe { rx, got: None }
    }

    /// What its thread read, once it is done, waiting up to `wait` for it.
    fn poll(&mut self, wait: Duration) {
        if self.got.is_none()
            && let Ok(v) = self.rx.recv_timeout(wait)
        {
            self.got = Some(v);
        }
    }

    fn over(&self) -> bool {
        self.got.as_ref().is_some_and(|g| g.1)
    }
}

/// What `from` gives, up to `cap` bytes, and whether it gave more: then it is read no further,
/// and its writer meets a closed pipe.
fn read_capped(mut from: impl Read, cap: usize) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match from.read(&mut chunk) {
            Ok(0) => return (kept, false),
            Ok(n) if kept.len() + n > cap => return (kept, true),
            Ok(n) => kept.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return (kept, false),
        }
    }
}

/// The waiter's memory, which nothing writes to disk.
struct Waiter {
    exe: PathBuf,
    clock: Clock,
    limit: f64,
    going: BTreeMap<(PathBuf, String), Going>,
    said: BTreeSet<String>,
}

impl Waiter {
    /// Said once: the same words are never said again by this waiter.
    fn say_once(&mut self, words: String) {
        if !self.said.contains(&words) {
            println!("{words}");
            self.said.insert(words);
        }
    }

    /// Every drain it started that has ended, reaped.
    fn reap(&mut self) {
        for g in self.going.values_mut() {
            if g.child
                .as_mut()
                .is_some_and(|c| matches!(c.try_wait(), Ok(Some(_)) | Err(_)))
            {
                g.child = None;
            }
        }
    }

    /// A command of this lt's, in a checkout's root, under the configuration its runs were held
    /// under (set, or removed where none was named).
    fn lt_in(&self, root: &Path, config: Option<&str>, args: &[&str]) -> Command {
        let mut c = Command::new(&self.exe);
        c.args(args).current_dir(root).stdin(Stdio::null());
        match config {
            Some(v) => c.env(crate::levels::ENV_CONFIG, v),
            None => c.env_remove(crate::levels::ENV_CONFIG),
        };
        c
    }

    /// A checkout's reader started, its output and its words read as they come.
    fn ask(&self, root: &Path, config: Option<&str>) -> std::result::Result<Reader, String> {
        use std::os::unix::process::CommandExt;
        let mut child = self
            .lt_in(root, config, &["queue", "drain", "--look"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| format!("its reader could not be started: {e}"))?;
        let (Some(out), Some(err)) = (child.stdout.take(), child.stderr.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("its reader's pipes could not be had".to_string());
        };
        Ok(Reader {
            child,
            status: None,
            pipes: [Pipe::new(out), Pipe::new(err)],
        })
    }

    /// One look over every checkout with runs held: their readers asked side by side, under
    /// the one time limit, so one that hangs costs the others nothing; drains started where a
    /// window is open, what cannot be drained said; the next opening any gave.
    fn look(&mut self) -> Option<f64> {
        let mut asked = Vec::new();
        for st in crate::state::all_states() {
            if st.held == 0 {
                continue;
            }
            let root = PathBuf::from(&st.record.root);
            if st.standing != crate::state::Standing::Here {
                self.say_once(format!(
                    "{}: its runs held are not drained: the checkout is {}",
                    root.display(),
                    match st.standing {
                        crate::state::Standing::NotMounted => "not mounted",
                        crate::state::Standing::Replaced => "set aside (another is at its root)",
                        _ => "gone",
                    }
                ));
                continue;
            }
            let config = super::held_under(&st.dir).flatten();
            let reader = self.ask(&root, config.as_deref());
            asked.push((st.dir, root, config, reader));
        }
        let deadline = Instant::now() + Duration::from_secs_f64(self.limit);
        while Instant::now() < deadline
            && asked
                .iter_mut()
                .any(|(.., r)| r.as_mut().is_ok_and(Reader::going))
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut next: Option<f64> = None;
        for (dir, root, config, reader) in asked {
            let look = match reader.and_then(|r| r.answer(self.limit)) {
                Ok(l) => l,
                Err(why) => {
                    self.say_once(format!(
                        "{}: its runs held could not be read: {why}",
                        root.display()
                    ));
                    continue;
                }
            };
            for w in look.windows {
                next = match (next, w.next) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                let Some(open) = w.open else { continue };
                if w.startable == 0 {
                    continue;
                }
                if let Some(why) = look.refused.as_ref().or(w.refused.as_ref()) {
                    self.say_once(format!(
                        "{}: the window {} is not drained in its opening at {}: {why}",
                        root.display(),
                        w.name,
                        self.clock.show(open, None)
                    ));
                    continue;
                }
                let key = (dir.clone(), w.name.clone());
                // Not while a drain it started is still going: the drain's own window lock would
                // refuse a second anyway, so this only spares starting one to be refused. And
                // one drain an opening: a run whose start failed is held again and startable
                // still, and waits for the next opening rather than being started at every
                // look; another drain in the same opening only for a run held (or retried) after
                // the last one started.
                if let Some(g) = self.going.get(&key)
                    && (g.child.is_some()
                        || ((g.open - open).abs() < 1.0 && w.newest.is_none_or(|t| t <= g.started)))
                {
                    continue;
                }
                self.start(&root, config.as_deref(), &w.name, open, key);
            }
        }
        next
    }

    /// A drain of the window started in the checkout's root, in a session of its own: stopping
    /// the waiter (a unit's stop signals its whole group) stops no drain or run that is going.
    fn start(
        &mut self,
        root: &Path,
        config: Option<&str>,
        window: &str,
        open: f64,
        key: (PathBuf, String),
    ) {
        use std::os::unix::process::CommandExt;
        let now = self.clock.epoch();
        let mut drain = self.lt_in(root, config, &["queue", "drain", "--window", window]);
        // SAFETY: setsid is safe between fork and exec, and touches the child alone.
        unsafe {
            drain.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        match drain.spawn() {
            Ok(child) => {
                println!(
                    "{}: started the drain of the window {window} in {} (pid {})",
                    self.clock.show(now, None),
                    root.display(),
                    child.id()
                );
                self.going.insert(
                    key,
                    Going {
                        child: Some(child),
                        open,
                        started: now,
                    },
                );
            }
            Err(e) => self.say_once(format!(
                "{}: the drain of the window {window} could not be started: {e}",
                root.display()
            )),
        }
    }
}

/// `lt queue drain --wait [--stand-by]`: the user's waiter, until it is stopped. Where another
/// is going, one a user: this one ends, as a success (so a unit that started it does not again);
/// or, standing by (as the printed unit starts it), it waits for the lock, asleep, and takes
/// over when that one ends, so a waiter started by hand and then ended leaves none.
pub fn cmd_wait(stand_by: bool) -> Result<i32> {
    let Some(lock_at) = super::wait_lock() else {
        bail!("no place for the user's state (neither XDG_STATE_HOME nor HOME is set)");
    };
    // Its own program, as it was before any wait: gone or replaced (an upgrade) while it stood
    // by or since, it can start no drain with it.
    let exe = std::env::current_exe().map_err(|e| Error(format!("this lt's own path: {e}")))?;
    let program = std::fs::metadata(&exe).ok().map(|m| (m.dev(), m.ino()));
    let _lock = if let Some(l) = fsutil::Lock::take(&lock_at, Duration::ZERO)? {
        l
    } else {
        let pid = super::wait_pid()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v.get("pid").and_then(serde_json::Value::as_u64))
            .map_or_else(|| "its pid unknown".to_string(), |p| format!("pid {p}"));
        if !stand_by {
            println!(
                "another `lt queue drain --wait` is going ({pid}; it holds {}): one a user, so this one ends",
                lock_at.display()
            );
            return Ok(0);
        }
        println!(
            "another `lt queue drain --wait` is going ({pid}; it holds {}): this one stands by, and takes over when it ends",
            lock_at.display()
        );
        fsutil::Lock::wait_for(&lock_at)?
    };
    // Who holds it, for doctor's look, which never takes the lock.
    if let Some(at) = super::wait_pid() {
        let me = std::process::id();
        let text = serde_json::json!({"pid": me, "pid_start": fsutil::process_started(me)});
        fsutil::write_by_rename(&at, text.to_string().as_bytes())?;
    }
    let test = crate::test_var("LT_TEST_WAIT").map(PathBuf::from);
    let (every, floor) = if test.is_some() {
        (0.2, 0.05)
    } else {
        (WAIT_LOOK, 1.0)
    };
    let mut w = Waiter {
        exe,
        clock: Clock::new(None)?,
        limit: crate::test_var("LT_TEST_LOOK_LIMIT")
            .and_then(|v| v.to_string_lossy().parse().ok())
            .unwrap_or(LOOK_LIMIT),
        going: BTreeMap::new(),
        said: BTreeSet::new(),
    };
    let mut looks: u64 = 0;
    loop {
        if std::fs::metadata(&w.exe).ok().map(|m| (m.dev(), m.ino())) != program {
            eprintln!(
                "lt: this lt's program {} is gone or replaced (an upgrade, say): the waiter can start no drain with it, so it ends; its unit starts the new one",
                w.exe.display()
            );
            return Ok(1);
        }
        w.reap();
        if w.going.values().all(|g| g.child.is_none())
            && let Some(log) = super::wait_log()
            && let Err(e) = fsutil::cut_to_tail(&log, LOG_MAX, LOG_KEEP)
        {
            w.say_once(format!("its log could not be cut: {e}"));
        }
        let next = w.look();
        looks += 1;
        if let Some(f) = &test {
            // write: a test's own file, named by the test, in a debug build alone
            let _ = std::fs::write(format!("{}.looks", f.display()), looks.to_string());
            if f.exists() {
                return Ok(0);
            }
        }
        let now = w.clock.epoch();
        let secs = next.map_or(every, |t| (t - now).clamp(floor, every));
        std::thread::sleep(Duration::from_secs_f64(secs));
    }
}

/// `lt queue drain --print-unit launchd|systemd`: a unit that keeps this lt's waiter going for
/// this user, printed and never installed. It runs this lt by its full path, sends its words and
/// its drains' to the waiter's log, and carries `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and
/// `XDG_DATA_HOME` where they are set, so it reads the same state; never `LINEAR_TIME_CONFIG`,
/// since each checkout is read under the configuration its runs were held under. Standard error
/// says what it left out, where it goes and what loads it.
pub fn cmd_print_unit(kind: &str) -> Result<i32> {
    let exe = std::env::current_exe().map_err(|e| Error(format!("this lt's own path: {e}")))?;
    let Some(log) = super::wait_log() else {
        bail!("no place for the user's state (neither XDG_STATE_HOME nor HOME is set)");
    };
    let carried: Vec<(&str, String)> = ["XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_DATA_HOME"]
        .into_iter()
        .filter_map(|k| {
            std::env::var(k)
                .ok()
                .filter(|v| !v.is_empty())
                .map(|v| (k, v))
        })
        .collect();
    let names = if carried.is_empty() {
        "no variable".to_string()
    } else {
        carried
            .iter()
            .map(|(k, _)| *k)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let comment = format!(
        "Printed by lt {} for this user's state: it carries {names} as set when it was printed, and never LINEAR_TIME_CONFIG (each checkout is read under the configuration its runs were held under). Where a waiter started by hand is going, its waiter stands by and takes over when that one ends. Stopping it stops no drain or held run that is going: each goes on to its end.",
        env!("CARGO_PKG_VERSION")
    );
    let (text, place, load) = match kind {
        "launchd" => (
            launchd(&exe, &log, &carried, &comment),
            super::unit_place(true),
            "launchctl bootstrap gui/$(id -u) PLACE",
        ),
        "systemd" => (
            systemd(&exe, &log, &carried, &comment),
            super::unit_place(false),
            "systemctl --user daemon-reload && systemctl --user enable --now linear-time-drain-wait.service (and, for runs while you are logged out, loginctl enable-linger)",
        ),
        other => bail!("--print-unit takes launchd or systemd, not {other:?}"),
    };
    print!("{text}");
    if crate::own_var_os(crate::levels::ENV_CONFIG).is_some() {
        eprintln!(
            "lt: LINEAR_TIME_CONFIG is set here and left out of the unit: the waiter reads each checkout under the configuration its runs were held under"
        );
    }
    eprintln!(
        "lt: no other variable of this shell is carried (a held run keeps what it was held with)"
    );
    eprintln!(
        "lt: stopping or restarting the unit stops no drain or held run that is going: each goes on to its end (`lt queue cancel N --running` stops one){}",
        if kind == "systemd" {
            "; logging out ends them all, as it ends every process of yours, unless lingering is enabled (loginctl enable-linger)"
        } else {
            ""
        }
    );
    let place = place.map_or_else(
        || "its platform's place".to_string(),
        |p| p.display().to_string(),
    );
    eprintln!(
        "lt: nothing was installed: save it as {place}, then: {}",
        load.replace("PLACE", &place)
    );
    if kind == "launchd" {
        eprintln!(
            "lt: where a checkout or your state is on a removable or protected volume, macOS asks for full disk access for {}",
            exe.display()
        );
    }
    Ok(0)
}

/// Text made safe inside an XML element or comment.
fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace("--", "-&#45;")
}

/// launchd's agent: kept alive, started at login.
fn launchd(exe: &Path, log: &Path, carried: &[(&str, String)], comment: &str) -> String {
    let mut env = String::new();
    if !carried.is_empty() {
        env.push_str("  <key>EnvironmentVariables</key>\n  <dict>\n");
        for (k, v) in carried {
            env.push_str(&format!(
                "    <key>{k}</key>\n      <string>{}</string>\n",
                xml(v)
            ));
        }
        env.push_str("  </dict>\n");
    }
    let log = xml(&log.display().to_string());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- {} -->
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
    <string>queue</string>
    <string>drain</string>
    <string>--wait</string>
    <string>--stand-by</string>
  </array>
{env}  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>AbandonProcessGroup</key>
  <true/>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#,
        comment.replace("--", "- -"),
        super::UNIT_LABEL,
        xml(&exe.display().to_string())
    )
}

/// A word of a systemd unit's line: `%` doubled (its specifiers), and quoted where it holds a
/// space, a quote or a backslash.
fn systemd_word(text: &str) -> String {
    let t = text.replace('%', "%%");
    if t.contains([' ', '\t', '"', '\'', '\\']) {
        format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        t
    }
}

/// systemd's user service: restarted always, started with the user's session.
fn systemd(exe: &Path, log: &Path, carried: &[(&str, String)], comment: &str) -> String {
    let mut env = String::new();
    for (k, v) in carried {
        let v = v
            .replace('%', "%%")
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        env.push_str(&format!("Environment=\"{k}={v}\"\n"));
    }
    let log = log.display().to_string().replace('%', "%%");
    format!(
        "# {comment}\n[Unit]\nDescription=lt queue drain --wait: each checkout's held runs started as its windows open\n\n[Service]\nExecStart={} queue drain --wait --stand-by\nRestart=on-failure\nRestartSec=10\nKillMode=process\n{env}StandardOutput=append:{log}\nStandardError=append:{log}\n\n[Install]\nWantedBy=default.target\n",
        systemd_word(&exe.display().to_string())
    )
}
