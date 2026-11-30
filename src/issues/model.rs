// SPDX-License-Identifier: MIT OR Apache-2.0
//! The item as the cache knows it, whatever tracker it came from: the model every adapter
//! derives from what its tracker returned, and everything the cache does reads (rendering,
//! list, search, SQL). What the tracker returned is kept whole beside it, so an adapter
//! improved later derives the model again without fetching.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One issue, pull request, ticket or note.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Item {
    /// Its key in the tracker: `412`, `PROJ-12`, `notes-3`. Letters, digits, `.`, `_`, `-`.
    pub key: String,
    /// Its number, where the tracker numbers its items.
    #[serde(default)]
    pub number: Option<u64>,
    /// `issue`, `pull request`, or the tracker's own word.
    pub kind: String,
    pub title: String,
    /// `open` or `closed`.
    pub state: String,
    /// The tracker's own word for its state: `merged`, `draft`, `closed (not planned)`.
    pub native_state: String,
    #[serde(default)]
    pub author: Option<String>,
    /// Times as RFC 3339 (`2031-03-04T10:00:00Z`).
    #[serde(default)]
    pub created_at: Option<String>,
    pub updated_at: String,
    #[serde(default)]
    pub closed_at: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub assignees: Vec<String>,
    #[serde(default)]
    pub milestone: Option<String>,
    /// The item it is a sub-item of, by key.
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub comments: Vec<Comment>,
    #[serde(default)]
    pub links: Vec<Link>,
    #[serde(default)]
    pub url: Option<String>,
    /// Whatever else the tracker said, as the adapter keeps it. `extra.facts`, a list of
    /// `[name, value]`, is shown in the item's table.
    #[serde(default)]
    pub extra: Value,
}

/// A comment, a review, a commit: anything said on an item, in order.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Comment {
    /// An anchor the tracker's links can point at (`issuecomment-1`).
    #[serde(default)]
    pub id: Option<String>,
    /// `comment`, `review`, `review comment`, `commit`, or the tracker's own word.
    pub kind: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub body: String,
    /// What the tracker says of it beside its body: `approved`, ``on `src/x.rs` line 4``.
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

/// A relation to another item: in this tracker by key, or elsewhere by what to show and where.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Link {
    /// `parent`, `sub-item`, `closes`, `closed by`, `mentioned in`.
    pub kind: String,
    /// The other item's key in this tracker, or empty where it is elsewhere.
    #[serde(default)]
    pub key: String,
    /// How to show it where it is elsewhere (`other/repo#5`).
    #[serde(default)]
    pub display: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

/// The tracker's own lists.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Lists {
    #[serde(default)]
    pub labels: Vec<Label>,
    #[serde(default)]
    pub milestones: Vec<Milestone>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Label {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub color: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Milestone {
    pub title: String,
    /// `open` or `closed`.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub due_on: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

/// What the copy keeps of each item between updates: enough for the indexes, the list, and the
/// other ends of its relations.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Meta {
    #[serde(default)]
    pub number: Option<u64>,
    pub kind: String,
    pub state: String,
    pub native_state: String,
    pub title: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub milestone: Option<String>,
    pub updated_at: String,
    /// The keys of the items it is related to in this tracker.
    #[serde(default)]
    pub rel: Vec<String>,
}

impl Meta {
    pub fn open(&self) -> bool {
        self.state == "open"
    }
}

impl Item {
    pub fn open(&self) -> bool {
        self.state == "open"
    }

    pub fn meta(&self) -> Meta {
        let mut rel: BTreeSet<String> = self
            .links
            .iter()
            .filter(|l| !l.key.is_empty() && l.kind != "mentioned in")
            .map(|l| l.key.clone())
            .collect();
        rel.extend(self.parent.clone());
        rel.remove(&self.key);
        Meta {
            number: self.number,
            kind: self.kind.clone(),
            state: self.state.clone(),
            native_state: self.native_state.clone(),
            title: self.title.clone(),
            labels: self.labels.clone(),
            milestone: self.milestone.clone(),
            updated_at: self.updated_at.clone(),
            rel: rel.into_iter().collect(),
        }
    }
}

/// Whether a key may name a file: letters, digits, `.`, `_` and `-`, not starting with `.`
/// (`name::key_shape`, the shape `Rule::Key` and `Rule::Page` hold).
pub use crate::name::key_shape as key_ok;

/// How an item is named in text: `#412` where it has a number, else its key.
pub fn display(key: &str, number: Option<u64>) -> String {
    number.map_or_else(|| key.to_string(), |n| format!("#{n}"))
}

/// The order keys are listed in: numbered ones by number, then the rest by key.
pub fn order(key: &str) -> (u64, String) {
    (key.parse::<u64>().unwrap_or(u64::MAX), key.to_string())
}
