// SPDX-License-Identifier: MIT OR Apache-2.0
//! The configuration's levels, how they combine, where each key came from, and trust.
//!
//! **The levels**, each later one overriding the earlier: what is built in; the user's
//! (`$XDG_CONFIG_HOME/linear-time/config.toml`, else `~/.config/linear-time/config.toml`); the
//! project's (the `linear-time.toml` marked `root = true`, found walking up from the working
//! directory, or with none so marked the topmost met before the repository's top or the
//! user's home; or the file `LINEAR_TIME_CONFIG` names); a directory tree's (every
//! `linear-time.toml` between the project's and the working directory, the nearer
//! overriding); and the environment.
//!
//! **One rule for combining:** a value, the nearer level's; a table, key by key; a list, the
//! nearer level's whole. What people add to or take from one entry at a time is therefore a
//! table keyed by name. A relative path is resolved against the directory of the file that set
//! it; a built-in default against the project's root. Where the data lives is the project's
//! or the user's to say, never a directory's.
//!
//! **Trust.** A file found in a directory may have come with a repository someone cloned, so a
//! project's or directory's file is read but not obeyed for what grants, until the user
//! allows it (`lt allow`, which keeps the file's path and the SHA-256 of it and of the shims'
//! file beside it; a changed byte in either asks again): where things are posted (a tracker's `repo`), and a data
//! directory outside the project. What restricts applies from every level at once, since
//! holding it back would make posting less safe: such a level may add a pattern to refuse,
//! but not change one or the mark a farther level set. The user's level and the environment
//! are always trusted. This protects a person from surprise, not from an agent with a shell,
//! which can run `lt allow` as well as anything else.

pub mod doctor;
pub mod trust;

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use crate::bail;
use crate::error::{Error, Result, io};
use crate::fsutil::{self, write_by_rename};

/// A level's file name in a project or a directory.
pub const NAME: &str = "linear-time.toml";
/// The shims' file beside a level's configuration (its hash is part of the level's).
pub const SHIMS_NAME: &str = "linear-time.shims.toml";
/// The environment variable naming the project's file, in place of the walk.
pub const ENV_CONFIG: &str = "LINEAR_TIME_CONFIG";
/// The environment's own key: the zone.
pub const ENV_ZONE: &str = "LINEAR_TIME_ZONE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    User,
    Project,
    Directory,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::User => "user",
            Kind::Project => "project",
            Kind::Directory => "directory",
        }
    }
}

/// Where a key's value came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    Builtin,
    File {
        kind: Kind,
        path: PathBuf,
        line: Option<usize>,
    },
    Environment(&'static str),
}

impl std::fmt::Display for Origin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Origin::Builtin => f.write_str("built in"),
            Origin::File { kind, path, line } => {
                write!(f, "{}: {}", kind.word(), path.display())?;
                if let Some(l) = line {
                    write!(f, ":{l}")?;
                }
                Ok(())
            }
            Origin::Environment(v) => write!(f, "environment: {v}"),
        }
    }
}

/// A file found, as `lt config files` lists it.
#[derive(Clone, Debug)]
pub struct Found {
    pub kind: Kind,
    pub path: PathBuf,
    pub trusted: bool,
    /// Allowed under an older lt's store, which is no longer trusted: to be allowed again.
    pub allowed_before: bool,
    /// Allowed once and changed since (or allowed under an older store): what was agreed to is
    /// not what it says now. A drain of held runs refuses under it.
    pub changed_since_allowed: bool,
}

/// Something a level set that is not obeyed until the user allows its file.
#[derive(Clone, Debug)]
pub struct Held {
    pub path: PathBuf,
    pub key: String,
    pub value: String,
    pub why: &'static str,
}

/// Every level read and combined.
#[derive(Clone, Debug, Default)]
pub struct Merged {
    pub table: Table,
    pub origins: BTreeMap<String, Origin>,
    pub held: Vec<Held>,
    pub files: Vec<Found>,
    /// The project's file, if there is one.
    pub project: Option<PathBuf>,
    /// The project's root: its file's directory, or the working directory.
    pub root: PathBuf,
    /// Each `beside` entry passed over because the class it names waits for `lt allow`.
    pub beside_passed: Vec<BesidePassed>,
}

/// A class's `beside` entry passed over: the class it names is held back until a file is
/// allowed (the one rule for classes), so the entry waits with it.
#[derive(Clone, Debug)]
pub struct BesidePassed {
    /// `queue.classes.heavy`, or `queues.q.classes.heavy`.
    pub class: String,
    /// The class it names.
    pub names: String,
    /// The file the entry is written in.
    pub at: PathBuf,
    /// The file not allowed that defines the class it names.
    pub from: PathBuf,
}

impl Merged {
    pub fn origin(&self, key: &str) -> Origin {
        self.origins.get(key).cloned().unwrap_or(Origin::Builtin)
    }

    /// A table's origin: its own where one is kept, else the first kept of a key within it (a
    /// table laid in with the one around it keeps only its leaves', as `beside` in a class).
    pub fn origin_within(&self, key: &str) -> Origin {
        if let Some(o) = self.origins.get(key) {
            return o.clone();
        }
        let below = format!("{key}.");
        self.origins
            .range(below.clone()..)
            .take_while(|(k, _)| k.starts_with(&below))
            .map(|(_, o)| o.clone())
            .next()
            .unwrap_or(Origin::Builtin)
    }
}

// ------------------------------------------------------------------------ finding them

/// The user's configuration file (whether or not it is there).
pub fn user_file() -> Option<PathBuf> {
    fsutil::xdg("XDG_CONFIG_HOME", ".config").map(|d| d.join("linear-time/config.toml"))
}

/// A key's value as one file sets it, as text (a string unquoted), or None.
pub fn says(file: &Path, key: &str) -> Option<String> {
    let t: Table = toml::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    match get(&t, key)? {
        Value::String(s) => Some(s.clone()),
        v => Some(v.to_string()),
    }
}

/// The projects the user's model reads (each a directory that holds a project's file), those
/// gone left out.
pub fn shared_projects() -> Vec<PathBuf> {
    read_store()
        .shared
        .iter()
        .map(PathBuf::from)
        .filter(|d| d.join(NAME).is_file())
        .collect()
}

/// Where the user's level keeps its record, if it names one: its `[data] dir`, relative to the
/// user's configuration directory.
pub fn user_data_dir() -> Option<PathBuf> {
    let file = user_file()?;
    let d = says(&file, "data.dir")?;
    let p = expand(&d);
    Some(if p.is_absolute() {
        p
    } else {
        file.parent()?.join(p)
    })
}

/// The user's own state: what they have allowed.
fn trust_file() -> Option<PathBuf> {
    fsutil::xdg("XDG_STATE_HOME", ".local/state").map(|d| d.join("linear-time/trust.json"))
}

/// The project's file and the directories' between it and `start`, the farther first.
fn walk(start: &Path) -> Result<(Option<PathBuf>, Vec<PathBuf>)> {
    if let Some(named) = crate::own_var_os(ENV_CONFIG) {
        let Some(named) = named.to_str() else {
            bail!(
                "{ENV_CONFIG} is not UTF-8 text ({}): name the configuration by a path that is",
                named.to_string_lossy()
            );
        };
        let p = expand(named);
        if !p.is_file() {
            bail!("{ENV_CONFIG} names {}, which is not a file", p.display());
        }
        return Ok((Some(p.canonicalize().unwrap_or(p)), vec![]));
    }
    let start = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    let home = fsutil::home().and_then(|h| h.canonicalize().ok());
    let mut met = vec![]; // nearest first
    for d in start.ancestors() {
        if home.as_deref() == Some(d) {
            break;
        }
        let f = d.join(NAME);
        if f.is_file() {
            let text = std::fs::read_to_string(&f).map_err(|e| io(&f, &e))?;
            let is_root = toml::from_str::<Table>(&text)
                .ok()
                .and_then(|t| t.get("root").and_then(Value::as_bool))
                .unwrap_or(false);
            met.push(f);
            if is_root {
                break;
            }
        }
        if d.join(".git").exists() || fsutil::is_test_root(d) {
            break;
        }
    }
    let project = met.pop();
    met.reverse();
    Ok((project, met))
}

/// Where no project is found from `start` and the search stopped at a repository's top: the
/// nearest `linear-time.toml` above that top saying `root = true`, below the home. Looked
/// for only to say where it is: never read for a key. None where a project was found, where
/// `LINEAR_TIME_CONFIG` names one, or where the search met no repository's top.
pub fn project_above_top(start: &Path) -> Option<PathBuf> {
    if crate::own_var_os(ENV_CONFIG).is_some() {
        return None;
    }
    if walk(start).ok()?.0.is_some() {
        return None;
    }
    let start = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    let home = fsutil::home().and_then(|h| h.canonicalize().ok());
    // Never past a test's root, which is itself looked in.
    let mut past_root = false;
    let mut below_root = |d: &&Path| {
        let go = !past_root;
        past_root = past_root || fsutil::is_test_root(d);
        go
    };
    let up: Vec<&Path> = start
        .ancestors()
        .take_while(|d| home.as_deref() != Some(*d))
        .take_while(&mut below_root)
        .collect();
    let at = up.iter().position(|d| d.join(".git").exists())?;
    up[at + 1..].iter().map(|d| d.join(NAME)).find(|f| {
        std::fs::read_to_string(f)
            .ok()
            .and_then(|t| toml::from_str::<Table>(&t).ok())
            .and_then(|t| t.get("root").and_then(Value::as_bool))
            .unwrap_or(false)
    })
}

/// What is said of a project above the repository's top the search stopped at, if any.
pub fn above_top_said(start: &Path) -> Option<String> {
    let f = project_above_top(start)?;
    let dir = f.parent().unwrap_or(&f);
    Some(format!(
        "one stands at {}, above this repository's top, and is not read: {ENV_CONFIG}={} would name it",
        dir.display(),
        f.display()
    ))
}

/// The file `LINEAR_TIME_CONFIG` names, as the walk reads it (`~/` taken as the home
/// directory), made absolute from the working directory without following a link: how a record
/// of it is kept and compared. None where it is unset or empty.
pub fn named_config() -> Option<PathBuf> {
    let v = crate::own_var_os(ENV_CONFIG)?;
    let p = expand(&v.to_string_lossy());
    Some(normal(&std::path::absolute(&p).unwrap_or(p)))
}

fn expand(s: &str) -> PathBuf {
    match (s.strip_prefix("~/"), fsutil::home()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(s),
    }
}

/// A path with `.` and `..` taken out, without asking the file system.
#[expect(
    clippy::disallowed_methods,
    reason = "a path's own parts, `..` and `.` taken out: no name read back"
)]
pub(crate) fn normal(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

// ------------------------------------------------------------------------ trust

/// The trust store's format. 1 (unnumbered) kept a 64-bit FNV hash of a level's two files
/// together, which is no defence against a file made to match one the user allowed; 2 keeps
/// each file's SHA-256. A store of another format allows nothing.
const STORE_VERSION: u32 = 2;

#[derive(Serialize, Deserialize, Default)]
struct TrustStore {
    #[serde(default)]
    version: u32,
    /// Each allowed level's directory, and its files' hashes when it was allowed.
    #[serde(default)]
    allowed: BTreeMap<String, Allowed>,
    /// Levels allowed under an older format, no longer obeyed: said as such until allowed or
    /// denied again.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    again: std::collections::BTreeSet<String>,
    /// The projects whose runs the user's model reads: each entered when the user allowed a
    /// file of it saying `[timer.model] share = "user"`, left when it is denied.
    #[serde(default)]
    shared: std::collections::BTreeSet<String>,
}

/// What a level was allowed as: the SHA-256 of its configuration and of the shims' file
/// beside it (None where there was none).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Allowed {
    config: String,
    shims: Option<String>,
}

/// The store as it is kept; one of an older format is turned into this one at once (under the
/// store's lock), its levels no longer allowed, and that is said once, here.
fn read_store() -> TrustStore {
    let Some(path) = trust_file() else {
        return TrustStore::default();
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return TrustStore::default();
    };
    let Ok(raw) = serde_json::from_str::<serde_json::Value>(&text) else {
        return TrustStore::default();
    };
    if raw["version"].as_u64() == Some(u64::from(STORE_VERSION)) {
        return serde_json::from_value(raw).unwrap_or_default();
    }
    let Ok(_lock) = fsutil::Lock::take(
        &path.with_extension("lock"),
        std::time::Duration::from_secs(10),
    ) else {
        return TrustStore::default();
    };
    // Read again under the lock: another lt may have turned it over a moment ago.
    let raw: serde_json::Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if raw["version"].as_u64() == Some(u64::from(STORE_VERSION)) {
        return serde_json::from_value(raw).unwrap_or_default();
    }
    let dirs = |key: &str| -> std::collections::BTreeSet<String> {
        match &raw[key] {
            serde_json::Value::Object(m) => m.keys().cloned().collect(),
            serde_json::Value::Array(a) => a
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect(),
            _ => std::collections::BTreeSet::new(),
        }
    };
    let store = TrustStore {
        version: STORE_VERSION,
        allowed: BTreeMap::new(),
        again: dirs("allowed"),
        shared: dirs("shared"),
    };
    if !store.again.is_empty() {
        eprintln!(
            "lt: what you allowed was kept by an older lt under a hash not fit to trust, so it is no longer obeyed; allow each again once you have read it:"
        );
        for d in &store.again {
            eprintln!("  lt allow {d}");
        }
    }
    if let Ok(text) = serde_json::to_string_pretty(&store) {
        let _ = write_by_rename(&path, format!("{text}\n").as_bytes());
    }
    store
}

/// A file's SHA-256, in hexadecimal; None where it cannot be read.
fn sha256(file: &Path) -> Option<String> {
    std::fs::read(file).ok().map(|b| fsutil::sha256_hex(&b))
}

/// What a level is allowed by: its configuration and the shims' file beside it, each hashed
/// by itself.
fn level_hash(file: &Path) -> Allowed {
    Allowed {
        config: sha256(file).unwrap_or_default(),
        shims: file.parent().and_then(|d| sha256(&d.join(SHIMS_NAME))),
    }
}

fn dir_key(file: &Path) -> String {
    file.parent()
        .unwrap_or(Path::new("/"))
        .display()
        .to_string()
}

fn is_trusted(store: &TrustStore, file: &Path) -> bool {
    store.version == STORE_VERSION
        && store
            .allowed
            .get(&dir_key(file))
            .is_some_and(|a| !a.config.is_empty() && *a == level_hash(file))
}

/// Whether a level was allowed under an older store's format and must be allowed again.
fn allowed_before(store: &TrustStore, file: &Path) -> bool {
    store.again.contains(&dir_key(file))
}

/// `lt allow` and `lt deny`: the levels found for `start` that are not the user's (or the one
/// in `dir`), allowed or no longer; what each holds back is said before it is allowed.
#[expect(
    clippy::too_many_lines,
    reason = "one step a level's file, said before it is allowed, in the order the person reads them"
)]
pub fn allow(start: &Path, dir: Option<&Path>, yes: bool, deny: bool) -> Result<()> {
    let files: Vec<PathBuf> = if let Some(d) = dir {
        let f = d.join(NAME);
        if !f.is_file() {
            bail!("no {NAME} in {}", d.display());
        }
        vec![f.canonicalize().unwrap_or(f)]
    } else {
        let (project, dirs) = walk(start)?;
        project.into_iter().chain(dirs).collect()
    };
    if files.is_empty() {
        bail!("no {NAME} here or above: nothing to allow");
    }
    let store_path =
        trust_file().ok_or_else(|| Error("no home directory for lt's state".into()))?;
    // An older store is turned over first, under its own taking of the lock.
    let _ = read_store();
    let _lock = fsutil::Lock::take(
        &store_path.with_extension("lock"),
        std::time::Duration::from_secs(10),
    )?;
    let mut store = read_store();
    if deny {
        for f in &files {
            store.shared.remove(&dir_key(f));
            let again = store.again.remove(&dir_key(f));
            let was = store.allowed.remove(&dir_key(f)).is_some() || again;
            println!(
                "{}: {}",
                f.display(),
                if was {
                    "no longer allowed"
                } else {
                    "was not allowed"
                }
            );
        }
    } else {
        // Hashed before they are read and shown: what is allowed is what was shown, or nothing.
        let shown: Vec<Allowed> = files.iter().map(|f| level_hash(f)).collect();
        let merged = read_levels(start, &TrustStore::default())?;
        // What allowing them would leave is read first, and nothing is asked or allowed where
        // a command would refuse it: each file's every key, the shims' file beside it, and the
        // levels combined as they would stand allowed (a name one key gives another to match).
        let mut trusting = TrustStore {
            version: STORE_VERSION,
            allowed: store.allowed.clone(),
            ..TrustStore::default()
        };
        for (f, h) in files.iter().zip(&shown) {
            trusting.allowed.insert(dir_key(f), h.clone());
        }
        read_levels(start, &trusting)
            .and_then(|whole| crate::config::shape::allowable(&files, whole))
            .map_err(|e| Error(format!("not allowed: {}", e.0)))?;
        let mut any = false;
        for f in &files {
            if is_trusted(&store, f) {
                println!("{}: allowed already", f.display());
                continue;
            }
            any = true;
            println!("{} would be obeyed in full:", f.display());
            let held: Vec<&Held> = merged.held.iter().filter(|h| h.path == *f).collect();
            if held.is_empty() {
                println!("  (it sets nothing held back now; a later change asks again)");
            }
            for h in held {
                println!("  {} = {}  ({})", h.key, h.value, h.why);
            }
            if let Some(d) = f.parent().filter(|d| d.join(SHIMS_NAME).is_file()) {
                let shims = d.join(SHIMS_NAME);
                println!("  and the shims defined in {}:", shims.display());
                let root = merged.root.clone();
                let held = crate::shims::held_in(&shims, &root);
                if held.is_empty() {
                    println!("    (they set nothing held back now)");
                }
                for h in held {
                    println!("    {} = {}  ({})", h.key, h.value, h.why);
                }
            }
        }
        if !any {
            return Ok(());
        }
        if !yes {
            // SAFETY: isatty only reads the state of a descriptor.
            if unsafe { libc::isatty(0) } != 1 {
                bail!("not allowed: confirm at a terminal, or give --yes");
            }
            eprint!("allow? [y/N] ");
            let mut answer = String::new();
            std::io::stdin()
                .read_line(&mut answer)
                .map_err(|e| Error(e.to_string()))?;
            if !answer.trim().eq_ignore_ascii_case("y") {
                bail!("not allowed");
            }
        }
        let changed: Vec<String> = files
            .iter()
            .zip(&shown)
            .filter(|(f, h)| level_hash(f) != **h)
            .map(|(f, _)| f.display().to_string())
            .collect();
        if !changed.is_empty() {
            bail!(
                "not allowed: {} changed since it was shown; nothing was allowed (`lt allow` again shows it as it is now)",
                changed.join(", ")
            );
        }
        for (f, h) in files.iter().zip(shown) {
            store.again.remove(&dir_key(f));
            store.allowed.insert(dir_key(f), h);
            if says(f, "timer.model.share").as_deref() == Some("user") {
                store.shared.insert(dir_key(f));
                println!(
                    "{}: its runs are read by your model (`lt model build --user`)",
                    f.display()
                );
            }
        }
        println!("allowed");
    }
    store.version = STORE_VERSION;
    let text = serde_json::to_string_pretty(&store).map_err(|e| Error(e.to_string()))?;
    write_by_rename(&store_path, format!("{text}\n").as_bytes())
}

/// Write a level's file (its configuration or its shims' file) with `bytes`, and where the
/// level was allowed before, keep it allowed: an edit made through lt by the user needs no
/// allowing again. What is allowed is the hash of the bytes written, never the file read
/// again, so a change made by another between the two is not allowed with it.
pub fn keep_allowed(shims_or_config: &Path, bytes: &[u8]) -> Result<()> {
    let config = shims_or_config
        .parent()
        .map(|d| d.join(NAME))
        .filter(|c| c.is_file());
    let was: Option<Allowed> = config.as_ref().and_then(|c| {
        let store = read_store();
        is_trusted(&store, c)
            .then(|| store.allowed.get(&dir_key(c)).cloned())
            .flatten()
    });
    write_by_rename(shims_or_config, bytes)?;
    if let (Some(mut now), Some(c), Some(store_path)) = (was, config, trust_file()) {
        let sum = fsutil::sha256_hex(bytes);
        if shims_or_config.file_name() == Some(std::ffi::OsStr::new(NAME)) {
            now.config = sum;
        } else {
            now.shims = Some(sum);
        }
        // `was` read the store, so it is of this format: no turning over under the lock.
        let _lock = fsutil::Lock::take(
            &store_path.with_extension("lock"),
            std::time::Duration::from_secs(10),
        )?;
        let mut store = read_store();
        store.allowed.insert(dir_key(&c), now);
        let text = serde_json::to_string_pretty(&store).map_err(|e| Error(e.to_string()))?;
        write_by_rename(&store_path, format!("{text}\n").as_bytes())?;
    }
    Ok(())
}

// ------------------------------------------------------------------------ combining

/// The line of each key in a file, by its dotted path.
pub fn key_lines(text: &str) -> BTreeMap<String, usize> {
    lines(text)
}

fn lines(text: &str) -> BTreeMap<String, usize> {
    fn walk(
        t: &toml::de::DeTable<'_>,
        prefix: &str,
        text: &str,
        out: &mut BTreeMap<String, usize>,
    ) {
        for (k, v) in t {
            let path = if prefix.is_empty() {
                k.get_ref().to_string()
            } else {
                format!("{prefix}.{}", k.get_ref())
            };
            let line = text[..k.span().start.min(text.len())].matches('\n').count() + 1;
            out.entry(path.clone()).or_insert(line);
            if let toml::de::DeValue::Table(inner) = v.get_ref() {
                walk(inner, &path, text, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    if let Ok(t) = toml::de::DeTable::parse(text) {
        walk(t.get_ref(), "", text, &mut out);
    }
    out
}

/// Every leaf key's dotted path in a table, with its value.
fn leaves(t: &Table, prefix: &str, out: &mut Vec<(String, Value)>) {
    for (k, v) in t {
        let path = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        match v {
            Value::Table(inner) => leaves(inner, &path, out),
            other => out.push((path, other.clone())),
        }
    }
}

fn get<'a>(t: &'a Table, path: &str) -> Option<&'a Value> {
    let mut parts = path.split('.');
    let mut v = t.get(parts.next()?)?;
    for p in parts {
        v = v.as_table()?.get(p)?;
    }
    Some(v)
}

/// `from` laid over `into` key by key, each key's origin recorded.
fn lay(
    into: &mut Table,
    from: Table,
    prefix: &str,
    origin: &dyn Fn(&str) -> Origin,
    origins: &mut BTreeMap<String, Origin>,
) {
    for (k, v) in from {
        let path = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        match (into.get_mut(&k), v) {
            (Some(Value::Table(mine)), Value::Table(theirs)) => {
                lay(mine, theirs, &path, origin, origins);
            }
            (_, v) => {
                origins.retain(|key, _| !key.starts_with(&format!("{path}.")));
                if let Value::Table(t) = &v {
                    let mut l = vec![];
                    leaves(t, &path, &mut l);
                    for (key, _) in l {
                        origins.insert(key.clone(), origin(&key));
                    }
                }
                origins.insert(path, origin(&k_path(prefix, &k)));
                into.insert(k, v);
            }
        }
    }
}

fn k_path(prefix: &str, k: &str) -> String {
    if prefix.is_empty() {
        k.to_string()
    } else {
        format!("{prefix}.{k}")
    }
}

/// One level's file read, checked, its paths resolved, and what it may not grant held back.
fn level(
    kind: Kind,
    path: &Path,
    trusted: bool,
    root: &Path,
    so_far: &Table,
    held: &mut Vec<Held>,
) -> Result<(Table, BTreeMap<String, usize>)> {
    let text = std::fs::read_to_string(path).map_err(|e| io(path, &e))?;
    let at = path.display().to_string();
    let mut t: Table =
        toml::from_str(&text).map_err(|e| Error(format!("{at}: {}", e.to_string().trim_end())))?;
    crate::config::check_level(&text, &at)?;
    let lines = lines(&text);
    let line = |k: &str| lines.get(k).map(|l| format!(":{l}")).unwrap_or_default();
    match kind {
        Kind::Directory if t.contains_key("data") => bail!(
            "{at}{}: [data] is set at the project's level or the user's, not a directory's: a subtree with its own record would split the estimates",
            line("data")
        ),
        Kind::Directory | Kind::User if get(&t, "timer.model.share").is_some() => bail!(
            "{at}{}: [timer.model] share is the project's to say: its runs are the project's record",
            line("timer")
        ),
        Kind::User if t.contains_key("root") => {
            bail!(
                "{at}{}: root is a project's word, not the user's",
                line("root")
            )
        }
        _ => {}
    }
    // A relative data directory is the file's own directory's.
    let parent = path.parent().unwrap_or(Path::new("/"));
    let base = parent
        .canonicalize()
        .unwrap_or_else(|_| parent.to_path_buf());
    if let Some(Value::String(d)) = get(&t, "data.dir").cloned() {
        let p = expand(&d);
        let abs = normal(&if p.is_absolute() { p } else { base.join(p) });
        if let Some(data) = t.get_mut("data").and_then(Value::as_table_mut) {
            data.insert("dir".into(), Value::String(abs.display().to_string()));
        }
    }
    // So is a tracker's directory.
    let names: Vec<String> = t
        .get("trackers")
        .and_then(Value::as_table)
        .map(|r| r.keys().cloned().collect())
        .unwrap_or_default();
    for name in names {
        for key in ["dir", "pages"] {
            if let Some(Value::String(d)) = get(&t, &format!("trackers.{name}.{key}")).cloned()
                && let Some(tt) = t
                    .get_mut("trackers")
                    .and_then(Value::as_table_mut)
                    .and_then(|x| x.get_mut(&name))
                    .and_then(Value::as_table_mut)
            {
                let p = expand(&d);
                let abs = normal(&if p.is_absolute() { p } else { base.join(p) });
                tt.insert(key.into(), Value::String(abs.display().to_string()));
            }
        }
    }
    // So are relative build directories.
    if let Some(Value::Array(dirs)) = get(&t, "timer.log.build_dirs").cloned() {
        let resolved: Vec<Value> = dirs
            .into_iter()
            .map(|d| match d {
                Value::String(s) => {
                    let p = expand(&s);
                    Value::String(
                        normal(&if p.is_absolute() { p } else { base.join(p) })
                            .display()
                            .to_string(),
                    )
                }
                other => other,
            })
            .collect();
        if let Some(log) = t
            .get_mut("timer")
            .and_then(Value::as_table_mut)
            .and_then(|t| t.get_mut("log"))
            .and_then(Value::as_table_mut)
        {
            log.insert("build_dirs".into(), Value::Array(resolved));
        }
    }
    if !trusted {
        // What a file not yet allowed may not grant waits (`trust::CONFIG`, one table: what
        // each key does, compared with what is in force without the file).
        trust::hold(trust::CONFIG, &mut t, so_far, root, path, held);
        drop_emptied_classes(&mut t);
    }
    Ok((t, lines))
}

/// The classes held back (the one rule for classes), by the table they would be in (`queue`,
/// or `queues.NAME`) and their name, with the file that sets them.
pub fn held_classes(m: &Merged) -> BTreeMap<(String, String), PathBuf> {
    let mut out = BTreeMap::new();
    for h in m.held.iter().filter(|h| h.why == trust::CLASSES) {
        let parts: Vec<&str> = h.key.split('.').collect();
        let at = match parts.as_slice() {
            ["queue", "classes", name, ..] => ("queue".to_string(), (*name).to_string()),
            ["queues", q, "classes", name, ..] => (format!("queues.{q}"), (*name).to_string()),
            _ => continue,
        };
        out.entry(at).or_insert_with(|| h.path.clone());
    }
    out
}

/// The files whose classes are held back, each once.
pub fn held_class_files(m: &Merged) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = vec![];
    for f in held_classes(m).into_values() {
        if !files.contains(&f) {
            files.push(f);
        }
    }
    files
}

/// Where a project's file not allowed sets classes of the queue, held back: what is said of it
/// (the files, and `lt allow`; each `beside` passed over meanwhile), at a run that queues and by
/// `lt queue`.
pub fn classes_held(m: &Merged) -> Option<String> {
    let files: Vec<String> = held_class_files(m)
        .iter()
        .map(|f| f.display().to_string())
        .collect();
    if files.is_empty() {
        return None;
    }
    let mut words = format!(
        "the queue's classes in {} wait for `lt allow` (a project's file not allowed sets no class)",
        files.join(" and ")
    );
    for b in &m.beside_passed {
        words.push_str(&format!(
            "; {}'s beside (in {}) names {}, which waits for `lt allow` in {}: passed over meanwhile",
            b.class,
            b.at.display(),
            b.names,
            b.from.display()
        ));
    }
    Some(words)
}

/// A key taken out of a table by its parts, where it is there.
fn remove_path(t: &mut Table, parts: &[&str]) {
    match parts {
        [last] => {
            t.remove(*last);
        }
        [first, rest @ ..] => {
            if let Some(Value::Table(next)) = t.get_mut(*first) {
                remove_path(next, rest);
            }
        }
        [] => {}
    }
}

/// Each class's `beside`, once the levels are combined: an entry naming a class held back is
/// passed over (and said with the held-back classes), so a user's own class beside a class a
/// project's file defines runs as it did before that file's classes waited; one naming a class
/// no file defines is refused, naming the file it is written in.
fn pass_over_beside(m: &mut Merged) -> Result<()> {
    let held = held_classes(m);
    let mut tables: Vec<String> = vec!["queue".into()];
    if let Some(qs) = m.table.get("queues").and_then(Value::as_table) {
        tables.extend(qs.keys().map(|q| format!("queues.{q}")));
    }
    for at in tables {
        let Some(Value::Table(classes)) = get(&m.table, &format!("{at}.classes")).cloned() else {
            continue;
        };
        for (name, class) in &classes {
            let Some(beside) = class.get("beside").and_then(Value::as_table) else {
                continue;
            };
            for other in beside.keys().filter(|o| !classes.contains_key(*o)) {
                let key = format!("{at}.classes.{name}.beside");
                // The entry's own origin, else its `beside`'s, else its class's (an empty
                // table keeps no leaf of its own).
                let file = [
                    format!("{key}.{other}"),
                    key.clone(),
                    format!("{at}.classes.{name}"),
                ]
                .iter()
                .find_map(|k| match m.origin_within(k) {
                    Origin::File { path, .. } => Some(path),
                    _ => None,
                })
                .or_else(|| m.project.clone())
                .unwrap_or_default();
                let Some(from) = held.get(&(at.clone(), other.clone())) else {
                    bail!(
                        "{}: [{at}.classes.{name}] beside names {other:?}, which is no class",
                        file.display()
                    );
                };
                m.beside_passed.push(BesidePassed {
                    class: format!("{at}.classes.{name}"),
                    names: other.clone(),
                    at: file,
                    from: from.clone(),
                });
            }
        }
    }
    for b in &m.beside_passed {
        let key = format!("{}.beside.{}", b.class, b.names);
        let parts: Vec<&str> = key.split('.').collect();
        remove_path(&mut m.table, &parts);
    }
    Ok(())
}

/// The classes a file not allowed set, emptied by the rule that holds back every key of them,
/// taken out: an empty class is still a class, and would be found by its name.
fn drop_emptied_classes(t: &mut Table) {
    let prune = |q: &mut Table| {
        if let Some(cs) = q.get_mut("classes").and_then(Value::as_table_mut) {
            cs.retain(|_, c| c.as_table().is_none_or(|c| !c.is_empty()));
            if cs.is_empty() {
                q.remove("classes");
            }
        }
    };
    if let Some(q) = t.get_mut("queue").and_then(Value::as_table_mut) {
        prune(q);
    }
    if let Some(qs) = t.get_mut("queues").and_then(Value::as_table_mut) {
        for q in qs.iter_mut().filter_map(|(_, q)| q.as_table_mut()) {
            prune(q);
        }
    }
}

/// Every level for the working directory `start`, combined.
pub fn read(start: &Path) -> Result<Merged> {
    read_levels(start, &read_store())
}

fn read_levels(start: &Path, store: &TrustStore) -> Result<Merged> {
    let (project, dirs) = walk(start)?;
    // Named as the run had it, where a held run's starter gave lt's own variables: never by
    // the starter's own, which would trust a file the run did not name.
    let named = crate::own_var_os(ENV_CONFIG).is_some();
    let root = project
        .as_ref()
        .and_then(|p| p.parent())
        .map_or_else(|| start.to_path_buf(), Path::to_path_buf);
    let mut m = Merged {
        project: project.clone(),
        root: root.clone(),
        ..Merged::default()
    };
    let mut todo: Vec<(Kind, PathBuf, bool)> = vec![];
    if let Some(u) = user_file().filter(|u| u.is_file()) {
        todo.push((Kind::User, u, true));
    }
    if let Some(p) = project {
        let t = named || is_trusted(store, &p);
        todo.push((Kind::Project, p, t));
    }
    for d in dirs {
        let t = is_trusted(store, &d);
        todo.push((Kind::Directory, d, t));
    }
    for (kind, path, trusted) in todo {
        let (t, lines) = level(kind, &path, trusted, &root, &m.table, &mut m.held)?;
        let p = path.clone();
        let origin = move |key: &str| Origin::File {
            kind,
            path: p.clone(),
            line: lines.get(key).copied(),
        };
        lay(&mut m.table, t, "", &origin, &mut m.origins);
        let before = !trusted && allowed_before(store, &path);
        m.files.push(Found {
            kind,
            allowed_before: before,
            changed_since_allowed: before
                || (!trusted && store.allowed.contains_key(&dir_key(&path))),
            path,
            trusted,
        });
    }
    pass_over_beside(&mut m)?;
    if let Ok(z) = std::env::var(ENV_ZONE)
        && !z.is_empty()
    {
        // Checked here, where its origin is known: past this point a bad zone would be
        // blamed on the project's file.
        crate::clock::Clock::new(Some(&z)).map_err(|e| Error(format!("{ENV_ZONE}: {e}")))?;
        let mut t = Table::new();
        let mut time = Table::new();
        time.insert("zone".into(), Value::String(z));
        t.insert("time".into(), Value::Table(time));
        lay(
            &mut m.table,
            t,
            "",
            &|_| Origin::Environment(ENV_ZONE),
            &mut m.origins,
        );
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_by_key() {
        let l = lines(
            "[time]\nzone = 'UTC'\n\n[trackers.t]\nrepo = 'a/b'\n[trackers.t.refuse]\nx = 'y'\n",
        );
        assert_eq!(l["time.zone"], 2);
        assert_eq!(l["trackers.t.repo"], 5);
        assert_eq!(l["trackers.t.refuse.x"], 7);
    }

    #[test]
    fn tables_by_key_values_and_lists_whole() {
        let mut into: Table = toml::from_str("a = 1\nl = [1, 2]\n[t]\nx = 1\ny = 2\n").unwrap();
        let from: Table = toml::from_str("l = [3]\n[t]\ny = 3\nz = 4\n").unwrap();
        let mut o = BTreeMap::new();
        lay(&mut into, from, "", &|_| Origin::Environment("X"), &mut o);
        assert_eq!(into["a"].as_integer(), Some(1));
        assert_eq!(into["l"].as_array().unwrap().len(), 1);
        let t = into["t"].as_table().unwrap();
        assert_eq!(
            (
                t["x"].as_integer(),
                t["y"].as_integer(),
                t["z"].as_integer()
            ),
            (Some(1), Some(3), Some(4))
        );
        assert!(o.contains_key("t.y") && !o.contains_key("t.x"));
    }

    #[test]
    fn normal_paths() {
        assert_eq!(normal(Path::new("/a/b/../c/./d")), Path::new("/a/c/d"));
    }
}

#[cfg(test)]
mod props {
    use super::*;
    use proptest::prelude::*;

    /// The keys a level may set, each always of one type, as the configuration's are.
    const PATHS: [&str; 6] = ["a", "b", "t.x", "t.y", "t.u.p", "l"];

    fn value(path: &str) -> BoxedStrategy<Value> {
        match path {
            "a" | "t.x" => any::<i32>().prop_map(|n| Value::Integer(n.into())).boxed(),
            "b" | "t.u.p" => "[a-z]{0,4}".prop_map(Value::String).boxed(),
            "t.y" => {
                prop::collection::vec(any::<i8>().prop_map(|n| Value::Integer(n.into())), 0..3)
                    .prop_map(Value::Array)
                    .boxed()
            }
            _ => prop::collection::vec("[a-z]{1,3}".prop_map(Value::String), 0..3)
                .prop_map(Value::Array)
                .boxed(),
        }
    }

    /// A level: some of the keys, each with a value.
    fn level() -> impl Strategy<Value = Vec<(String, Value)>> {
        let each: Vec<BoxedStrategy<Option<(String, Value)>>> = PATHS
            .iter()
            .map(|p| prop::option::of(value(p).prop_map(move |v| (p.to_string(), v))).boxed())
            .collect();
        each.prop_map(|v| v.into_iter().flatten().collect())
    }

    fn table(pairs: &[(String, Value)]) -> Table {
        let mut t = Table::new();
        for (path, v) in pairs {
            let mut cur = &mut t;
            let parts: Vec<&str> = path.split('.').collect();
            for part in &parts[..parts.len() - 1] {
                cur = cur
                    .entry(*part)
                    .or_insert_with(|| Value::Table(Table::new()))
                    .as_table_mut()
                    .expect("a table");
            }
            cur.insert(parts[parts.len() - 1].to_string(), v.clone());
        }
        t
    }

    fn file(i: usize) -> Origin {
        Origin::File {
            kind: Kind::Directory,
            path: PathBuf::from(format!("level-{i}")),
            line: None,
        }
    }

    fn laid(levels: &[Table]) -> (Table, BTreeMap<String, Origin>) {
        let mut out = Table::new();
        let mut origins = BTreeMap::new();
        for (i, l) in levels.iter().enumerate() {
            lay(&mut out, l.clone(), "", &|_| file(i), &mut origins);
        }
        (out, origins)
    }

    proptest! {
        #![proptest_config(crate::prop_config(64))]

        /// A level allowed and then changed in any one byte, of either file, is not obeyed.
        #[test]
        fn any_byte_changed_asks_again(
            config in prop::collection::vec(any::<u8>(), 1..200),
            shims in prop::collection::vec(any::<u8>(), 1..200),
            in_shims in any::<bool>(),
            at in any::<prop::sample::Index>(),
            to in 1u8..=255,
        ) {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join(NAME);
            std::fs::write(&file, &config).unwrap();
            std::fs::write(dir.path().join(SHIMS_NAME), &shims).unwrap();
            let mut store = TrustStore { version: STORE_VERSION, ..TrustStore::default() };
            store.allowed.insert(dir_key(&file), level_hash(&file));
            prop_assert!(is_trusted(&store, &file));
            let (target, mut bytes) = if in_shims {
                (dir.path().join(SHIMS_NAME), shims)
            } else {
                (file.clone(), config)
            };
            let i = at.index(bytes.len());
            bytes[i] ^= to;
            std::fs::write(&target, &bytes).unwrap();
            prop_assert!(!is_trusted(&store, &file));
            // And a store of another format allows nothing, whatever its entries.
            store.allowed.insert(dir_key(&file), level_hash(&file));
            prop_assert!(is_trusted(&store, &file));
            store.version = 1;
            prop_assert!(!is_trusted(&store, &file));
        }
    }

    proptest! {
        #![proptest_config(crate::prop_config(256))]

        /// The nearest level to set a key gives its value, a list whole, and `--origin` names
        /// that level; a key no level sets is absent.
        #[test]
        fn the_nearest_wins_and_is_named(levels in prop::collection::vec(level(), 1..5)) {
            let tables: Vec<Table> = levels.iter().map(|l| table(l)).collect();
            let (out, origins) = laid(&tables);
            for path in PATHS {
                let last = levels
                    .iter()
                    .enumerate()
                    .rev()
                    .find_map(|(i, l)| l.iter().find(|(p, _)| p == path).map(|(_, v)| (i, v)));
                if let Some((i, v)) = last {
                    prop_assert_eq!(get(&out, path), Some(v));
                    prop_assert_eq!(origins.get(path), Some(&file(i)));
                } else {
                    prop_assert_eq!(get(&out, path), None);
                }
            }
        }

        /// Laying levels is associative: three levels laid one by one, or the nearer two first
        /// and the result over the farthest, give the same. This holds for keys that keep one
        /// type at every level, which is every key, since a file giving a key another type is
        /// an error before it is laid. Were it not so: with `x` a table in the farthest, a
        /// number in the middle and a table in the nearest, one by one gives the nearest table
        /// alone, while the nearer two first merge that table into the farthest's.
        #[test]
        fn laying_is_associative(a in level(), b in level(), c in level()) {
            let (a, b, c) = (table(&a), table(&b), table(&c));
            let (left, _) = laid(&[a.clone(), b.clone(), c.clone()]);
            let (bc, _) = laid(&[b, c]);
            let (right, _) = laid(&[a, bc]);
            prop_assert_eq!(left, right);
        }
    }
}
