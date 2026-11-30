// SPDX-License-Identifier: MIT OR Apache-2.0
//! The archive of a copy's old items: items the tracker closed long ago (and, where a project
//! says so, open ones untouched as long) rolled out of the copy's loose files into one zip a
//! year (or a month) of their last update, `archive/<group>.zip`, each holding the item's
//! `raw/<key>.json` and `items/<key>.json` deflated. `archive/contents.json` is what is
//! archived: each item's file, the tracker's updated time and the SHA-256 and size of both
//! entries. An entry of a zip it does not list is stale, and goes at that zip's next rewrite.
//!
//! The copy stays a cache: the archive is in the user's own state beside the copy, and its
//! contents name the tracker they were made for, so contents made for another (or left with no
//! copy) are never read: a copy made again discards them. Nothing here changes what a reading
//! command answers: every reader of an item goes through `copy::item`, which reads the loose
//! file, then the archive, then the loose file once more (an item coming back is written loose
//! before it leaves the contents). Every step first settles what a killed one left, so after
//! any step every item is exactly one of loose or archived.
//!
//! An archived item has no page on disk (`view` renders at read; the copy's lists name the
//! command that shows it). One whose tracker's updated time changes is written loose again by
//! the sync that fetched it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use super::copy::{self, ITEMS, RAW};
use super::model::{Meta, order};
use crate::config::{Archive as Rules, Group};
use crate::error::{Error, Result, io};
use crate::fsutil::{self, sha256_hex, write_by_rename};
use crate::name::{Name, Rule, of};

pub const DIR: &str = "archive";
pub const CONTENTS: &str = "contents.json";
const VERSION: u32 = 1;
/// No archived entry is read past this many bytes, whatever its zip says of it.
const ENTRY_BOUND: u64 = 64 << 20;

/// What is archived, and when the check last ran.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Contents {
    pub version: u32,
    /// The tracker the archive was made for (`Tracker::address`): read only where the copy's
    /// state names the same.
    #[serde(rename = "for")]
    pub made_for: String,
    /// When the check last ran, in seconds since the epoch by the configured clock.
    pub checked: Option<f64>,
    pub items: BTreeMap<String, Entry>,
    /// When a change of the adapter's derivation last brought every archived item back loose,
    /// and how many: `lt issue status` says it, so an archive found empty after an upgrade of
    /// lt is explained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brought_back: Option<BroughtBack>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct BroughtBack {
    /// Seconds since the epoch, by the configured clock.
    pub at: f64,
    pub items: usize,
    /// The derivation the copy was made by before.
    pub from: String,
}

/// One archived item.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entry {
    /// The zip it is in, by name (`2030.zip`).
    pub file: String,
    /// The tracker's updated time of the item archived: one fetched with another comes back.
    pub updated: String,
    /// SHA-256 and size of the item's JSON (`items/<key>.json`) and of what the tracker
    /// returned (`raw/<key>.json`), byte for byte as they were loose.
    pub hash: String,
    pub size: u64,
    pub raw_hash: String,
    pub raw_size: u64,
}

type Stamp = (u64, i128);

/// A file's size and modification time, to know an opened one is still the file there.
fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    let t = m
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i128);
    Some((m.len(), t))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The contents read for this process, by path, kept while neither they nor the copy's state
/// change on disk.
type ContentsCache = HashMap<PathBuf, ((Stamp, Option<Stamp>), Option<Arc<Contents>>)>;
static CONTENTS_READ: OnceLock<Mutex<ContentsCache>> = OnceLock::new();
/// The zips opened for this process, by path, kept while the file is the same.
type ZipCache = HashMap<PathBuf, (Stamp, zip::ZipArchive<File>)>;
static ZIPS: OnceLock<Mutex<ZipCache>> = OnceLock::new();

/// The archive's contents in a copy's directory, where they are this copy's: of this version,
/// and made for the tracker the copy's state names. None otherwise, or where there are none.
/// Shared, not copied: one item's lookup costs no copy of the rest.
pub fn contents(dir: &Path) -> Option<Arc<Contents>> {
    let path = dir.join(DIR).join(CONTENTS);
    let st = stamp(&path)?;
    let state_st = stamp(&dir.join(copy::STATE));
    let mut cache = lock(CONTENTS_READ.get_or_init(Default::default));
    if let Some((s, c)) = cache.get(&path)
        && *s == (st, state_st)
    {
        return c.clone();
    }
    let made_for = copy::read_state(dir).map(|s| s.made_for);
    let c = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<Contents>(&t).ok())
        .filter(|c| c.version == VERSION && Some(&c.made_for) == made_for.as_ref());
    // Refused whole where it names anything lt never gives: no path is joined to a key
    // or a file of it before this.
    let c = match c {
        Some(c) if !names_only_lts(&c) => {
            static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
                eprintln!(
                    "lt: {}: {NOT_LTS}: not read (`lt issue sync --full` writes its items loose again)",
                    path.display()
                );
            }
            None
        }
        c => c.map(Arc::new),
    };
    cache.insert(path, ((st, state_st), c.clone()));
    c
}

/// What a refused contents is said to do.
const NOT_LTS: &str = "names what is not an archive's (a key or a zip of a name lt never gives)";

/// Whether every key of the contents is an item's key lt could give (and none of the copy's own
/// names), and every file a zip's name lt gives.
fn names_only_lts(c: &Contents) -> bool {
    c.items
        .iter()
        .all(|(k, e)| copy::is_item_key(k) && zip_name_ok(&e.file))
}

/// Whether the copy has contents that are not read (not this copy's, or naming what lt never
/// gives): nothing is written over them but by a full sync, which first writes every item loose.
pub fn refused(dir: &Path) -> bool {
    dir.join(DIR).join(CONTENTS).exists() && contents(dir).is_none()
}

/// The keys archived in a copy (none where its contents are not this copy's).
pub fn archived(dir: &Path) -> BTreeSet<String> {
    contents(dir)
        .map(|c| c.items.keys().cloned().collect())
        .unwrap_or_default()
}

/// One entry of a zip of the archive, where it is there and of the size the contents give.
fn read_entry(dir: &Path, file: &str, name: &str, size: u64) -> Option<Vec<u8>> {
    if size > ENTRY_BOUND {
        return None;
    }
    let path = zip_path(dir, file)?;
    let st = stamp(&path)?;
    let mut zips = lock(ZIPS.get_or_init(Default::default));
    if zips.get(&path).is_none_or(|(s, _)| *s != st) {
        let z = zip::ZipArchive::new(File::open(&path).ok()?).ok()?;
        zips.insert(path.clone(), (st, z));
    }
    let (_, z) = zips.get_mut(&path)?;
    let mut e = z.by_name(name).ok()?;
    if e.size() != size {
        return None;
    }
    let mut out = Vec::with_capacity(size as usize);
    e.by_ref().take(size + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 == size).then_some(out)
}

/// An archived item's JSON, byte for byte as it was loose; None where it is not archived or its
/// entry does not read back as the contents say.
pub fn item_bytes(dir: &Path, key: &str) -> Option<Vec<u8>> {
    let c = contents(dir)?;
    let e = c.items.get(key)?;
    read_entry(dir, &e.file, &format!("{ITEMS}/{key}.json"), e.size)
        .filter(|b| sha256_hex(b) == e.hash)
}

/// What the tracker returned for an archived item, as it was kept loose.
pub fn raw_bytes(dir: &Path, key: &str) -> Option<Vec<u8>> {
    let c = contents(dir)?;
    let e = c.items.get(key)?;
    read_entry(dir, &e.file, &format!("{RAW}/{key}.json"), e.raw_size)
        .filter(|b| sha256_hex(b) == e.raw_hash)
}

/// A zip's name as lt gives it: a year, or a year and a month (`2030.zip`, `2030-04.zip`).
fn zip_name_ok(name: &str) -> bool {
    Rule::Zip.holds(name)
}

/// A zip of the archive in its directory, by a name `Rule::Zip` holds (None where it is no zip's
/// name): so a name read from the contents is never a path out of the archive's directory.
fn zip_path(dir: &Path, file: &str) -> Option<PathBuf> {
    Name::<of::Zip>::ok(file).map(|n| n.path_in(&dir.join(DIR)))
}

/// The zip an item last updated at `updated` (the tracker's time) goes in: by its year or month
/// in UTC, so a change of zone moves nothing.
pub fn group_of(updated: &str, group: Group) -> Option<String> {
    let ts: jiff::Timestamp = updated.parse().ok()?;
    let d = ts.to_zoned_datetime(jiff::tz::TimeZone::UTC);
    Some(match group {
        Group::Year => format!("{:04}.zip", d.year()),
        Group::Month => format!("{:04}-{:02}.zip", d.year(), d.month()),
    })
}

fn write_contents(dir: &Path, c: &Contents) -> Result<()> {
    let text = serde_json::to_string_pretty(c).map_err(|e| Error(e.to_string()))?;
    write_by_rename(
        &dir.join(DIR).join(CONTENTS),
        format!("{text}\n").as_bytes(),
    )
}

fn loose_json(dir: &Path, key: &str) -> Result<PathBuf> {
    copy::key_file(dir, ITEMS, key)
}

/// An item's loose files (what was returned, the model, the page) removed.
fn remove_loose(dir: &Path, key: &str) -> Result<()> {
    fsutil::remove(&copy::key_file(dir, RAW, key)?)?;
    fsutil::remove(&loose_json(dir, key)?)?;
    fsutil::remove(&copy::item_path(dir, key)?)
}

/// These keys taken out of the contents (an item come back loose, or gone from the tracker).
/// Call it under the copy's lock, after anything loose is written.
pub fn forget(dir: &Path, keys: &BTreeSet<String>) -> Result<()> {
    let Some(mut c) = contents(dir).map(|c| (*c).clone()) else {
        return Ok(());
    };
    let before = c.items.len();
    c.items.retain(|k, _| !keys.contains(k));
    if c.items.len() != before {
        write_contents(dir, &c)?;
    }
    Ok(())
}

/// Every archived item taken out of the contents, and the check made due at the next sync: for
/// a copy derived again, whose archived items were written loose from their raw.
pub fn forget_all(dir: &Path, at: f64, from: &str) -> Result<()> {
    let Some(mut c) = contents(dir).map(|c| (*c).clone()) else {
        return Ok(());
    };
    c.brought_back = Some(BroughtBack {
        at,
        items: c.items.len(),
        from: from.to_string(),
    });
    c.items.clear();
    c.checked = None;
    write_contents(dir, &c)
}

/// The archive of a copy that is none of this copy's (made for another tracker, or with no
/// copy) removed: what lt made in its own directory, the contents and the zips by lt's names.
pub fn discard(dir: &Path) -> Result<()> {
    let at = dir.join(DIR);
    let Ok(d) = std::fs::read_dir(&at) else {
        return Ok(());
    };
    for e in d.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == CONTENTS || zip_name_ok(&name) {
            fsutil::remove(&e.path())?;
        }
    }
    Ok(())
}

/// What a killed step left, settled: an item both loose and archived is removed loose where the
/// two are the same (the step was killed before it removed it), and taken out of the contents
/// where they differ (it came back). Whether the contents changed.
fn settle(dir: &Path, c: &mut Contents) -> Result<bool> {
    let mut gone = vec![];
    for (k, e) in &c.items {
        let Some(bytes) = loose_json(dir, k).ok().and_then(|p| std::fs::read(p).ok()) else {
            continue;
        };
        if sha256_hex(&bytes) == e.hash {
            remove_loose(dir, k)?;
        } else {
            gone.push(k.clone());
        }
    }
    for k in &gone {
        c.items.remove(k);
    }
    Ok(!gone.is_empty())
}

/// Whether the check is due after a sync: enabled, the copy holds more than `min_items`, and
/// `every` has passed since it last ran.
pub fn due(dir: &Path, rules: &Rules, items: usize, now: f64) -> bool {
    rules.enabled
        && items > rules.min_items
        && contents(dir)
            .and_then(|c| c.checked)
            .is_none_or(|t| now - t >= rules.every * 86_400.0 || t > now)
}

/// Whether an item is one the rules archive now: loose, not a create waiting, not kept by label,
/// milestone or key, not touched by a write waiting, and not updated by the tracker for the
/// rule's length (closed, or open where open items are archived at all).
fn wanted(key: &str, m: &Meta, rules: &Rules, now: f64, held: &BTreeSet<String>) -> bool {
    if key.starts_with("pending-") || held.contains(key) {
        return false;
    }
    let shown = key.trim_start_matches('#');
    if rules
        .keep_items
        .iter()
        .any(|k| k.trim_start_matches('#') == shown)
        || m.labels.iter().any(|l| rules.keep_labels.contains(l))
        || m.milestone
            .as_ref()
            .is_some_and(|x| rules.keep_milestones.contains(x))
    {
        return false;
    }
    let Ok(ts) = m.updated_at.parse::<jiff::Timestamp>() else {
        return false;
    };
    let age = (now - ts.as_second() as f64) / 86_400.0;
    let after = if m.open() {
        rules.open_after
    } else {
        Some(rules.closed_after)
    };
    after.is_some_and(|d| age >= d)
}

/// What a step archived, or would.
#[derive(Default)]
pub struct Step {
    /// Each item archived, with its zip.
    pub archived: Vec<(String, String)>,
    /// The bytes of the loose files they had.
    pub freed: u64,
    /// The zips written.
    pub files: BTreeSet<String>,
}

fn loose_bytes(dir: &Path, key: &str) -> u64 {
    [
        copy::key_file(dir, RAW, key),
        loose_json(dir, key),
        copy::item_path(dir, key),
    ]
    .iter()
    .filter_map(|p| std::fs::metadata(p.as_ref().ok()?).ok())
    .map(|m| m.len())
    .sum()
}

/// A kill point for the tests (debug builds only): the step stops dead after the named stage.
pub fn stop_after(stage: &str) {
    if crate::test_var("LT_TEST_ARCHIVE_STOP").is_some_and(|v| v == stage) {
        std::process::exit(9);
    }
}

/// The archive step, under the copy's lock: what a killed one left settled, then every item the
/// rules want archived written into its zip (the zip read back before it takes its name), then
/// the contents, then the loose files removed. `held` names items with a write waiting. With
/// `dry_run`, nothing is written: what would go is said.
pub fn run(
    dir: &Path,
    made_for: &str,
    rules: &Rules,
    now: f64,
    held: &BTreeSet<String>,
    dry_run: bool,
) -> Result<Step> {
    if refused(dir) {
        crate::bail!(
            "{}: not read, so nothing is archived over it: `lt issue sync --full` first",
            dir.join(DIR).join(CONTENTS).display()
        );
    }
    let mut c = contents(dir).map_or_else(
        || Contents {
            version: VERSION,
            made_for: made_for.to_string(),
            ..Contents::default()
        },
        |c| (*c).clone(),
    );
    let state = copy::read_state(dir).unwrap_or_default();
    let mut changed = false;
    if !dry_run {
        changed = settle(dir, &mut c)?;
    }
    let mut step = Step::default();
    let mut by_file: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (k, m) in state.ordered() {
        if c.items.contains_key(k)
            || !loose_json(dir, k).is_ok_and(|p| p.is_file())
            || !copy::key_file(dir, RAW, k).is_ok_and(|p| p.is_file())
            || !wanted(k, m, rules, now, held)
        {
            continue;
        }
        let Some(file) = group_of(&m.updated_at, rules.group) else {
            continue;
        };
        step.freed += loose_bytes(dir, k);
        step.archived.push((k.clone(), file.clone()));
        by_file.entry(file).or_default().push(k.clone());
    }
    if dry_run {
        step.files = by_file.into_keys().collect();
        return Ok(step);
    }
    for (file, keys) in &by_file {
        let kept: BTreeSet<String> = c
            .items
            .iter()
            .filter(|(_, e)| &e.file == file)
            .map(|(k, _)| k.clone())
            .collect();
        let updated: BTreeMap<&str, &str> = keys
            .iter()
            .map(|k| (k.as_str(), state.items[k].updated_at.as_str()))
            .collect();
        let made = rewrite_zip(dir, file, &kept, keys, &updated, rules.level)?;
        c.items.extend(made);
        step.files.insert(file.clone());
    }
    stop_after("zip");
    c.checked = Some(now);
    if changed || !by_file.is_empty() || contents(dir).is_none_or(|old| old.checked != c.checked) {
        write_contents(dir, &c)?;
        // The contents' rename on disk before the loose files go: a power loss then
        // leaves an item loose, or archived, never in neither.
        fsutil::sync_dir(&dir.join(DIR));
    }
    stop_after("contents");
    for (k, _) in &step.archived {
        remove_loose(dir, k)?;
    }
    remove_unnamed_zips(dir, &c)?;
    Ok(step)
}

/// Every zip of lt's naming that the contents no longer name, removed.
fn remove_unnamed_zips(dir: &Path, c: &Contents) -> Result<()> {
    let named: BTreeSet<&str> = c.items.values().map(|e| e.file.as_str()).collect();
    let Ok(d) = std::fs::read_dir(dir.join(DIR)) else {
        return Ok(());
    };
    for e in d.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if zip_name_ok(&name) && !named.contains(name.as_str()) {
            fsutil::remove(&e.path())?;
        }
    }
    Ok(())
}

fn zerr(path: &Path) -> impl Fn(zip::result::ZipError) -> Error + '_ {
    move |e| Error(format!("{}: {e}", path.display()))
}

/// The key an entry of a zip is for (`raw/12.json` and `items/12.json` are both 12's).
fn key_of_entry(name: &str) -> Option<&str> {
    let (dir, file) = name.split_once('/')?;
    ((dir == RAW || dir == ITEMS) && !file.contains('/'))
        .then(|| file.strip_suffix(".json"))
        .flatten()
}

/// A zip written again by rename: the entries of the items still archived in it copied as they
/// are (not compressed again), the new items added from their loose files, and the whole read
/// back from the same file (every entry of each item it lists, the new ones against their loose
/// bytes' hashes) before it takes the name. The new items' entries, for the contents.
fn rewrite_zip(
    dir: &Path,
    file: &str,
    kept: &BTreeSet<String>,
    new: &[String],
    updated: &BTreeMap<&str, &str>,
    level: u32,
) -> Result<Vec<(String, Entry)>> {
    let path = zip_path(dir, file)
        .ok_or_else(|| Error(format!("{file:?}: {}: refused", Rule::Zip.says())))?;
    let mut old = File::open(&path)
        .ok()
        .and_then(|f| zip::ZipArchive::new(f).ok());
    let new_keys: BTreeSet<&str> = new.iter().map(String::as_str).collect();
    let mut made: Vec<(String, Entry)> = vec![];
    fsutil::write_by_rename_with(&path, |f| {
        let mut w = zip::ZipWriter::new(&mut *f);
        let mut copied: BTreeSet<String> = BTreeSet::new();
        if let Some(old) = old.as_mut() {
            for i in 0..old.len() {
                let e = old.by_index_raw(i).map_err(zerr(&path))?;
                let name = e.name().map_err(zerr(&path))?.into_owned();
                let Some(k) = key_of_entry(&name) else {
                    continue;
                };
                if kept.contains(k) && !new_keys.contains(k) && copied.insert(name.clone()) {
                    w.raw_copy_file(e).map_err(zerr(&path))?;
                }
            }
        }
        let opts = zip::write::SimpleFileOptions::DEFAULT
            .compression_method(zip::CompressionMethod::Deflated)
            .compression_level(Some(i64::from(level)));
        for k in new {
            let mut sums = vec![];
            for sub in [RAW, ITEMS] {
                let p = copy::key_file(dir, sub, k)?;
                let bytes = std::fs::read(&p).map_err(|e| io(&p, &e))?;
                w.start_file(format!("{sub}/{k}.json"), opts)
                    .map_err(zerr(&path))?;
                w.write_all(&bytes).map_err(|e| io(&path, &e))?;
                sums.push((sha256_hex(&bytes), bytes.len() as u64));
            }
            let (raw, item) = (sums.remove(0), sums.remove(0));
            made.push((
                k.clone(),
                Entry {
                    file: file.to_string(),
                    updated: updated.get(k.as_str()).copied().unwrap_or("").to_string(),
                    hash: item.0,
                    size: item.1,
                    raw_hash: raw.0,
                    raw_size: raw.1,
                },
            ));
        }
        w.finish().map_err(zerr(&path))?;
        f.seek(SeekFrom::Start(0)).map_err(|e| io(&path, &e))?;
        let mut back = zip::ZipArchive::new(&mut *f).map_err(zerr(&path))?;
        let read = |back: &mut zip::ZipArchive<&mut File>, name: &str| -> Option<Vec<u8>> {
            let mut e = back.by_name(name).ok()?;
            let mut out = vec![];
            e.read_to_end(&mut out).ok()?;
            Some(out)
        };
        for (k, e) in &made {
            let item = read(&mut back, &format!("{ITEMS}/{k}.json"));
            let raw = read(&mut back, &format!("{RAW}/{k}.json"));
            if item.is_none_or(|b| sha256_hex(&b) != e.hash)
                || raw.is_none_or(|b| sha256_hex(&b) != e.raw_hash)
            {
                return Err(Error(format!(
                    "{}: {k} did not read back as written; nothing archived",
                    path.display()
                )));
            }
        }
        for k in kept.iter().filter(|k| !new_keys.contains(k.as_str())) {
            if read(&mut back, &format!("{ITEMS}/{k}.json")).is_none() {
                return Err(Error(format!(
                    "{}: {k}, archived there, did not read back; nothing archived",
                    path.display()
                )));
            }
        }
        Ok(())
    })?;
    Ok(made)
}

/// What doctor finds wrong with a copy's archive: a zip that does not read, an item its zip
/// lacks or holds otherwise than listed, an item both loose and archived (outside a step,
/// which settles it), contents that are not this copy's. Each a line; none where all is well.
pub fn faults(dir: &Path) -> Vec<String> {
    let path = dir.join(DIR).join(CONTENTS);
    let Some(c) = contents(dir) else {
        let named = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Contents>(&t).ok());
        return match named {
            Some(n) if !names_only_lts(&n) => {
                vec![format!("{}: {NOT_LTS}: never read", path.display())]
            }
            _ if path.exists() => vec![format!(
                "{}: not this copy's (another version, or made for another tracker): never read",
                path.display()
            )],
            _ => vec![],
        };
    };
    let mut out = vec![];
    // Each zip opened once, whatever number of items it holds.
    let mut read: BTreeMap<&str, bool> = BTreeMap::new();
    for (k, e) in &c.items {
        let Some(zip) = zip_path(dir, &e.file) else {
            out.push(format!(
                "{k}: listed in {:?}, which is no zip's name",
                e.file
            ));
            continue;
        };
        let reads = *read.entry(e.file.as_str()).or_insert_with(|| {
            let ok = File::open(&zip)
                .ok()
                .and_then(|f| zip::ZipArchive::new(f).ok())
                .is_some();
            if !ok {
                out.push(format!("{}: does not read as a zip", zip.display()));
            }
            ok
        });
        if !reads {
            continue;
        }
        if item_bytes(dir, k).is_none() || raw_bytes(dir, k).is_none() {
            out.push(format!(
                "{k}: listed in {} but its zip lacks it, or holds it otherwise than listed",
                e.file
            ));
        }
        if loose_json(dir, k).is_ok_and(|p| p.exists()) {
            out.push(format!("{k}: both loose and archived"));
        }
    }
    out
}

/// What `lt issue status` says of the archive: how many items in how many zips of what size,
/// when it was last checked, and why it is empty where a change of derivation emptied it.
pub fn status_lines(dir: &Path, rules: &Rules, show: &dyn Fn(f64) -> String) -> Vec<String> {
    let Some(c) = contents(dir) else {
        return vec!["archived: none".into()];
    };
    let files: BTreeSet<&str> = c.items.values().map(|e| e.file.as_str()).collect();
    let bytes: u64 = files
        .iter()
        .filter_map(|f| zip_path(dir, f))
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .sum();
    let n = c.items.len();
    let mut out = vec![format!(
        "archived: {n} item{} in {} archive{} ({})",
        if n == 1 { "" } else { "s" },
        files.len(),
        if files.len() == 1 { "" } else { "s" },
        crate::term::bytes(bytes)
    )];
    out.push(match c.checked {
        Some(t) if rules.enabled => format!(
            "archive checked at {}; checked again after a sync once {} days have passed",
            show(t),
            rules.every
        ),
        Some(t) => format!(
            "archive checked at {} (by `lt issue archive`: no check after a sync, `enabled = false`)",
            show(t)
        ),
        None => "archive not checked since it was emptied".into(),
    });
    if let Some(b) = &c.brought_back {
        out.push(format!(
            "at {} a new version of the adapter's derivation (the copy was made by {}) brought {} archived item{} back loose, derived again; the next check archives them again",
            show(b.at),
            b.from,
            b.items,
            if b.items == 1 { "" } else { "s" }
        ));
    }
    out
}

/// Every key archived, in the listing order.
pub fn keys_in_order(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = archived(dir).into_iter().collect();
    v.sort_by_key(|k| order(k));
    v
}
