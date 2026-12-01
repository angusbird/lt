// SPDX-License-Identifier: MIT OR Apache-2.0
//! What several agents writing at once need of the file system and the process table: a file
//! replaced whole by a rename, a line appended in one write, a lock the system drops when its
//! holder dies, and a few questions about processes and git.
//!
//! **Where lt writes.** Every write lt makes (a file made, replaced, appended to or removed, a
//! directory made, a lock taken) goes through this module, and a test keeps it so
//! (`tests/guard.rs`). In the binary, `guard_writes` puts one rule in force before anything
//! else runs, with no place at all until `set_places`, so it fails closed. A write is made
//! only inside a place, matched by its path as written, with no link followed anywhere below
//! the place (even one that stays inside the project), and never in a git directory, whatever
//! names it. The places are the user's own directories of lt's; the record's directory (the
//! data directory's `runs/`: nothing else of the data directory), the level files lt keeps (one by one: never the project's root as a whole), a
//! files tracker's directory and what an allowed level names (`config::places`); and a path
//! the person names on that command line or in the environment. Nothing is followed through
//! a link at the last component. So a link committed in a cloned repository leads no write
//! anywhere else, `.git/hooks` above all.
//! The places are set once; only what the person names adds to them. A caller of the
//! library that never calls `guard_writes` writes where it asks: the rule is the binary's, the
//! library being for the binary and its tests, and a guard switched on by linking it would
//! make every unit test that writes into a temporary directory register it.
//!
//! **What the rule does not close.** The directory is checked by its path, then written into
//! by its path: the check and the write are two steps, not one on a directory held open
//! (`openat`). A process of another user, or of this one, that swaps a directory on the way
//! for a link between the two can lead that one write where the link points. A cloned
//! repository cannot, since its links are there before `lt` starts and are refused; it takes
//! a program running beside `lt` that can already write in the project. The last component
//! is never followed in any case (`O_NOFOLLOW`, and a rename replaces a link rather than
//! writing through it).

use std::path::{Path, PathBuf};

mod places;
mod process;
#[cfg(test)]
mod tests;
mod write;
use places::may_write_in;
pub use places::{
    Place, TEST_ROOT, Unresolved, guard_writes, is_test_root, leads_inside, named, real_path,
    resolve, set_places, typed, user_places, writable, xdg,
};
pub use process::{
    GIT_LOCAL, git, git_local_set, git_within, group_lives, hostname, own_command, pid_alive,
    process_is, process_started, unique,
};
pub use write::{
    Lock, append_line, cut_to_tail, is_temporary, link_by_rename, make_dir, make_dir_new,
    open_append, remove, remove_dir, remove_dir_all, rename_dir, sync_dir, write_by_rename,
    write_by_rename_mode, write_by_rename_with, write_new,
};

/// SHA-256, in hexadecimal: where a hash decides what is trusted or what is answered (the
/// trust store, the index's freshness, a scope's model file), so no two inputs can be made to
/// share one.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut hex, b| {
            use std::fmt::Write;
            let _ = write!(hex, "{b:02x}");
            hex
        })
}

/// FNV-1a, 64 bits: the same on every machine and every compiler, which the standard
/// library's hasher does not promise. Only where a collision blurs and decides nothing (the
/// model's word slots and cluster seed, the index's chunk of a key with no number).
pub fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The nearest of the known words to a mistyped one, if any is near enough to be what was meant.
pub fn nearest<'a>(word: &str, known: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let mut best: Option<(usize, &str)> = None;
    for k in known {
        let d = levenshtein(&word.to_lowercase(), &k.to_lowercase());
        let room = (k.chars().count().max(word.chars().count()) / 3).max(1);
        if d <= room && best.is_none_or(|(b, _)| d < b) {
            best = Some((d, k));
        }
    }
    best.map(|(_, k)| k)
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// A path shown relative to a root where it lies under it.
pub fn relative(path: &Path, root: &Path) -> String {
    if path == root {
        return ".".into();
    }
    if let Ok(rest) = path.strip_prefix(root) {
        return rest.display().to_string();
    }
    if let Some(home) = home()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return format!("~/{}", rest.display());
    }
    "(outside the project)".into()
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}
