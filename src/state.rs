// SPDX-License-Identifier: MIT OR Apache-2.0
//! Where lt keeps a project's files that are not the record: in the user's own directories,
//! never in the project, so nothing lt runs, sends or shows as a tracker's word is read from
//! where a repository can put it.
//!
//! One directory a checkout, `$XDG_STATE_HOME/linear-time/projects/<name>-<hash>/` (else
//! `~/.local/state/...`): `<name>` is the root's last component, for a person reading the
//! listing; `<hash>` the first 16 hexadecimal digits of SHA-256 over the root's real path
//! (every link resolved, so a root reached through a link and by its own path is one
//! checkout; two clones are two paths, two directories). It holds each tracker's copy (with
//! its outbox, sync record and requests' state), the installed shims, and the start lines of
//! runs in flight. Its `project.json` records the real root and the checkout's identity
//! (`identity`); a directory whose record names another root is an error naming both, never
//! a state shared by accident. The models are caches, in `$XDG_CACHE_HOME/linear-time/projects/`
//! under the same key.
//!
//! **The identity is checked at every use**, since another repository can be made at a
//! path one used. Asking git at every call is too slow for a long history, so the record keeps
//! a mark of the checkout (the device, inode and birth time of its `.git`, else of its root):
//! one `stat` a call. Where the mark differs, git is asked: the checkout is the same one where
//! the recorded root commit is still a root of `HEAD` (a history of several roots keeps its
//! state; a shallow clone's oldest commit is where its history was cut, so a shallow and a full
//! clone of one repository are two identities, as two clones are two states anyway); a
//! checkout that had no commit (`name:`) gaining one is the same. Otherwise the state is set
//! aside (renamed `<key>-other-<n>`, marked replaced), said, and this checkout starts afresh;
//! a set-aside state comes back only by `lt state adopt`, by the person.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsutil;

/// The record a project's directory keeps of whose it is.
pub const RECORD: &str = "project.json";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The project's root, its real path.
    pub root: String,
    /// What the checkout is, beyond where: `git:<root commit>` in a git repository, else
    /// `name:<the root's last component>`. Two clones share it; a checkout moved keeps it, so a
    /// directory left by a moved checkout can be found and named.
    pub identity: String,
    /// The checkout as the file system has it, for checking the identity at each use with no
    /// call to git (None in a record made before it was kept).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<Mark>,
    /// Set aside because another checkout was found at its root: when (seconds since the
    /// epoch, by the system's clock).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<u64>,
}

/// The device, inode and birth time (where the file system keeps one) of a checkout's `.git`,
/// else of its root: a repository made again at the same path has another.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub dev: u64,
    pub ino: u64,
    #[serde(default)]
    pub born: Option<String>,
}

/// The mark of the checkout at this real root, now.
pub fn mark(real_root: &Path) -> Option<Mark> {
    use std::os::unix::fs::MetadataExt;
    let git = real_root.join(".git");
    let m = std::fs::symlink_metadata(&git)
        .or_else(|_| std::fs::symlink_metadata(real_root))
        .ok()?;
    let born = m
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| format!("{}.{:09}", d.as_secs(), d.subsec_nanos()));
    Some(Mark {
        dev: m.dev(),
        ino: m.ino(),
        born,
    })
}

/// The root commits of the repository at this real root (None where it is none, or has no
/// commit yet).
fn roots(real_root: &Path) -> Option<Vec<String>> {
    let out = fsutil::git(real_root, &["rev-list", "--max-parents=0", "HEAD"])?;
    let v: Vec<String> = out
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    (!v.is_empty()).then_some(v)
}

/// Whether a recorded identity is the checkout at this real root's: its root commit still a
/// root here, or a checkout with no commit then (by name, at this same root).
pub fn same_checkout(recorded: &str, real_root: &Path) -> bool {
    if let Some(commit) = recorded.strip_prefix("git:") {
        roots(real_root).is_some_and(|r| r.iter().any(|c| c == commit))
    } else {
        // A checkout with no commit then: the same where its name is.
        let now = identity(real_root);
        now.starts_with("git:") || now == recorded
    }
}

fn base(var: &str, under: &str) -> Option<PathBuf> {
    fsutil::xdg(var, under).map(|d| d.join("linear-time").join("projects"))
}

/// The directory of every project's state: `$XDG_STATE_HOME/linear-time/projects`.
pub fn projects_dir() -> Option<PathBuf> {
    base("XDG_STATE_HOME", ".local/state")
}

/// The project's root as its real path (as given, where it cannot be resolved).
pub fn real_root(root: &Path) -> PathBuf {
    fsutil::real_path(root).unwrap_or_else(|| root.to_path_buf())
}

/// The name of a project's directory, from its real root: `<name>-<16 hex>`.
pub fn key(real_root: &Path) -> String {
    let name: String = real_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let hash = fsutil::sha256_hex(real_root.as_os_str().as_encoded_bytes());
    let name = if name.is_empty() { "root".into() } else { name };
    format!("{name}-{}", &hash[..16])
}

/// A project's state directory, under a given `$XDG_STATE_HOME` (the tests' own).
pub fn project_dir_in(state_home: &Path, root: &Path) -> PathBuf {
    state_home
        .join("linear-time/projects")
        .join(key(&real_root(root)))
}

/// A project's state directory (made by the first write into it).
pub fn project_dir(root: &Path) -> Option<PathBuf> {
    projects_dir().map(|d| d.join(key(&real_root(root))))
}

/// A project's caches' directory: `$XDG_CACHE_HOME/linear-time/projects/<key>`.
pub fn cache_dir(root: &Path) -> Option<PathBuf> {
    base("XDG_CACHE_HOME", ".cache").map(|d| d.join(key(&real_root(root))))
}

/// The checkout's identity: its root commit where it is a git repository, else its name.
pub fn identity(real_root: &Path) -> String {
    match roots(real_root) {
        // The oldest root, where a history has several.
        Some(r) => format!("git:{}", r.last().map_or("", String::as_str)),
        None => format!(
            "name:{}",
            real_root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        ),
    }
}

/// A state directory whose record names another root than this one is an error naming both;
/// one with no record yet is this project's to make. One of another identity at this root
/// (another repository made where this one was) is set aside and said: this checkout then
/// has none, and makes its own. Called at every load.
pub fn check(root: &Path, dir: &Path) -> Result<()> {
    let real = real_root(root);
    let shown = real.display().to_string();
    let Some(r) = read_record(dir) else {
        return Ok(());
    };
    if r.root != shown {
        return Err(Error(format!(
            "{}: this state is the project at {}, not the one at {shown} (two roots with one key): move it aside and run again",
            dir.display(),
            r.root
        )));
    }
    if r.replaced.is_none() && r.mark.is_some() && r.mark == mark(&real) {
        return Ok(());
    }
    if r.replaced.is_none() && same_checkout(&r.identity, &real) {
        // The same checkout, its `.git` made again (or a record from before the mark): the
        // mark renewed; a first commit's identity kept.
        let rec = Record {
            identity: if r.identity.starts_with("git:") {
                r.identity.clone()
            } else {
                identity(&real)
            },
            mark: mark(&real),
            ..r
        };
        return write_record(dir, &rec);
    }
    set_aside(dir, &r, &real)
}

fn write_record(dir: &Path, rec: &Record) -> Result<()> {
    let text = serde_json::to_string_pretty(rec).map_err(|e| Error(e.to_string()))?;
    fsutil::write_by_rename(&dir.join(RECORD), format!("{text}\n").as_bytes())
}

/// The state of another checkout found at this root set aside, beside the others, as
/// `<key>-other-<n>`, marked replaced; said with what it holds.
fn set_aside(dir: &Path, r: &Record, real: &Path) -> Result<()> {
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let aside = (1..=u32::MAX)
        .map(|n| dir.with_file_name(format!("{name}-other-{n}")))
        .find(|d| std::fs::symlink_metadata(d).is_err())
        .unwrap_or_else(|| dir.with_file_name(format!("{name}-other")));
    let waiting = waiting_in(&dir.join("issues"));
    if let Err(e) = fsutil::rename_dir(dir, &aside) {
        // Another `lt` here set it aside first.
        return match read_record(dir) {
            Some(now) if now.identity == r.identity && now.replaced.is_none() => Err(e),
            _ => Ok(()),
        };
    }
    let when = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let rec = Record {
        replaced: Some(when),
        ..r.clone()
    };
    write_record(&aside, &rec)?;
    eprintln!(
        "lt: the state kept for {} was another checkout's ({}, not {}): set aside as {} ({waiting} write(s) waiting, never sent from here); this checkout starts afresh. `lt state list` names it; `lt state remove {}` removes it",
        real.display(),
        r.identity,
        identity(real),
        aside.display(),
        aside.display()
    );
    Ok(())
}

pub fn read_record(dir: &Path) -> Option<Record> {
    std::fs::read_to_string(dir.join(RECORD))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
}

/// The project's state directory, ready to be written in: its record made where there is
/// none, and checked where there is one. A record naming another root is an error naming both.
pub fn ensure(root: &Path) -> Result<PathBuf> {
    let dir = project_dir(root).ok_or_else(|| {
        Error("no directory for lt's state: neither XDG_STATE_HOME nor HOME is set".into())
    })?;
    let real = real_root(root);
    let shown = real.display().to_string();
    check(root, &dir)?;
    if read_record(&dir).is_none() {
        let rec = Record {
            root: shown,
            identity: identity(&real),
            mark: mark(&real),
            replaced: None,
        };
        // A checkout moved or renamed whose old state holds writes waiting or runs held: said
        // once each.
        // One of this repository with nothing waiting is not news (a worktree a task makes
        // and removes), and is listed by `lt state list` and counted by `lt doctor`.
        for o in orphans()
            .iter()
            .filter(|o| (o.waiting > 0 || o.held > 0) && o.record.identity == rec.identity)
            .filter(|o| std::fs::symlink_metadata(o.dir.join(SAID)).is_err())
        {
            eprintln!("lt: {}", orphan_words(o, &real));
            let _ = fsutil::write_by_rename(&o.dir.join(SAID), b"");
        }
        write_record(&dir, &rec)?;
    }
    Ok(dir)
}

/// The mark in an orphan's directory that it was said at a run.
const SAID: &str = "orphan-said";

// ------------------------------------------------------------------ the old layout, orphans

/// What of the old layout (before the copy and the shims moved to the user's state) is still in
/// the project's data directory: its `issues/` and `shims/`. Never read; named.
pub fn old_layout(data_dir: &Path) -> Vec<PathBuf> {
    ["issues", "shims"]
        .iter()
        .map(|d| data_dir.join(d))
        .filter(|p| std::fs::symlink_metadata(p).is_ok())
        .collect()
}

/// Writes waiting in the stores of waiting writes under a directory of copies
/// (`<dir>/<tracker>/outbox.json`): counted, never read for anything else, and nothing that
/// does not parse is counted.
pub fn waiting_in(issues: &Path) -> usize {
    let Ok(d) = std::fs::read_dir(issues) else {
        return 0;
    };
    d.flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("outbox.json")).ok())
        .filter_map(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .map(|v| {
            v.get("entries")
                .and_then(|e| e.as_array())
                .map_or(0, Vec::len)
        })
        .sum()
}

/// The mark that the person has seen the old layout's notice (`lt state old-layout --seen`).
const OLD_SEEN: &str = "old-layout-seen";
/// The day the old layout was last said at a run.
const OLD_SAID: &str = "old-layout-said";

/// The old layout said on standard error: where it matters, always (a tracker's command
/// while the old store holds writes waiting, a shims command while the old shims directory is
/// there); at any other command at most once a day (`day`, a number of days, by the configured
/// clock), so a command run often never says it often; never once the person has seen it.
pub fn say_old_layout(data_dir: &Path, state_dir: &Path, root: &Path, command: &str, day: i64) {
    let old = old_layout(data_dir);
    if old.is_empty() || std::fs::symlink_metadata(state_dir.join(OLD_SEEN)).is_ok() {
        return;
    }
    let matters = match command {
        "issue" => waiting_in(&data_dir.join("issues")) > 0,
        "shims" => old.iter().any(|p| p.ends_with("shims")),
        _ => false,
    };
    let said = std::fs::read_to_string(state_dir.join(OLD_SAID))
        .ok()
        .and_then(|t| t.trim().parse::<i64>().ok());
    if !matters && said == Some(day) {
        return;
    }
    eprintln!(
        "lt: {}; `lt state old-layout --seen` stops this notice",
        old_layout_words(data_dir, state_dir, &old)
    );
    if ensure(root).is_ok() {
        let _ = fsutil::write_by_rename(&state_dir.join(OLD_SAID), format!("{day}\n").as_bytes());
    }
}

/// `lt state old-layout [--seen]`: what of the old layout is here, said; with `seen`, never
/// said at a run again (`lt doctor` still names it).
pub fn old_layout_command(
    data_dir: &Path,
    state_dir: &Path,
    root: &Path,
    seen: bool,
) -> Result<()> {
    let old = old_layout(data_dir);
    if old.is_empty() {
        println!("nothing of the old layout is here");
        return Ok(());
    }
    println!("{}", old_layout_words(data_dir, state_dir, &old));
    if seen {
        ensure(root)?;
        fsutil::write_by_rename(&state_dir.join(OLD_SEEN), b"")?;
        println!("seen: not said at a run again; `lt doctor` names it while it is there");
    }
    Ok(())
}

pub fn old_layout_words(data_dir: &Path, state_dir: &Path, old: &[PathBuf]) -> String {
    let shown: Vec<String> = old.iter().map(|p| p.display().to_string()).collect();
    let waiting = waiting_in(&data_dir.join("issues"));
    let mut s = format!(
        "the copies and shims are kept in {} now; {} here {} from the old layout and no longer read",
        state_dir.display(),
        shown.join(" and "),
        if shown.len() == 1 { "is" } else { "are" }
    );
    if waiting > 0 {
        s.push_str(&format!(
            "; {waiting} write(s) waiting in its store were not sent and will not be: look at them, and make again what is still wanted"
        ));
    }
    if old.iter().any(|p| p.ends_with("shims")) {
        s.push_str("; `lt shims install`, and evaluate what `lt shims env` prints, which puts the shims first on PATH in place of the old one");
    }
    s.push_str("; remove the old directories when you have looked");
    s
}

/// Where a state's checkout stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Its root is there, and it is that checkout's.
    Here,
    /// Its root is gone (moved, renamed or removed).
    Gone,
    /// Its root is on a file system not mounted now: not gone, and never offered.
    NotMounted,
    /// Set aside: another checkout was found at its root.
    Replaced,
}

impl Standing {
    pub fn word(self) -> &'static str {
        match self {
            Standing::Here => "here",
            Standing::Gone => "gone",
            Standing::NotMounted => "not mounted now",
            Standing::Replaced => "replaced",
        }
    }
}

/// A directory of a checkout's state, with where its checkout stands and the writes waiting.
pub struct Orphan {
    pub dir: PathBuf,
    pub record: Record,
    pub waiting: usize,
    /// Runs held for later in it, still to be done.
    pub held: usize,
    pub standing: Standing,
}

/// Where a recorded checkout stands: a root that is missing is not mounted where its nearest
/// ancestor that is there is on another device than the root's recorded mark.
fn standing(r: &Record) -> Standing {
    use std::os::unix::fs::MetadataExt;
    if r.replaced.is_some() {
        return Standing::Replaced;
    }
    let root = Path::new(&r.root);
    if std::fs::symlink_metadata(root).is_ok() {
        return Standing::Here;
    }
    let up = root
        .ancestors()
        .skip(1)
        .find_map(|a| std::fs::metadata(a).ok());
    match (&r.mark, up) {
        (Some(m), Some(up)) if up.dev() != m.dev => Standing::NotMounted,
        _ => Standing::Gone,
    }
}

/// Every project's state of this user, by directory.
pub fn all_states() -> Vec<Orphan> {
    let Some(all) = projects_dir() else {
        return vec![];
    };
    let Ok(d) = std::fs::read_dir(&all) else {
        return vec![];
    };
    let mut out: Vec<Orphan> = d
        .flatten()
        .filter_map(|e| {
            let dir = e.path();
            let record = read_record(&dir)?;
            Some(Orphan {
                waiting: waiting_in(&dir.join("issues")),
                held: held_in(&dir),
                standing: standing(&record),
                dir,
                record,
            })
        })
        .collect();
    out.sort_by(|a, b| a.dir.cmp(&b.dir));
    out
}

/// Every project's state whose recorded root is gone (not one not mounted now, nor one set
/// aside).
pub fn orphans() -> Vec<Orphan> {
    all_states()
        .into_iter()
        .filter(|o| o.standing == Standing::Gone)
        .collect()
}

/// What is said of an orphan of this repository at a run: `adopt` is offered only where the
/// checkout could be it moved (the same last component), since one repository has many
/// checkouts (worktrees, forks) and a shared root commit is no reason by itself.
pub fn orphan_words(o: &Orphan, here: &Path) -> String {
    let same_name = Path::new(&o.record.root).file_name() == here.file_name();
    let then = if same_name {
        format!(
            "`lt state adopt {}` shows what it holds and takes it for this checkout",
            o.dir.display()
        )
    } else {
        format!(
            "`lt state list` names it; `lt state remove {}` removes it",
            o.dir.display()
        )
    };
    format!(
        "the state of {}, which is gone, is in {} ({} write(s) waiting, {} run(s) held): {then}",
        o.record.root,
        o.dir.display(),
        o.waiting,
        o.held
    )
}

/// The writes waiting in a state, by the tracker each was queued for.
pub fn waiting_by_tracker(dir: &Path) -> std::collections::BTreeMap<String, usize> {
    let mut out = std::collections::BTreeMap::new();
    let Ok(d) = std::fs::read_dir(dir.join("issues")) else {
        return out;
    };
    for e in d.flatten() {
        let Some(v) = std::fs::read_to_string(e.path().join("outbox.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        else {
            continue;
        };
        for entry in v
            .get("entries")
            .and_then(|x| x.as_array())
            .into_iter()
            .flatten()
        {
            let to = entry
                .get("for")
                .and_then(|x| x.as_str())
                .filter(|x| !x.is_empty())
                .unwrap_or("a tracker not recorded");
            *out.entry(to.to_string()).or_insert(0) += 1;
        }
    }
    out
}

/// `lt state list`: every state of this user, one line each.
pub fn list() {
    let all = all_states();
    if all.is_empty() {
        println!("no project's state is kept");
        return;
    }
    let now = std::time::SystemTime::now();
    for o in &all {
        let age = std::fs::metadata(&o.dir)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .map_or_else(String::new, |d| {
                format!(", last changed {} day(s) ago", d.as_secs() / 86_400)
            });
        println!(
            "{}  {}  {}  {} waiting, {} held{age}  ({})",
            o.dir.display(),
            o.standing.word(),
            o.record.root,
            o.waiting,
            o.held,
            o.record.identity
        );
    }
}

/// `lt state remove DIR`: a state of this user removed, with its caches: by its full path
/// under the projects' directory; one holding writes waiting only with `force`.
pub fn remove(from: &Path, force: bool) -> Result<()> {
    let (from, rec) = one_of_mine(from)?;
    let waiting = waiting_in(&from.join("issues"));
    let held = held_in(&from);
    if held > 0 && !force {
        crate::bail!(
            "{}: {held} run(s) held, never started, are in it: look at them (`lt queue held` in its checkout), then `lt state remove --force {}`",
            from.display(),
            from.display()
        );
    }
    if waiting > 0 && !force {
        crate::bail!(
            "{}: {waiting} write(s) wait in it, never sent: look at them (`lt state list`), then `lt state remove --force {}`",
            from.display(),
            from.display()
        );
    }
    if standing(&rec) == Standing::Here && !force {
        crate::bail!(
            "{}: the state of {}, which is there and uses it: `--force` to remove it all the same",
            from.display(),
            rec.root
        );
    }
    fsutil::remove_dir_all(&from)?;
    if let (Some(caches), Some(key)) = (
        base("XDG_CACHE_HOME", ".cache"),
        from.file_name().map(PathBuf::from),
    ) {
        let cache = caches.join(key);
        if cache.is_dir() {
            fsutil::remove_dir_all(&cache)?;
        }
    }
    println!("removed {} (the state of {})", from.display(), rec.root);
    Ok(())
}

/// How many runs held for later in a checkout's state are still to start.
#[cfg(feature = "held")]
fn held_in(state: &Path) -> usize {
    crate::held::still_held(state)
}

/// What a state holds of runs held for later, for `adopt`'s listing: how many, and for which
/// windows ("" where none).
#[cfg(feature = "held")]
fn held_words(state: &Path) -> String {
    let all = crate::held::list(state).unwrap_or_default();
    let still: Vec<_> = all.iter().filter(|e| e.state.still_held()).collect();
    if still.is_empty() {
        return String::new();
    }
    let mut windows: Vec<&str> = still.iter().map(|e| e.run.window.as_str()).collect();
    windows.sort_unstable();
    windows.dedup();
    format!("; {} run(s) held (for {})", still.len(), windows.join(", "))
}

#[cfg(not(feature = "held"))]
fn held_words(state: &Path) -> String {
    match held_in(state) {
        0 => String::new(),
        n => format!("; {n} run(s) held"),
    }
}

/// In a build without held runs, every held run's directory there is counted: this lt cannot
/// read which have been cancelled, and removes none unasked.
#[cfg(not(feature = "held"))]
fn held_in(state: &Path) -> usize {
    std::fs::read_dir(state.join("held")).map_or(0, |rd| {
        rd.flatten()
            .filter(|e| e.path().join("run.json").is_file())
            .count()
    })
}

/// A directory given on the command line that is one of this user's projects' states, by its
/// full path, with its record.
fn one_of_mine(from: &Path) -> Result<(PathBuf, Record)> {
    let all = projects_dir().ok_or_else(|| Error("no directory for lt's state".into()))?;
    let from = std::path::absolute(from).map_err(|e| crate::error::io(from, &e))?;
    if from.parent() != Some(all.as_path()) {
        crate::bail!(
            "{}: not a project's state (they are in {})",
            from.display(),
            all.display()
        );
    }
    let Some(rec) = read_record(&from) else {
        crate::bail!("{}: no {RECORD}: not a project's state", from.display());
    };
    Ok((from, rec))
}

/// `lt state adopt DIR`: a checkout's state left where its root was (it moved, or was
/// renamed, or another checkout was made at its root and it was set aside) taken for this
/// one: renamed to this checkout's key, its record rewritten; its caches with it. Only a
/// directory under the user's own state whose root is gone (or that was set aside), of this
/// checkout's own repository, and only where this checkout has none of its own yet. What it
/// holds is shown first; it is taken only with `yes`.
pub fn adopt(root: &Path, from: &Path, yes: bool) -> Result<()> {
    let (from, old) = one_of_mine(from)?;
    let real = real_root(root);
    if !same_checkout(&old.identity, &real) {
        crate::bail!(
            "{}: the state of another repository ({}; this checkout is {}): never taken for this one. `lt state remove {}` removes it",
            from.display(),
            old.identity,
            identity(&real),
            from.display()
        );
    }
    if old.replaced.is_none() && Path::new(&old.root).exists() {
        crate::bail!(
            "{}: its project is still at {}: two checkouts never share a state",
            from.display(),
            old.root
        );
    }
    let to = project_dir(root).ok_or_else(|| Error("no directory for lt's state".into()))?;
    if to.exists() {
        crate::bail!(
            "{}: this checkout has a state of its own already: `lt state remove {}` first, if nothing in it is wanted",
            to.display(),
            to.display()
        );
    }
    if !yes {
        let by = waiting_by_tracker(&from);
        let writes: usize = by.values().sum();
        let trackers: Vec<String> = by.iter().map(|(t, n)| format!("{n} for {t}")).collect();
        let copies: Vec<String> = std::fs::read_dir(from.join("issues"))
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        println!(
            "{} is the state of {} ({}): {writes} write(s) waiting{}{}{}. `lt state adopt --yes {}` takes it for this checkout ({}); a write queued for another tracker than this checkout names is held, never sent",
            from.display(),
            old.root,
            old.identity,
            if trackers.is_empty() {
                String::new()
            } else {
                format!(" ({})", trackers.join(", "))
            },
            if copies.is_empty() {
                String::new()
            } else {
                format!("; the copies of {}", copies.join(", "))
            },
            held_words(&from),
            from.display(),
            real.display()
        );
        return Ok(());
    }
    fsutil::rename_dir(&from, &to)?;
    let rec = Record {
        root: real.display().to_string(),
        identity: identity(&real),
        mark: mark(&real),
        replaced: None,
    };
    write_record(&to, &rec)?;
    let _ = fsutil::remove(&to.join(SAID));
    if let (Some(cache), Some(from_key)) = (cache_dir(root), from.file_name()) {
        let old_cache = cache.with_file_name(from_key);
        if old_cache.is_dir() && !cache.exists() {
            let _ = fsutil::rename_dir(&old_cache, &cache);
        }
    }
    println!(
        "{} is now this checkout's state ({})",
        to.display(),
        real.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_the_name_and_the_paths_hash() {
        let k = key(Path::new("/home/someone/work/my project"));
        assert!(k.starts_with("my_project-"), "{k}");
        assert_eq!(k.len(), "my_project-".len() + 16);
        assert_ne!(k, key(Path::new("/home/someone/other/my project")));
        assert_eq!(key(Path::new("/")).len(), "root-".len() + 16);
    }

    /// A root that is missing is gone where what is left above it is on its own
    /// device, and not mounted now where it was on another (a drive taken out): never offered.
    #[test]
    fn a_root_on_a_device_not_there_now_is_not_gone() {
        use std::os::unix::fs::MetadataExt;
        let d = tempfile::tempdir().unwrap();
        let dev = std::fs::metadata(d.path()).unwrap().dev();
        let rec = |dev| Record {
            root: d.path().join("drive/work/thing").display().to_string(),
            identity: "name:thing".into(),
            mark: Some(Mark {
                dev,
                ino: 1,
                born: None,
            }),
            replaced: None,
        };
        assert_eq!(standing(&rec(dev)), Standing::Gone);
        assert_eq!(standing(&rec(dev.wrapping_add(1))), Standing::NotMounted);
        let here = Record {
            root: d.path().display().to_string(),
            ..rec(dev)
        };
        assert_eq!(standing(&here), Standing::Here);
        let aside = Record {
            replaced: Some(1),
            ..here
        };
        assert_eq!(standing(&aside), Standing::Replaced);
    }

    #[test]
    fn a_root_through_a_link_is_the_same_checkout() {
        let d = tempfile::tempdir().unwrap();
        let real = d.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, d.path().join("link")).unwrap();
        let s = d.path().join("state");
        assert_eq!(
            project_dir_in(&s, &real),
            project_dir_in(&s, &d.path().join("link"))
        );
    }
}
