// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writes that wait: where `[requests] writes = "queue"` (or `on_limit = "queue"` and the
//! tracker asks for fewer calls), a write the tracker cannot take now is kept here and sent
//! later, by the next command that talks to the tracker, by `lt issue sync`, or by `lt issue
//! pending --send`. No daemon sends it.
//!
//! The store is `outbox.json` in the copy's directory, rewritten by rename under
//! `.outbox.lock`. Each entry is one write, numbered in the order it was made; one item's
//! writes go in that order, so a write to an item with an earlier one waiting waits too,
//! though the tracker can be reached. A queued `create` has no number until it is sent: it
//! takes the local key `pending-N`, later writes may name that key, and they are sent to the
//! item's real key once it exists. The store keeps which real key each sent create took (the
//! newest `SENT_KEPT`), so a later command, or another `lt`, that names the local key reaches
//! the item it became. A write refused when it is sent (refused, not found, a
//! duplicate title found again) is dropped, and kept in `refused` until a command has said so
//! once. A write whose placeholders cannot be filled when it is sent (`stamp_at = "send"`)
//! keeps waiting with that error, and is never sent until mended or dropped.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use serde_json::Value;

use super::model::{Comment, Item, Link};
use super::tracker::Edit;
use crate::error::{Error, Result};
use crate::fsutil::{Lock, write_by_rename};

const STORE: &str = "outbox.json";
const LOCK: &str = ".outbox.lock";
/// Held by the one `lt` sending the waiting writes, for the whole of its sending.
const SENDER: &str = ".outbox-sender.lock";

/// One write, as it will be sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Op {
    Comment {
        key: String,
        body: String,
    },
    Create {
        /// `pending-N` until it is sent.
        key: String,
        title: String,
        body: String,
        labels: Vec<String>,
        assignees: Vec<String>,
        milestone: Option<String>,
    },
    Edit {
        key: String,
        change: Edit,
        /// `label` is an edit of labels alone, said as such.
        #[serde(default)]
        label: bool,
    },
    Close {
        key: String,
        reason: String,
    },
    Sub {
        parent: String,
        child: String,
    },
}

impl Op {
    /// The items it touches.
    pub fn keys(&self) -> Vec<&str> {
        match self {
            Op::Comment { key, .. }
            | Op::Create { key, .. }
            | Op::Edit { key, .. }
            | Op::Close { key, .. } => vec![key],
            Op::Sub { parent, child } => vec![parent, child],
        }
    }

    fn keys_mut(&mut self) -> Vec<&mut String> {
        match self {
            Op::Comment { key, .. }
            | Op::Create { key, .. }
            | Op::Edit { key, .. }
            | Op::Close { key, .. } => vec![key],
            Op::Sub { parent, child } => vec![parent, child],
        }
    }

    /// Every text it hands the tracker that is filled from placeholders (the strict check at the
    /// send): a comment, a title, a body, a close's reason; whether each is the body.
    pub fn texts_mut(&mut self) -> Vec<(&mut String, bool)> {
        match self {
            Op::Comment { body, .. } => vec![(body, true)],
            Op::Create { title, body, .. } => vec![(title, false), (body, true)],
            Op::Edit { change, .. } => change
                .title
                .iter_mut()
                .map(|t| (t, false))
                .chain(change.body.iter_mut().map(|b| (b, true)))
                .collect(),
            Op::Close { reason, .. } => vec![(reason, false)],
            Op::Sub { .. } => vec![],
        }
    }

    /// As it would read once filled at its send: each text with its escapes taken out, for
    /// the overlay of what waits.
    #[must_use]
    pub fn unescaped(&self) -> Op {
        let mut op = self.clone();
        for (t, _) in op.texts_mut() {
            *t = unescape(t);
        }
        op
    }

    /// Its body, where it has one to stamp.
    pub fn body_mut(&mut self) -> Option<&mut String> {
        match self {
            Op::Comment { body, .. } | Op::Create { body, .. } => Some(body),
            Op::Edit { change, .. } => change.body.as_mut(),
            _ => None,
        }
    }

    pub fn is_comment(&self) -> bool {
        matches!(self, Op::Comment { .. })
    }

    /// A key as a write's words show it: `#12` for a number, a local or named key as it is.
    pub fn shown_key(k: &str) -> String {
        if k.starts_with("pending-") || !k.chars().all(|c| c.is_ascii_digit()) {
            k.to_string()
        } else {
            format!("#{k}")
        }
    }

    /// In words: `comment on #12`, `create "Title"`.
    pub fn describe(&self) -> String {
        let k = |k: &str| Op::shown_key(k);
        match self {
            Op::Comment { key, .. } => format!("comment on {}", k(key)),
            Op::Create { key, title, .. } => format!("create {} {title:?}", k(key)),
            Op::Edit {
                key, label: true, ..
            } => format!("label {}", k(key)),
            Op::Edit { key, .. } => format!("edit {}", k(key)),
            Op::Close { key, reason } => format!("close {} ({reason})", k(key)),
            Op::Sub { parent, child } => format!("sub-item {} of {}", k(child), k(parent)),
        }
    }

    /// The same write, with the keys `renamed` gives (a queued create's local key, now real).
    pub fn rename(&mut self, renamed: &BTreeMap<String, String>) {
        for key in self.keys_mut() {
            if let Some(real) = renamed.get(key.as_str()) {
                key.clone_from(real);
            }
        }
    }
}

/// A write waiting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Its number, in the order writes were made.
    pub n: u64,
    pub op: Op,
    /// When it was queued (seconds since the epoch, the configured clock).
    pub asked: f64,
    /// How often sending it was tried since, and the last failure.
    #[serde(default)]
    pub tries: u32,
    #[serde(default)]
    pub error: Option<String>,
    /// Whether its body is filled already (`stamp_at = "queue"`), or is filled when sent.
    #[serde(default)]
    pub stamped: bool,
    /// The directory placeholders are filled from (the body file's).
    #[serde(default)]
    pub base: Option<PathBuf>,
    /// A send failed in a way that may have reached the tracker (a timeout, a fault of its
    /// own): it may have been made, so it is not sent again without the person's word
    /// (`lt issue pending --resend N`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub maybe_sent: bool,
    /// The tracker it was queued for (`Tracker::address`). An entry for another than the one
    /// configured now, or with none, is held and never sent.
    #[serde(default, rename = "for")]
    pub made_for: String,
}

/// A queued write the tracker refused when it was sent, kept until said once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Refused {
    pub n: u64,
    pub what: String,
    pub why: String,
}

/// A queued create once sent: the local key it was queued under and the key the tracker gave
/// it, for the tracker it was sent to (`Tracker::address`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sent {
    pub local: String,
    pub real: String,
    #[serde(default, rename = "for")]
    pub made_for: String,
}

/// How many sent creates the store remembers, the oldest let go first: a local key is named
/// again soon after its create is sent, by the agent that queued it, or not at all.
pub const SENT_KEPT: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub next: u64,
    #[serde(default)]
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub refused: Vec<Refused>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sent: Vec<Sent>,
}

/// What became of a write to be queued, decided again under the store's lock (`Store::queue`).
#[derive(Debug, PartialEq)]
pub enum Queue {
    /// Queued, with its number.
    Queued(u64),
    /// It names a local key that no queued create holds and no sent one is remembered by.
    Unmade(String),
    /// It was to wait only behind earlier writes to its item, and none waits now (a drain sent
    /// them meanwhile): not queued, to be sent instead.
    Free,
}

impl Store {
    /// The entries waiting that touch any of these keys.
    pub fn touching(&self, keys: &[&str]) -> Vec<&Entry> {
        self.entries
            .iter()
            .filter(|e| e.op.keys().iter().any(|k| keys.contains(k)))
            .collect()
    }

    /// A write added at the end, numbered; a create given its local key. Its number.
    pub fn push(&mut self, mut op: Op, asked: f64, stamped: bool, base: Option<PathBuf>) -> u64 {
        self.next = self
            .next
            .max(self.entries.iter().map(|e| e.n).max().unwrap_or(0))
            + 1;
        let n = self.next;
        if let Op::Create { key, .. } = &mut op {
            *key = format!("pending-{n}");
            // A store begun again numbers afresh: a key it gives again is the new create's.
            let local = key.clone();
            self.sent.retain(|s| s.local != local);
        }
        self.entries.push(Entry {
            n,
            op,
            asked,
            tries: 0,
            error: None,
            stamped,
            base,
            maybe_sent: false,
            made_for: String::new(),
        });
        n
    }

    /// The real key of each create sent to the tracker at `address`, by its local key; a local
    /// key a queued create holds (a store begun again) is not among them.
    pub fn sent_keys(&self, address: &str) -> BTreeMap<String, String> {
        let queued: BTreeSet<&str> = self
            .entries
            .iter()
            .filter_map(|e| match &e.op {
                Op::Create { key, .. } => Some(key.as_str()),
                _ => None,
            })
            .collect();
        self.sent
            .iter()
            .filter(|s| s.made_for == address && !queued.contains(s.local.as_str()))
            .map(|s| (s.local.clone(), s.real.clone()))
            .collect()
    }

    /// A create sent: its local key and the key the tracker at `address` gave it, kept for a
    /// later write that names the local key; the newest `SENT_KEPT` kept.
    pub fn record_sent(&mut self, local: &str, real: &str, address: &str) {
        self.sent.retain(|s| s.local != local);
        self.sent.push(Sent {
            local: local.to_string(),
            real: real.to_string(),
            made_for: address.to_string(),
        });
        let over = self.sent.len().saturating_sub(SENT_KEPT);
        self.sent.drain(..over);
    }

    /// A write queued for the tracker at `address`, decided again here, under the store's lock,
    /// whatever was read before it: its keys renamed where a create was sent meanwhile; refused
    /// where a local key is left that no queued create holds; given back to be sent (`Free`)
    /// where it was to wait only behind earlier writes (`behind`) and none of this tracker's
    /// waits now. Otherwise pushed, marked as this tracker's.
    pub fn queue(
        &mut self,
        mut op: Op,
        behind: bool,
        address: &str,
        asked: f64,
        stamped: bool,
        base: Option<PathBuf>,
    ) -> Queue {
        op.rename(&self.sent_keys(address));
        let keys = op.keys();
        let ours = |e: &&Entry| e.made_for.is_empty() || queued_elsewhere(e, address).is_none();
        if let Some(k) = keys
            .iter()
            .find(|k| k.starts_with("pending-") && !self.touching(&[k]).iter().any(ours))
        {
            return Queue::Unmade((*k).to_string());
        }
        let earlier = self.touching(&keys).iter().any(ours);
        if behind && !earlier {
            return Queue::Free;
        }
        let n = self.push(op, asked, stamped, base);
        if let Some(e) = self.entries.iter_mut().find(|e| e.n == n) {
            e.made_for = address.to_string();
        }
        Queue::Queued(n)
    }

    /// A queued create the person found made as `real` at the tracker at `address` (one held as
    /// "may have been posted", say): taken out and kept as sent, as a drain's send is, and every
    /// write queued for its local key renamed to `real`, to be sent there; nothing dropped. What
    /// was done, in words; refused, changing nothing, where `n` is no queued create, `real` is
    /// itself a local key, or another create's already, or the create was queued for another
    /// tracker than this one (or before lt kept which).
    pub fn made(&mut self, n: u64, real: &str, address: &str) -> Result<Vec<String>> {
        let Some(i) = self.entries.iter().position(|e| e.n == n) else {
            return Err(Error(format!(
                "no write waits as {n} (`lt issue pending` lists what waits)"
            )));
        };
        let Op::Create { key, .. } = &self.entries[i].op else {
            return Err(Error(format!(
                "{} (queued as {n}) is no create: --made says which key a create was made as; a write found made is taken out with --drop {n}",
                self.entries[i].op.describe()
            )));
        };
        let local = key.clone();
        // A create held for another tracker: KEY would be recorded as this one's, and a later
        // write naming its local key sent to KEY here.
        if let Some(why) = queued_elsewhere(&self.entries[i], address) {
            let how = if self.entries[i].made_for.is_empty() {
                format!(
                    "lt cannot tell it was this tracker's: if it was made, --drop {n} (the writes queued for it go with it); if it was not, --resend {n} --to '{address}' sends it here"
                )
            } else {
                format!("with that tracker configured again, --made there; or --drop {n}")
            };
            return Err(Error(format!(
                "{local} (queued as {n}) {why}: --made records a create only at the tracker it was queued for, and nothing changed ({how})"
            )));
        }
        if real.starts_with("pending-") {
            return Err(Error(format!(
                "{real} is a local key, which the tracker never gives: name the key the item was made as"
            )));
        }
        if let Some(other) = self
            .sent
            .iter()
            .find(|s| s.real == real && s.made_for == address && s.local != local)
        {
            return Err(Error(format!(
                "{real} is another create's already ({} was sent as it): nothing changed",
                other.local
            )));
        }
        let gone = self.entries.remove(i);
        self.record_sent(&local, real, address);
        let renamed = BTreeMap::from([(local.clone(), real.to_string())]);
        let mut said = vec![format!(
            "{local} was made as {}: {} (queued as {n}) kept as sent",
            Op::shown_key(real),
            gone.op.describe()
        )];
        for e in &mut self.entries {
            if e.op.keys().contains(&local.as_str()) {
                e.op.rename(&renamed);
                said.push(format!(
                    "{} (queued as {}) goes to it when sent",
                    e.op.describe(),
                    e.n
                ));
            }
        }
        Ok(said)
    }

    /// Entry `n` taken out, with every later write to the item a dropped create would have
    /// made (it will never exist); what was taken, in words.
    pub fn drop_entry(&mut self, n: u64) -> Vec<String> {
        let Some(i) = self.entries.iter().position(|e| e.n == n) else {
            return vec![];
        };
        let gone = self.entries.remove(i);
        let mut said = vec![format!("{} (queued as {n})", gone.op.describe())];
        if let Op::Create { key, .. } = &gone.op {
            let key = key.clone();
            self.entries.retain(|e| {
                let keep = !e.op.keys().contains(&key.as_str());
                if !keep {
                    said.push(format!(
                        "{} (queued as {}: it names the create dropped, and goes with it)",
                        e.op.describe(),
                        e.n
                    ));
                }
                keep
            });
        }
        said
    }
}

/// The store of a copy's waiting writes.
pub struct Outbox {
    dir: PathBuf,
}

impl Outbox {
    pub fn new(copy: &Path) -> Outbox {
        Outbox {
            dir: copy.to_path_buf(),
        }
    }

    /// What waits now. A store that cannot be read is said, never taken for empty.
    pub fn read(&self) -> Result<Store> {
        let p = self.dir.join(STORE);
        match std::fs::read_to_string(&p) {
            Ok(s) => serde_json::from_str(&s).map_err(|e| {
                Error(format!(
                    "{}: not a store of waiting writes ({e}); nothing in it was sent or dropped",
                    p.display()
                ))
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
            Err(e) => Err(crate::error::io(&p, &e)),
        }
    }

    pub fn write(&self, s: &Store) -> Result<()> {
        let text = serde_json::to_string_pretty(s).map_err(|e| Error(e.to_string()))?;
        write_by_rename(&self.dir.join(STORE), text.as_bytes())
    }

    /// The store's lock: waited on up to `wait`; None where another holds it.
    pub fn lock(&self, wait: Duration) -> Result<Option<Lock>> {
        Lock::take(&self.dir.join(LOCK), wait)
    }

    /// The sender's lock, held while waiting writes are sent (the store's lock is taken only
    /// to read and write it): waited on up to `wait`; None where another sends.
    pub fn sender(&self, wait: Duration) -> Result<Option<Lock>> {
        Lock::take(&self.dir.join(SENDER), wait)
    }

    /// Change the store under its lock; what `f` returns.
    pub fn change<T>(&self, f: impl FnOnce(&mut Store) -> T) -> Result<T> {
        let Some(_lock) = self.lock(Duration::from_secs(30))? else {
            return Err(Error(
                "the store of waiting writes is busy (another lt is sending them): try again"
                    .into(),
            ));
        };
        let mut s = self.read()?;
        let out = f(&mut s);
        self.write(&s)?;
        Ok(out)
    }
}

// ---------------------------------------------------------------- what a read shows

/// How a comment laid over an item is marked: never a tracker's own note.
const NOT_SENT: &str = "not yet sent (queued as ";

/// Whether an item rests on a write not yet sent (laid over it at read; never on disk).
/// Why an entry is not this tracker's to send (`address`), in words; None where it is.
pub fn queued_elsewhere(e: &Entry, address: &str) -> Option<String> {
    if e.made_for == address {
        None
    } else if e.made_for.is_empty() {
        Some("was queued before lt kept which tracker a write is for".into())
    } else {
        Some(format!(
            "was queued for {}, not {address} (the tracker configured now)",
            e.made_for
        ))
    }
}

/// Whether what the person typed names this tracker's address: as `lt issue pending` shows
/// it, its words' spacing and (for GitHub, whose names are not case-sensitive) case aside.
pub fn names_address(named: &str, address: &str) -> bool {
    let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let named = words(named);
    named == address || (address.starts_with("github ") && named.to_lowercase() == address)
}

/// A text kept to be filled again at its send, as it reads now: every `{{` escaped, so the
/// strict fill at the send gives it back whole (`stamp::fill`'s escape, `\{{` for `{{`).
pub fn escape(text: &str) -> String {
    text.replace("{{", "\\{{")
}

/// A kept text as it would go: its escapes taken out (the inverse of `escape`).
pub fn unescape(text: &str) -> String {
    text.replace("\\{{", "{{")
}

pub fn is_pending(item: &Item) -> bool {
    item.extra.get("pending").is_some_and(|v| !v.is_null())
}

/// Whether a comment is one not yet sent.
pub fn is_pending_comment(c: &Comment) -> bool {
    c.note.as_deref().is_some_and(|n| n.starts_with(NOT_SENT))
}

fn iso(epoch: f64) -> Option<String> {
    let micros = (epoch * 1e6).round() as i64;
    jiff::Timestamp::from_microsecond(micros)
        .ok()
        .map(|t| t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
}

/// The writes waiting for this item laid over it in the order they were made, as if made,
/// each marked as not yet sent; what was laid, in words. Nothing of it is written anywhere.
pub fn lay(item: &mut Item, entries: &[Entry]) -> Vec<String> {
    let mut said = vec![];
    for e in entries
        .iter()
        .filter(|e| e.op.keys().contains(&item.key.as_str()))
    {
        let mark = format!("{NOT_SENT}{})", e.n);
        let e = &Entry {
            op: e.op.unescaped(),
            ..e.clone()
        };
        match &e.op {
            Op::Comment { body, .. } => item.comments.push(Comment {
                kind: "comment".into(),
                author: Some("you".into()),
                created_at: iso(e.asked),
                body: body.clone(),
                note: Some(mark.clone()),
                ..Comment::default()
            }),
            Op::Edit { change, .. } => {
                if let Some(t) = &change.title {
                    item.title.clone_from(t);
                }
                if let Some(b) = &change.body {
                    item.body.clone_from(b);
                }
                for l in &change.add_labels {
                    if !item.labels.contains(l) {
                        item.labels.push(l.clone());
                    }
                }
                item.labels.retain(|l| !change.remove_labels.contains(l));
                for a in &change.add_assignees {
                    if !item.assignees.contains(a) {
                        item.assignees.push(a.clone());
                    }
                }
                item.assignees
                    .retain(|a| !change.remove_assignees.contains(a));
                if let Some(m) = &change.milestone {
                    item.milestone = Some(m.clone()).filter(|m| !m.is_empty());
                }
            }
            Op::Close { reason, .. } => {
                item.state = "closed".into();
                item.native_state = if reason == "completed" {
                    "closed".into()
                } else {
                    format!("closed ({reason})")
                };
            }
            Op::Sub { parent, child } => {
                if item.key == *child {
                    item.parent = Some(parent.clone());
                } else if !item
                    .links
                    .iter()
                    .any(|l| l.kind == "sub-item" && l.key == *child)
                {
                    item.links.push(Link {
                        kind: "sub-item".into(),
                        key: child.clone(),
                        ..Link::default()
                    });
                }
            }
            Op::Create { .. } => {}
        }
        said.push(format!("{} (queued as {})", e.op.describe(), e.n));
    }
    if !said.is_empty() {
        if !item.extra.is_object() {
            item.extra = serde_json::json!({});
        }
        item.extra["pending"] = Value::from(said.clone());
    }
    said
}

/// Each create waiting, as the item it would make (under its local key, with no number), and
/// the writes after it laid over it.
pub fn created(entries: &[Entry]) -> Vec<Item> {
    let mut out = vec![];
    let entries: Vec<Entry> = entries
        .iter()
        .map(|e| Entry {
            op: e.op.unescaped(),
            ..e.clone()
        })
        .collect();
    let entries = entries.as_slice();
    for e in entries {
        if let Op::Create {
            key,
            title,
            body,
            labels,
            assignees,
            milestone,
        } = &e.op
        {
            let mut item = Item {
                key: key.clone(),
                kind: "issue".into(),
                title: title.clone(),
                state: "open".into(),
                native_state: "open (not yet sent)".into(),
                author: Some("you".into()),
                created_at: iso(e.asked),
                updated_at: iso(e.asked).unwrap_or_default(),
                labels: labels.clone(),
                assignees: assignees.clone(),
                milestone: milestone.clone(),
                body: body.clone(),
                ..Item::default()
            };
            // Its own create is among the writes laid, so it is said with them.
            lay(&mut item, entries);
            out.push(item);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(key: &str) -> Op {
        Op::Comment {
            key: key.into(),
            body: "b".into(),
        }
    }

    #[test]
    fn a_tracker_is_named_by_its_address_alone() {
        let gh = "github https://github.com/owner/name";
        assert!(names_address(gh, gh));
        assert!(names_address(
            "  github   https://github.com/Owner/Name ",
            gh
        ));
        assert!(!names_address("github https://github.com/owner/other", gh));
        assert!(!names_address("owner/name", gh));
        let files = "files /work/Notes";
        assert!(names_address("files /work/Notes", files));
        assert!(
            !names_address("files /work/notes", files),
            "a path keeps its case"
        );
    }

    fn create() -> Op {
        Op::Create {
            key: String::new(),
            title: "T".into(),
            body: "b".into(),
            labels: vec![],
            assignees: vec![],
            milestone: None,
        }
    }

    #[test]
    fn a_create_takes_a_local_key_and_dropping_it_drops_what_names_it() {
        let mut s = Store::default();
        let n = s.push(create(), 0.0, true, None);
        assert_eq!(s.entries[0].op.keys(), ["pending-1"]);
        s.push(comment("pending-1"), 0.0, true, None);
        s.push(comment("7"), 0.0, true, None);
        assert_eq!(s.touching(&["pending-1"]).len(), 2);
        let said = s.drop_entry(n);
        assert_eq!(said.len(), 2, "{said:?}");
        assert_eq!(s.entries.len(), 1);
        assert_eq!(s.entries[0].op.describe(), "comment on #7");
        // Numbers are never used twice.
        assert_eq!(s.push(comment("7"), 0.0, true, None), 4);
    }

    /// The race of a write and another `lt`'s drain, its steps ordered by hand: one `lt` reads the store (a create waits, so its
    /// write is to wait behind it), another's drain sends the create, and then the first queues
    /// its write. Decided again under the lock, the write is given back to be sent to the real
    /// key, or queued under it; never left under a local key no create holds.
    #[test]
    fn a_write_decided_before_another_drain_sent_its_create_reaches_the_real_key() {
        let here = "files /work/notes";
        let mut s = Store::default();
        s.queue(create(), false, here, 0.0, true, None);
        assert_eq!(s.entries[0].op.keys(), ["pending-1"]);
        // The first `lt`, without the lock: an earlier write waits.
        let read = s.clone();
        assert_eq!(read.touching(&["pending-1"]).len(), 1);
        // The other's drain, under the lock: the create sent, and kept as sent.
        s.entries.remove(0);
        s.record_sent("pending-1", "5", here);
        // The first again, under the lock: nothing waits now, so it is sent instead.
        assert_eq!(
            s.queue(comment("pending-1"), true, here, 0.0, true, None),
            Queue::Free
        );
        assert_eq!(s.entries.len(), 0);
        // Where it waits for a reason of its own (the tracker away), under the real key.
        assert_eq!(
            s.queue(comment("pending-1"), false, here, 0.0, true, None),
            Queue::Queued(2)
        );
        assert_eq!(s.entries[0].op.keys(), ["5"]);
        // A local key no create holds, or one another tracker's create was sent as, is refused.
        assert_eq!(
            s.queue(comment("pending-9"), false, here, 0.0, true, None),
            Queue::Unmade("pending-9".into())
        );
        s.record_sent("pending-7", "8", "files /work/other");
        assert_eq!(
            s.queue(comment("pending-7"), false, here, 0.0, true, None),
            Queue::Unmade("pending-7".into())
        );
    }

    #[test]
    fn the_sent_keys_are_bounded_and_a_key_given_again_is_the_new_creates() {
        let here = "files /work/notes";
        let mut s = Store::default();
        for i in 0..SENT_KEPT + 5 {
            s.record_sent(&format!("pending-{i}"), &i.to_string(), here);
        }
        assert_eq!(s.sent.len(), SENT_KEPT);
        let keys = s.sent_keys(here);
        assert!(!keys.contains_key("pending-4"), "the oldest let go");
        assert_eq!(keys["pending-5"], "5");
        // A store begun again numbers from 1: its new create holds the key, not the old one.
        let mut s = Store::default();
        s.record_sent("pending-1", "5", here);
        s.queue(create(), false, here, 0.0, true, None);
        assert_eq!(s.sent_keys(here).get("pending-1"), None);
        assert_eq!(s.sent.len(), 0);
    }

    #[test]
    fn a_rename_reaches_every_key() {
        let mut op = Op::Sub {
            parent: "pending-2".into(),
            child: "9".into(),
        };
        op.rename(&BTreeMap::from([("pending-2".into(), "12".into())]));
        assert_eq!(op.keys(), ["12", "9"]);
        assert_eq!(op.describe(), "sub-item #9 of #12");
    }

    #[test]
    fn the_store_round_trips_and_a_torn_one_is_said() {
        let d = tempfile::tempdir().unwrap();
        let o = Outbox::new(d.path());
        assert_eq!(o.read().unwrap(), Store::default());
        o.change(|s| s.push(comment("1"), 5.0, false, None))
            .unwrap();
        let s = o.read().unwrap();
        assert_eq!(s.entries.len(), 1);
        assert!(!s.entries[0].stamped);
        std::fs::write(d.path().join(STORE), "{not json").unwrap();
        assert!(o.read().unwrap_err().0.contains("nothing in it was sent"));
    }
}
