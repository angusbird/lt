// SPDX-License-Identifier: MIT OR Apache-2.0
//! The queue's directory and its tickets, and what is read of the machine: its load and free disk.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{Machine, QueueConf, Ticket};
use crate::error::{Error, Result};
use crate::fsutil;
use crate::name::{Name, Rule as NameRule, of};

/// The queue's directory: the configuration's, else the user's state (`queue/` for the
/// default queue, `queues/NAME/` for a named one).
pub fn dir_of(conf: &QueueConf) -> Option<PathBuf> {
    conf.dir.clone().or_else(|| {
        let state = crate::fsutil::xdg("XDG_STATE_HOME", ".local/state")?;
        let base = state.join("linear-time");
        Some(match &conf.name {
            None => base.join("queue"),
            Some(n) => n.path_in(&base.join("queues")),
        })
    })
}

/// Every live ticket, in line; the dead (their process gone from this machine) removed.
pub fn tickets(dir: &Path, age_step: f64) -> Result<Vec<Ticket>> {
    let host = fsutil::hostname();
    let mut out = vec![];
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(crate::error::io(dir, &e)),
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let Some(t) = std::fs::read_to_string(&p)
            .ok()
            .and_then(|s| serde_json::from_str::<Ticket>(&s).ok())
        else {
            continue;
        };
        // A ticket is its file: an `id` from inside it that is not its file's name is no
        // ticket of lt's, and nothing is ever removed or rewritten by it.
        if p.file_stem().and_then(|s| s.to_str()) != Some(t.id.as_str())
            || !NameRule::Ticket.holds(&t.id)
        {
            eprintln!(
                "lt: {}: its id {:?} is not its file's name, or no ticket's id: no ticket of lt's, passed over",
                p.display(),
                t.id
            );
            continue;
        }
        // Dead, unless what its command started still runs (`Ticket::left`): that holds.
        if t.host == host && !t.alive() && t.left().is_none() {
            let _ = fsutil::remove(&p);
            continue;
        }
        out.push(t);
    }
    let now = real_now();
    out.sort_by(|a, b| a.place(now, age_step).cmp(&b.place(now, age_step)));
    Ok(out)
}

/// A ticket's file in the queue's directory, by its id as a `Name` (`NameRule::Ticket`): so no id,
/// read from a ticket or made, names a file outside the queue's directory.
pub(super) fn ticket_path(dir: &Path, id: &str) -> Result<PathBuf> {
    Ok(Name::<of::Ticket>::checked(id)?.file_in(dir, ".json"))
}

pub(super) fn write_ticket(dir: &Path, t: &Ticket) -> Result<()> {
    let text = serde_json::to_string(t).map_err(|e| Error(e.to_string()))?;
    fsutil::write_by_rename(&ticket_path(dir, &t.id)?, text.as_bytes())
}

/// The machine's load per core, one minute's (`LINEAR_TIME_FAKE_LOAD` stands it in, for tests).
pub fn load_a_core() -> Option<f64> {
    if let Some(v) = crate::test_var("LINEAR_TIME_FAKE_LOAD")
        .and_then(|v| v.into_string().ok())
        .and_then(|s| s.parse().ok())
    {
        return Some(v);
    }
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get) as f64;
    crate::timer::loadavg().map(|l| l[0] / cores)
}

/// Free bytes of the file system holding `path`.
pub fn free_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs fills the struct it is given from a path that is a valid C string.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: as above: `c` lives across the call and `s` is a valid out-pointer.
    let r = unsafe { libc::statvfs(c.as_ptr(), &raw mut s) };
    // `f_bavail` is a u32 on macOS and a u64 on Linux: the conversion is needed on the one and
    // is the same type on the other.
    #[cfg_attr(
        target_os = "linux",
        allow(
            clippy::useless_conversion,
            reason = "f_bavail is already a u64 on Linux"
        )
    )]
    let avail = u64::from(s.f_bavail);
    (r == 0).then(|| avail * s.f_frsize)
}

/// Now by the system's clock, in seconds: arrival and aging are the machine's, not the
/// configured clock's (which tests stand still).
pub fn real_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

pub(super) fn machine(conf: &QueueConf) -> Machine {
    let mut free = BTreeMap::new();
    for c in conf.classes.values() {
        if let Some((p, _)) = &c.free_disk
            && let Some(f) = free_bytes(p)
        {
            free.insert(p.clone(), f);
        }
    }
    Machine {
        now: real_now(),
        age_step: conf.age_step,
        load: load_a_core(),
        free,
    }
}
