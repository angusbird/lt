// SPDX-License-Identifier: MIT OR Apache-2.0
//! The copy of one tracker: what it returned for each item, kept whole (`raw/<key>.json`, and
//! `raw/lists.json` for its labels and milestones), the model derived from that
//! (`items/<key>.json`, `items/lists.json`), and the markdown rendered from the model (`<key>.md`,
//! linked to one another and to the tracker, and the indexes `README.md`, `open.md`,
//! `closed.md`, `labels.md` and `milestones.md`), never the other way. A copy derived by
//! another version of its adapter is derived again from what it kept, with no fetch.
//!
//! An update fetches what changed since the last (by the tracker's own times, never the
//! clock), and the items at the other end of what changed: an item another now mentions gains
//! a reference, and a relation changed changes the file at both ends. With keys it fetches
//! those items and their other ends alone. With nothing changed, no file changes. Nothing is
//! written unless every fetch succeeded, and every file is written by a rename.
//!
//! A full update keeps only what the tracker returned: every other item's files (what was
//! returned, the model, the page) and its line in the state are removed, whatever put them
//! there. An item the tracker holds but could not read now (`Changed::passed_over`) is not
//! gone from it, and keeps its last copy. An update that is not full removes nothing: it
//! cannot know an item is gone.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::model::{Item, Lists, Meta, display, order};
use super::render::{render_indexes, render_item};
use super::tracker::Tracker;
use crate::bail;
use crate::error::{Error, Result};
use crate::fsutil::{remove, write_by_rename};
use crate::name::{CopyFile, Name, Rule, of};

pub const STATE: &str = ".state.json";
pub const RAW: &str = "raw";
pub const ITEMS: &str = "items";
pub const LISTS: &str = "lists.json";

/// The names the copy gives its own files beside the items', and whether a key is one (kept in
/// `name.rs`, where `Rule::Key` refuses them).
pub use crate::name::{OWN_NAMES, own_name};

/// How the times a tracker stored are shown on a page: in a zone, with the offset, as every
/// other time lt writes; or as stored (`lt issue view --utc`). What is kept as data (`raw/`,
/// `items/`, the index) is never changed by it.
pub enum Times {
    Zone(crate::clock::Clock),
    Stored,
}

impl Times {
    /// A stored time as it is shown; text that is no time, as it is.
    pub fn show(&self, stored: &str) -> String {
        match self {
            Times::Zone(c) => c.show_stored(stored).unwrap_or_else(|| stored.to_string()),
            Times::Stored => stored.to_string(),
        }
    }

    /// Every stored time within a text (`yes, 2031-03-02T08:00:00Z`), each shown.
    pub(super) fn within(&self, text: &str) -> String {
        if matches!(self, Times::Stored) {
            return text.to_string();
        }
        let rx = regex::Regex::new(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z")
            .expect("a valid pattern");
        rx.replace_all(text, |c: &regex::Captures| self.show(&c[0]))
            .into_owned()
    }

    /// The day a stored time falls on, as shown (`YYYY-MM-DD`): for `--since DAY`.
    pub fn day(&self, stored: &str) -> String {
        self.show(stored).chars().take(10).collect()
    }

    /// What a copy's pages were rendered in, kept in its state: the zone's name, or `stored`.
    pub fn key(&self) -> String {
        match self {
            Times::Zone(c) => c.zone_name(),
            Times::Stored => "stored".into(),
        }
    }
}

/// What is kept between updates.
#[derive(Serialize, Deserialize, Default)]
pub struct State {
    /// The tracker's own time to ask for changes from.
    pub since: Option<String>,
    /// The adapter and version that derived the models kept.
    #[serde(default)]
    pub derived_by: String,
    /// The zone the pages were rendered in (`Times::key`): a copy found in another is
    /// rendered again from `items/`, with no fetch.
    #[serde(default)]
    pub zone: String,
    /// The tracker it is a copy of (`Tracker::address`): a copy made for another is never
    /// read as this one's.
    #[serde(default, rename = "for")]
    pub made_for: String,
    pub items: BTreeMap<String, Meta>,
}

impl State {
    /// The items, in the order they are listed: by number, then by key.
    pub fn ordered(&self) -> Vec<(&String, &Meta)> {
        let mut v: Vec<(&String, &Meta)> = self.items.iter().collect();
        v.sort_by_key(|(k, _)| order(k));
        v
    }
}

/// What of a copy is the tracker's word, as names in its directory: its state, its sync
/// record and pending refreshes, what was returned, the models, the index and every page.
/// The rest (the store of waiting writes, the requests' state, the locks) is this user's.
pub fn tracker_files(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = [STATE, ".synced", ".pending", RAW, ITEMS, "index"]
        .iter()
        .map(|n| dir.join(n))
        .collect();
    if let Ok(d) = std::fs::read_dir(dir) {
        out.extend(
            d.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "md")),
        );
    }
    out.retain(|p| std::fs::symlink_metadata(p).is_ok());
    out
}

/// The copy's state, or None where there is none or it is refused (said once a process, as
/// `read_state_checked` says it).
pub fn read_state(dir: &Path) -> Option<State> {
    static SAID: std::sync::Mutex<BTreeSet<PathBuf>> = std::sync::Mutex::new(BTreeSet::new());
    match read_state_checked(dir) {
        Ok(s) => s,
        Err(why) => {
            if SAID
                .lock()
                .is_ok_and(|mut said| said.insert(dir.to_path_buf()))
            {
                eprintln!("lt: {why}");
            }
            None
        }
    }
}

/// The copy's state (None where there is none), or why it is refused whole: a key in it that is
/// no item's key. A refused state is read as none, so the next sync makes the copy again,
/// and nothing is opened or removed on its word.
pub fn read_state_checked(dir: &Path) -> std::result::Result<Option<State>, String> {
    let Some(state) = std::fs::read_to_string(dir.join(STATE))
        .ok()
        .and_then(|t| serde_json::from_str::<State>(&t).ok())
    else {
        return Ok(None);
    };
    match state.items.keys().find(|k| !is_item_key(k)) {
        Some(k) => Err(format!(
            "{}: names {k:?}, which is no item's key: not read (`lt issue sync --full` makes the copy again)",
            dir.join(STATE).display()
        )),
        None => Ok(Some(state)),
    }
}

/// The one check of an item's key, wherever it was read (the tracker, the copy's own state,
/// its archive's contents, a file's name): letters, digits, `.`, `_` and `-`, not beginning
/// with `.`, and none of the copy's own names. A key that fails it never names a file.
pub fn is_item_key(key: &str) -> bool {
    Rule::Key.holds(key)
}

/// An item's file in the copy: `SUB/KEY.json` (`RAW` or `ITEMS`), or its page `KEY.md` where
/// `sub` is empty. Every path made from a key is made here, through its `Name` (`Rule::Key`),
/// so a key that fails is refused (`tests/guard.rs` holds the source to it).
pub fn key_file(dir: &Path, sub: &'static str, key: &str) -> Result<PathBuf> {
    let Ok(name) = Name::<of::Key>::checked(key) else {
        bail!(
            "{key:?} is no item's key (letters, digits, `.`, `_` and `-`, and none of the copy's own names): refused"
        );
    };
    Ok(if sub.is_empty() {
        name.file_in(dir, ".md")
    } else {
        name.file_in(&dir.join(sub), ".json")
    })
}

/// An item's file in the copy, by its key checked: what the update writes.
fn item_file(sub: &'static str, key: &str) -> Result<CopyFile> {
    Ok(CopyFile::item(sub, &Name::<of::Key>::checked(key)?))
}

/// An item's page in the copy, by its key checked.
fn page_file(key: &str) -> Result<CopyFile> {
    Ok(CopyFile::page(&Name::<of::Key>::checked(key)?))
}

/// What an update did.
pub struct Summary {
    pub fetched: usize,
    pub added: Vec<String>,
    pub changed: Vec<String>,
    /// The keys of the items a full update removed, in the listing order.
    pub removed: Vec<String>,
}

impl Summary {
    /// The line `lt issue sync` prints.
    pub fn line(&self) -> String {
        let mut line = format!(
            "{} fetched; {} files added, {} changed",
            self.fetched,
            self.added.len(),
            self.changed.len()
        );
        if !self.removed.is_empty() {
            let n = self.removed.len();
            line.push_str(&format!(
                "; {n} item{} removed: {}",
                if n == 1 { "" } else { "s" },
                self.removed.join(", ")
            ));
        }
        line
    }
}

/// The path of an item's markdown in the copy.
pub fn item_path(dir: &Path, key: &str) -> Result<PathBuf> {
    key_file(dir, "", key)
}

/// An item's model as its bytes, byte for byte as kept: the loose file, else the archive's
/// entry, else the loose file once more (an item coming back is written loose before it leaves
/// the archive's contents, so a reader between the two finds it one way or the other).
pub fn item_bytes(dir: &Path, key: &str) -> Option<Vec<u8>> {
    let loose = key_file(dir, ITEMS, key).ok()?;
    std::fs::read(&loose)
        .ok()
        .or_else(|| super::archive::item_bytes(dir, key))
        .or_else(|| std::fs::read(&loose).ok())
}

/// An item's model, from the copy (loose or archived).
pub fn item(dir: &Path, key: &str) -> Option<Item> {
    serde_json::from_slice(&item_bytes(dir, key)?).ok()
}

/// Whether the copy holds an item, loose or archived.
pub fn has(dir: &Path, key: &str) -> bool {
    key_file(dir, ITEMS, key).is_ok_and(|p| p.is_file())
        || super::archive::archived(dir).contains(key)
        || item_bytes(dir, key).is_some()
}

/// What the tracker returned for an item, as kept (loose or archived).
pub fn raw_bytes(dir: &Path, key: &str) -> Option<Vec<u8>> {
    let loose = key_file(dir, RAW, key).ok()?;
    std::fs::read(&loose)
        .ok()
        .or_else(|| super::archive::raw_bytes(dir, key))
        .or_else(|| std::fs::read(&loose).ok())
}

/// The keys of the items loose in the copy (by their model's file).
pub fn loose_keys(dir: &Path) -> BTreeSet<String> {
    std::fs::read_dir(dir.join(ITEMS))
        .map(|d| {
            d.flatten()
                .filter_map(|e| {
                    let p = e.path();
                    let stem = p.file_stem()?.to_str()?.to_string();
                    (p.extension()? == "json" && stem != "lists").then_some(stem)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The keys of every item in the copy, loose or archived, in the listing order: the state's and
/// the archive's, never whatever else lies among the models (doctor names a stray).
pub fn keys(dir: &Path) -> Vec<String> {
    let mut keys: Vec<String> = read_state(dir)
        .map(|s| s.items.into_keys().collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .chain(super::archive::archived(dir))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    keys.sort_by_key(|k| order(k));
    keys
}

/// The files among the copy's models that are no item's (not in its state, not its lists):
/// left as they are, read by nothing, named by doctor.
pub fn strays(dir: &Path) -> Vec<String> {
    let known: BTreeSet<String> = read_state(dir)
        .map(|s| s.items.into_keys().collect())
        .unwrap_or_default();
    let mut v: Vec<String> = loose_keys(dir)
        .into_iter()
        .filter(|k| !known.contains(k))
        .map(|k| format!("{ITEMS}/{k}.json"))
        .collect();
    v.sort();
    v
}

/// Every item's model in the copy, loose or archived, by key in the listing order.
pub fn items(dir: &Path) -> Result<Vec<Item>> {
    keys(dir).into_iter().map(|k| read_item(dir, &k)).collect()
}

/// One item's model, or an error naming what could not be read.
pub fn read_item(dir: &Path, key: &str) -> Result<Item> {
    let p = key_file(dir, ITEMS, key)?;
    let bytes = item_bytes(dir, key).ok_or_else(|| {
        Error(format!(
            "{}: not readable, loose or archived; `lt issue sync --full`",
            p.display()
        ))
    })?;
    serde_json::from_slice(&bytes).map_err(|e| Error(format!("{}: {e}", p.display())))
}

pub fn lists(dir: &Path) -> Lists {
    std::fs::read_to_string(dir.join(ITEMS).join(LISTS))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub(super) fn pretty(v: &impl Serialize) -> Result<String> {
    serde_json::to_string_pretty(v)
        .map(|t| format!("{t}\n"))
        .map_err(|e| Error(e.to_string()))
}

/// Bring the copy in `dir` up to date with the tracker: everything (`full`, or where there is no
/// copy yet), what changed since the last update, or the keys given. Call it under the copy's
/// lock.
#[expect(
    clippy::too_many_lines,
    reason = "one pass of the copy's update under its lock: split, the steps would pass the lock's state between them"
)]
pub fn update(
    t: &dyn Tracker,
    dir: &Path,
    keys: Option<&BTreeSet<String>>,
    full: bool,
    times: &Times,
) -> Result<Summary> {
    // A copy made for another tracker is none of this one's: made again, whole.
    let old = read_state(dir).filter(|o| o.made_for == t.address());
    if old.is_none() {
        // An archive beside a copy that is not this one's is none of this one's either.
        super::archive::discard(dir)?;
    }
    let archive = old
        .as_ref()
        .and_then(|_| super::archive::contents(dir))
        .unwrap_or_default();
    let rezone = old.as_ref().is_some_and(|o| o.zone != times.key());
    let full = full || old.is_none();
    let since = if full {
        None
    } else {
        old.as_ref().and_then(|o| o.since.clone())
    };
    let rederive = old.as_ref().is_some_and(|o| o.derived_by != t.derived_by());
    let derived_before = old
        .as_ref()
        .map(|o| o.derived_by.clone())
        .unwrap_or_default();
    let old_items = old.map(|o| o.items).unwrap_or_default();
    let mut metas: BTreeMap<String, Meta> = if full {
        BTreeMap::new()
    } else {
        old_items.clone()
    };

    let raw_lists = t.lists()?;
    let by_key = keys.filter(|_| !full);
    let (mut fetched, next_since, passed_over) = if let Some(ks) = by_key {
        (t.fetch(ks)?, since.clone(), BTreeSet::new())
    } else {
        let c = t.changed(since.as_deref())?;
        (c.items, c.since.or_else(|| since.clone()), c.passed_over)
    };
    if full {
        // Not gone from the tracker, only unreadable now: kept as last read.
        for k in &passed_over {
            if let Some(m) = old_items.get(k) {
                metas.insert(k.clone(), m.clone());
            }
        }
    }
    let mut models: Vec<Item> = fetched.iter().map(|r| t.derive(r)).collect::<Result<_>>()?;
    for m in &models {
        if !is_item_key(&m.key) {
            bail!(
                "the tracker gave a key no file can be named by: {:?}",
                m.key
            );
        }
    }
    if let Some(ks) = by_key {
        let have: BTreeSet<&String> = models.iter().map(|m| &m.key).collect();
        let missing: Vec<&String> = ks.iter().filter(|k| !have.contains(k)).collect();
        if !missing.is_empty() {
            bail!(
                "no such item in {}: {}",
                t.describe(),
                missing
                    .iter()
                    .map(|k| k.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    if !full {
        // The other ends: what these mention, and what they are or were related to.
        let have: BTreeSet<String> = models.iter().map(|m| m.key.clone()).collect();
        let mut other = BTreeSet::new();
        for m in &models {
            other.extend(t.mentions(m));
            other.extend(m.meta().rel);
            other.extend(metas.get(&m.key).map(|x| x.rel.clone()).unwrap_or_default());
        }
        let extra: BTreeSet<String> = other
            .into_iter()
            .filter(|k| !have.contains(k) && metas.contains_key(k))
            .collect();
        if !extra.is_empty() {
            let more = t.fetch(&extra)?;
            for r in &more {
                models.push(t.derive(r)?);
            }
            fetched.extend(more);
        }
    }
    // An archived item fetched whose model is byte for byte the one archived stays archived (a
    // full sync leaves it so); one that changed comes back loose, and leaves the archive's
    // contents after the state is written. By the model and not the tracker's updated time
    // alone: a files tracker's item edited by hand keeps its time. A copy derived again brings
    // every archived item back, derived from its raw.
    //
    // And only where its entry reads back, hash and all: a zip removed or damaged while
    // its contents still list it would otherwise keep the item lost at every sync. Every
    // archived item fetched is read back for it.
    let mut stays: BTreeSet<String> = BTreeSet::new();
    if !rederive {
        // What the tracker returned must be the archived one too: a raw changed in what
        // the model does not keep is written new, as a loose item's is.
        for (raw, m) in fetched.iter().zip(&models) {
            if let Some(e) = archive.items.get(&m.key)
                && crate::fsutil::sha256_hex(pretty(m)?.as_bytes()) == e.hash
                && crate::fsutil::sha256_hex(pretty(raw)?.as_bytes()) == e.raw_hash
                && super::archive::item_bytes(dir, &m.key).is_some()
                && super::archive::raw_bytes(dir, &m.key).is_some()
            {
                stays.insert(m.key.clone());
            }
        }
    }
    let mut files: BTreeMap<CopyFile, String> = BTreeMap::new();
    for (raw, m) in fetched.iter().zip(&models) {
        if !stays.contains(&m.key) {
            files.insert(item_file(RAW, &m.key)?, pretty(raw)?);
        }
    }
    // Derived again from what was kept, where another derivation made the copy.
    if rederive {
        let fetched_keys: BTreeSet<String> = models.iter().map(|m| m.key.clone()).collect();
        for key in metas.keys().cloned().collect::<Vec<_>>() {
            if fetched_keys.contains(&key) {
                continue;
            }
            let p = key_file(dir, RAW, &key)?;
            let raw: Value = raw_bytes(dir, &key)
                .and_then(|t| serde_json::from_slice(&t).ok())
                .ok_or_else(|| {
                    Error(format!(
                        "{}: not readable; `lt issue sync --full`",
                        p.display()
                    ))
                })?;
            if archive.items.contains_key(&key) {
                files.insert(item_file(RAW, &key)?, pretty(&raw)?);
            }
            models.push(t.derive(&raw)?);
        }
    }
    for m in &models {
        metas.insert(m.key.clone(), m.meta());
        if !stays.contains(&m.key) {
            files.insert(item_file(ITEMS, &m.key)?, pretty(m)?);
        }
    }
    // What stays archived after this update: archived, and neither changed nor derived again.
    let still: BTreeSet<String> = archive
        .items
        .keys()
        .filter(|k| item_file(ITEMS, k).is_ok_and(|f| !files.contains_key(&f)))
        .cloned()
        .collect();
    let lists = t.derive_lists(&raw_lists);
    files.insert(CopyFile::own_in(RAW, LISTS), pretty(&raw_lists)?);
    files.insert(CopyFile::own_in(ITEMS, LISTS), pretty(&lists)?);
    let known: BTreeSet<String> = metas.keys().cloned().collect();
    // The markdown is rendered from the model as it is kept, so the two cannot differ.
    for m in models.iter().filter(|m| !stays.contains(&m.key)) {
        let kept: Item = serde_json::from_str(&files[&item_file(ITEMS, &m.key)?])
            .map_err(|e| Error(e.to_string()))?;
        files.insert(page_file(&m.key)?, render_item(&kept, &known, t, times));
    }
    // Rendered in another zone: every other page again, from the model kept.
    if rezone {
        for key in metas.keys() {
            if files.contains_key(&page_file(key)?) || still.contains(key) {
                continue;
            }
            let p = key_file(dir, ITEMS, key)?;
            let kept = item(dir, key).ok_or_else(|| {
                Error(format!(
                    "{}: not readable; `lt issue sync --full`",
                    p.display()
                ))
            })?;
            files.insert(page_file(key)?, render_item(&kept, &known, t, times));
        }
    }
    let shown_since = times.show(&next_since.clone().unwrap_or_default());
    files.extend(render_indexes(&metas, &lists, &shown_since, t, &still));

    // The pages are read with a pager or `cat`: control characters in them are shown as
    // escapes, as `view` shows them; the JSON keeps the text as the tracker sent it.
    for (rel, text) in &mut files {
        if rel.is_page()
            && let std::borrow::Cow::Owned(shown) = crate::term::visible(text)
        {
            *text = shown;
        }
    }
    let (mut added, mut changed) = (vec![], vec![]);
    for (rel, text) in &files {
        match std::fs::read_to_string(rel.path_in(dir)) {
            Err(_) => added.push(rel.clone()),
            Ok(cur) if cur != *text => changed.push(rel.clone()),
            Ok(_) => {}
        }
    }
    let state = State {
        since: next_since.filter(|s| !s.is_empty()),
        derived_by: t.derived_by(),
        zone: times.key(),
        made_for: t.address(),
        items: metas,
    };
    let state_text = pretty(&state)?;
    for rel in added.iter().chain(&changed) {
        write_by_rename(&rel.path_in(dir), files[rel].as_bytes())?;
    }
    if rederive && !archive.items.is_empty() {
        // Killed here (a test's kill point), the archived items are both loose and listed:
        // read loose, and the next update derives them again.
        super::archive::stop_after("rederive");
    }
    let removed = if full {
        remove_gone(dir, &old_items, &state.items, &passed_over, &files)?
    } else {
        vec![]
    };
    if std::fs::read_to_string(dir.join(STATE)).ok().as_deref() != Some(state_text.as_str()) {
        write_by_rename(&dir.join(STATE), state_text.as_bytes())?;
    }
    // Contents refused: every item fetched was written loose above, so they go, with the
    // zips, and the next check makes them again.
    if full && super::archive::refused(dir) {
        super::archive::discard(dir)?;
    }
    // Loose now, or gone from the tracker: out of the archive's contents.
    if rederive && !archive.items.is_empty() {
        let now = match times {
            Times::Zone(c) => c.epoch(),
            Times::Stored => 0.0,
        };
        super::archive::forget_all(dir, now, &derived_before)?;
    } else {
        let out: BTreeSet<String> = archive
            .items
            .keys()
            .filter(|k| !still.contains(*k) || removed.contains(*k))
            .cloned()
            .collect();
        if !out.is_empty() {
            super::archive::forget(dir, &out)?;
        }
    }
    Ok(Summary {
        fetched: fetched.len(),
        added: added.iter().map(|f| f.as_str().to_string()).collect(),
        changed: changed.iter().map(|f| f.as_str().to_string()).collect(),
        removed,
    })
}

/// After a full update, every item's files the tracker did not return removed: each key the
/// old state named or a file in `raw/` or `items/` is named by, that is neither kept now nor
/// passed over. A page that is also one of the copy's own (an index) is left to be written.
fn remove_gone(
    dir: &Path,
    old: &BTreeMap<String, Meta>,
    kept: &BTreeMap<String, Meta>,
    passed_over: &BTreeSet<String>,
    files: &BTreeMap<CopyFile, String>,
) -> Result<Vec<String>> {
    let mut named: BTreeSet<String> = old.keys().cloned().collect();
    named.extend(super::archive::archived(dir));
    for sub in [RAW, ITEMS] {
        let Ok(d) = std::fs::read_dir(dir.join(sub)) else {
            continue;
        };
        named.extend(d.flatten().filter_map(|e| {
            let p = e.path();
            let stem = p.file_stem()?.to_str()?.to_string();
            let item = p.extension()? == "json" && format!("{stem}.json") != LISTS;
            (item && is_item_key(&stem)).then_some(stem)
        }));
    }
    let mut gone: Vec<String> = named
        .into_iter()
        .filter(|k| !kept.contains_key(k) && !passed_over.contains(k))
        .collect();
    gone.sort_by_key(|k| order(k));
    for k in &gone {
        remove(&key_file(dir, RAW, k)?)?;
        remove(&key_file(dir, ITEMS, k)?)?;
        if !files.contains_key(&page_file(k)?) {
            remove(&item_path(dir, k)?)?;
        }
    }
    Ok(gone)
}

/// A page as written to disk: control characters shown as escapes, as `view` shows them.
fn on_disk(text: String) -> String {
    match crate::term::visible(&text) {
        std::borrow::Cow::Owned(shown) => shown,
        std::borrow::Cow::Borrowed(_) => text,
    }
}

/// The copy's lists (`open.md` and the rest) rendered again from its state, each written where
/// it changed: after the archive changed which items have a page. Under the copy's lock.
pub fn write_indexes(t: &dyn Tracker, dir: &Path, times: &Times) -> Result<()> {
    let Some(state) = read_state(dir) else {
        return Ok(());
    };
    let archived = super::archive::archived(dir);
    let since = times.show(&state.since.clone().unwrap_or_default());
    for (rel, text) in render_indexes(&state.items, &lists(dir), &since, t, &archived) {
        let text = on_disk(text);
        if std::fs::read_to_string(rel.path_in(dir)).ok().as_deref() != Some(text.as_str()) {
            write_by_rename(&rel.path_in(dir), text.as_bytes())?;
        }
    }
    Ok(())
}

/// Archived items written loose again from the archive (what was returned, the model, the page),
/// then taken out of its contents, then the lists written again. The keys brought back, in
/// the listing order; a key not archived is passed over. Under the copy's lock.
pub fn unarchive(
    t: &dyn Tracker,
    dir: &Path,
    keys: &BTreeSet<String>,
    times: &Times,
) -> Result<Vec<String>> {
    let archived = super::archive::archived(dir);
    let mut back: Vec<String> = keys
        .iter()
        .filter(|k| archived.contains(*k))
        .cloned()
        .collect();
    if back.is_empty() {
        return Ok(back);
    }
    back.sort_by_key(|k| order(k));
    let known: BTreeSet<String> = read_state(dir)
        .map(|s| s.items.into_keys().collect())
        .unwrap_or_default();
    for k in &back {
        let (Some(raw), Some(json)) = (
            super::archive::raw_bytes(dir, k),
            super::archive::item_bytes(dir, k),
        ) else {
            bail!(
                "{}: its archive does not read back; `lt issue sync --full` fetches it again",
                display(k, k.parse().ok())
            );
        };
        let item: Item = serde_json::from_slice(&json).map_err(|e| Error(format!("{k}: {e}")))?;
        write_by_rename(&key_file(dir, RAW, k)?, &raw)?;
        write_by_rename(&key_file(dir, ITEMS, k)?, &json)?;
        write_by_rename(
            &item_path(dir, k)?,
            on_disk(render_item(&item, &known, t, times)).as_bytes(),
        )?;
    }
    super::archive::forget(dir, &back.iter().cloned().collect())?;
    write_indexes(t, dir, times)?;
    Ok(back)
}
