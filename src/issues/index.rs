// SPDX-License-Identifier: MIT OR Apache-2.0
//! The index `lt issue sql` reads in place of every item's JSON (`[trackers.NAME.index]`).
//!
//! What costs a query time on a large copy is opening and parsing one JSON file per item. The
//! index keeps each table already built, in Arrow's own file format (which DataFusion reads
//! with no further dependency), in chunks of numbers: items 1 to `chunk` in chunk 0, and so
//! on, so a write that changes one item rewrites one chunk's files. Bodies and comments' text,
//! nearly all the bytes, are kept apart by default and read only by a query that names one.
//! With `tables+text`, a table `terms` holds each word of the chosen texts by item, for a
//! query to join where `LIKE` would read every body.
//!
//! The JSON stays the truth. The manifest records, for every item, its JSON file's size and
//! time and a hash of it, and the same for every file of the index. Before a query answers,
//! each is compared with what is on disk; where size or time differ the file is hashed, and a
//! chunk whose items or files no longer match is built again from the JSON: written, where
//! the copy's lock can be had at once, and otherwise built in memory for this answer alone. So
//! a stale or damaged index costs time, never a wrong row. (A hand edit that keeps a file's
//! size and time both is not seen; `lt issue index rebuild` is for that.) Every file is
//! written by rename, under the copy's lock, and the manifest last: a write that fails part
//! way leaves files the manifest does not describe, which the next check builds again.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::name::{Name, Rule, of};

use async_trait::async_trait;
use datafusion::arrow::array::{ArrayRef, RecordBatch, new_null_array};
use datafusion::arrow::compute::concat_batches;
use datafusion::arrow::datatypes::{DataType, SchemaRef};
use datafusion::arrow::ipc::reader::FileReader;
use datafusion::arrow::ipc::writer::FileWriter;
use datafusion::catalog::{Session, TableProvider};
use datafusion::datasource::MemTable;
use datafusion::error::DataFusionError;
use datafusion::logical_expr::{Expr, TableType};
use datafusion::physical_plan::ExecutionPlan;
use serde::{Deserialize, Serialize};

use super::copy::ITEMS as JSON;
use super::model::Item;
use super::sql;
use crate::config::{Bodies, Index, Level};
use crate::error::{Error, Result, io};
use crate::fsutil::{Lock, fnv, sha256_hex, write_by_rename};

/// The index's directory, in the copy's.
pub const DIR: &str = "index";
const MANIFEST: &str = "manifest.json";
/// 4: a file's hash is its SHA-256 (it was FNV, which a file could be made to match).
const VERSION: u32 = 4;
/// The tables kept, in the order they are registered; `terms` only with `tables+text`.
const TABLES: [&str; 5] = ["issues", "comments", "labels", "assignees", "links"];

/// A file as last seen: its size, its time (nanoseconds since the epoch) and a hash of it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Sig {
    size: u64,
    time: u64,
    /// SHA-256, in hexadecimal.
    hash: String,
}

#[derive(Serialize, Deserialize, Default)]
struct Manifest {
    version: u32,
    /// The settings it was built with: other settings make it all stale.
    settings: String,
    /// Each chunk: the items it was built from, and its files.
    chunks: BTreeMap<u64, Chunk>,
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct Chunk {
    items: BTreeMap<String, Sig>,
    files: BTreeMap<String, Sig>,
}

fn settings_key(s: &Index) -> String {
    let text = if s.level == Level::TablesText {
        s.text.join(",")
    } else {
        String::new()
    };
    format!(
        "level={} bodies={} chunk={} text={text}",
        s.level.word(),
        s.bodies.word(),
        s.chunk
    )
}

/// A file's size and time, or None where it is not there.
fn stat(path: &Path) -> Option<(u64, u64)> {
    let m = fs::metadata(path).ok()?;
    let t = m
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some((m.len(), t.as_nanos() as u64))
}

/// Whether a file is still what `sig` saw, hashing it only where its size or time differ.
/// `refreshed` is set where only its time moved (the same bytes), so the manifest learns it.
fn unchanged(path: &Path, sig: &Sig, refreshed: &mut Option<Sig>) -> bool {
    let Some((size, time)) = stat(path) else {
        return false;
    };
    if size == sig.size && time == sig.time {
        return true;
    }
    if size != sig.size {
        return false;
    }
    match fs::read(path) {
        Ok(bytes) if sha256_hex(&bytes) == sig.hash => {
            *refreshed = Some(Sig {
                size,
                time,
                hash: sig.hash.clone(),
            });
            true
        }
        _ => false,
    }
}

fn chunk_of(n: u64, chunk: u64) -> u64 {
    n.saturating_sub(1) / chunk
}

/// Keys that are no numbers are spread over this many chunks of their own, by a hash, past
/// every chunk a number could fall in.
const KEYED: u64 = 64;

/// A key's chunk: a number's by its number, any other's by a hash of it.
fn chunk_of_key(key: &str, chunk: u64) -> u64 {
    match key.parse::<u64>() {
        Ok(n) => chunk_of(n, chunk),
        Err(_) => (1 << 40) + fnv(key.as_bytes()) % KEYED,
    }
}

/// The keys of every item's model in the copy, loose or archived, by chunk.
fn items_by_chunk(dir: &Path, chunk: u64) -> BTreeMap<u64, Vec<String>> {
    let mut out: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    for key in super::copy::keys(dir) {
        out.entry(chunk_of_key(&key, chunk)).or_default().push(key);
    }
    for v in out.values_mut() {
        v.sort_by_key(|k| super::model::order(k));
    }
    out
}

fn index_dir(dir: &Path) -> PathBuf {
    dir.join(DIR)
}

fn read_manifest(dir: &Path) -> Manifest {
    fs::read_to_string(index_dir(dir).join(MANIFEST))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        // Its names are lt's or it is none: a chunk's files are index files directly in the
        // index's directory, its items items' keys; the index is built again otherwise, and
        // nothing is read or removed by them.
        .filter(|m: &Manifest| {
            m.chunks.values().all(|c| {
                c.files.keys().all(|f| index_file_ok(f))
                    && c.items.keys().all(|k| super::copy::is_item_key(k))
            })
        })
        .unwrap_or_default()
}

/// An index file's name as `file_name` makes them: `TABLE[PART]-K.arrow`, letters, digits and
/// `_` before the number (`Rule::IndexFile`), so it is directly in the index's directory.
fn index_file_ok(name: &str) -> bool {
    Rule::IndexFile.holds(name)
}

/// An index file in the index's directory `idir`, by its name as a `Name` (None where it is no
/// index file's name): nothing named in the manifest is read or removed outside `idir`.
fn index_file(idir: &Path, name: &str) -> Option<PathBuf> {
    Name::<of::IndexFile>::ok(name).map(|n| n.path_in(idir))
}

/// An index file lt names itself (`file_name`), in `idir`.
fn own_index_file(idir: &Path, name: &str) -> Result<PathBuf> {
    index_file(idir, name)
        .ok_or_else(|| Error(format!("{name:?}: {}: refused", Rule::IndexFile.says())))
}

/// What the check found: the chunks to build again, and whether the manifest learnt anything
/// (a file touched but not changed) that is worth writing.
struct Check {
    stale: BTreeSet<u64>,
    learnt: bool,
}

fn check(dir: &Path, m: &mut Manifest, by_chunk: &BTreeMap<u64, Vec<String>>, s: &Index) -> Check {
    let all = m.version != VERSION || m.settings != settings_key(s);
    let mut stale = BTreeSet::new();
    let mut learnt = false;
    let keys: BTreeSet<u64> = by_chunk.keys().chain(m.chunks.keys()).copied().collect();
    let archived = super::archive::contents(dir);
    for k in keys {
        let numbers = by_chunk.get(&k).map(Vec::as_slice).unwrap_or_default();
        let fresh = !all
            && m.chunks.get_mut(&k).is_some_and(|rec| {
                let mut have: Vec<&String> = rec.items.keys().collect();
                have.sort_by_key(|k| super::model::order(k));
                if !have.into_iter().eq(numbers.iter()) {
                    return false;
                }
                for (n, sig) in &mut rec.items {
                    let mut seen = None;
                    let Ok(loose) = super::copy::key_file(dir, JSON, n) else {
                        return false;
                    };
                    // An archived item is signed by its contents' hash: checked with no zip
                    // opened, and the same bytes moved into the archive change nothing.
                    let same = if loose.exists() {
                        unchanged(&loose, sig, &mut seen)
                    } else {
                        archived
                            .as_ref()
                            .and_then(|c| c.items.get(n))
                            .is_some_and(|e| e.hash == sig.hash && e.size == sig.size)
                    };
                    if !same {
                        return false;
                    }
                    if let Some(new) = seen {
                        *sig = new;
                        learnt = true;
                    }
                }
                for (name, sig) in &mut rec.files {
                    let mut seen = None;
                    if !index_file(&index_dir(dir), name)
                        .is_some_and(|p| unchanged(&p, sig, &mut seen))
                    {
                        return false;
                    }
                    if let Some(new) = seen {
                        *sig = new;
                        learnt = true;
                    }
                }
                true
            });
        if !fresh {
            stale.insert(k);
        }
    }
    Check { stale, learnt }
}

/// One chunk's tables, built from its items' JSON, with what each item's file was.
struct Built {
    items: BTreeMap<String, Sig>,
    tables: Vec<(&'static str, RecordBatch)>,
}

fn build_chunk(dir: &Path, repo: &str, s: &Index, numbers: &[String]) -> Result<Built> {
    let mut items = BTreeMap::new();
    let mut values = Vec::with_capacity(numbers.len());
    for n in numbers {
        let p = super::copy::key_file(dir, JSON, n)?;
        let (size, time, bytes) = if let Some((size, time)) = stat(&p) {
            (size, time, fs::read(&p).map_err(|e| io(&p, &e))?)
        } else {
            let bytes = super::archive::item_bytes(dir, n)
                .ok_or_else(|| Error(format!("{}: gone", p.display())))?;
            (bytes.len() as u64, 0, bytes)
        };
        let v: Item =
            serde_json::from_slice(&bytes).map_err(|e| Error(format!("{}: {e}", p.display())))?;
        items.insert(
            n.clone(),
            Sig {
                size,
                time,
                hash: sha256_hex(&bytes),
            },
        );
        values.push(v);
    }
    let terms = (s.level == Level::TablesText).then_some(s.text.as_slice());
    let tables = sql::build_items(values.iter(), repo, terms)?;
    Ok(Built { items, tables })
}

/// The column of a table that holds text kept apart, if it has one.
fn body_column(table: &str) -> Option<usize> {
    sql::schema_of(table).and_then(|s| match table {
        "issues" | "comments" => s.index_of("body").ok(),
        _ => None,
    })
}

fn file_name(table: &str, part: &str, k: u64) -> String {
    format!("{table}{part}-{k}.arrow")
}

fn ipc_bytes(b: &RecordBatch) -> Result<Vec<u8>> {
    let err = |e: datafusion::arrow::error::ArrowError| Error(format!("writing the index: {e}"));
    let mut w = FileWriter::try_new(Vec::new(), &b.schema()).map_err(err)?;
    w.write(b).map_err(err)?;
    w.finish().map_err(err)?;
    w.into_inner().map_err(err)
}

/// The files a chunk's tables are kept in, by name: the main part and, where bodies are apart,
/// the bodies.
fn split(s: &Index, tables: &[(&'static str, RecordBatch)], k: u64) -> Vec<(String, RecordBatch)> {
    let mut out = vec![];
    for (table, b) in tables {
        match body_column(table) {
            Some(i) if s.bodies != Bodies::Inline => {
                let mut main = b.clone();
                main.remove_column(i);
                out.push((file_name(table, "", k), main));
                if s.bodies == Bodies::Apart {
                    let body = b.project(&[i]).expect("the body column is there");
                    out.push((file_name(table, "_bodies", k), body));
                }
            }
            _ => out.push((file_name(table, "", k), b.clone())),
        }
    }
    out
}

/// Build the stale chunks again and write them, and the manifest; under the copy's lock.
fn write(dir: &Path, repo: &str, s: &Index, m: &mut Manifest, stale: &BTreeSet<u64>) -> Result<()> {
    let by_chunk = items_by_chunk(dir, s.chunk);
    let idir = index_dir(dir);
    if m.version != VERSION || m.settings != settings_key(s) {
        // Built otherwise: every file of it goes, whatever it was named.
        if let Ok(entries) = fs::read_dir(&idir) {
            for e in entries.flatten() {
                if e.path().extension().is_some_and(|x| x == "arrow") {
                    let _ = crate::fsutil::remove(&e.path());
                }
            }
        }
        *m = Manifest {
            version: VERSION,
            settings: settings_key(s),
            chunks: BTreeMap::new(),
        };
    }
    for k in stale {
        let old: BTreeSet<String> = m
            .chunks
            .get(k)
            .map(|c| c.files.keys().cloned().collect())
            .unwrap_or_default();
        let Some(numbers) = by_chunk.get(k) else {
            for p in old.iter().filter_map(|f| index_file(&idir, f)) {
                let _ = crate::fsutil::remove(&p);
            }
            m.chunks.remove(k);
            continue;
        };
        let built = build_chunk(dir, repo, s, numbers)?;
        let mut files = BTreeMap::new();
        for (name, b) in split(s, &built.tables, *k) {
            let bytes = ipc_bytes(&b)?;
            let path = own_index_file(&idir, &name)?;
            write_by_rename(&path, &bytes)?;
            let (size, time) =
                stat(&path).ok_or_else(|| Error(format!("{}: not written", path.display())))?;
            files.insert(
                name,
                Sig {
                    size,
                    time,
                    hash: sha256_hex(&bytes),
                },
            );
        }
        for p in old
            .iter()
            .filter(|f| !files.contains_key(*f))
            .filter_map(|f| index_file(&idir, f))
        {
            let _ = crate::fsutil::remove(&p);
        }
        m.chunks.insert(
            *k,
            Chunk {
                items: built.items,
                files,
            },
        );
    }
    // Compact: at a hundred thousand items it is read before every answer.
    let text = serde_json::to_string(&m).map_err(|e| Error(e.to_string()))?;
    write_by_rename(&idir.join(MANIFEST), format!("{text}\n").as_bytes())
}

/// Bring the index up to date with the copy's JSON: after the copy changed, under its lock.
/// Returns how many chunks were built again.
pub fn refresh(dir: &Path, repo: &str, s: &Index) -> Result<usize> {
    if s.level == Level::None {
        return Ok(0);
    }
    let mut m = read_manifest(dir);
    let c = check(dir, &mut m, &items_by_chunk(dir, s.chunk), s);
    if c.stale.is_empty() && !c.learnt {
        return Ok(0);
    }
    write(dir, repo, s, &mut m, &c.stale)?;
    Ok(c.stale.len())
}

/// Throw the index away (under the copy's lock): nothing is lost, the next query builds it.
pub fn drop_all(dir: &Path) -> Result<bool> {
    let idir = index_dir(dir);
    if !idir.exists() {
        return Ok(false);
    }
    crate::fsutil::remove_dir_all(&idir)?;
    Ok(true)
}

/// What exists, its size beside the JSON's, how fresh, and what the configuration asks for.
pub fn status(dir: &Path, s: &Index) -> String {
    let by_chunk = items_by_chunk(dir, s.chunk);
    let items: usize = by_chunk.values().map(Vec::len).sum();
    let json_bytes: u64 = by_chunk
        .values()
        .flatten()
        .filter_map(|n| stat(&super::copy::key_file(dir, JSON, n).ok()?).map(|(b, _)| b))
        .sum();
    let mut m = read_manifest(dir);
    let built = !m.chunks.is_empty();
    let index_bytes: u64 = m
        .chunks
        .values()
        .flat_map(|c| c.files.values())
        .map(|f| f.size)
        .sum();
    let files: usize = m.chunks.values().map(|c| c.files.len()).sum();
    let asked = settings_key(s);
    let mut out = vec![format!(
        "configured: {asked}{}",
        if s.level == Level::None {
            " (no index: a query reads the JSON)"
        } else {
            ""
        }
    )];
    out.push(format!(
        "the copy: {items} items, {} of JSON",
        crate::term::bytes(json_bytes)
    ));
    if built {
        let c = check(dir, &mut m, &by_chunk, s);
        out.push(format!(
            "the index: {} chunks, {files} files, {}; built as {}",
            m.chunks.len(),
            crate::term::bytes(index_bytes),
            m.settings
        ));
        out.push(if c.stale.is_empty() {
            "fresh: every chunk matches the JSON".into()
        } else {
            format!(
                "stale: {} of {} chunks (the next query or sync builds them again)",
                c.stale.len(),
                by_chunk.len().max(m.chunks.len())
            )
        });
    } else {
        out.push("the index: none built (the next query or sync builds it)".into());
    }
    out.join("\n")
}

// ------------------------------------------------------------------------ reading it

/// Where one chunk of a table is read from.
#[derive(Debug, Clone)]
enum Part {
    /// Built in memory for this answer (the index was stale and its lock busy).
    Memory(RecordBatch),
    /// From the index's files; its text, where it has any, from `bodies`.
    Files { main: PathBuf, bodies: BodySource },
}

#[derive(Debug, Clone)]
enum BodySource {
    /// In the main file (bodies inline, or a table with no body).
    Inline,
    /// In a file of its own.
    Apart(PathBuf),
    /// Not kept: built again from these items' JSON when a query names it.
    Json {
        dir: PathBuf,
        repo: String,
        numbers: Vec<String>,
    },
}

fn read_ipc(path: &Path) -> Result<RecordBatch> {
    let f = fs::File::open(path).map_err(|e| io(path, &e))?;
    let err = |e: datafusion::arrow::error::ArrowError| Error(format!("{}: {e}", path.display()));
    let r = FileReader::try_new_buffered(f, None).map_err(err)?;
    let schema = r.schema();
    let batches: Vec<RecordBatch> = r.collect::<std::result::Result<_, _>>().map_err(err)?;
    concat_batches(&schema, &batches).map_err(err)
}

/// One table of the index: its chunks, and the column of its text, read only when named.
#[derive(Debug)]
struct Chunked {
    name: &'static str,
    schema: SchemaRef,
    body: Option<usize>,
    parts: Vec<Part>,
}

impl Chunked {
    fn load(&self, part: &Part, with_body: bool) -> Result<RecordBatch> {
        let (main, bodies) = match part {
            Part::Memory(b) => return Ok(b.clone()),
            Part::Files { main, bodies } => (read_ipc(main)?, bodies),
        };
        let Some(i) = self.body else {
            return Ok(main);
        };
        let body: ArrayRef = match bodies {
            BodySource::Inline => return Ok(main),
            _ if !with_body => new_null_array(&DataType::Utf8, main.num_rows()),
            BodySource::Apart(p) => read_ipc(p)?.column(0).clone(),
            BodySource::Json { dir, repo, numbers } => {
                let items = sql::read_items(dir, Some(numbers))?;
                let tables = sql::build_items(items.iter(), repo, None)?;
                let (_, b) = tables
                    .into_iter()
                    .find(|(n, _)| *n == self.name)
                    .ok_or_else(|| Error(format!("no table {}", self.name)))?;
                b.column(i).clone()
            }
        };
        let mut columns = main.columns().to_vec();
        columns.insert(i, body);
        RecordBatch::try_new(self.schema.clone(), columns)
            .map_err(|e| Error(format!("the index's {}: {e}", self.name)))
    }
}

#[async_trait]
impl TableProvider for Chunked {
    fn schema(&self) -> SchemaRef {
        self.schema.clone()
    }

    fn table_type(&self) -> TableType {
        TableType::Base
    }

    async fn scan(
        &self,
        state: &dyn Session,
        projection: Option<&[usize]>,
        filters: &[Expr],
        limit: Option<usize>,
    ) -> datafusion::error::Result<Arc<dyn ExecutionPlan>> {
        let with_body = self
            .body
            .is_some_and(|b| projection.is_none_or(|p| p.contains(&b)));
        let batches = self
            .parts
            .iter()
            .map(|p| self.load(p, with_body))
            .collect::<Result<Vec<_>>>()
            .map_err(|e| DataFusionError::Execution(e.0))?;
        MemTable::try_new(self.schema.clone(), vec![batches])?
            .scan(state, projection, filters, limit)
            .await
    }
}

/// The tables a query reads, from the index: checked against the JSON first, and what is stale
/// built again, written where `try_lock` gives the lock and in memory where it does not.
pub fn tables(
    dir: &Path,
    repo: &str,
    s: &Index,
    try_lock: impl FnOnce() -> Option<Lock>,
) -> Result<Vec<(&'static str, Arc<dyn TableProvider>)>> {
    let by_chunk = items_by_chunk(dir, s.chunk);
    let mut m = read_manifest(dir);
    let c = check(dir, &mut m, &by_chunk, s);
    let mut memory: BTreeMap<u64, Built> = BTreeMap::new();
    if !c.stale.is_empty() || c.learnt {
        if let Some(lock) = try_lock() {
            write(dir, repo, s, &mut m, &c.stale)?;
            drop(lock);
        } else {
            for k in &c.stale {
                if let Some(numbers) = by_chunk.get(k) {
                    memory.insert(*k, build_chunk(dir, repo, s, numbers)?);
                }
            }
        }
    }
    let mut names: Vec<&'static str> = TABLES.to_vec();
    if s.level == Level::TablesText {
        names.push("terms");
    }
    let idir = index_dir(dir);
    let mut out: Vec<(&'static str, Arc<dyn TableProvider>)> = vec![];
    for name in names {
        let schema = sql::schema_of(name).ok_or_else(|| Error(format!("no table {name}")))?;
        let body = body_column(name);
        let mut parts = vec![];
        for (k, numbers) in &by_chunk {
            if let Some(b) = memory.get(k) {
                let (_, batch) = b
                    .tables
                    .iter()
                    .find(|(n, _)| *n == name)
                    .ok_or_else(|| Error(format!("no table {name}")))?;
                parts.push(Part::Memory(batch.clone()));
                continue;
            }
            let bodies = match (body, s.bodies) {
                (None, _) | (_, Bodies::Inline) => BodySource::Inline,
                (Some(_), Bodies::Apart) => {
                    BodySource::Apart(own_index_file(&idir, &file_name(name, "_bodies", *k))?)
                }
                (Some(_), Bodies::None) => BodySource::Json {
                    dir: dir.to_path_buf(),
                    repo: repo.to_string(),
                    numbers: numbers.clone(),
                },
            };
            parts.push(Part::Files {
                main: own_index_file(&idir, &file_name(name, "", *k))?,
                bodies,
            });
        }
        let table = Chunked {
            name,
            schema: schema.clone(),
            body,
            parts,
        };
        if name == "links" {
            // A relation is seen from both its ends, which may lie in two chunks: kept once.
            out.push((name, Arc::new(distinct_links(&table)?)));
        } else {
            out.push((name, Arc::new(table)));
        }
    }
    Ok(out)
}

fn distinct_links(t: &Chunked) -> Result<MemTable> {
    use datafusion::arrow::array::{Array, AsArray, StringBuilder};
    let mut seen = BTreeSet::new();
    for p in &t.parts {
        let b = t.load(p, false)?;
        let (f, to, k) = (
            b.column(0).as_string::<i32>(),
            b.column(1).as_string::<i32>(),
            b.column(2).as_string::<i32>(),
        );
        for i in 0..b.num_rows() {
            if !f.is_null(i) && !to.is_null(i) {
                seen.insert((
                    f.value(i).to_string(),
                    to.value(i).to_string(),
                    k.value(i).to_string(),
                ));
            }
        }
    }
    let (mut f, mut to, mut k) = (
        StringBuilder::new(),
        StringBuilder::new(),
        StringBuilder::new(),
    );
    for (a, b, c) in seen {
        f.append_value(a);
        to.append_value(b);
        k.append_value(c);
    }
    let batch = RecordBatch::try_new(
        t.schema.clone(),
        vec![
            Arc::new(f.finish()),
            Arc::new(to.finish()),
            Arc::new(k.finish()),
        ],
    )
    .map_err(|e| Error(e.to_string()))?;
    MemTable::try_new(t.schema.clone(), vec![vec![batch]]).map_err(|e| Error(e.to_string()))
}

#[cfg(test)]
mod tests {
    /// A manifest whose chunk names a file that is no index file of lt's (`../../victim`), or
    /// an item that is no item's key, is read as none: the index is built again, and nothing is
    /// read or removed by its names.
    #[test]
    fn a_manifest_naming_another_file_is_read_as_none() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(super::index_dir(dir.path())).unwrap();
        let sig = serde_json::json!({"size": 1, "time": 1, "hash": "x"});
        for (item, file) in [
            ("1", "../../victim"),
            ("../x", "issues-0.arrow"),
            ("1", "issues-0.arrow"),
        ] {
            let m = serde_json::json!({"version": 1, "settings": "s",
                "chunks": {"0": {"items": {item: sig}, "files": {file: sig}}}});
            std::fs::write(
                super::index_dir(dir.path()).join(super::MANIFEST),
                m.to_string(),
            )
            .unwrap();
            let read = super::read_manifest(dir.path());
            assert_eq!(
                read.chunks.is_empty(),
                file != "issues-0.arrow" || item != "1",
                "{item} {file}"
            );
        }
    }

    use super::*;

    #[test]
    fn fnv_is_the_published_one() {
        assert_eq!(fnv(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn a_file_of_the_same_size_is_hashed_and_only_its_own_bytes_pass() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("1.json");
        fs::write(&f, b"{\"title\": \"abc\"}").unwrap();
        let (size, _) = stat(&f).unwrap();
        let sig = Sig {
            size,
            time: 0,
            hash: sha256_hex(&fs::read(&f).unwrap()),
        };
        // Its time moved, its bytes did not: unchanged, and the manifest learns the time.
        let mut learnt = None;
        assert!(unchanged(&f, &sig, &mut learnt));
        assert!(learnt.is_some_and(|l| l.hash == sig.hash && l.time != 0));
        // One byte other, the same size: changed.
        fs::write(&f, b"{\"title\": \"abd\"}").unwrap();
        let mut learnt = None;
        assert!(!unchanged(&f, &sig, &mut learnt));
        assert!(learnt.is_none());
    }

    #[test]
    fn a_manifest_of_the_older_format_is_built_again_whole() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(index_dir(dir.path())).unwrap();
        // Version 3 kept FNV's 64 bits as a number.
        fs::write(
            index_dir(dir.path()).join(MANIFEST),
            r#"{"version":3,"settings":"","chunks":{"0":{"items":{"1":{"size":9,"time":1,"hash":12345}},"files":{}}}}"#,
        )
        .unwrap();
        let m = read_manifest(dir.path());
        assert_ne!(m.version, VERSION);
        assert_eq!(m.chunks.len(), 0);
    }

    #[test]
    fn chunks_by_number() {
        assert_eq!(chunk_of(1, 2000), 0);
        assert_eq!(chunk_of(2000, 2000), 0);
        assert_eq!(chunk_of(2001, 2000), 1);
        assert_eq!(chunk_of(0, 2), 0);
        assert_eq!(chunk_of_key("2001", 2000), 1);
        assert!(chunk_of_key("notes-a", 2000) >= 1 << 40);
    }
}

#[cfg(test)]
mod props {
    use super::*;
    use crate::issues::model::{Comment, Link};
    use proptest::prelude::*;

    const QUERIES: &[&str] = &[
        "SELECT key, number, kind, title, state, native_state, labels, assignees, comments, parent, extra FROM issues ORDER BY key",
        "SELECT key, body FROM issues ORDER BY key",
        "SELECT label, count(*) AS n FROM labels GROUP BY label ORDER BY label",
        "SELECT key, kind, author, body FROM comments ORDER BY key, kind, body",
        "SELECT * FROM links ORDER BY from_key, to_key, kind",
        "SELECT key FROM issues WHERE 'bug' = ANY(labels) ORDER BY key",
        "SELECT count(*) AS n FROM issues WHERE body LIKE '%zz%'",
    ];

    fn item() -> impl Strategy<Value = Item> {
        (
            prop_oneof![
                (1u64..60).prop_map(|n| n.to_string()),
                "[a-z]{1,4}-[0-9]{1,2}"
            ],
            "[a-z ]{0,12}",
            any::<bool>(),
            prop::collection::vec(prop::sample::select(vec!["bug", "docs", "fix"]), 0..3),
            prop::collection::vec("[a-z z]{0,20}", 0..4),
            "[a-z z\n]{0,30}",
            prop::option::of(1u64..60),
            prop::collection::vec(
                (
                    prop::sample::select(vec!["closes", "closed by", "mentioned in", "sub-item"]),
                    1u64..60,
                ),
                0..3,
            ),
        )
            .prop_map(
                |(key, title, open, labels, comments, body, parent, links)| {
                    let mut labels: Vec<String> = labels.into_iter().map(String::from).collect();
                    labels.sort();
                    labels.dedup();
                    Item {
                        number: key.parse().ok(),
                        kind: if key.len() % 2 == 0 {
                            "issue"
                        } else {
                            "pull request"
                        }
                        .into(),
                        title,
                        state: if open { "open" } else { "closed" }.into(),
                        native_state: if open { "open" } else { "closed" }.into(),
                        updated_at: "2031-03-04T10:00:00Z".into(),
                        labels,
                        parent: parent.map(|p| p.to_string()),
                        body,
                        comments: comments
                            .into_iter()
                            .map(|b| Comment {
                                kind: "comment".into(),
                                body: b,
                                ..Comment::default()
                            })
                            .collect(),
                        links: links
                            .into_iter()
                            .map(|(k, n)| Link {
                                kind: k.into(),
                                key: n.to_string(),
                                ..Link::default()
                            })
                            .collect(),
                        extra: if key.len() > 2 {
                            serde_json::json!({"x": 1})
                        } else {
                            serde_json::Value::Null
                        },
                        key,
                        ..Item::default()
                    }
                },
            )
    }

    proptest! {
        #![proptest_config(crate::prop_config(12))]

        /// For any copy and any of a family of queries, the index answers what the JSON does,
        /// at any chunk size and wherever bodies are kept.
        #[test]
        fn the_index_answers_as_the_json(items in prop::collection::vec(item(), 0..25), chunk in prop::sample::select(vec![1u64, 2, 7, 2000]), bodies in prop::sample::select(vec![Bodies::Apart, Bodies::Inline, Bodies::None]), text in any::<bool>()) {
            let dir = tempfile::tempdir().unwrap();
            let mut seen = BTreeSet::new();
            std::fs::create_dir_all(dir.path().join(JSON)).unwrap();
            for it in &items {
                if seen.insert(it.key.clone()) {
                    let p = dir.path().join(JSON).join(format!("{}.json", it.key));
                    std::fs::write(p, serde_json::to_string(it).unwrap()).unwrap();
                }
            }
            let s = Index {
                level: if text { Level::TablesText } else { Level::Tables },
                bodies,
                chunk,
                text: vec!["title".into(), "body".into(), "comments".into()],
                ..Index::default()
            };
            let lock = dir.path().join(".lock");
            for q in QUERIES {
                let want = sql::query(sql::from_json(dir.path(), "t").unwrap(), &BTreeMap::new(), q, sql::Format::Table, "x", &crate::config::Index::default()).unwrap();
                let got = sql::query(
                    tables(dir.path(), "t", &s, || Lock::take(&lock, std::time::Duration::ZERO).ok().flatten()).unwrap(),
                    &BTreeMap::new(), q, sql::Format::Table, "x", &crate::config::Index::default()).unwrap();
                prop_assert_eq!(&got, &want, "{}", q);
            }
        }
    }
}
