// SPDX-License-Identifier: MIT OR Apache-2.0
//! `[queue.windows.NAME] keep_awake`: the machine kept from sleeping when idle while a held run
//! goes (a closed lid still sleeps), by the platform's own keeper. The keeper watches the run's starter (the `lt run --held-run`
//! process, which lives exactly as long as the run goes), so it ends by itself however the run
//! ends, and lt never has to remember to stop it: macOS's `caffeinate -i -w PID`, and Linux's
//! `systemd-inhibit --what=idle --mode=block` around a shell that waits while that pid lives
//! (looking each second). Found as lt finds a program of its own: on `PATH`, past lt's shims,
//! never by a relative entry (which would be joined to the run's directory, inside the
//! checkout), with shims off in its environment. It is looked at a moment after it starts: one
//! that has already ended (refused, as `systemd-inhibit` is outside an active session) keeps
//! nothing awake, and is said so. On another platform, or where none is found, there is none,
//! and the run goes on either way.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::config::Config;
use crate::doctor::Finding;

/// This platform's keeper, by name ("" where there is none).
#[cfg(target_os = "macos")]
pub const KEEPER: &str = "caffeinate";
#[cfg(target_os = "linux")]
pub const KEEPER: &str = "systemd-inhibit";
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub const KEEPER: &str = "";

/// How long a keeper is given to refuse before it is taken to hold.
const LOOK_AFTER: Duration = Duration::from_millis(200);

/// The keeper's program: the first on `PATH` by an absolute entry that is not one of lt's
/// shims; or why there is none here.
pub fn find() -> std::result::Result<PathBuf, String> {
    if KEEPER.is_empty() {
        return Err("lt knows no keeper on this platform".to_string());
    }
    let lt = crate::shims::lt_exe().unwrap_or_default();
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|d| d.is_absolute())
        .map(|d| d.join(KEEPER))
        .find(|f| runnable(f) && !crate::shims::is_shim(f, &lt))
        .ok_or_else(|| format!("{KEEPER} is not on PATH"))
}

/// How long doctor waits for the keeper's answer around `true`.
const ANSWER_LIMIT: Duration = Duration::from_secs(5);

/// The most of a keeper's words read back, from the end.
const WORDS_READ: u64 = 4096;

/// The keeper as a command: found, with shims off, its words where `words` sends them.
fn command(at: &Path, args: &[&str], words: Stdio) -> Command {
    let mut c = Command::new(at);
    c.args(args)
        .env(crate::shims::ENV_OFF, "off")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(words);
    c
}

/// Its arguments, to hold while `pid` lives, or (None) around `true`: a look whether it is
/// allowed here at all.
fn args(n: u64, pid: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = if cfg!(target_os = "macos") {
        vec!["-i".into()]
    } else {
        vec![
            "--what=idle".into(),
            "--mode=block".into(),
            "--who=lt".into(),
            format!("--why=a held run (#{n})"),
        ]
    };
    match pid {
        Some(p) if cfg!(target_os = "macos") => a.extend(["-w".into(), p.into()]),
        Some(p) => a.extend([
            "sh".into(),
            "-c".into(),
            "while kill -0 \"$0\" 2>/dev/null; do sleep 1; done".into(),
            p.into(),
        ]),
        None => a.push("true".into()),
    }
    a
}

/// How the keeper ended, with the last line it said.
fn ended_words(how: &str, status: std::process::ExitStatus, said: &str) -> String {
    match said.trim().lines().last() {
        Some(l) => format!("{KEEPER} {how} ({status}): {l}"),
        None => format!("{KEEPER} {how} ({status})"),
    }
}

/// The last of what a keeper said into `at` ([`WORDS_READ`] at most).
fn said_in(at: &Path) -> String {
    use std::io::{Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(at) else {
        return String::new();
    };
    let len = f.metadata().map_or(0, |m| m.len());
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(WORDS_READ)));
    let mut bytes = Vec::new();
    let _ = std::io::Read::read_to_end(&mut f, &mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Whether a keeper may hold in this session: found, and not refused when it is run around
/// `true`, within five seconds (`ANSWER_LIMIT`).
pub fn allowed_here() -> std::result::Result<(), String> {
    let at = find()?;
    let a = args(0, None);
    let refs: Vec<&str> = a.iter().map(String::as_str).collect();
    let mut child = command(&at, &refs, Stdio::piped())
        .spawn()
        .map_err(|e| format!("{} could not be started: {e}", at.display()))?;
    let deadline = std::time::Instant::now() + ANSWER_LIMIT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{KEEPER} did not answer in {} s, so lt could not tell whether it may hold",
                    ANSWER_LIMIT.as_secs()
                ));
            }
        }
    };
    if status.success() {
        return Ok(());
    }
    let mut said = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = std::io::Read::read_to_string(&mut e, &mut said);
    }
    Err(ended_words("refused in this session", status, &said))
}

fn runnable(f: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(f).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The window's name, where it keeps the machine awake while its held runs go.
pub fn wanted(c: &Config, window: &str) -> Option<String> {
    c.queue
        .windows
        .get(window)
        .is_some_and(|w| w.keep_awake)
        .then(|| window.to_string())
}

/// Doctor's warning for each window that keeps the machine awake where no keeper is to be had.
pub fn doctor(id: &'static str, c: &Config) -> Vec<Finding> {
    if !c.queue.windows.values().any(|w| w.keep_awake) {
        return vec![];
    }
    let Err(why) = allowed_here() else {
        return vec![];
    };
    c.queue
        .windows
        .values()
        .filter(|w| w.keep_awake)
        .map(|w| {
            Finding::warn(
                id,
                format!(
                    "the window {} has keep_awake set, and no keeper holds in this session ({why})",
                    w.name
                ),
                "the machine may sleep when idle while its held runs go (and a run started with nobody logged in may be refused where this session is not)",
            )
            .fix("put the keeper on PATH (on Linux, systemd's systemd-inhibit, inside an active session), or set keep_awake = false")
        })
        .collect()
}

/// The starter's last word before the command, then, where it lets the command start, the
/// keeper of the window named: every start passes here, a terminal's foreground included
/// (which gives the command no group of its own).
pub fn after(
    mut word: crate::timer::LastWord,
    (n, state): (u64, &Path),
    window: Option<String>,
) -> crate::timer::LastWord {
    let words = super::run_dir(&super::dir_in(state), n)
        .ok()
        .map(|d| d.join("keeper.log"));
    Box::new(move |estimated: Option<&crate::timer::Estimate>| {
        let leave = word(estimated);
        if leave.is_none() {
            keep(n, window.as_deref(), words.as_deref());
        }
        leave
    })
}

/// The keeper started for the held run `n` of the window named (none where none is), watching
/// this process (its starter), and said on standard error; or, where there is none to be had,
/// that said. Its words go to `words` (`keeper.log` in the run's directory, begun again at each
/// start), never to a pipe it could outlive. Never waited on.
pub fn keep(n: u64, window: Option<&str>, words: Option<&Path>) {
    let Some(window) = window else { return };
    let me = std::process::id().to_string();
    let started = find().and_then(|at| {
        let a = args(n, Some(&me));
        let refs: Vec<&str> = a.iter().map(String::as_str).collect();
        // Begun again at each start: the last start's words go, and lt's own rule for a
        // child's output makes the file (the user's alone, never through a link).
        let into = words
            .and_then(|w| {
                let _ = crate::fsutil::remove(w);
                crate::fsutil::open_append(w).ok()
            })
            .map_or_else(Stdio::null, Stdio::from);
        let mut child = command(&at, &refs, into)
            .spawn()
            .map_err(|e| format!("{} could not be started: {e}", at.display()))?;
        std::thread::sleep(LOOK_AFTER);
        if let Ok(Some(status)) = child.try_wait() {
            let said = words.map(said_in).unwrap_or_default();
            return Err(ended_words("ended at once", status, &said));
        }
        Ok(child.id())
    });
    match started {
        Ok(k) => {
            eprintln!("lt: kept awake (idle sleep held off) while #{n} goes ({KEEPER}, pid {k})");
        }
        Err(why) => eprintln!(
            "lt: #{n} is not kept awake: keep_awake is set for the window {window}, and no keeper holds here ({why}); the machine may sleep when idle while it goes"
        ),
    }
}
