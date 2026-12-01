// SPDX-License-Identifier: MIT OR Apache-2.0
//! A name lt makes a path's part from, checked, its rule kept by its type.
//!
//! Every string lt reads from a file (its copy's state, contents, pages and index, a queue's
//! ticket, a shims file's list, the record) or from the environment or a configuration, and
//! then uses as a part of a path, is a [`Name`] first. A `Name` is made only by
//! [`Name::checked`], under the rule of the field it was read from, and every rule holds one
//! file's name: never empty, no `/` and no NUL, never `.` or `..`, never beginning with `.`.
//! So [`Name::path_in`] is always directly in the directory it is given: what a name read
//! from one of lt's files may write over or remove is within the directory that file speaks
//! for, and nowhere else.
//!
//! `tests/guard.rs` holds the source to it: outside this module no path is joined from
//! anything but a literal, a constant or a `Name`, but for a short list, each line with its
//! reason.

use std::fmt;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// The names the issues' copy gives its own files beside the items' (`items/lists.json`,
/// `open.md` and the other lists): never an item's key, whatever the case (a volume may not
/// tell `Open.md` from `open.md`).
pub const OWN_NAMES: &[&str] = &["lists", "open", "closed", "labels", "milestones", "readme"];

/// The field a name was read from, and so the rule it is held to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rule {
    /// An item's key (the tracker's, the copy's state, the archive's contents, a command's
    /// argument, a file's name): letters, digits, `.`, `_` and `-`, not beginning with `.`,
    /// and none of the copy's own names ([`OWN_NAMES`]) in any case.
    Key,
    /// A page's file, `NAME.md`, its `NAME` an item's key's shape (the lists' pages too).
    Page,
    /// A zip of the archive, as lt names them: `YYYY.zip` or `YYYY-MM.zip`.
    Zip,
    /// A file of the index, as lt names them: `TABLE-K.arrow`, `TABLE` letters, digits and
    /// `_`, `K` digits.
    IndexFile,
    /// A queue's ticket's id, as lt makes them: digits, with `-` between.
    Ticket,
    /// A run held for later, by its number: digits, not beginning with 0.
    Held,
    /// A window of held runs (`[queue.windows.NAME]`): letters, digits, `_` and `-`.
    Window,
    /// A shim's program: letters, digits, `.`, `_`, `+` and `-`, not beginning with `.`,
    /// `_` or `-`, and neither `lt` nor `linear-time` in any case.
    Program,
    /// A program looked for on `PATH` (a shim's name, the first word of its `runs`, `gh`): one
    /// file's name and no more, as it is only read and run (and may be `lt` itself).
    Command,
    /// A machine's name (`LINEAR_TIME_MACHINE`, or the machine's own), and the record's files
    /// named by it: letters, digits, `.`, `,`, `_` and `-`, not beginning with `.`.
    Machine,
    /// A name a configuration gives (a tracker, a queue, a group, a class): lower-case
    /// letters, digits, `_` and `-`.
    Config,
}

impl Rule {
    /// What the rule asks, as a refusal says it.
    pub fn says(self) -> &'static str {
        match self {
            Rule::Key => {
                "an item's key is letters, digits, `.`, `_` and `-`, not beginning with `.`, and none of the copy's own names"
            }
            Rule::Page => "a page's name is an item's key's shape and `.md`",
            Rule::Zip => "an archive's zip is named `YYYY.zip` or `YYYY-MM.zip`",
            Rule::IndexFile => "an index file is named `TABLE-K.arrow`",
            Rule::Ticket => "a ticket's id is digits, with `-` between",
            Rule::Held => "a held run's id is a number from 1, digits alone",
            Rule::Window => "a window's name is letters, digits, - and _",
            Rule::Program => {
                "a program's name is letters, digits, `.`, `_`, `+` and `-`, not beginning with `.`, `_` or `-`, and not lt's own"
            }
            Rule::Command => "a program on PATH is one file's name",
            Rule::Machine => {
                "a machine's name is letters, digits, `.`, `,`, `_` and `-`, not beginning with `.`"
            }
            Rule::Config => "a name is lower-case letters, digits, `_` and `-`",
        }
    }

    /// Whether `text` passes the rule.
    pub fn holds(self, text: &str) -> bool {
        one_file(text)
            && match self {
                Rule::Key => key_shape(text) && !own_name(text),
                Rule::Page => text.strip_suffix(".md").is_some_and(key_shape),
                Rule::Zip => zip_shape(text),
                Rule::IndexFile => index_shape(text),
                Rule::Ticket => {
                    text.starts_with(|c: char| c.is_ascii_digit())
                        && !text.ends_with('-')
                        && !text.contains("--")
                        && text.chars().all(|c| c.is_ascii_digit() || c == '-')
                }
                Rule::Window => {
                    !text.is_empty()
                        && text
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
                }
                Rule::Held => {
                    !text.is_empty()
                        && text.len() <= 18
                        && !text.starts_with('0')
                        && text.chars().all(|c| c.is_ascii_digit())
                }
                Rule::Program => {
                    !text.starts_with(['_', '-'])
                        && text
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
                        // Without case: on a volume blind to it `LT` is the file `lt`.
                        && !["lt", "linear-time"].contains(&text.to_ascii_lowercase().as_str())
                }
                Rule::Command => true,
                Rule::Machine => text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || ".,_-".contains(c)),
                Rule::Config => text
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c)),
            }
    }
}

/// What every rule holds first: one file's name, directly in a directory.
fn one_file(text: &str) -> bool {
    !text.is_empty() && !text.starts_with('.') && !text.contains(['/', '\\', '\0'])
}

/// An item's key's shape: letters, digits, `.`, `_` and `-`, not beginning with `.`.
pub fn key_shape(key: &str) -> bool {
    !key.is_empty()
        && !key.starts_with('.')
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// Whether a key is one of the copy's own names, in any case.
pub fn own_name(key: &str) -> bool {
    OWN_NAMES.contains(&key.to_ascii_lowercase().as_str())
}

fn zip_shape(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".zip") else {
        return false;
    };
    let digits = |s: &str, n: usize| s.len() == n && s.chars().all(|c| c.is_ascii_digit());
    match stem.split_once('-') {
        None => digits(stem, 4),
        Some((y, m)) => digits(y, 4) && digits(m, 2),
    }
}

fn index_shape(name: &str) -> bool {
    name.strip_suffix(".arrow")
        .and_then(|n| n.rsplit_once('-'))
        .is_some_and(|(table, k)| {
            !table.is_empty()
                && table.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !k.is_empty()
                && k.chars().all(|c| c.is_ascii_digit())
        })
}

/// A rule as a type: a `Name<K>` passed `K`'s rule, so a function that wants an item's
/// key takes a `Name<of::Key>` and cannot be given a command's or a ticket's name.
pub trait Kind {
    const RULE: Rule;
}

/// The rules as types, one a field lt reads a name from (each [`Rule`]'s own).
pub mod of {
    use super::{Kind, Rule};

    macro_rules! kinds {
        ($($k:ident),*) => {$(
            #[doc = concat!("[`Rule::", stringify!($k), "`] as a type.")]
            #[derive(Clone, Copy, Debug)]
            pub struct $k;
            impl Kind for $k {
                const RULE: Rule = Rule::$k;
            }
        )*};
    }
    kinds!(
        Key, Page, Zip, IndexFile, Ticket, Held, Window, Program, Command, Machine, Config
    );
}

/// A directory inside a project, relative to its root, as a held run keeps it: plain parts
/// alone (not absolute, no `..`; `.` for the root itself), so whatever root it is put under, it
/// stays inside. Made only by [`InsideDir::checked`].
pub struct InsideDir(PathBuf);

impl InsideDir {
    /// `text` as a directory inside a root, or the refusal saying what it must be.
    pub fn checked(text: &str) -> Result<InsideDir> {
        let p = PathBuf::from(text);
        let plain = p.components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        });
        if text.is_empty() || !plain {
            return Err(Error(format!(
                "{text:?}: a directory inside the project, relative to its root, with no `..`: refused"
            )));
        }
        Ok(InsideDir(p))
    }

    /// The directory under `dir`, the root it is inside.
    pub fn path_in(&self, dir: &Path) -> PathBuf {
        dir.join(&self.0)
    }
}

/// A name that has passed `K`'s rule: one file's name, directly in whatever directory it is
/// joined to. Made only by [`Name::checked`] and [`Name::ok`].
pub struct Name<K>(String, PhantomData<fn() -> K>);

impl<K: Kind> Name<K> {
    /// `text` as a name under `K`'s rule, or the refusal saying what the rule asks.
    pub fn checked(text: &str) -> Result<Name<K>> {
        if K::RULE.holds(text) {
            Ok(Name(text.to_string(), PhantomData))
        } else {
            Err(Error(format!("{text:?}: {}: refused", K::RULE.says())))
        }
    }

    /// `text` as a name under `K`'s rule, where it passes.
    pub fn ok(text: &str) -> Option<Name<K>> {
        K::RULE
            .holds(text)
            .then(|| Name(text.to_string(), PhantomData))
    }
}

impl<K> Name<K> {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The file or directory of this name directly in `dir`.
    pub fn path_in(&self, dir: &Path) -> PathBuf {
        dir.join(&self.0)
    }

    /// The file of this name and the extension `ext` (a literal: `".json"`) directly in `dir`.
    /// The extension holds no separator, so the file is still directly in `dir`.
    pub fn file_in(&self, dir: &Path, ext: &'static str) -> PathBuf {
        debug_assert!(!ext.contains(['/', '\\', '\0']), "an extension, not a path");
        dir.join(format!("{}{ext}", self.0))
    }
}

// By the text alone, whatever the rule's type: no bound on `K`.
impl<K> Clone for Name<K> {
    fn clone(&self) -> Self {
        Name(self.0.clone(), PhantomData)
    }
}

impl<K> fmt::Debug for Name<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl<K> PartialEq for Name<K> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<K> Eq for Name<K> {}

impl<K> PartialOrd for Name<K> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl<K> Ord for Name<K> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.cmp(&other.0)
    }
}

impl<K> std::hash::Hash for Name<K> {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.0.hash(h);
    }
}

impl<K> fmt::Display for Name<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<K> PartialEq<str> for Name<K> {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl<K> PartialEq<&str> for Name<K> {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

/// A file of the issues' copy, by its path from the copy's directory: one of the copy's
/// own (`open.md`, `raw/lists.json`: constants), an item's (`raw/KEY.json`, `items/KEY.json`) or
/// an item's page (`KEY.md`), the key a checked [`Name`]. Made only by these, so joining one to
/// the copy's directory is a file the copy keeps, and the check is carried, not remembered.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CopyFile(String);

impl CopyFile {
    /// One of the copy's own files at its top (a literal: `"open.md"`).
    pub fn own(file: &'static str) -> CopyFile {
        debug_assert!(one_file(file), "one file's name");
        CopyFile(file.to_string())
    }

    /// One of the copy's own files in one of its directories (literals: `"raw"`, `"lists.json"`).
    pub fn own_in(sub: &'static str, file: &'static str) -> CopyFile {
        debug_assert!(one_file(sub) && one_file(file), "one file's name each");
        CopyFile(format!("{sub}/{file}"))
    }

    /// An item's file in one of the copy's directories (a literal: `"raw"`, `"items"`).
    pub fn item(sub: &'static str, key: &Name<of::Key>) -> CopyFile {
        debug_assert!(one_file(sub), "one file's name");
        CopyFile(format!("{sub}/{}.json", key.as_str()))
    }

    /// An item's page at the copy's top.
    pub fn page(key: &Name<of::Key>) -> CopyFile {
        CopyFile(format!("{}.md", key.as_str()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether it is a page (`.md`), read with a pager or `cat`.
    pub fn is_page(&self) -> bool {
        // lt names every page itself, `.md` in lower case.
        Path::new(&self.0).extension().is_some_and(|x| x == "md")
    }

    /// The file in the copy's directory `dir`.
    pub fn path_in(&self, dir: &Path) -> PathBuf {
        dir.join(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_rule_lets_a_step_or_a_separator_by() {
        let rules = [
            Rule::Key,
            Rule::Page,
            Rule::Zip,
            Rule::IndexFile,
            Rule::Ticket,
            Rule::Held,
            Rule::Program,
            Rule::Command,
            Rule::Machine,
            Rule::Config,
        ];
        for r in rules {
            for bad in [
                "", ".", "..", "../x", "a/b", "a\\b", ".hidden", "a\0b", "/abs",
            ] {
                assert!(!r.holds(bad), "{r:?} let {bad:?} by");
            }
        }
    }

    #[test]
    fn each_rule_takes_what_lt_makes() {
        assert!(Rule::Key.holds("412") && Rule::Key.holds("a.b_c-d"));
        assert!(!Rule::Key.holds("Open") && !Rule::Key.holds("readme"));
        assert!(Rule::Page.holds("412.md") && Rule::Page.holds("open.md"));
        assert!(!Rule::Page.holds("412.json"));
        assert!(Rule::Zip.holds("2030.zip") && Rule::Zip.holds("2030-04.zip"));
        assert!(!Rule::Zip.holds("2030-4.zip") && !Rule::Zip.holds("x.zip"));
        assert!(
            Rule::IndexFile.holds("items-3.arrow")
                && Rule::IndexFile.holds("comments_bodies-0.arrow")
        );
        assert!(!Rule::IndexFile.holds("items.arrow"));
        assert!(
            Rule::Ticket.holds("000000000001764000000000-4242") && Rule::Ticket.holds("000001")
        );
        assert!(!Rule::Ticket.holds("1-") && !Rule::Ticket.holds("x1"));
        assert!(Rule::Held.holds("1") && Rule::Held.holds("120"));
        assert!(!Rule::Held.holds("0") && !Rule::Held.holds("01") && !Rule::Held.holds("1-2"));
        assert!(Rule::Program.holds("cargo") && Rule::Program.holds("g++"));
        assert!(!Rule::Program.holds("LT") && !Rule::Program.holds("-x"));
        assert!(
            Rule::Machine.holds("Model10,1-8c-8G") && Rule::Machine.holds("runs-m-2030-04.jsonl")
        );
        assert!(Rule::Config.holds("main") && !Rule::Config.holds("Main"));
    }

    #[test]
    fn a_name_is_directly_in_its_directory() {
        let d = Path::new("/d");
        let n = Name::<of::Key>::checked("412").unwrap();
        assert_eq!(n.path_in(d), Path::new("/d/412"));
        assert_eq!(n.file_in(d, ".json"), Path::new("/d/412.json"));
        assert_eq!(n.file_in(d, ".json").parent(), Some(d));
    }

    #[test]
    fn a_copys_file_is_inside_the_copy() {
        let d = Path::new("/c");
        let k = Name::<of::Key>::checked("412").unwrap();
        assert_eq!(
            CopyFile::item("raw", &k).path_in(d),
            Path::new("/c/raw/412.json")
        );
        assert_eq!(CopyFile::page(&k).path_in(d), Path::new("/c/412.md"));
        assert_eq!(
            CopyFile::own_in("items", "lists.json").path_in(d),
            Path::new("/c/items/lists.json")
        );
        assert!(CopyFile::page(&k).is_page() && !CopyFile::item("raw", &k).is_page());
    }

    #[test]
    fn a_names_type_checks_its_own_rule() {
        assert!(Name::<of::Key>::checked("../x").is_err());
        assert!(Name::<of::Key>::ok("open").is_none());
        assert!(Name::<of::Page>::ok("open.md").is_some());
        assert!(Name::<of::Ticket>::ok("x1").is_none());
        assert!(Name::<of::Program>::checked("LT").is_err());
        assert!(Name::<of::Command>::ok("lt").is_some());
    }
}
