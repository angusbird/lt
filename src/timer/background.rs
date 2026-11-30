// SPDX-License-Identifier: MIT OR Apache-2.0
//! A run at the background's priority (`lt run --background`, a class's or a shim's
//! `background = true`): its command is started in the platform's low class, set in the child
//! between fork and exec, so the whole tree it starts inherits it and lt's own process is left as
//! it is. Nothing here raises a priority.
//!
//! - **macOS:** `setpriority(PRIO_DARWIN_PROCESS, 0, PRIO_DARWIN_BG)`, what `taskpolicy -b`
//!   does before it execs: setpriority(2) says the process's scheduling priority goes to the
//!   lowest, its disk I/O is throttled and its new sockets' network I/O too. It can be set only on
//!   the calling process (`who` 0), so in the child before exec; the state outlives the exec and
//!   is inherited by what the command starts (`ps -o pri` shows 4 for both). A spawn attribute
//!   (`posix_spawnattr_setflags`' `POSIX_SPAWN_...`) has no documented flag for it.
//! - **Linux:** `setpriority(PRIO_PROCESS, 0, 19)` and the idle I/O class (`ioprio_set` with
//!   `IOPRIO_CLASS_IDLE`), what `nice -n 19 ionice -c 3` does: both documented, both inherited
//!   by children, and both allowed to any process for itself. `SCHED_IDLE` is lower still, but
//!   it starves a run outright on a busy machine where nice 19 only yields.
//!
//! Where a call fails (a sandbox that refuses `ioprio_set`), the command still runs, at the
//! usual priority, and lt says so once and keeps the run as not background: the child writes a
//! byte to a pipe closed at exec, which the parent reads once the spawn has returned.

use std::os::fd::{FromRawFd, OwnedFd};
use std::process::Command;

/// Whether this platform has a background class lt can put a run in; why not where it has not.
pub fn available() -> Result<(), &'static str> {
    // The tests' stand-in for a platform with none.
    if crate::test_var("LINEAR_TIME_FAKE_NO_BACKGROUND").is_some() {
        return Err("this platform has no background class lt knows");
    }
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        Ok(())
    } else {
        Err("this platform has no background class lt knows")
    }
}

/// The read end of the pipe the child reports a failure on.
pub struct Asked(Option<OwnedFd>);

impl Asked {
    /// Whether the command runs in the background class: false where the child could not set
    /// it, or the pipe could not be made (then nothing was asked of the child).
    pub fn held(self) -> bool {
        let Some(fd) = self.0 else { return false };
        let mut b = [0u8; 1];
        // SAFETY: a read into a one-byte buffer from a pipe this process owns; the write end
        // is closed (the child's at its exec, the parent's after the spawn), so it never blocks.
        let n = unsafe {
            libc::read(
                std::os::fd::AsRawFd::as_raw_fd(&fd),
                b.as_mut_ptr().cast(),
                1,
            )
        };
        n == 0
    }
}

/// Ask that `cmd`'s child lower itself to the background class before it execs. The returned
/// value says, once the spawn has returned (and `close_writer` been called), whether it did.
pub fn lower(cmd: &mut Command) -> (Asked, Option<OwnedFd>) {
    use std::os::unix::process::CommandExt;
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: pipe fills the two-int array it is given.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return (Asked(None), None);
    }
    // SAFETY: both descriptors were just made by pipe and are owned here alone.
    let (r, w) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    for fd in [&r, &w] {
        // SAFETY: setting close-on-exec on a descriptor this process owns.
        unsafe {
            libc::fcntl(
                std::os::fd::AsRawFd::as_raw_fd(fd),
                libc::F_SETFD,
                libc::FD_CLOEXEC,
            )
        };
    }
    let wfd = std::os::fd::AsRawFd::as_raw_fd(&w);
    // SAFETY: between fork and exec only async-signal-safe calls are made (setpriority,
    // syscall, write), on this process alone, and nothing is allocated.
    unsafe {
        cmd.pre_exec(move || {
            if !lower_self() {
                let b = [1u8];
                // Between fork and exec, where only an async-signal-safe call may be made:
                // write: one byte to the pipe that tells the parent the lowering failed.
                libc::write(wfd, b.as_ptr().cast(), 1);
            }
            Ok(())
        });
    }
    (Asked(Some(r)), Some(w))
}

/// Put the calling process in the background class; false where the platform refused.
fn lower_self() -> bool {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: setpriority on this process (`who` 0), as setpriority(2) allows.
        unsafe { libc::setpriority(libc::PRIO_DARWIN_PROCESS, 0, libc::PRIO_DARWIN_BG) == 0 }
    }
    #[cfg(target_os = "linux")]
    {
        const IOPRIO_WHO_PROCESS: libc::c_long = 1;
        const IOPRIO_CLASS_IDLE: libc::c_long = 3;
        const IOPRIO_CLASS_SHIFT: libc::c_long = 13;
        // SAFETY: setpriority and ioprio_set on this process (`who` 0) alone.
        unsafe {
            libc::setpriority(libc::PRIO_PROCESS, 0, 19) == 0
                && libc::syscall(
                    libc::SYS_ioprio_set,
                    IOPRIO_WHO_PROCESS,
                    0 as libc::c_long,
                    IOPRIO_CLASS_IDLE << IOPRIO_CLASS_SHIFT,
                ) == 0
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        false
    }
}
