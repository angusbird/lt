// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt issue`: a tracker's items read and written through one door, so that reading costs no
//! call to the tracker where the copy will do, a write is never made twice, and the copy is
//! refreshed for exactly what changed. One copy, lock and freshness a tracker.
//!
//! Reads (`view`, `list`, `search`, `sql`) come from the copy. A read that finds the copy older
//! than the tracker's `stale_minutes` brings it up to date first, so it never trails by more
//! than that for whoever is reading; `view --live` reads the tracker itself and refreshes the
//! copy on the way.
//!
//! Writes (`comment`, `create`, `edit`, `label`, `close`, `sub`) are refused before anything is
//! sent where the tracker cannot make them; otherwise they go to the tracker once and then
//! refresh the copy of what they wrote. A body is stamped on the way out (its placeholders
//! filled from the clock and the record, `lt stamp`'s language), checked against the tracker's
//! `refuse` patterns (and a comment's first line against `mark`); a title, a label's, an
//! assignee's and a milestone's name are stamped as strictly and checked too, and every text of
//! a write is checked once more as it is sent (`op_refused`); the file is rewritten with
//! what was posted only after the post succeeded, so a failed post tried again is stamped
//! afresh.
//!
//! One update of a copy at a time: an advisory lock on its `.lock`, which the system releases
//! when its holder exits or dies, so a killed process never keeps it. A refresh that cannot be
//! made now (the lock held past a minute, the tracker failing) queues its keys in `.pending`,
//! appended a line at a time, and the next sync makes it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::copy;
use super::model::display;
use super::tracker::Tracker;
use crate::bail;
use crate::config::{self, Config, TrackerKind};
use crate::error::Result;
use crate::fsutil::{Lock, append_line, write_by_rename};

const SYNCED: &str = ".synced";
pub(super) const PENDING: &str = ".pending";
pub(super) const LOCK: &str = ".lock";

/// The adapter for a tracker's configuration.
pub fn open_tracker(
    tc: &config::Tracker,
    copy: &Path,
    config: &Config,
) -> Result<Box<dyn Tracker>> {
    match &tc.kind {
        #[cfg(feature = "github")]
        TrackerKind::Github { repo } => Ok(Box::new(
            crate::github::adapter::GitHub::new(repo).batch(tc.requests.batch),
        )),
        #[cfg(not(feature = "github"))]
        TrackerKind::Github { .. } => bail!("{}", crate::cli::NO_GITHUB),
        TrackerKind::Files {
            dir,
            author,
            read_only,
        } => Ok(Box::new(super::files::Files::new(
            dir,
            author.clone(),
            *read_only,
            copy,
            config.clock()?,
        ))),
    }
}

/// How a tracker of this kind's failed calls are read (the adapter's `failure`, as a function
/// the pacer can keep).
fn failure_of(kind: &TrackerKind) -> fn(&str) -> crate::requests::Failure {
    match kind {
        #[cfg(feature = "github")]
        TrackerKind::Github { .. } => crate::github::gh::failure,
        _ => |_| crate::requests::Failure::Lasting,
    }
}

pub struct Cache {
    pub config: Config,
    pub tc: config::Tracker,
    pub dir: PathBuf,
    pub(super) tracker: Box<dyn Tracker>,
    /// How it talks to the tracker, clamped to the adapter's limits.
    pub req: crate::requests::Requests,
    /// What reads show of writes not yet sent (`[requests] pending`, or `--pending`).
    pub show: crate::requests::Pending,
}

/// A copy made for another tracker than this one (or before lt kept which) is not read as
/// this one's: what in it is the tracker's word is removed under the copy's lock, so the next
/// read fetches it afresh. The writes waiting stay, each held by its own address.
fn not_anothers(dir: &Path, t: &dyn Tracker) -> Result<()> {
    let address = t.address();
    let foreign = |d: &Path| copy::read_state(d).is_some_and(|s| s.made_for != address);
    if !foreign(dir) {
        return Ok(());
    }
    let Some(_lock) = Lock::take(&dir.join(LOCK), Cache::lock_wait())? else {
        bail!("the copy is busy (another update holds it): try again");
    };
    if let Some(s) = copy::read_state(dir).filter(|s| s.made_for != address) {
        let was = if s.made_for.is_empty() {
            "before lt kept which tracker a copy is of".to_string()
        } else {
            format!("of {}", s.made_for)
        };
        eprintln!(
            "lt: the copy in {} was made {was}, not of {address}: it is made again from the tracker",
            dir.display()
        );
        for p in copy::tracker_files(dir) {
            if p.is_dir() {
                crate::fsutil::remove_dir_all(&p)?;
            } else {
                crate::fsutil::remove(&p)?;
            }
        }
    }
    Ok(())
}

/// A key as given: `#412` is `412`. One that fails the copy's one check of a key
/// (`copy::is_item_key`) is refused before anything is read or written for it.
pub(super) fn key_of(given: &str) -> Result<String> {
    let key = given.trim().trim_start_matches('#').to_string();
    if !copy::is_item_key(&key) {
        bail!(
            "{given:?} is no item's key (letters, digits, `.`, `_` and `-`, not beginning with `.`, and none of the copy's own names): refused"
        );
    }
    Ok(key)
}

pub(super) fn shown(keys: &[String]) -> String {
    keys.iter()
        .map(|k| display(k, k.parse().ok()))
        .collect::<Vec<_>>()
        .join(" ")
}

impl Cache {
    pub fn open(name: Option<&str>) -> Result<Cache> {
        let config = crate::config::load(true)?;
        crate::state::ensure(&config.root)?;
        let tc = config.tracker(name)?.clone();
        let dir = config.issues_dir(&tc.name);
        let tracker = open_tracker(&tc, &dir, &config)?;
        let (requests, _) = tc
            .requests
            .clamped(tracker.limits(), crate::requests::adapter_of(&tc.kind));
        crate::requests::install(&dir, &requests, failure_of(&tc.kind));
        not_anothers(&dir, tracker.as_ref())?;
        Ok(Cache {
            config,
            tc,
            dir,
            tracker,
            show: requests.pending,
            req: requests,
        })
    }

    /// The tracker, for one call: each call is traced to `LINEAR_TIME_TRACE_TRACKER`'s file
    /// where it is set (the tests count calls by it, whatever the adapter).
    pub(super) fn t(&self, op: &str) -> &dyn Tracker {
        if let Some(p) = crate::test_var("LINEAR_TIME_TRACE_TRACKER") {
            crate::fsutil::named(Path::new(&p), false);
            let _ = append_line(Path::new(&p), &format!("{} {op}", self.tc.name));
        }
        self.tracker.as_ref()
    }

    /// The writes waiting for this tracker: what the overlay shows and what a new write to
    /// the same item waits behind. One queued for another is held apart.
    pub(super) fn ours(&self) -> Result<super::outbox::Store> {
        let address = self.tracker.address();
        let mut store = self.outbox().read()?;
        store
            .entries
            .retain(|e| super::outbox::queued_elsewhere(e, &address).is_none());
        Ok(store)
    }

    /// What a new write to an item waits behind: this tracker's writes, and those with no
    /// address queued under its name, which `--to` may yet send here.
    pub(super) fn holding(&self) -> Result<super::outbox::Store> {
        let address = self.tracker.address();
        let mut store = self.outbox().read()?;
        store.entries.retain(|e| {
            e.made_for.is_empty() || super::outbox::queued_elsewhere(e, &address).is_none()
        });
        Ok(store)
    }

    /// How long a lock is waited for (`LINEAR_TIME_LOCK_WAIT`, 60 s): the copy's, and the
    /// sender's where the person changes what waits.
    pub(super) fn lock_wait() -> Duration {
        let secs = std::env::var("LINEAR_TIME_LOCK_WAIT")
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(60.0);
        Duration::from_secs_f64(secs.max(0.0))
    }

    pub(super) fn lock(&self) -> Result<Option<Lock>> {
        Lock::take(&self.dir.join(LOCK), Self::lock_wait())
    }

    /// The refreshes waiting (each item once, however often it was asked for), with when the
    /// first of each was asked (seconds since the epoch; 0 where a line holds no time).
    pub(super) fn pending_since(&self) -> BTreeMap<String, f64> {
        let mut out: BTreeMap<String, f64> = BTreeMap::new();
        let text = std::fs::read_to_string(self.dir.join(PENDING)).unwrap_or_default();
        for l in whole_lines(&text).lines() {
            let mut f = l.split('\t');
            let key = f.next().unwrap_or("").trim();
            if key.is_empty() {
                continue;
            }
            let at = f.next().and_then(|t| t.trim().parse().ok()).unwrap_or(0.0);
            let e = out.entry(key.to_string()).or_insert(at);
            *e = e.min(at);
        }
        out
    }

    /// The keys refreshed (`done`) taken out of the refreshes waiting; a line appended by
    /// another `lt` since they were read is kept. Called under the copy's lock, which every
    /// reader of the file that empties it holds; an append takes no lock, so one made between
    /// this read and its rename is lost, and the next sync fetches that item by its time.
    pub(super) fn forget_pending(&self, done: &BTreeSet<String>) -> Result<()> {
        let p = self.dir.join(PENDING);
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        write_by_rename(&p, without_keys(&text, done).as_bytes())
    }

    pub(super) fn pending(&self) -> BTreeSet<String> {
        self.pending_since().into_keys().collect()
    }

    pub(super) fn queue(&self, keys: &[String]) {
        let now = self.config.clock().map_or(0.0, |c| c.epoch());
        for k in keys {
            let _ = append_line(&self.dir.join(PENDING), &format!("{k}\t{now}"));
        }
    }

    /// When the copy was last brought up to date, as seconds since the epoch.
    pub(super) fn synced(&self) -> Option<f64> {
        std::fs::read_to_string(self.dir.join(SYNCED))
            .ok()
            .and_then(|s| s.trim().parse().ok())
    }

    pub(super) fn stale(&self) -> bool {
        let now = self.config.clock().map_or(0.0, |c| c.epoch());
        self.synced()
            .is_none_or(|t| now - t > self.tc.stale_minutes * 60.0)
    }

    /// The copy brought up to date for these keys, under the lock (taken by the caller).
    pub(super) fn update(
        &self,
        keys: Option<&BTreeSet<String>>,
        full: bool,
    ) -> Result<copy::Summary> {
        let what = match keys {
            Some(k) => format!("fetch {}", k.iter().cloned().collect::<Vec<_>>().join(",")),
            None => "changed".to_string(),
        };
        let summary = copy::update(self.t(&what), &self.dir, keys, full, &self.times()?)?;
        self.export_pages();
        Ok(summary)
    }

    /// After an update, the pages exported where `pages` names (allowed): said, never fatal,
    /// where they cannot be written; the copy itself is up to date either way.
    pub(super) fn export_pages(&self) {
        let Some(to) = &self.tc.pages else { return };
        let at = self.config.clock().map_or_else(
            |_| String::new(),
            |c| {
                format!(
                    "{} {}",
                    c.show(c.epoch(), Some(crate::clock::Form::Datetime)),
                    c.zone_name()
                )
            },
        );
        match super::pages::export_pages(&self.dir, to, &self.tracker.describe(), &at) {
            Err(why) => eprintln!("lt: the pages were not written to {}: {why}", to.display()),
            Ok(e) if e.newly_left && !e.left.is_empty() => eprintln!(
                "lt: in {}, not lt's (a person's, or changed since lt wrote them), so left as they are and their pages not exported: {}",
                to.display(),
                e.left.join(", ")
            ),
            Ok(_) => {}
        }
    }

    /// The pages' times: in the zone in force.
    pub(super) fn times(&self) -> Result<copy::Times> {
        Ok(copy::Times::Zone(self.config.clock()?))
    }

    /// Refresh the copy of these keys there and then; where that cannot be done, queue them.
    pub(super) fn refresh(&self, keys: &[String]) -> bool {
        let wanted: BTreeSet<String> = keys.iter().cloned().collect();
        let Ok(Some(lock)) = self.lock() else {
            self.queue(keys);
            eprintln!(
                "(the copy is busy: {} queued for the next sync)",
                shown(keys)
            );
            return false;
        };
        let r = self.update(Some(&wanted), false);
        if r.is_ok() {
            self.index_after_update();
        }
        drop(lock);
        match r {
            Ok(_) => true,
            Err(why) => {
                self.queue(keys);
                eprintln!(
                    "(the copy of {} could not be refreshed now: queued for the next sync; {why})",
                    shown(keys)
                );
                false
            }
        }
    }

    /// Bring the whole copy up to date: what is pending, then whatever changed.
    pub fn sync(&self, full: bool) -> Result<copy::Summary> {
        // What waits goes first; the sync then fetches what it changed.
        self.drain(false);
        let Some(lock) = self.lock()? else {
            bail!("the copy is busy (another update holds it): not synced now")
        };
        let pending = self.pending();
        let mut summary = self.update(None, full)?;
        if !pending.is_empty()
            && let Some(state) = copy::read_state(&self.dir)
        {
            let wanted: BTreeSet<String> = pending
                .iter()
                .filter(|&k| state.items.contains_key(k))
                .cloned()
                .collect();
            if !wanted.is_empty() {
                let more = self.update(Some(&wanted), false)?;
                summary.fetched += more.fetched;
                summary.added.extend(more.added);
                summary.changed.extend(more.changed);
            }
        }
        self.forget_pending(&pending)?;
        let now = self.config.clock()?.epoch();
        write_by_rename(&self.dir.join(SYNCED), format!("{now}\n").as_bytes())?;
        // The archive's check, where it is due: said, never fatal (the copy is up to date).
        let items = copy::read_state(&self.dir).map_or(0, |s| s.items.len());
        if super::archive::due(&self.dir, &self.tc.archive, items, now)
            && let Err(why) = self.archive_step(false)
        {
            eprintln!("(the copy's old items were not archived now: {why})");
        }
        self.index_after_update();
        drop(lock);
        Ok(summary)
    }

    /// Every item a waiting write names (any tracker's): never archived while it waits.
    fn held_keys(&self) -> Result<BTreeSet<String>> {
        Ok(self
            .outbox()
            .read()?
            .entries
            .iter()
            .flat_map(|e| e.op.keys())
            .map(str::to_string)
            .collect())
    }

    /// The archive step, under the copy's lock (taken by the caller): the old items the rules
    /// want rolled into the archive, the lists written again, and the pages exported.
    fn archive_step(&self, dry_run: bool) -> Result<super::archive::Step> {
        let now = self.config.clock()?.epoch();
        let step = super::archive::run(
            &self.dir,
            &self.tracker.address(),
            &self.tc.archive,
            now,
            &self.held_keys()?,
            dry_run,
        )?;
        if !dry_run && !step.archived.is_empty() {
            copy::write_indexes(self.tracker.as_ref(), &self.dir, &self.times()?)?;
            self.export_pages();
        }
        Ok(step)
    }

    /// `lt issue status`: read from the copy alone, with no call to the tracker.
    pub(super) fn status(&self) -> Result<()> {
        let clock = self.config.clock()?;
        let show = |t: f64| {
            format!(
                "{} {}",
                clock.show(t, Some(crate::clock::Form::Datetime)),
                clock.zone_name()
            )
        };
        println!("{}", self.as_of()?);
        println!("kept in {}", self.dir.display());
        let state = copy::read_state(&self.dir);
        let total = state.as_ref().map_or(0, |s| s.items.len());
        let loose = copy::loose_keys(&self.dir).len();
        println!("items: {total} ({loose} loose)");
        for l in super::archive::status_lines(&self.dir, &self.tc.archive, &show) {
            println!("{l}");
        }
        let waiting = self.ours()?.entries.len();
        let pending = self.pending().len();
        println!("writes waiting to be sent: {waiting}; items waiting to be refreshed: {pending}");
        Ok(())
    }

    /// `lt issue archive`: the step now, whatever `min_items` and `every` say.
    pub(super) fn archive_now(&self, dry_run: bool) -> Result<()> {
        let Some(lock) = self.lock()? else {
            bail!("the copy is busy (another update holds it): not archived now")
        };
        if copy::read_state(&self.dir).is_none() {
            bail!("there is no copy yet: `lt issue sync` first");
        }
        let step = self.archive_step(dry_run)?;
        if !dry_run {
            self.index_after_update();
        }
        drop(lock);
        for (k, file) in &step.archived {
            println!("{}\t{file}", display(k, k.parse().ok()));
        }
        let n = step.archived.len();
        println!(
            "{} {n} item{} into {} archive{}, freeing {} of loose files",
            if dry_run { "would archive" } else { "archived" },
            if n == 1 { "" } else { "s" },
            step.files.len(),
            if step.files.len() == 1 { "" } else { "s" },
            crate::term::bytes(step.freed)
        );
        Ok(())
    }

    /// Archived items written loose again (`lt issue unarchive`, and before a write to one).
    pub(super) fn unarchive(&self, keys: &BTreeSet<String>) -> Result<Vec<String>> {
        let Some(lock) = self.lock()? else {
            bail!("the copy is busy (another update holds it): try again")
        };
        let back = copy::unarchive(self.tracker.as_ref(), &self.dir, keys, &self.times()?)?;
        if !back.is_empty() {
            self.index_after_update();
            self.export_pages();
        }
        drop(lock);
        Ok(back)
    }

    /// After the copy changed, under its lock: the index brought up to date with it. A failure
    /// is said and is not fatal: the index is left stale, and the next query builds it again.
    #[cfg(feature = "sql")]
    pub(super) fn index_after_update(&self) {
        if let Err(why) = super::index::refresh(&self.dir, self.tc.name.as_str(), &self.tc.index) {
            eprintln!(
                "(the index could not be brought up to date: {why}; the next query builds it)"
            );
        }
    }

    #[cfg(not(feature = "sql"))]
    #[allow(clippy::unused_self)] // the same call as the build with SQL
    pub(super) fn index_after_update(&self) {}

    /// Before a read: a sync where the copy is stale; said, never fatal, where it cannot be made.
    pub fn fresh(&self) {
        if self.stale()
            && let Err(why) = self.sync(false)
        {
            eprintln!("(the copy could not be brought up to date: {why}; reading it as it is)");
        }
    }

    pub fn as_of(&self) -> Result<String> {
        let clock = self.config.clock()?;
        Ok(match self.synced() {
            Some(t) => format!(
                "the copy as brought up to date with {} at {} {}",
                self.tracker.describe(),
                clock.show(t, Some(crate::clock::Form::Datetime)),
                clock.zone_name()
            ),
            None => "the copy, of no known age".to_string(),
        })
    }

    pub(super) fn say_age(&self) {
        let clock = self.config.clock().ok();
        let when = match (self.synced(), &clock) {
            (Some(t), Some(c)) => format!("{} {}", c.show(t, None), c.zone_name()),
            _ => "no known time".into(),
        };
        let pending: Vec<String> = self.pending().into_iter().collect();
        let waiting = if pending.is_empty() {
            String::new()
        } else {
            format!("; waiting to be refreshed: {}", shown(&pending))
        };
        eprintln!(
            "(the copy was last brought up to date with {} at {when}{waiting})",
            self.tracker.describe()
        );
    }
}

/// A file's whole lines: a last line without its newline is one another writer is appending,
/// half visible, and is left for the next read (`12` read for `1234`).
fn whole_lines(text: &str) -> &str {
    text.rfind('\n').map_or("", |i| &text[..=i])
}

/// The refreshes waiting, as `.pending` holds them, without the keys in `done`: the other
/// whole lines kept as they are. A line half written is dropped, never kept to be joined to the
/// next append.
fn without_keys(text: &str, done: &BTreeSet<String>) -> String {
    whole_lines(text)
        .lines()
        .filter(|l| {
            let key = l.split('\t').next().unwrap_or("").trim();
            !key.is_empty() && !done.contains(key)
        })
        .fold(String::new(), |mut out, l| {
            out.push_str(l);
            out.push('\n');
            out
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_lines_of_the_refreshes_waiting_are_read() {
        assert_eq!(whole_lines("1\t5\n12"), "1\t5\n");
        assert_eq!(whole_lines("12"), "");
        assert_eq!(whole_lines(""), "");
        assert_eq!(whole_lines("1\t5\n2\t6\n"), "1\t5\n2\t6\n");
    }

    #[test]
    fn only_the_keys_refreshed_are_taken_out() {
        let done: BTreeSet<String> = ["1".to_string()].into_iter().collect();
        assert_eq!(
            without_keys("1\t5\n2\t6\n1\t7\n\n3\t8\n34", &done),
            "2\t6\n3\t8\n"
        );
    }
}
