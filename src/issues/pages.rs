// SPDX-License-Identifier: MIT OR Apache-2.0
//! The copy's pages exported to a directory of the person's (`pages = "DIR"`), where a file lt did not write is never written over, and the directory claimed (`lt issue pages --claim`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::copy::pretty;
use crate::bail;
use crate::error::Result;
use crate::fsutil::{remove, write_by_rename};
use crate::name::{Name, Rule, of};

// ---------------------------------------------------------------------- the pages' export

/// What was last exported, kept beside the copy (never in the directory exported to): the
/// directory, whether it was given to lt to fill, and each page lt wrote there: the SHA-256 of
/// the copy's page it came from and of the bytes written. A file there is lt's only while it
/// is byte for byte what lt wrote.
#[derive(Serialize, Deserialize, Default)]
pub(super) struct Exported {
    dir: String,
    #[serde(default)]
    claimed: bool,
    #[serde(default)]
    files: BTreeMap<String, Written>,
    /// The files left as not lt's at the last export, so they are said when that changes.
    #[serde(default)]
    left: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub(super) struct Written {
    page: String,
    bytes: String,
}

const EXPORTED: &str = ".pages.json";

/// A page's name, as the export writes them: `NAME.md`, the name a key's shape (no `/`, not
/// beginning with `.`): a `Name` under `Rule::Page`, so the page is directly in the pages'
/// directory.
fn page_name_ok(name: &str) -> bool {
    Rule::Page.holds(name)
}

/// A page's file in the pages' directory `to`; None where the name is no page's.
fn page_in(to: &Path, name: &str) -> Option<PathBuf> {
    Name::<of::Page>::ok(name).map(|n| n.path_in(to))
}

pub(super) fn exported(copy: &Path, to: &Path) -> Exported {
    let shown = to.display().to_string();
    std::fs::read_to_string(copy.join(EXPORTED))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(|e: &Exported| e.dir == shown)
        // Its names are pages' names or the record is refused whole: nothing is written over or
        // removed by it outside the pages' directory.
        .filter(|e: &Exported| match e.files.keys().chain(&e.left).find(|n| !page_name_ok(n)) {
            Some(n) => {
                eprintln!(
                    "lt: {}: names {n:?}, which is not a page's name: not read (the pages are written again, and nothing of a person's is touched)",
                    copy.join(EXPORTED).display()
                );
                false
            }
            None => true,
        })
        .unwrap_or(Exported {
            dir: shown,
            ..Exported::default()
        })
}

/// Whether the file at `path` is lt's: there, no link, and byte for byte what lt wrote.
fn is_lts(path: &Path, w: Option<&Written>) -> bool {
    let Some(w) = w else { return false };
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
        && std::fs::read(path).is_ok_and(|b| crate::fsutil::sha256_hex(&b) == w.bytes)
}

/// The pages' export: what it wrote, and what it left as not lt's.
pub struct Export {
    pub written: usize,
    pub left: Vec<String>,
    /// Whether the files left differ from the last export's (to say them once).
    pub newly_left: bool,
}

/// The copy's pages written into `to` as well (`pages = "DIR"`), each under a first line
/// saying it is lt's copy (of `from`) and when it was written (`at`). Only a file that is not
/// there, or that is byte for byte what lt last wrote, is written or removed: a file a
/// person put there or changed is never written over or removed, and is named. A
/// directory that holds anything at the first export is refused until it is given to lt
/// (`lt issue pages --claim`). Nothing there is ever shown as the tracker's.
pub fn export_pages(copy: &Path, to: &Path, from: &str, at: &str) -> Result<Export> {
    let old = exported(copy, to);
    if !old.claimed && std::fs::read_dir(to).is_ok_and(|mut d| d.next().is_some()) {
        bail!(
            "{} holds files lt did not write: give the export a directory of its own, or `lt issue pages --claim` to let lt write its pages beside them (it never writes over or removes a file it did not write)",
            to.display()
        );
    }
    let mut now = Exported {
        dir: old.dir.clone(),
        claimed: true,
        files: BTreeMap::new(),
        left: vec![],
    };
    let mut pages: Vec<(String, String)> = vec![];
    if let Ok(d) = std::fs::read_dir(copy) {
        for e in d.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if Path::new(&name).extension().is_some_and(|x| x == "md")
                && let Ok(text) = std::fs::read_to_string(e.path())
            {
                pages.push((name, text));
            }
        }
    }
    pages.sort();
    let mut written = 0;
    for (name, text) in &pages {
        let Some(path) = page_in(to, name) else {
            continue;
        };
        let page = crate::fsutil::sha256_hex(text.as_bytes());
        let mine = old.files.get(name);
        let there = std::fs::symlink_metadata(&path).is_ok();
        if there && !is_lts(&path, mine) {
            now.left.push(name.clone());
            continue;
        }
        if there && mine.is_some_and(|w| w.page == page) {
            now.files
                .insert(name.clone(), mine.cloned().expect("there"));
            continue;
        }
        let head = format!(
            "> A copy written by lt at {at} from {from}. lt never reads this directory: `lt issue view` shows an item as lt keeps it."
        );
        let bytes = format!("{head}\n\n{text}");
        write_by_rename(&path, bytes.as_bytes())?;
        written += 1;
        now.files.insert(
            name.clone(),
            Written {
                page,
                bytes: crate::fsutil::sha256_hex(bytes.as_bytes()),
            },
        );
    }
    for (name, w) in &old.files {
        if now.files.contains_key(name) || pages.iter().any(|(n, _)| n == name) {
            continue;
        }
        // Its names passed `page_name_ok` as the record was read.
        let Some(path) = page_in(to, name) else {
            continue;
        };
        if is_lts(&path, Some(w)) {
            remove(&path)?;
        } else if std::fs::symlink_metadata(&path).is_ok() {
            now.left.push(name.clone());
        }
    }
    now.left.sort();
    let newly_left = now.left != old.left;
    write_by_rename(&copy.join(EXPORTED), pretty(&now)?.as_bytes())?;
    Ok(Export {
        written,
        left: now.left,
        newly_left,
    })
}

/// `lt issue pages --claim`: the export's directory given to lt to fill, files of a person's
/// in it or not (lt still writes over none of them).
pub fn claim_pages(copy: &Path, to: &Path) -> Result<()> {
    let mut e = exported(copy, to);
    e.claimed = true;
    write_by_rename(&copy.join(EXPORTED), pretty(&e)?.as_bytes())
}

/// What the export stands at, read from the record beside the copy and from the directory:
/// whether it is given to lt, the pages lt keeps there, and the files of the copy's pages'
/// names there that are not lt's (for `lt issue pages` and `lt doctor`). Changes nothing.
pub fn pages_state(copy: &Path, to: &Path) -> (bool, usize, Vec<String>) {
    let e = exported(copy, to);
    let mut left = vec![];
    let mut kept = 0;
    if let Ok(d) = std::fs::read_dir(copy) {
        for x in d.flatten() {
            let name = x.file_name().to_string_lossy().into_owned();
            if Path::new(&name).extension().is_none_or(|y| y != "md") {
                continue;
            }
            let Some(path) = page_in(to, &name) else {
                continue;
            };
            if is_lts(&path, e.files.get(&name)) {
                kept += 1;
            } else if std::fs::symlink_metadata(&path).is_ok() {
                left.push(name);
            }
        }
    }
    left.sort();
    (e.claimed, kept, left)
}
