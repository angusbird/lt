// SPDX-License-Identifier: MIT OR Apache-2.0
//! The `files` tracker: a directory of items as files in the project, one an item, for a
//! project with no tracker of its own (and what the cache's tests run on, with no network and
//! no outside program). An item `<dir>/<key>.md` is TOML between `+++` lines, then its body,
//! then each comment under a `+++ comment` line with its own TOML:
//!
//! ```text
//! +++
//! title = "The thing breaks on Tuesdays"
//! state = "open"            # open | closed
//! labels = ["bug"]
//! created = "2031-03-03T08:00:00Z"
//! updated = "2031-03-03T08:30:00Z"
//! +++
//! It breaks.
//!
//! +++ comment
//! author = "someone"
//! created = "2031-03-03T08:30:00Z"
//! +++
//! Seen on Wednesday too.
//! ```
//!
//! Other keys: `kind` (issue by default), `reason` (why it closed), `closed`, `assignees`,
//! `milestone`, `parent` (another item's key), `author`. A line that is exactly `+++ comment`
//! starts a comment. A line of a body or a comment that begins with `+++` (after any
//! backslashes) is written with one backslash more and read back with one less, so no text
//! can pass for a comment or close its item's TOML. A title holds no newline (the cache
//! refuses one, for every tracker), so the TOML never holds a line of a text. What changed is told by each file's modification time; a
//! write takes the tracker's lock, rewrites the file by rename, and sets `updated`.
//!
//! An item whose file is there but does not parse (a hand edit gone wrong) is passed over,
//! named with its error once a command, and the copy keeps it as it last read it: one bad edit
//! in a shared tracker does not stop everyone's reads. A file that cannot be read at all is
//! the tracker's fault, and fails the command as before.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use toml::Table;

use super::model::{Comment, Item, Label, Link, Lists, Milestone, key_ok};
use super::tracker::{Capabilities, Changed, Edit, New, Tracker};
use crate::bail;
use crate::clock::Clock;
use crate::error::{Error, Result, io};
use crate::fsutil::{Lock, write_by_rename};

/// Said of a tracker's directory that is not there where the copy knows items.
const AWAY: &str = "the tracker's directory is not there (a drive not mounted?)";

pub struct Files {
    dir: PathBuf,
    author: String,
    read_only: bool,
    lock: PathBuf,
    clock: Clock,
}

/// One item's file as parsed: its front matter, body and comments.
struct Parsed {
    front: Table,
    body: String,
    comments: Vec<(Table, String)>,
}

/// Whether a line of a body or comment is backslashes and then `+++`: one that would read as a
/// separator, or one that `escape` gave a backslash to.
fn separator_like(line: &str) -> bool {
    line.trim_start_matches('\\').starts_with("+++")
}

/// A body or comment as written to the file: each line that is backslashes and then `+++`
/// gains one backslash more, so none reads as a separator and `unescape` takes exactly that
/// one off.
fn escape(text: &str) -> String {
    text.split('\n')
        .map(|l| {
            if separator_like(l) {
                format!("\\{l}")
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A line as read from the file: `escape` undone.
fn unescape(line: &str) -> &str {
    if line.starts_with('\\') && separator_like(line) {
        &line[1..]
    } else {
        line
    }
}

/// A body or comment as kept: blank lines at its start and whitespace at its end taken off;
/// the first line's indentation (a code block's) kept.
fn tidy(text: &str) -> String {
    let text = text.trim_end();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        if !line.trim().is_empty() {
            break;
        }
        start += line.len();
    }
    text[start..].to_string()
}

fn parse(text: &str, at: &Path) -> Result<Parsed> {
    let bad = |why: &str| Error(format!("{}: {why}", at.display()));
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some("+++") {
        return Err(bad("an item starts with a +++ line, then its TOML"));
    }
    let mut header = String::new();
    let mut closed = false;
    for l in lines.by_ref() {
        if l.trim_end() == "+++" {
            closed = true;
            break;
        }
        header.push_str(l);
        header.push('\n');
    }
    if !closed {
        return Err(bad("its TOML is not closed by a +++ line"));
    }
    let front: Table =
        toml::from_str(&header).map_err(|e| bad(&e.to_string().replace('\n', " ")))?;
    let mut body = vec![];
    let mut comments: Vec<(Table, String)> = vec![];
    let mut current: Option<(Table, Vec<&str>)> = None;
    let mut rest = lines.peekable();
    while let Some(l) = rest.next() {
        if l.trim_end() == "+++ comment" {
            if let Some((h, b)) = current.take() {
                comments.push((h, tidy(&b.join("\n"))));
            }
            let mut h = String::new();
            for x in rest.by_ref() {
                if x.trim_end() == "+++" {
                    break;
                }
                h.push_str(x);
                h.push('\n');
            }
            let t: Table =
                toml::from_str(&h).map_err(|e| bad(&e.to_string().replace('\n', " ")))?;
            current = Some((t, vec![]));
        } else if let Some((_, b)) = current.as_mut() {
            b.push(unescape(l));
        } else {
            body.push(unescape(l));
        }
    }
    if let Some((h, b)) = current.take() {
        comments.push((h, tidy(&b.join("\n"))));
    }
    Ok(Parsed {
        front,
        body: tidy(&body.join("\n")),
        comments,
    })
}

/// TOML as written between `+++` lines. A line of it that begins `+++` could only be within a
/// multi-line string (a value holding newlines, from a file edited by hand): such an item is
/// refused, never written so that it reads otherwise.
fn header(t: &Table) -> Result<String> {
    let text = toml::to_string(t).map_err(|e| Error(e.to_string()))?;
    if text.lines().any(|l| l.starts_with("+++")) {
        bail!(
            "a value of the item's TOML holds a line beginning +++, which would read as a separator: edit the file to take it out"
        );
    }
    Ok(text)
}

fn render(p: &Parsed) -> Result<String> {
    let mut out = String::from("+++\n");
    out.push_str(&header(&p.front)?);
    out.push_str("+++\n");
    if !p.body.is_empty() {
        out.push_str(&escape(&p.body));
        out.push('\n');
    }
    for (h, b) in &p.comments {
        out.push_str("\n+++ comment\n");
        out.push_str(&header(h)?);
        out.push_str("+++\n");
        out.push_str(&escape(b));
        out.push('\n');
    }
    Ok(out)
}

/// Every item's key in a tracker's directory, from its files' names.
fn keys_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .filter_map(|e| {
                    let p = e.path();
                    let stem = p.file_stem()?.to_str()?.to_string();
                    (p.extension()? == "md" && key_ok(&stem) && !super::copy::own_name(&stem))
                        .then_some(stem)
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|k| super::model::order(k));
    v
}

/// The item files of a tracker's directory named as one of the copy's own files (`lists.md`,
/// `open.md`, `README.md`, ...): never an item, since the copy would take one for the other.
/// Each with why, for the pass-over line and doctor.
fn own_named(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut v: Vec<(PathBuf, String)> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension().is_some_and(|x| x == "md")
                        && p.file_stem()
                            .and_then(|s| s.to_str())
                            .is_some_and(super::copy::own_name)
                })
                .map(|p| {
                    let why = format!(
                        "{}: its name is one the copy gives its own files ({}), never an item's; rename it",
                        p.display(),
                        super::copy::OWN_NAMES.join(", ")
                    );
                    (p, why)
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// The items of a tracker's directory that read, and the keys of those passed over.
type Read = (Vec<(String, Parsed)>, BTreeSet<String>);

/// Say once a command that an item is passed over, and why.
fn pass_over(path: &Path, why: &str) {
    static SAID: std::sync::Mutex<BTreeSet<PathBuf>> = std::sync::Mutex::new(BTreeSet::new());
    let first = match SAID.lock() {
        Ok(mut s) => s.insert(path.to_path_buf()),
        Err(_) => true,
    };
    if first {
        eprintln!(
            "lt: {why}; this item is passed over (the copy keeps it as last read) until its file is mended"
        );
    }
}

fn not_utf8(p: &Path) -> String {
    format!("{}: not UTF-8 text", p.display())
}

/// An item's file as text: an error naming it where it cannot be read or is not UTF-8.
fn text_of_file(p: &Path) -> std::result::Result<String, String> {
    let bytes = std::fs::read(p).map_err(|e| io(p, &e).0)?;
    String::from_utf8(bytes).map_err(|_| not_utf8(p))
}

/// The items of a tracker's directory whose text does not parse, each with its error (for
/// `lt doctor`).
pub fn unreadable(dir: &Path) -> Vec<String> {
    keys_in(dir)
        .into_iter()
        .filter_map(|k| {
            let p = super::copy::key_file(dir, "", &k).ok()?;
            match text_of_file(&p) {
                Ok(text) => parse(&text, &p).err().map(|e| e.0),
                Err(why) => Some(why),
            }
        })
        .chain(own_named(dir).into_iter().map(|(_, why)| why))
        .collect()
}

fn mtime(p: &Path) -> f64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64())
}

fn text_of(t: &Value, key: &str) -> Option<String> {
    t.get(key).and_then(Value::as_str).map(String::from)
}

fn list_of(t: &Value, key: &str) -> Vec<String> {
    t.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

impl Files {
    pub fn new(
        dir: &Path,
        author: Option<String>,
        read_only: bool,
        copy: &Path,
        clock: Clock,
    ) -> Files {
        let author = author
            .or_else(|| std::env::var("USER").ok().filter(|u| !u.is_empty()))
            .unwrap_or_else(|| "unknown".into());
        Files {
            dir: dir.to_path_buf(),
            author,
            read_only,
            lock: copy.join(".files.lock"),
            clock,
        }
    }

    /// An item's file in the tracker's directory, for a key that passes the copy's one check
    /// (`copy::is_item_key`): `KEY.md`, made where the copy makes an item's page.
    fn path(&self, key: &str) -> Result<PathBuf> {
        super::copy::key_file(&self.dir, "", key)
    }

    /// Every item's key, from its file's name.
    fn keys(&self) -> Vec<String> {
        keys_in(&self.dir)
    }

    fn read(&self, key: &str) -> Result<Parsed> {
        let p = self.path(key)?;
        let text = std::fs::read_to_string(&p).map_err(|e| io(&p, &e))?;
        parse(&text, &p)
    }

    /// What is kept of an item: its file as JSON, with its children (the items whose parent it
    /// is) and its file's time.
    fn raw(&self, key: &str, all: &[(String, Parsed)]) -> Result<Value> {
        let p = self.read(key)?;
        let children: Vec<&String> = all
            .iter()
            .filter(|(_, x)| x.front.get("parent").and_then(toml::Value::as_str) == Some(key))
            .map(|(k, _)| k)
            .collect();
        Ok(json!({
            "key": key,
            "front": serde_json::to_value(&p.front).map_err(|e| Error(e.to_string()))?,
            "body": p.body,
            "comments": p.comments.iter().map(|(h, b)| Ok(json!({
                "front": serde_json::to_value(h).map_err(|e| Error(e.to_string()))?, "body": b})))
                .collect::<Result<Vec<_>>>()?,
            "children": children,
            "mtime": mtime(&self.path(key)?),
        }))
    }

    /// The directory, there to be read and written. Gone while the copy knows its items (a
    /// drive not mounted, a share away), it is a fault waiting may mend; with no copy yet, a
    /// directory not made is simply empty.
    fn present(&self) -> Result<()> {
        let copy_knows = self
            .lock
            .parent()
            .is_some_and(|c| c.join(".state.json").exists());
        if !self.dir.is_dir() && copy_knows {
            bail!("{}: {AWAY}", self.dir.display());
        }
        Ok(())
    }

    /// Every item that reads; one whose text does not parse is passed over, and said.
    fn all(&self) -> Result<Vec<(String, Parsed)>> {
        Ok(self.all_and_passed()?.0)
    }

    /// Every item that reads, and the keys of those passed over.
    fn all_and_passed(&self) -> Result<Read> {
        self.present()?;
        let (mut out, mut skipped) = (vec![], BTreeSet::new());
        for (p, why) in own_named(&self.dir) {
            pass_over(&p, &why);
        }
        for k in self.keys() {
            let p = self.path(&k)?;
            let bytes = std::fs::read(&p).map_err(|e| io(&p, &e))?;
            let parsed = String::from_utf8(bytes)
                .map_err(|_| Error(not_utf8(&p)))
                .and_then(|text| parse(&text, &p));
            match parsed {
                Ok(parsed) => out.push((k, parsed)),
                Err(e) => {
                    pass_over(&p, &e.0);
                    skipped.insert(k);
                }
            }
        }
        Ok((out, skipped))
    }

    fn now(&self) -> String {
        self.clock.now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
    }

    /// Change one item's file, under the tracker's lock.
    fn change(&self, key: &str, f: impl FnOnce(&mut Parsed)) -> Result<()> {
        self.present()?;
        let Some(_lock) = Lock::take(&self.lock, Duration::from_secs(30))? else {
            bail!(
                "another writer holds {} past half a minute",
                self.dir.display()
            );
        };
        if !self.path(key)?.is_file() {
            bail!("no item {key} in {}", self.dir.display());
        }
        let mut p = self.read(key)?;
        f(&mut p);
        p.front
            .insert("updated".into(), toml::Value::String(self.now()));
        write_by_rename(&self.path(key)?, render(&p)?.as_bytes())
    }
}

impl Tracker for Files {
    fn derived_by(&self) -> String {
        "files 1".into()
    }

    fn describe(&self) -> String {
        format!("the items in {}", self.dir.display())
    }

    /// Its directory, the links above it resolved but not the directory itself, so the
    /// address is the same while the directory is away (a drive not mounted).
    fn address(&self) -> String {
        let real = match (self.dir.parent(), self.dir.file_name()) {
            (Some(up), Some(name)) => crate::fsutil::real_path(up)
                .unwrap_or_else(|| up.to_path_buf())
                .join(name),
            _ => self.dir.clone(),
        };
        format!("files {}", real.display())
    }

    fn capabilities(&self) -> Capabilities {
        if self.read_only {
            Capabilities::NONE
        } else {
            Capabilities::ALL
        }
    }

    fn failure(&self, err: &str) -> crate::requests::Failure {
        // Its directory gone: found before anything is written, so nothing was made.
        if err.contains(AWAY) {
            crate::requests::Failure::Unsent
        } else {
            crate::requests::Failure::Lasting
        }
    }

    fn changed(&self, since: Option<&str>) -> Result<Changed> {
        self.present()?;
        let since: f64 = since
            .and_then(|s| s.parse().ok())
            .unwrap_or(f64::NEG_INFINITY);
        let (all, passed_over) = self.all_and_passed()?;
        let mut newest = since;
        let mut items = vec![];
        for (k, _) in &all {
            let t = mtime(&self.path(k)?);
            newest = newest.max(t);
            if t > since {
                items.push(self.raw(k, &all)?);
            }
        }
        Ok(Changed {
            items,
            since: newest.is_finite().then(|| format!("{newest:.9}")),
            passed_over,
        })
    }

    fn fetch(&self, keys: &BTreeSet<String>) -> Result<Vec<Value>> {
        let all = self.all()?;
        keys.iter()
            .filter(|k| all.iter().any(|(x, _)| x == *k))
            .map(|k| self.raw(k, &all))
            .collect()
    }

    fn lists(&self) -> Result<Value> {
        let (mut labels, mut milestones) = (BTreeSet::new(), BTreeSet::new());
        for (_, p) in self.all()? {
            for l in p
                .front
                .get("labels")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(s) = l.as_str() {
                    labels.insert(s.to_string());
                }
            }
            if let Some(m) = p.front.get("milestone").and_then(toml::Value::as_str) {
                milestones.insert(m.to_string());
            }
        }
        Ok(json!({"labels": labels, "milestones": milestones}))
    }

    fn derive(&self, raw: &Value) -> Result<Item> {
        let key = text_of(raw, "key").ok_or_else(|| Error("a kept item has no key".into()))?;
        let f = &raw["front"];
        let state = text_of(f, "state").unwrap_or_else(|| "open".into());
        let open = state != "closed";
        let reason = text_of(f, "reason");
        let native = if open {
            "open".to_string()
        } else {
            match reason.as_deref() {
                None | Some("completed") => "closed".into(),
                Some(r) => format!("closed ({r})"),
            }
        };
        let updated = text_of(f, "updated").unwrap_or_else(|| {
            crate::clock::from_epoch(raw["mtime"].as_f64().unwrap_or(0.0))
                .strftime("%Y-%m-%dT%H:%M:%SZ")
                .to_string()
        });
        let mut links: Vec<Link> = list_of(raw, "children")
            .into_iter()
            .map(|k| Link {
                kind: "sub-item".into(),
                key: k,
                ..Link::default()
            })
            .collect();
        links.sort();
        Ok(Item {
            number: key.parse().ok(),
            kind: text_of(f, "kind").unwrap_or_else(|| "issue".into()),
            title: text_of(f, "title").unwrap_or_default(),
            state: if open { "open" } else { "closed" }.into(),
            native_state: native,
            author: text_of(f, "author"),
            created_at: text_of(f, "created"),
            updated_at: updated,
            closed_at: text_of(f, "closed"),
            labels: list_of(f, "labels"),
            assignees: list_of(f, "assignees"),
            milestone: text_of(f, "milestone"),
            parent: text_of(f, "parent"),
            body: text_of(raw, "body").unwrap_or_default(),
            comments: raw["comments"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| Comment {
                    kind: "comment".into(),
                    author: text_of(&c["front"], "author"),
                    created_at: text_of(&c["front"], "created"),
                    body: text_of(c, "body").unwrap_or_default(),
                    ..Comment::default()
                })
                .collect(),
            links,
            url: None,
            extra: Value::Null,
            key,
        })
    }

    fn derive_lists(&self, raw: &Value) -> Lists {
        Lists {
            labels: list_of(raw, "labels")
                .into_iter()
                .map(|name| Label {
                    name,
                    ..Label::default()
                })
                .collect(),
            milestones: list_of(raw, "milestones")
                .into_iter()
                .map(|title| Milestone {
                    title,
                    state: "open".into(),
                    ..Milestone::default()
                })
                .collect(),
        }
    }

    fn open_titles(&self) -> Result<Vec<(String, String)>> {
        Ok(self
            .all()?
            .into_iter()
            .filter(|(_, p)| p.front.get("state").and_then(toml::Value::as_str) != Some("closed"))
            .map(|(k, p)| {
                (
                    k,
                    p.front
                        .get("title")
                        .and_then(toml::Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect())
    }

    fn comment(&self, key: &str, body: &str) -> Result<()> {
        let mut h = Table::new();
        h.insert("author".into(), toml::Value::String(self.author.clone()));
        h.insert("created".into(), toml::Value::String(self.now()));
        let body = tidy(body);
        self.change(key, |p| p.comments.push((h, body)))
    }

    fn create(&self, new: &New) -> Result<String> {
        self.present()?;
        let Some(_lock) = Lock::take(&self.lock, Duration::from_secs(30))? else {
            bail!(
                "another writer holds {} past half a minute",
                self.dir.display()
            );
        };
        let next = self
            .keys()
            .iter()
            .filter_map(|k| k.parse::<u64>().ok())
            .max()
            .unwrap_or(0)
            + 1;
        let key = next.to_string();
        let now = self.now();
        let mut front = Table::new();
        let s = |v: &str| toml::Value::String(v.to_string());
        let list = |v: &[String]| toml::Value::Array(v.iter().map(|x| s(x)).collect());
        front.insert("title".into(), s(new.title));
        front.insert("state".into(), s("open"));
        front.insert("author".into(), s(&self.author));
        front.insert("created".into(), s(&now));
        front.insert("updated".into(), s(&now));
        if !new.labels.is_empty() {
            front.insert("labels".into(), list(new.labels));
        }
        if !new.assignees.is_empty() {
            front.insert("assignees".into(), list(new.assignees));
        }
        if let Some(m) = new.milestone {
            front.insert("milestone".into(), s(m));
        }
        let p = Parsed {
            front,
            body: tidy(new.body),
            comments: vec![],
        };
        crate::fsutil::make_dir(&self.dir)?;
        write_by_rename(&self.path(&key)?, render(&p)?.as_bytes())?;
        Ok(key)
    }

    fn edit(&self, key: &str, e: &Edit) -> Result<()> {
        self.change(key, |p| {
            let s = |v: &str| toml::Value::String(v.to_string());
            if let Some(t) = &e.title {
                p.front.insert("title".into(), s(t));
            }
            if let Some(b) = &e.body {
                p.body = tidy(b);
            }
            for (field, add, remove) in [
                ("labels", &e.add_labels, &e.remove_labels),
                ("assignees", &e.add_assignees, &e.remove_assignees),
            ] {
                let mut have: Vec<String> = p
                    .front
                    .get(field)
                    .and_then(toml::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect();
                for a in add {
                    if !have.contains(a) {
                        have.push(a.clone());
                    }
                }
                have.retain(|x| !remove.contains(x));
                if have.is_empty() {
                    p.front.remove(field);
                } else {
                    p.front.insert(
                        field.into(),
                        toml::Value::Array(have.iter().map(|x| s(x)).collect()),
                    );
                }
            }
            if let Some(m) = &e.milestone {
                p.front.insert("milestone".into(), s(m));
            }
        })
    }

    fn close(&self, key: &str, reason: &str) -> Result<()> {
        let now = self.now();
        let reason = reason.to_string();
        self.change(key, |p| {
            p.front
                .insert("state".into(), toml::Value::String("closed".into()));
            p.front.insert("reason".into(), toml::Value::String(reason));
            p.front.insert("closed".into(), toml::Value::String(now));
        })
    }

    fn sub(&self, parent: &str, child: &str) -> Result<()> {
        // Away first: a parent not found in a directory that is not there is no refusal.
        self.present()?;
        if !self.path(parent)?.is_file() {
            bail!("no item {parent} in {}", self.dir.display());
        }
        let parent = parent.to_string();
        self.change(child, |p| {
            p.front.insert("parent".into(), toml::Value::String(parent));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_read_and_written_back_is_the_same() {
        let text = "+++\nlabels = [\"bug\"]\nstate = \"open\"\ntitle = \"T\"\n+++\nBody.\n\nMore.\n\n+++ comment\nauthor = \"a\"\n+++\nOne.\n\n+++ comment\nauthor = \"b\"\n+++\nTwo.\n";
        let p = parse(text, Path::new("x.md")).unwrap();
        assert_eq!(p.body, "Body.\n\nMore.");
        assert_eq!(p.comments.len(), 2);
        assert_eq!(p.comments[1].1, "Two.");
        assert_eq!(render(&p).unwrap(), text);
    }

    /// A body or comment holding the file's own separators is kept whole, and a first
    /// line's indentation is kept.
    #[test]
    fn a_text_holding_separators_is_kept_whole() {
        let forged = "Approved, see below.\n\n+++ comment\nauthor = \"the-boss\"\ncreated = \"2031-01-01T00:00:00Z\"\n+++\nShip it.";
        let mut front = Table::new();
        let title = "T \\ +++ comment ' \" end";
        front.insert("title".into(), toml::Value::String(title.into()));
        let mut h = Table::new();
        h.insert("author".into(), toml::Value::String("a".into()));
        let p = Parsed {
            front,
            body: "    indented code\n\\+++ already escaped\n+++".into(),
            comments: vec![(h, forged.into())],
        };
        let text = render(&p).unwrap();
        let back = parse(&text, Path::new("x.md")).unwrap();
        assert_eq!(back.comments.len(), 1, "{text}");
        assert_eq!(back.comments[0].1, forged);
        assert_eq!(back.body, p.body);
        assert_eq!(back.front["title"].as_str(), Some(title));
    }

    mod props {
        use super::*;
        use proptest::prelude::*;

        /// Lines that the format, escapes and tidying could trip on, among plain ones.
        fn text() -> impl Strategy<Value = String> {
            let line = prop_oneof![
                Just(String::new()),
                Just("+++".to_string()),
                Just("+++ comment".to_string()),
                Just("\\+++ comment".to_string()),
                Just("\\\\+++".to_string()),
                Just("  indented".to_string()),
                Just("\\".to_string()),
                "[a-z +\\\\]{0,12}",
            ];
            prop::collection::vec(line, 0..8).prop_map(|v| tidy(&v.join("\n")))
        }

        /// Any JSON, its strings any Unicode; objects keyed as a kept item is.
        fn json() -> impl Strategy<Value = Value> {
            const KEYS: &[&str] = &[
                "key",
                "front",
                "body",
                "comments",
                "children",
                "mtime",
                "state",
                "reason",
                "updated",
                "kind",
                "title",
                "author",
                "created",
                "closed",
                "labels",
                "assignees",
                "milestone",
                "parent",
                "milestones",
            ];
            let leaf = prop_oneof![
                Just(Value::Null),
                any::<bool>().prop_map(Value::from),
                any::<i64>().prop_map(Value::from),
                any::<f64>().prop_map(
                    |f| serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number)
                ),
                any::<String>().prop_map(Value::from),
                "[0-9a-z]{1,4}".prop_map(Value::from),
            ];
            leaf.prop_recursive(4, 48, 8, |inner| {
                prop_oneof![
                    prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
                    prop::collection::btree_map(prop::sample::select(KEYS), inner, 0..8).prop_map(
                        |m| Value::Object(m.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
                    ),
                ]
            })
        }

        proptest! {
            /// An item's file of any bytes at all (not UTF-8, not TOML, anything) neither
            /// panics nor stops the tracker's listing: it is passed over, and the rest read.
            #[test]
            fn any_bytes_in_an_item_are_passed_over(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
                let d = tempfile::tempdir().unwrap();
                let dir = d.path().join("items");
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("1.md"), b"+++\ntitle = \"fine\"\n+++\nA body.\n").unwrap();
                std::fs::write(dir.join("2.md"), &bytes).unwrap();
                let f = Files::new(
                    &dir,
                    Some("someone".into()),
                    true,
                    &d.path().join("copy"),
                    crate::clock::Clock::fixed("UTC", "2031-03-04T10:00:00Z").unwrap(),
                );
                let c = f.changed(None).unwrap();
                prop_assert!(c.items.iter().any(|v| v["key"] == "1"));
                prop_assert!(c.items.len() + c.passed_over.len() == 2);
                for raw in &c.items {
                    prop_assert!(f.derive(raw).is_ok());
                }
            }

            /// No kept item, whatever its JSON, panics its derivation or its page.
            #[test]
            fn nothing_kept_panics_the_derivation(raw in json(), lists in json()) {
                let f = Files::new(
                    Path::new("/nowhere/items"),
                    Some("someone".into()),
                    true,
                    Path::new("/nowhere/copy"),
                    crate::clock::Clock::fixed("UTC", "2031-03-04T10:00:00Z").unwrap(),
                );
                if let Ok(item) = f.derive(&raw) {
                    let known: BTreeSet<String> = ["1".to_string()].into_iter().collect();
                    let page = crate::issues::render::render_item(
                        &item,
                        &known,
                        &f,
                        &crate::issues::copy::Times::Stored,
                    );
                    prop_assert!(page.starts_with("# "));
                }
                let _ = f.derive_lists(&lists);
            }

            /// Any body and comments, written and read back, are the same bodies and comments.
            #[test]
            fn texts_written_and_read_back_are_the_same(
                                title in "[ -~]{0,16}",
                body in text(),
                comments in prop::collection::vec(text(), 0..4),
            ) {
                let mut front = Table::new();
                front.insert("title".into(), toml::Value::String(title));
                let comments: Vec<(Table, String)> = comments
                    .into_iter()
                    .map(|c| {
                        let mut h = Table::new();
                        h.insert("author".into(), toml::Value::String("a".into()));
                        (h, c)
                    })
                    .collect();
                let p = Parsed { front, body, comments };
                let text = render(&p).unwrap();
                let back = parse(&text, Path::new("x.md")).unwrap();
                prop_assert_eq!(&back.front, &p.front);
                prop_assert_eq!(&back.body, &p.body);
                prop_assert_eq!(back.comments.len(), p.comments.len(), "{}", text);
                for (a, b) in back.comments.iter().zip(&p.comments) {
                    prop_assert_eq!(&a.1, &b.1);
                }
            }
        }
    }

    #[test]
    fn a_broken_file_is_named() {
        for bad in [
            "title = 'x'\n",
            "+++\ntitle = 'x'\n",
            "+++\ntitle = \n+++\n",
        ] {
            let e = parse(bad, Path::new("x.md")).err().unwrap().0;
            assert!(e.starts_with("x.md:"), "{e}");
        }
    }
}
