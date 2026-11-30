// SPDX-License-Identifier: MIT OR Apache-2.0
//! The cache over any tracker: `lt issue`, the `issues` feature (on by default). The cache owns
//! the copy, the lock, staleness, the pending queue, stamping and the marks on what is posted,
//! rendering, list, search and SQL; an adapter (`tracker::Tracker`) owns talking to one kind of
//! tracker. Two adapters: `files`, a directory of items in the project, and `github` (its own
//! feature). A build without this feature has the timer and the stamps alone.

pub mod archive;
pub mod cache;
pub mod commands;
pub mod copy;
pub mod doctor;
pub mod files;
pub mod find;
#[cfg(feature = "sql")]
pub mod index;
pub mod model;
pub mod outbox;
pub mod pages;
pub mod render;
#[cfg(feature = "sql")]
pub mod sql;
pub mod tracker;
pub mod writes;
