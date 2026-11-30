// SPDX-License-Identifier: MIT OR Apache-2.0
//! Where lt writes: the places, the guard that holds the rule, and whether a directory may be written in.

use std::fs::{self};
use std::path::{Path, PathBuf};

use super::home;
use crate::error::{Error, Result};

// ---------------------------------------------------------------------------- where lt writes

/// A place lt may write in, given to `set_places` or `named`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// A directory and what is beneath it. `own_link`: whether the directory's own path may be
    /// a link (one the user or an allowed level names may; one a project brings may not).
    /// Below it, no link is ever followed. `links_from`: where a link is looked for from, where
    /// that is above the directory (the data directory, for its `runs/`).
    Dir {
        path: PathBuf,
        own_link: bool,
        links_from: Option<PathBuf>,
    },
    /// One file, by its path.
    File(PathBuf),
    /// Never a place, whatever names it: a git directory.
    Never(PathBuf),
}

impl Place {
    pub fn dir(path: &Path) -> Place {
        Place::Dir {
            path: path.to_path_buf(),
            own_link: true,
            links_from: None,
        }
    }

    /// A directory a project's file names, never allowed: not even its own path a link.
    pub fn strict_dir(path: &Path) -> Place {
        Place::Dir {
            path: path.to_path_buf(),
            own_link: false,
            links_from: None,
        }
    }

    /// A directory inside another lt keeps (`runs/` in the data directory): only it is the
    /// place, and no link is followed from `top` down (`top` itself a link too, where
    /// `strict`).
    pub fn dir_within(top: &Path, path: &Path, strict: bool) -> Place {
        Place::Dir {
            path: path.to_path_buf(),
            own_link: !strict,
            links_from: Some(top.to_path_buf()),
        }
    }
}

/// A place as kept: its path as written (absolute) and as the file system resolves it.
#[derive(Clone, Debug)]
pub(super) struct Kept {
    lexical: PathBuf,
    real: PathBuf,
    file: bool,
    /// A file the person typed on the command line (`typed`): it alone may be in a git
    /// directory, and even then never in its hooks or its own configuration.
    typed: bool,
    own_link: bool,
    /// Where links are looked for from: the place itself, or a directory above it.
    links_from: PathBuf,
}

/// The rule's state: off until `guard_writes`; then the places, and the git directories that
/// are never one. Process-wide in the binary; in this crate's own unit tests, each test
/// thread has its own, off unless the test turns it on.
#[derive(Clone, Debug, Default)]
pub(super) struct Guard {
    on: bool,
    /// Whether the places were set (once: `set_places`).
    set: bool,
    places: Vec<Kept>,
    never: Vec<PathBuf>,
}

#[cfg(not(test))]
static GUARD: std::sync::RwLock<Guard> = std::sync::RwLock::new(Guard {
    on: false,
    set: false,
    places: Vec::new(),
    never: Vec::new(),
});

#[cfg(not(test))]
fn guard() -> Guard {
    GUARD
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

#[cfg(not(test))]
fn change_guard(f: impl FnOnce(&mut Guard)) {
    f(&mut GUARD
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner));
}

#[cfg(test)]
thread_local! {
    static GUARD: std::cell::RefCell<Guard> = std::cell::RefCell::new(Guard::default());
}

#[cfg(test)]
fn guard() -> Guard {
    GUARD.with(|g| g.borrow().clone())
}

#[cfg(test)]
fn change_guard(f: impl FnOnce(&mut Guard)) {
    GUARD.with(|g| f(&mut g.borrow_mut()));
}

/// One of the user's base directories: `$VAR` (`XDG_STATE_HOME` and its kin), else
/// `~/<under>`. Every directory of the user's that lt reads or writes is found by this.
///
/// In a debug build run by the tests (`LINEAR_TIME_TEST_NOW` set), only `$VAR`, never the home:
/// a test that forgot to give lt its own directories finds none, and fails, rather than writing
/// in the real home of whoever runs it.
pub fn xdg(var: &str, under: &str) -> Option<PathBuf> {
    if let Some(d) = std::env::var_os(var).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(d));
    }
    if crate::test_var(crate::clock::TEST).is_some() {
        return None;
    }
    home().map(|h| h.join(under))
}

/// The user's own directories of lt's: its configuration, state, data and cache.
pub fn user_places() -> Vec<PathBuf> {
    [
        ("XDG_CONFIG_HOME", ".config"),
        ("XDG_STATE_HOME", ".local/state"),
        ("XDG_DATA_HOME", ".local/share"),
        ("XDG_CACHE_HOME", ".cache"),
    ]
    .iter()
    .filter_map(|(var, under)| xdg(var, under))
    .map(|d| d.join("linear-time"))
    .collect()
}

/// A path made absolute and its `.` and `..` taken out as written, no link asked about.
#[expect(
    clippy::disallowed_methods,
    reason = "a path's own parts, `..` and `.` taken out: no name read back"
)]
fn lexical(p: &Path) -> PathBuf {
    use std::path::Component;
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let mut out = PathBuf::new();
    for c in abs.components() {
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

pub(super) fn keep(g: &mut Guard, place: &Place) {
    let place = match place {
        Place::Dir {
            path,
            own_link,
            links_from,
        } => Place::Dir {
            path: lexical(path),
            own_link: *own_link,
            links_from: links_from.as_deref().map(lexical),
        },
        Place::File(path) => Place::File(lexical(path)),
        Place::Never(path) => Place::Never(lexical(path)),
    };
    match &place {
        Place::Never(p) => {
            if let Some(r) = real_path(p)
                && !g.never.contains(&r)
            {
                g.never.push(r);
            }
        }
        Place::Dir {
            path,
            own_link,
            links_from,
        } => {
            if let Some(real) = real_path(path) {
                let lexical = lexical(path);
                g.places.push(Kept {
                    links_from: links_from
                        .clone()
                        .filter(|f| lexical.starts_with(f))
                        .unwrap_or_else(|| lexical.clone()),
                    lexical,
                    real,
                    file: false,
                    typed: false,
                    own_link: *own_link,
                });
            }
        }
        Place::File(path) => {
            if let Some(real) = real_path(path) {
                g.places.push(Kept {
                    lexical: lexical(path),
                    real,
                    file: true,
                    typed: false,
                    own_link: false,
                    links_from: lexical(path),
                });
            }
        }
    }
}

/// Put the rule in force with no place at all: until `set_places`, every write is refused.
pub fn guard_writes() {
    change_guard(|g| g.on = true);
}

/// The places: the user's own and these (the project's, as its configuration resolved them),
/// and the git directories that are never one (with `GIT_DIR` and `GIT_COMMON_DIR`). Once: a
/// later call changes nothing; only what the person names (`named`) adds to them.
pub fn set_places(places: &[Place]) {
    change_guard(|g| {
        if g.set {
            return;
        }
        g.set = true;
        for p in user_places() {
            keep(g, &Place::dir(&p));
        }
        for var in ["GIT_DIR", "GIT_COMMON_DIR"] {
            if let Some(d) = std::env::var_os(var).filter(|v| !v.is_empty()) {
                keep(g, &Place::Never(PathBuf::from(d)));
            }
        }
        for p in places {
            keep(g, p);
        }
    });
}

/// A file or directory the person named (on the command line or in the environment): it
/// becomes a place, for this command alone (a git directory never does).
pub fn named(path: &Path, is_dir: bool) {
    let place = if is_dir {
        Place::dir(path)
    } else {
        Place::File(path.to_path_buf())
    };
    change_guard(|g| keep(g, &place));
}

/// A file the person typed on the command line (`lt stamp FILE`): a place for this command
/// alone, and the one that may be in a git directory (a commit message stamped in place by a
/// `commit-msg` hook), never in a `hooks` directory and never git's own `config`. What a
/// configuration, a shim or the environment names is `named`, and never in one.
pub fn typed(path: &Path) {
    named(path, false);
    let lexical = lexical(path);
    change_guard(|g| {
        for k in &mut g.places {
            if k.file && k.lexical == lexical {
                k.typed = true;
            }
        }
    });
}

/// Whether a path in a git directory is one no command line may name: in its hooks, or its
/// own configuration, by its name in any case (a volume may not tell `CONFIG` from `config`) or
/// by being the same file (a hard link), device and inode.
fn git_never(real: &Path, name: Option<&std::ffi::OsStr>) -> bool {
    use std::os::unix::fs::MetadataExt;
    const OWN: [&str; 2] = ["config", "config.worktree"];
    let id = |p: &Path| fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    real.components().any(|c| c.as_os_str() == "hooks")
        || name.is_some_and(|n| {
            let lower = n.to_string_lossy().to_ascii_lowercase();
            OWN.contains(&lower.as_str())
                || id(&real.join(n))
                    .is_some_and(|this| OWN.iter().any(|c| id(&real.join(c)) == Some(this)))
        })
}

/// The first part of `path` from `from` down (`from` itself where `inclusive`) that is a link.
#[expect(
    clippy::disallowed_methods,
    reason = "a path's own parts, walked down from `from`: no name read back"
)]
fn link_below(from: &Path, path: &Path, inclusive: bool) -> Option<PathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    let mut cur = from.to_path_buf();
    if inclusive && fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink()) {
        return Some(cur);
    }
    for part in rest.components() {
        cur.push(part);
        match fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() => return Some(cur),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

/// The directories a test's lt may write in, and nowhere else, separated as `PATH`'s
/// are: read by a debug build alone, as the test clock is (`crate::test_var`), and set by the
/// tests to the test's own directory (two, where a test's projects share one user).
pub const TEST_ROOT: &str = "LINEAR_TIME_TEST_ROOT";

/// In a debug build, a write outside the tests' roots (`LINEAR_TIME_TEST_ROOT`) where they are
/// named, and every write where the test clock is set and no root is named: why it is refused.
/// A test that forgot to take a person's settings away (`LINEAR_TIME_CONFIG` naming their
/// project) would otherwise let a clock years ahead summarise a real record it takes for old.
/// A release build reads neither variable, so this is never in force where a person runs lt.
fn outside_test_root(dir: &Path, what: &Path) -> Option<String> {
    let Some(roots) = crate::test_var(TEST_ROOT) else {
        return crate::test_var(crate::clock::TEST).map(|_| {
            format!(
                "{}: the test clock is set and no {TEST_ROOT} names where a test may write: nothing is written",
                what.display()
            )
        });
    };
    // Where the write really lands: a link inside a root that leads out of it is outside.
    let real = real_path(dir)?;
    let inside = std::env::split_paths(&roots)
        .filter_map(|r| real_path(&r))
        .any(|r| real.starts_with(r));
    (!inside).then(|| {
        format!(
            "{} is outside {TEST_ROOT} ({}): a test's lt writes nowhere else",
            what.display(),
            roots.to_string_lossy()
        )
    })
}

/// In a debug build, whether `dir` is one of the tests' roots (`LINEAR_TIME_TEST_ROOT`): the
/// walk for a project stops there, so a test's lt never reads a file above the test's
/// own directory, whatever `TMPDIR` is under. Always false in a release build.
pub fn is_test_root(dir: &Path) -> bool {
    let Some(roots) = crate::test_var(TEST_ROOT) else {
        return false;
    };
    let Some(real) = real_path(dir) else {
        return false;
    };
    std::env::split_paths(&roots)
        .filter_map(|r| real_path(&r))
        .any(|r| r == real)
}

/// Refused where the rule is in force and writing `what` in `dir` is not inside a place: by
/// its path as written, with no link followed below the place, never in a git directory, and
/// never through a link that leads nowhere.
pub(super) fn may_write_in(dir: &Path, what: &Path) -> Result<()> {
    // lt's own refusals first, so a test sees what a person would; then the tests' root.
    guarded(dir, what)?;
    match outside_test_root(dir, what) {
        Some(why) => Err(Error(why)),
        None => Ok(()),
    }
}

pub(super) fn guarded(dir: &Path, what: &Path) -> Result<()> {
    let g = guard();
    if !g.on {
        return Ok(());
    }
    let real = match resolve(dir) {
        Ok(real) => real,
        Err(why) => {
            return Err(Error(format!(
                "{}: {}; lt writes nothing through it",
                what.display(),
                why.words()
            )));
        }
    };
    let (dir_l, what_l) = (lexical(dir), lexical(what));
    let in_git = real.components().any(|c| c.as_os_str() == ".git")
        || g.never.iter().any(|n| real.starts_with(n));
    let typed_here = g
        .places
        .iter()
        .any(|p| p.typed && what_l == p.lexical && p.real.parent() == Some(real.as_path()));
    if in_git && typed_here && !git_never(&real, what_l.file_name()) {
        return Ok(());
    }
    if in_git {
        return Err(Error(format!(
            "{} is in a git directory (it leads to {}): lt never writes there, whatever names it",
            what.display(),
            real.display()
        )));
    }
    let mut link = None;
    for p in &g.places {
        if p.file {
            if what_l == p.lexical && p.real.parent() == Some(real.as_path()) {
                return Ok(());
            }
            continue;
        }
        if !dir_l.starts_with(&p.lexical) {
            continue;
        }
        match link_below(&p.links_from, &dir_l, !p.own_link) {
            None if real.starts_with(&p.real) => return Ok(()),
            None => {}
            Some(l) => link = Some(l),
        }
    }
    if let Some(l) = link {
        return Err(Error(format!(
            "{}: {} is a link, and lt follows no link below where it keeps its files (a repository could bring one): remove it, and lt makes the directory; a place elsewhere is named in [data] dir",
            what.display(),
            l.display()
        )));
    }
    Err(Error(format!(
        "{} is outside the places lt writes in (it leads to {}): the record's directory in the project (runs/ in its data directory), the files lt keeps at its root, what an allowed level names, your own directories of lt's, and what you name on the command line",
        what.display(),
        real.display()
    )))
}

/// Why a path did not resolve (`resolve`), each said in its own words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unresolved {
    /// A part is a link that leads nowhere, which could be made to lead anywhere later.
    Dangling,
    /// A part is a link that leads, through others or itself, back to itself.
    Loop,
    /// A part was there when lt looked, and gone (or changed) when it looked again: removed
    /// meanwhile, by another process or a person.
    Removed,
}

impl Unresolved {
    /// What is wrong, in words that follow "a path:".
    pub fn words(self) -> &'static str {
        match self {
            Unresolved::Dangling => "a link that leads nowhere is on the way to it",
            Unresolved::Loop => "a link on the way to it leads back to itself (a loop of links)",
            Unresolved::Removed => {
                "a part of it was removed or changed while lt looked at it: try again"
            }
        }
    }

    /// What is in the way, as a noun: "a link that leads nowhere".
    pub fn noun(self) -> &'static str {
        match self {
            Unresolved::Dangling => "a link that leads nowhere",
            Unresolved::Loop => "a loop of links",
            Unresolved::Removed => "a part removed while lt looked (try again)",
        }
    }
}

/// A path as the file system resolves it: its deepest part that is there made real (every link
/// followed), the rest added as written. None where it cannot be (`resolve` says why).
pub fn real_path(p: &Path) -> Option<PathBuf> {
    resolve(p).ok()
}

/// `real_path`, saying why where a path does not resolve: a link that leads nowhere, a loop of
/// links, or a part removed between lt's two looks at it.
#[expect(
    clippy::disallowed_methods,
    reason = "a path's own parts, put back after its real part: no name read back"
)]
pub fn resolve(p: &Path) -> std::result::Result<PathBuf, Unresolved> {
    let mut rest = vec![];
    let mut cur = p.to_path_buf();
    let whole = |real: PathBuf, rest: &[std::ffi::OsString]| {
        let mut out = real;
        for part in rest.iter().rev() {
            out.push(part);
        }
        out
    };
    loop {
        if let Ok(real) = cur.canonicalize() {
            return Ok(whole(real, &rest));
        }
        if fs::symlink_metadata(&cur).is_ok() {
            // There now, and not when it was resolved a moment ago: made meanwhile by another
            // process (several lt at once make the same directories), or a link that leads
            // nowhere or round. Resolved once more, it is the first; else what is wrong is read
            // from the failure and from a third look.
            return match cur.canonicalize() {
                Ok(real) => Ok(whole(real, &rest)),
                Err(e) if e.raw_os_error() == Some(libc::ELOOP) => Err(Unresolved::Loop),
                Err(_) => match fs::symlink_metadata(&cur) {
                    Ok(m) if m.file_type().is_symlink() => Err(Unresolved::Dangling),
                    _ => Err(Unresolved::Removed),
                },
            };
        }
        let (Some(parent), Some(name)) = (cur.parent(), cur.file_name()) else {
            return Ok(p.to_path_buf());
        };
        rest.push(name.to_os_string());
        cur = parent.to_path_buf();
    }
}

/// Whether a path, as the file system resolves it, is inside `root` (as it resolves): a link
/// inside the project counts as leaving it unless it leads back inside.
pub fn leads_inside(p: &Path, root: &Path) -> bool {
    match (real_path(p), real_path(root)) {
        (Some(p), Some(root)) => p.starts_with(root),
        _ => false,
    }
}

/// Whether this user may write in a directory (or a file), as the system answers.
pub fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: access only reads the path, which is a NUL-terminated string that outlives the call.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}
