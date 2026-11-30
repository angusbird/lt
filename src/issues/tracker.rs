// SPDX-License-Identifier: MIT OR Apache-2.0
//! The line between the cache and a tracker. The cache owns the copy, the lock, staleness,
//! the pending queue, stamping and the marks on what is posted, rendering, list, search and
//! SQL; an adapter owns talking to one kind of tracker, and deriving the model from what it
//! says.
//!
//! A write returns nothing but whether it was made: the cache then fetches what it touched
//! through the same door as any refresh, so an adapter can never hand back an item older than
//! the tracker's, and a refresh that cannot be made is queued the one way. Credentials are
//! never linear-time's: an adapter uses its tracker's own tool or an environment variable it
//! names.
//!
//! A third way in, designed and not yet built: an adapter that is a separate program,
//! `lt-tracker-KIND` on `PATH`, speaking this trait as one JSON request a line on its standard
//! input and one answer a line on its standard output (`{"op": "fetch", "keys": [...]}` →
//! `{"ok": [...]}` or `{"error": "..."}`), so a tracker can be added without a change here.

use std::collections::BTreeSet;

use serde_json::Value;

use super::model::{Item, Lists};
use crate::error::Result;

/// What a tracker can do. A write it cannot do is refused by the cache before anything is sent.
#[derive(Clone, Copy, Debug)]
#[allow(clippy::struct_excessive_bools)] // each is one capability, as the tracker has it or not
pub struct Capabilities {
    pub comment: bool,
    pub create: bool,
    pub edit: bool,
    pub label: bool,
    pub close: bool,
    /// Closing with a reason other than "completed".
    pub close_reason: bool,
    pub sub_items: bool,
    pub milestones: bool,
}

impl Capabilities {
    pub const ALL: Capabilities = Capabilities {
        comment: true,
        create: true,
        edit: true,
        label: true,
        close: true,
        close_reason: true,
        sub_items: true,
        milestones: true,
    };
    pub const NONE: Capabilities = Capabilities {
        comment: false,
        create: false,
        edit: false,
        label: false,
        close: false,
        close_reason: false,
        sub_items: false,
        milestones: false,
    };
}

/// What the tracker returned since a time: the items, and the time to ask from next.
pub struct Changed {
    pub items: Vec<Value>,
    pub since: Option<String>,
    /// Items the tracker holds but could not be read now (a files tracker's file that does
    /// not parse): not gone from it, so a full update keeps their last copy.
    pub passed_over: BTreeSet<String>,
}

/// A new item.
pub struct New<'a> {
    pub title: &'a str,
    pub body: &'a str,
    pub labels: &'a [String],
    pub assignees: &'a [String],
    pub milestone: Option<&'a str>,
}

/// A change to an item; what is None or empty is left as it is.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Edit {
    pub title: Option<String>,
    pub body: Option<String>,
    pub add_labels: Vec<String>,
    pub remove_labels: Vec<String>,
    pub add_assignees: Vec<String>,
    pub remove_assignees: Vec<String>,
    pub milestone: Option<String>,
}

pub trait Tracker {
    /// The kind of tracker (`github`, `files`) and the version of its derivation: a copy
    /// derived by another is derived again from what it kept, without fetching.
    fn derived_by(&self) -> String;
    /// The tracker in words, for the copy's README: `someone/thing on GitHub`.
    fn describe(&self) -> String;
    /// Which tracker this is, as kept on its copy and on each write queued for it: its
    /// kind and its address. A copy or a write made for another address is never taken for
    /// this one's.
    fn address(&self) -> String;
    /// Its site's name, for "on GitHub" beside a link (None where items have no address).
    fn site(&self) -> Option<&str> {
        None
    }
    fn capabilities(&self) -> Capabilities;
    /// The most it can be asked for: items a call, calls at once (`[requests]` is clamped to it).
    fn limits(&self) -> crate::requests::Limits {
        crate::requests::Limits {
            batch: 1,
            at_once: 1,
        }
    }
    /// How a failed call failed: whether waiting may mend it, or the tracker asks for fewer.
    fn failure(&self, _err: &str) -> crate::requests::Failure {
        crate::requests::Failure::Lasting
    }
    /// Everything changed since `since` (everything, where None). Called with None, what it
    /// returns (with what it passed over) is the whole tracker: a full update removes the rest.
    fn changed(&self, since: Option<&str>) -> Result<Changed>;
    /// These items as they stand. An error where any is missing, so nothing partial is kept.
    fn fetch(&self, keys: &BTreeSet<String>) -> Result<Vec<Value>>;
    /// The tracker's own lists (labels, milestones), as it returned them.
    fn lists(&self) -> Result<Value>;
    fn derive(&self, raw: &Value) -> Result<Item>;
    fn derive_lists(&self, raw: &Value) -> Lists;
    /// Other items of this tracker an item's text mentions, whose copies gain a reference.
    fn mentions(&self, _item: &Item) -> BTreeSet<String> {
        BTreeSet::new()
    }
    /// A text with the tracker's references to items in the copy made links to their files.
    fn local_text(&self, text: &str, _known: &BTreeSet<String>) -> String {
        text.to_string()
    }
    /// The open items' keys and titles, read from the tracker, for refusing a duplicate.
    fn open_titles(&self) -> Result<Vec<(String, String)>>;
    fn comment(&self, key: &str, body: &str) -> Result<()>;
    /// The new item's key.
    fn create(&self, new: &New) -> Result<String>;
    fn edit(&self, key: &str, edit: &Edit) -> Result<()>;
    fn close(&self, key: &str, reason: &str) -> Result<()>;
    fn sub(&self, parent: &str, child: &str) -> Result<()>;
}
