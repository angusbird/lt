// SPDX-License-Identifier: MIT OR Apache-2.0
//! How the cache talks to a tracker: how many items one call asks for, how many calls may be
//! in flight together, how long between them, and what is done when one fails.
//!
//! The settings are `[issues.requests]` (every tracker's baseline) laid under
//! `[trackers.NAME.requests]`, each by the levels' one rule; an adapter states its own limits
//! (the largest batch, how many calls may overlap), and a setting past one is clamped and
//! said by `lt config`.
//!
//! **No daemon:** every `lt` talks to the tracker itself, so what must hold across processes
//! is kept in the copy's directory. `min_interval` is the last call's time in
//! `.requests.json`, read and written under `.requests.lock` for the instant of deciding;
//! `at_once` is that many slot locks (`.slot-N.lock`), one held for each call in flight. Both
//! are advisory locks the system drops when their holder dies, so a killed `lt` holds nothing.
//!
//! **A failure** is the adapter's to read ([`Failure`]): a lasting one (refused, not found) is
//! returned at once; a passing one (the network, the tracker's own fault) is tried again by
//! `retry`'s steps; a word to slow down is waited out by the same steps where `on_limit =
//! "wait"`, or returned where `"fail"`. All waiting, for a slot, the interval and the steps, is
//! bounded by `max_wait`. Where a tracker gives no time to wait (as `gh` does not, unless
//! asked for its headers), the steps are the wait.
//!
//! The adapter's outward calls go through [`paced`]; the cache installs the settings for its
//! tracker ([`install`]). With nothing installed (a command that opened no cache), a call is
//! made as it is.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::error::{Error, Result};
use crate::fsutil::{self, Lock};

/// How a tracker's call failed, as its adapter reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Waiting will not mend it (refused, not found, a bad request).
    Lasting,
    /// It may pass, and the call may have reached the tracker (a timeout, a reset, the
    /// tracker's own fault): a read is tried again, a write never by itself.
    Passing,
    /// It failed before anything reached the tracker (its host not found, the connection
    /// refused, no network): sending it again cannot make anything twice.
    Unsent,
    /// The tracker asks for fewer calls.
    SlowDown,
}

/// What an adapter can do at most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Items one call can ask for.
    pub batch: u32,
    /// Calls that may be in flight together.
    pub at_once: u32,
}

/// When a word to slow down is waited out, or returned (and the write queued, where `Queue`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum OnLimit {
    #[default]
    Wait,
    Queue,
    Fail,
}

/// A write the tracker cannot take now: an error (`Send`), or kept and sent later (`Queue`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Writes {
    #[default]
    Send,
    Queue,
}

/// When a waiting write's placeholders are filled: as it is sent, or as it is queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StampAt {
    #[default]
    Send,
    Queue,
}

/// What a read shows of writes not yet sent: laid over the copy as if made, each change
/// marked (`Applied`); listed at an item's head alone (`Marked`); nothing (`Hidden`: `lt issue
/// pending` is the only place they show).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum Pending {
    #[default]
    Applied,
    Marked,
    Hidden,
}

/// When refreshes that could not be made are made: at the next command that talks to the
/// tracker, once so many wait, or once the oldest has waited so many seconds. `lt issue sync`
/// makes them whatever this says.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Flush {
    #[default]
    Now,
    After(u32),
    Every(f64),
}

/// `retry`: how often a passing failure is tried again, and how long between.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Retry {
    pub times: u32,
    /// Seconds before the first try again; each next step `factor` times the last, at most
    /// `at_most` seconds.
    pub first: f64,
    pub factor: f64,
    pub at_most: f64,
}

impl Retry {
    /// Seconds to wait before try number `n` again (0 is the first retry).
    pub fn step(&self, n: u32) -> f64 {
        (self.first * self.factor.powi(n.try_into().unwrap_or(i32::MAX))).min(self.at_most)
    }
}

/// One tracker's settings, as configured and then clamped by its adapter.
#[derive(Clone, Debug, PartialEq)]
pub struct Requests {
    pub batch: u32,
    pub at_once: u32,
    /// Seconds between calls.
    pub min_interval: f64,
    pub retry: Retry,
    pub on_limit: OnLimit,
    /// Seconds a call may wait in all, for a slot, the interval and its retries.
    pub max_wait: f64,
    pub writes: Writes,
    pub stamp_at: StampAt,
    pub flush: Flush,
    pub pending: Pending,
}

impl Default for Requests {
    fn default() -> Self {
        Requests {
            batch: 50,
            at_once: 1,
            min_interval: 0.25,
            retry: Retry {
                times: 3,
                first: 2.0,
                factor: 2.0,
                at_most: 60.0,
            },
            on_limit: OnLimit::Wait,
            max_wait: 600.0,
            writes: Writes::Send,
            stamp_at: StampAt::Send,
            flush: Flush::Now,
            pending: Pending::Applied,
        }
    }
}

impl Requests {
    /// These settings within the adapter's limits, and a line for each that was clamped. The
    /// built-in value clamped (a files tracker's batch of 50) is clamped and not said: no one
    /// set it, and every such tracker would say it.
    #[must_use]
    pub fn clamped(&self, limits: Limits, adapter: &str) -> (Requests, Vec<String>) {
        let mut r = self.clone();
        let mut said = vec![];
        let built_in = Requests::default();
        if r.batch > limits.batch && r.batch != built_in.batch {
            said.push(format!(
                "batch = {} is clamped to {}: the most {adapter} takes",
                r.batch, limits.batch
            ));
        }
        r.batch = r.batch.min(limits.batch);
        if r.at_once > limits.at_once && r.at_once != built_in.at_once {
            said.push(format!(
                "at_once = {} is clamped to {}: the most {adapter} takes",
                r.at_once, limits.at_once
            ));
        }
        r.at_once = r.at_once.min(limits.at_once);
        (r, said)
    }
}

/// The adapter's name, as a clamp is said.
pub fn adapter_of(kind: &crate::config::TrackerKind) -> &'static str {
    match kind {
        crate::config::TrackerKind::Github { .. } => "GitHub",
        crate::config::TrackerKind::Files { .. } => "the files adapter",
    }
}

/// What a tracker of this kind can be asked for at most, without opening it (`lt config`).
pub fn limits_of(kind: &crate::config::TrackerKind) -> Limits {
    match kind {
        #[cfg(feature = "github")]
        crate::config::TrackerKind::Github { .. } => crate::github::adapter::GitHub::LIMITS,
        _ => Limits {
            batch: 1,
            at_once: 1,
        },
    }
}

struct Pacer {
    dir: PathBuf,
    r: Requests,
    classify: fn(&str) -> Failure,
}

static PACER: Mutex<Option<Pacer>> = Mutex::new(None);

/// The settings this process's tracker calls follow, kept in the copy's directory `dir`, with
/// the adapter's reading of its failures.
pub fn install(dir: &Path, r: &Requests, classify: fn(&str) -> Failure) {
    if let Ok(mut p) = PACER.lock() {
        *p = Some(Pacer {
            dir: dir.to_path_buf(),
            r: r.clone(),
            classify,
        });
    }
}

/// What a write's error says where it failed in a way that may have reached the tracker: it is
/// never sent again by itself, and the person is told to look first.
pub const MAY_HAVE_POSTED: &str = "may have been posted: look before you retry";

/// One outward read, `what` naming it in errors and the trace: in a slot, after the interval,
/// tried again as its failures allow.
pub fn paced<T>(what: &str, call: impl FnMut() -> Result<T>) -> Result<T> {
    paced_as(what, false, call)
}

/// One outward write: as `paced`, but tried again only where it failed before anything was
/// sent, or the tracker asked for fewer calls. A failure that may have reached the tracker
/// comes back saying it `MAY_HAVE_POSTED`.
pub fn paced_write<T>(what: &str, call: impl FnMut() -> Result<T>) -> Result<T> {
    paced_as(what, true, call)
}

fn paced_as<T>(what: &str, write: bool, call: impl FnMut() -> Result<T>) -> Result<T> {
    let p = PACER
        .lock()
        .ok()
        .and_then(|p| p.as_ref().map(|p| (p.dir.clone(), p.r.clone(), p.classify)));
    match p {
        None => {
            let mut call = call;
            trace(what, now());
            call()
        }
        Some((dir, r, classify)) => paced_in(&dir, &r, classify, what, write, call),
    }
}

/// `paced`, with the settings given: what the tests drive.
pub fn paced_in<T>(
    dir: &Path,
    r: &Requests,
    classify: fn(&str) -> Failure,
    what: &str,
    write: bool,
    mut call: impl FnMut() -> Result<T>,
) -> Result<T> {
    let began = Instant::now();
    let left = |began: Instant| Duration::from_secs_f64(r.max_wait).saturating_sub(began.elapsed());
    let mut tries = 0u32;
    loop {
        let result = {
            let _slot = slot(dir, r.at_once, left(began))?.ok_or_else(|| {
                Error(format!(
                    "{what}: waited max_wait ({}) for one of {} slot(s) to the tracker; nothing was sent",
                    crate::clock::duration(r.max_wait / 60.0, false),
                    r.at_once
                ))
            })?;
            interval(dir, r.min_interval, left(began), what)?;
            call()
        };
        let err = match result {
            Ok(v) => return Ok(v),
            Err(e) => e,
        };
        let kind = classify(&err.0);
        let why = match kind {
            Failure::Lasting => return Err(err),
            Failure::SlowDown if r.on_limit != OnLimit::Wait => {
                return Err(Error(format!(
                    "{} (the tracker asks for fewer calls; on_limit = \"{}\")",
                    err.0,
                    if r.on_limit == OnLimit::Fail {
                        "fail"
                    } else {
                        "queue"
                    }
                )));
            }
            Failure::SlowDown => "the tracker asks for fewer calls",
            Failure::Passing if write => {
                return Err(Error(format!("{} ({what}: {MAY_HAVE_POSTED})", err.0)));
            }
            Failure::Passing => "it may pass",
            Failure::Unsent => "nothing was sent",
        };
        let step = r.retry.step(tries);
        if tries >= r.retry.times || began.elapsed().as_secs_f64() + step > r.max_wait {
            return Err(Error(format!(
                "{} (tried {} time{}; {why}, but retry and max_wait allow no more)",
                err.0,
                tries + 1,
                if tries == 0 { "" } else { "s" }
            )));
        }
        tries += 1;
        std::thread::sleep(Duration::from_secs_f64(step.max(0.0)));
    }
}

/// Hold one of `at_once` slots, waiting up to `wait` for one; None where none came free.
fn slot(dir: &Path, at_once: u32, wait: Duration) -> Result<Option<Lock>> {
    let n = at_once.max(1);
    if n == 1 {
        return Lock::take(&dir.join(".slot-0.lock"), wait);
    }
    let began = Instant::now();
    loop {
        for i in 0..n {
            if let Some(l) = Lock::take(&dir.join(format!(".slot-{i}.lock")), Duration::ZERO)? {
                return Ok(Some(l));
            }
        }
        if began.elapsed() >= wait {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Wait until `min_interval` seconds have passed since the last call to this tracker from any
/// process, and mark this one's time. A state that cannot be read is no last call.
/// Wait out the interval since the last call of any `lt` on this copy, then take this call's
/// time as the last. Its trace line is written while the lock is held and with the same time,
/// so the trace shows the spacing the lock keeps, whatever the scheduler does after.
fn interval(dir: &Path, min_interval: f64, wait: Duration, what: &str) -> Result<()> {
    if min_interval <= 0.0 {
        trace(what, now());
        return Ok(());
    }
    let Some(_lock) = Lock::take(&dir.join(".requests.lock"), wait)? else {
        trace(what, now());
        return Ok(());
    };
    let path = dir.join(".requests.json");
    let last = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("last").and_then(serde_json::Value::as_f64));
    if let Some(last) = last {
        let gap = last + min_interval - now();
        if gap > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(gap.min(wait.as_secs_f64())));
        }
    }
    let at = now();
    trace(what, at);
    let text = serde_json::json!({"last": at}).to_string();
    fsutil::write_by_rename(&path, text.as_bytes())
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Each call made, with the system's time, to `LINEAR_TIME_TRACE_CALLS`'s file where set (the
/// tests read the spacing and the tries from it).
fn trace(what: &str, at: f64) {
    if let Some(p) = crate::test_var("LINEAR_TIME_TRACE_CALLS") {
        fsutil::named(Path::new(&p), false);
        let _ = fsutil::append_line(Path::new(&p), &format!("{at:.3} {what}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn quick() -> Requests {
        Requests {
            min_interval: 0.0,
            retry: Retry {
                times: 3,
                first: 0.001,
                factor: 2.0,
                at_most: 0.01,
            },
            ..Requests::default()
        }
    }

    fn by_text(e: &str) -> Failure {
        if e.contains("slow") {
            Failure::SlowDown
        } else if e.contains("502") {
            Failure::Passing
        } else {
            Failure::Lasting
        }
    }

    /// A call that fails with `errors` in turn, then answers; and how often it was made.
    fn calls(dir: &Path, r: &Requests, errors: &[&str]) -> (Result<u32>, u32) {
        let n = Cell::new(0u32);
        let out = paced_in(dir, r, by_text, "a call", false, || {
            let i = n.get();
            n.set(i + 1);
            match errors.get(i as usize) {
                Some(e) => Err(Error((*e).to_string())),
                None => Ok(i),
            }
        });
        (out, n.get())
    }

    #[test]
    fn a_passing_failure_is_tried_again_and_a_lasting_one_is_not() {
        let d = tempfile::tempdir().unwrap();
        let (out, n) = calls(d.path(), &quick(), &["HTTP 502", "HTTP 502"]);
        assert_eq!((out.unwrap(), n), (2, 3));
        let (out, n) = calls(d.path(), &quick(), &["HTTP 404: Not Found"]);
        assert_eq!(n, 1);
        assert_eq!(out.unwrap_err().0, "HTTP 404: Not Found");
        let (out, n) = calls(d.path(), &quick(), &["HTTP 502"; 9]);
        assert_eq!(n, 4, "the first try and three more");
        assert!(out.unwrap_err().0.contains("tried 4 times"));
    }

    #[test]
    fn a_word_to_slow_down_is_waited_out_or_returned() {
        let d = tempfile::tempdir().unwrap();
        let (out, n) = calls(d.path(), &quick(), &["slow down"]);
        assert_eq!((out.unwrap(), n), (1, 2));
        let fail = Requests {
            on_limit: OnLimit::Fail,
            ..quick()
        };
        let (out, n) = calls(d.path(), &fail, &["slow down"]);
        assert_eq!(n, 1);
        assert!(out.unwrap_err().0.contains("on_limit = \"fail\""));
    }

    #[test]
    fn max_wait_bounds_the_retries() {
        let d = tempfile::tempdir().unwrap();
        let r = Requests {
            max_wait: 0.05,
            retry: Retry {
                times: 100,
                first: 0.02,
                factor: 1.0,
                at_most: 1.0,
            },
            ..quick()
        };
        let began = Instant::now();
        let (out, n) = calls(d.path(), &r, &["HTTP 502"; 200]);
        assert!(out.is_err());
        assert!(n <= 4, "{n} tries in 50 ms of steps of 20");
        assert!(began.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn calls_are_spaced_by_min_interval() {
        let d = tempfile::tempdir().unwrap();
        let r = Requests {
            min_interval: 0.05,
            ..quick()
        };
        let began = Instant::now();
        for _ in 0..4 {
            calls(d.path(), &r, &[]).0.unwrap();
        }
        assert!(
            began.elapsed() >= Duration::from_millis(150),
            "three gaps of 50 ms at least: {:?}",
            began.elapsed()
        );
    }

    #[test]
    fn a_slot_is_one_of_at_once() {
        let d = tempfile::tempdir().unwrap();
        let a = slot(d.path(), 2, Duration::ZERO).unwrap();
        let b = slot(d.path(), 2, Duration::ZERO).unwrap();
        let c = slot(d.path(), 2, Duration::from_millis(30)).unwrap();
        assert!(a.is_some() && b.is_some());
        assert!(c.is_none(), "both slots are held");
        drop(a);
        assert!(slot(d.path(), 2, Duration::ZERO).unwrap().is_some());
    }

    #[test]
    fn settings_past_an_adapters_limits_are_clamped_and_said() {
        let r = Requests {
            batch: 500,
            at_once: 9,
            ..Requests::default()
        };
        let (c, said) = r.clamped(
            Limits {
                batch: 50,
                at_once: 4,
            },
            "GitHub",
        );
        assert_eq!((c.batch, c.at_once), (50, 4));
        assert_eq!(said.len(), 2);
        assert!(said[0].contains("batch = 500 is clamped to 50: the most GitHub takes"));
        // The built-in batch, past a files tracker's 1: clamped, and not said.
        let (c, said) = Requests::default().clamped(
            Limits {
                batch: 1,
                at_once: 1,
            },
            "the files adapter",
        );
        assert_eq!((c.batch, c.at_once), (1, 1));
        assert_eq!(said.len(), 0);
    }
}
