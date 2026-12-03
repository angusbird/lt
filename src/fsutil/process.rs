// SPDX-License-Identifier: MIT OR Apache-2.0
//! Questions about processes and git: whether a process lives and since when, the host's name, git's own answers.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Whether a process of this number is alive on this machine: there, and not one that has
/// exited and waits for its parent to reap it (a zombie), which is over, however late its
/// parent reaps it (a shell at its next prompt).
pub fn pid_alive(pid: i64) -> bool {
    if pid <= 0 || pid > i64::from(i32::MAX) {
        return false;
    }
    // SAFETY: kill with signal 0 sends nothing; it only asks whether the process exists.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if r == 0 {
        return !u32::try_from(pid).is_ok_and(zombie);
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Whether the process `pid`, which `kill(pid, 0)` answers for, has exited and waits to be
/// reaped. On Linux its state in `/proc/<pid>/stat` is `Z`. On macOS the system gives no BSD
/// information of a zombie (`proc_pidinfo` answers nothing), as it does of every process of the
/// user's own still running; so a process it answers `kill` for and gives nothing of is taken
/// for one.
fn zombie(pid: u32) -> bool {
    #[cfg(target_os = "macos")]
    {
        bsd_info(pid).is_none()
    }
    #[cfg(not(target_os = "macos"))]
    {
        stat_fields(pid).is_some_and(|f| f.first().is_some_and(|s| s == "Z"))
    }
}

/// The fields of `/proc/<pid>/stat` after the command's name (which is in parentheses and may
/// hold spaces): its state first.
#[cfg(not(target_os = "macos"))]
fn stat_fields(pid: u32) -> Option<Vec<String>> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    Some(rest.split_whitespace().map(String::from).collect())
}

/// What the system gives of a process: its BSD information, None where it gives none (no such
/// process, a zombie, or another user's it does not show).
#[cfg(target_os = "macos")]
fn bsd_info(pid: u32) -> Option<libc::proc_bsdinfo> {
    let mut info: libc::proc_bsdinfo = unsafe {
        // SAFETY: a zeroed proc_bsdinfo is a valid value of a plain C struct.
        std::mem::zeroed()
    };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: the buffer is a proc_bsdinfo of the size given; the call writes no more.
    let n = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&raw mut info).cast(),
            size,
        )
    };
    (n == size).then_some(info)
}

/// When a process started, as a number the system keeps for it and never changes while it
/// lives (microseconds since the epoch on macOS; clock ticks since boot on Linux): with its
/// pid, what names one process. None where it cannot be read, and for a process that has exited
/// and is not yet reaped (a zombie), on both: it is over.
pub fn process_started(pid: u32) -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        bsd_info(pid).map(|i| i.pbi_start_tvsec * 1_000_000 + i.pbi_start_tvusec)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let fields = stat_fields(pid)?;
        if fields.first().is_some_and(|f| f == "Z") {
            return None;
        }
        fields.get(19)?.parse().ok()
    }
}

/// Whether the process `pid` is the one that started at `start` (as `process_started` reads
/// it): alive, and started then where `start` is known. A pid is reused once its process is
/// gone, so a pid alone may name another process now.
pub fn process_is(pid: i64, start: Option<u64>) -> bool {
    pid_alive(pid)
        && start.is_none_or(|s| u32::try_from(pid).ok().and_then(process_started) == Some(s))
}

/// Whether any process of the group `pgid` is left running, the group being the one whose
/// leader started at `leader_start`. A group's id is its leader's pid, which the system gives no
/// other process while the group has a member: so where the leader is gone and some member
/// still runs, the group is still the one it was; where a process `pgid` lives and started at
/// another time, the id was taken again, by a new group. A process that has exited and waits to
/// be reaped (a zombie) is not running, though `kill(-g, 0)` still answers for its group. Never
/// lt's own group.
pub fn group_lives(pgid: i64, leader_start: Option<u64>) -> bool {
    let Ok(g) = libc::pid_t::try_from(pgid) else {
        return false;
    };
    // SAFETY: getpgrp has no arguments and cannot fail.
    if g <= 1 || g == unsafe { libc::getpgrp() } {
        return false;
    }
    // SAFETY: kill with signal 0 sends nothing; it only asks whether any of the group is there.
    let any = unsafe { libc::kill(-g, 0) } == 0
        || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    if !any {
        return false;
    }
    if pid_alive(pgid) {
        return leader_start
            .is_none_or(|s| u32::try_from(pgid).ok().and_then(process_started) == Some(s));
    }
    // The leader has exited and waits to be reaped: `kill` answers for it alone as well as for a
    // member, so the members are listed, and the group lives where one runs (where they cannot
    // be listed, as `kill` answered).
    // SAFETY: kill with signal 0 sends nothing; it only asks whether the process is there.
    if unsafe { libc::kill(g, 0) } == 0 && u32::try_from(g).is_ok_and(zombie) {
        return a_member_runs(g).unwrap_or(true);
    }
    // The leader is gone, reaped: what `kill` answered for is a member of the group.
    true
}

/// Whether a process of the group `g` runs that has not exited (a zombie answers `kill` and
/// runs nothing), for a group whose leader is a zombie. None where the group's members cannot
/// be listed, or are listed as none (the group has its zombie leader at least).
fn a_member_runs(g: libc::pid_t) -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        let mut pids = vec![0 as libc::pid_t; 4096];
        let size = libc::c_int::try_from(pids.len() * std::mem::size_of::<libc::pid_t>()).ok()?;
        // SAFETY: the buffer holds `size` bytes of pids; the call writes no more.
        let n = unsafe { libc::proc_listpgrppids(g, pids.as_mut_ptr().cast(), size) };
        // It gives the number of pids written (a zombie among them), and 0 both for a group of
        // none and on an error (a buffer too small: errno ENOMEM), never -1 (macOS 27, by a
        // probe): so none listed is not known to be none.
        let n = usize::try_from(n).ok().filter(|n| *n > 0)?;
        Some(
            pids[..n.min(pids.len())]
                .iter()
                .any(|p| *p > 0 && pid_alive(i64::from(*p))),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let want = g.to_string();
        let mut runs = false;
        for e in std::fs::read_dir("/proc").ok()?.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            // After the name: the state, the parent, the group.
            if let Some(f) = stat_fields(pid)
                && f.get(2) == Some(&want)
                && f.first().is_some_and(|st| st != "Z")
            {
                runs = true;
                break;
            }
        }
        Some(runs)
    }
}

pub fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is as long as the length given, and is read only up to its first nul.
    let r = unsafe { libc::gethostname(buf.as_mut_ptr().cast::<libc::c_char>(), buf.len()) };
    if r != 0 {
        return "unknown".into();
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

/// Something different on every call in this process and between processes: for a run's id,
/// where nothing need be secret.
pub fn unique() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mixed = (nanos as u64)
        ^ (u64::from(std::process::id()) << 40)
        ^ N.fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
    format!("{:012x}", mixed & 0xFFFF_FFFF_FFFF)
}

/// A program lt runs for itself (`git`, `sysctl`, `gh`): found on PATH past every shim, and
/// with shims switched off in its environment (for a wrapper lt does not know as a shim), so
/// none of lt's own calls is timed, queued or kept as a run of the person's.
pub fn own_command(name: &str) -> Command {
    let mut c = Command::new(crate::shims::past_shims(name).unwrap_or_else(|| PathBuf::from(name)));
    c.env(crate::shims::ENV_OFF, "off");
    c
}

/// git's own repository-local variables, as `git rev-parse --local-env-vars` lists them (git
/// 2.50, and `GIT_INTERNAL_SUPER_PREFIX`, which older gits list too: 2.39 does; a test holds
/// every name the local git lists to be here): what git exports to a hook for its own
/// repository, and takes away itself when it moves into a submodule. lt asks git about the
/// directory it is given, so its own reads run without them: a hook's `GIT_DIR` naming
/// another repository would otherwise answer a run's commit, `dirty`, the checkout's identity
/// and `{{commit}}` for that one. The person's configuration and credentials (`HOME`,
/// `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_SYSTEM`, `GIT_CONFIG_NOSYSTEM`, `GIT_SSH*`, `GIT_ASKPASS`)
/// and `GIT_CEILING_DIRECTORIES` stay.
pub const GIT_LOCAL: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
    // Listed by older gits (2.39) and not by 2.50: cleared all the same, which a git that no
    // longer knows it never notices.
    "GIT_INTERNAL_SUPER_PREFIX",
];

/// git as lt runs it for its own reads: past the shims, without git's repository-local
/// variables, never taking git's optional locks, in `dir`.
fn own_git(dir: &Path) -> Command {
    let mut c = own_command("git");
    for v in GIT_LOCAL {
        c.env_remove(v);
    }
    c.arg("--no-optional-locks").arg("-C").arg(dir);
    c
}

/// The repository-local git variables set in lt's own environment, by name (what doctor says).
pub fn git_local_set() -> Vec<&'static str> {
    GIT_LOCAL
        .iter()
        .copied()
        .filter(|v| std::env::var_os(v).is_some_and(|x| !x.is_empty()))
        .collect()
}

/// A git command's output, trimmed, or None where there is no git, no repository or a failure.
/// It never takes git's optional locks, so it is safe beside another's commit.
pub fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = own_git(dir).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// As `git`, given until `deadline`: past it the command is stopped and None returned, so a
/// slow repository never holds a run up.
pub fn git_within(dir: &Path, args: &[&str], deadline: Instant) -> Option<String> {
    use std::process::Stdio;
    let child = own_git(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    read_within(child, deadline)
}

/// A child's standard output (piped), trimmed, where it ends well by `deadline`; past it the
/// child is killed and reaped, and None returned.
pub(super) fn read_within(mut child: std::process::Child, deadline: Instant) -> Option<String> {
    use std::io::Read;
    let mut out = child.stdout.take()?;
    // Read as it comes, so a long answer never fills the pipe and stalls git.
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        out.read_to_string(&mut s).ok().map(|_| s)
    });
    // The deadline is asked before the child is reaped: one that ended past it is not read,
    // however soon it is seen to have ended.
    loop {
        let ended = if Instant::now() < deadline {
            child.try_wait()
        } else {
            Err(std::io::ErrorKind::TimedOut.into())
        };
        match ended {
            Ok(Some(status)) => {
                let text = reader.join().ok().flatten()?;
                return status.success().then(|| text.trim().to_string());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(1)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}
