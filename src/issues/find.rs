// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt issue list` and `lt issue search`: the copy's items, filtered, read from the copy's
//! models with no call to the tracker.

use crate::term::visible;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use regex::{Regex, RegexBuilder};

use super::copy::{Times, item, read_state};
use super::model::{Item, Meta, display};
use super::render::short_kind;
use crate::bail;
use crate::cli::Filters;
use crate::error::{Error, Result};

/// The text of an item that a search reads: title, body, and every comment and review.
struct Parts {
    title: String,
    body: String,
    comments: String,
}

/// What a read shows of writes not yet sent: items with them laid over (pending creates
/// among them, under their local keys), and for `marked`, how many wait on each item.
#[derive(Default)]
pub struct Laid {
    pub items: BTreeMap<String, Item>,
    pub marked: BTreeMap<String, usize>,
}

impl Laid {
    /// Every item to read, in the copy's order and the pending creates after, each with the
    /// meta a read shows.
    fn rows(&self, state: &super::copy::State) -> Vec<(String, Meta)> {
        let mut out: Vec<(String, Meta)> = state
            .ordered()
            .into_iter()
            .map(|(k, m)| {
                let m = self.items.get(k).map_or_else(|| m.clone(), Item::meta);
                (k.clone(), m)
            })
            .collect();
        for (k, i) in &self.items {
            if !state.items.contains_key(k) {
                out.push((k.clone(), i.meta()));
            }
        }
        out
    }

    fn mark(&self, key: &str) -> String {
        if let Some(i) = self.items.get(key) {
            let n = i
                .extra
                .get("pending")
                .and_then(serde_json::Value::as_array)
                .map_or(0, Vec::len);
            format!("   [not yet sent: {n} write(s) shown as made]")
        } else if let Some(n) = self.marked.get(key) {
            format!("   [{n} write(s) waiting to be sent]")
        } else {
            String::new()
        }
    }
}

/// An item's texts; None where the copy cannot read it (an archive damaged or gone).
fn parts(dir: &Path, key: &str, meta: &Meta, laid: &Laid) -> Option<Parts> {
    let it = match laid.items.get(key) {
        Some(it) => it.clone(),
        None => item(dir, key)?,
    };
    Some(Parts {
        title: meta.title.clone(),
        body: it.body,
        comments: it
            .comments
            .iter()
            .map(|c| c.body.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    })
}

fn keep(m: &Meta, f: &Filters, list_alone: bool, times: &Times) -> bool {
    let open = m.open();
    let want_open = f.open || (list_alone && !f.closed);
    if (want_open && !open) || (f.closed && open) {
        return false;
    }
    if (f.issues && m.kind != "issue") || (f.prs && m.kind != "pull request") {
        return false;
    }
    let labels: Vec<String> = m.labels.iter().map(|l| l.to_lowercase()).collect();
    let holds = |want: &str| labels.iter().any(|l| l.contains(&want.to_lowercase()));
    if !f.label.iter().all(|w| holds(w)) || f.no_label.iter().any(|w| holds(w)) {
        return false;
    }
    if let Some(ms) = &f.milestone
        && !m
            .milestone
            .as_deref()
            .is_some_and(|t| t.to_lowercase().contains(&ms.to_lowercase()))
    {
        return false;
    }
    if let Some(since) = &f.since
        && times.day(&m.updated_at) < *since
    {
        return false;
    }
    true
}

fn line(key: &str, m: &Meta, with_labels: bool) -> String {
    let kind = short_kind(&m.kind);
    let labels = if with_labels && !m.labels.is_empty() {
        format!("   ({})", m.labels.join(", "))
    } else {
        String::new()
    };
    format!(
        "{} {kind}[{}] {}{labels}",
        display(key, m.number),
        m.native_state,
        m.title
    )
}

/// `list`: a line each, newest first; open ones alone unless `--closed` or `--all` is given.
pub fn list(dir: &Path, f: &Filters, times: &Times, laid: &Laid) -> Result<usize> {
    let Some(state) = read_state(dir) else {
        bail!("the copy is empty: `lt issue sync` makes it")
    };
    let alone = !f.open && !f.closed && !f.all;
    let mut shown = 0;
    for (key, m) in laid.rows(&state).iter().rev() {
        if keep(m, f, alone, times) {
            println!("{}{}", visible(&line(key, m, true)), laid.mark(key));
            shown += 1;
            if f.limit.is_some_and(|l| shown >= l) {
                break;
            }
        }
    }
    Ok(shown)
}

/// `search`: those holding every word (without regard to case) or matching every `/regex/`,
/// in the part asked for, each with the lines that matched and `context` lines about them.
#[allow(clippy::too_many_arguments)] // the command's own arguments, and what reads show
pub fn search(
    dir: &Path,
    words: &[String],
    f: &Filters,
    within: &str,
    context: usize,
    titles: bool,
    times: &Times,
    laid: &Laid,
    skip: &BTreeSet<String>,
) -> Result<(usize, usize, usize)> {
    let Some(state) = read_state(dir) else {
        bail!("the copy is empty: `lt issue sync` makes it")
    };
    let tests: Vec<Regex> = words
        .iter()
        .map(|w| {
            let pattern = if w.len() > 2 && w.starts_with('/') && w.ends_with('/') {
                w[1..w.len() - 1].to_string()
            } else {
                regex::escape(w)
            };
            RegexBuilder::new(&pattern)
                .case_insensitive(true)
                .build()
                .map_err(|e| Error(format!("{w:?} is not a regular expression: {e}")))
        })
        .collect::<Result<_>>()?;
    let (mut shown, mut skipped, mut unread) = (0, 0, 0);
    for (key, m) in laid.rows(&state).iter().rev() {
        if !keep(m, f, false, times) {
            continue;
        }
        if skip.contains(key) {
            skipped += 1;
            continue;
        }
        let Some(p) = parts(dir, key, m, laid) else {
            unread += 1;
            continue;
        };
        let hay = match within {
            "title" => p.title,
            "body" => p.body,
            "comments" => p.comments,
            _ => [p.title, p.body, p.comments].join("\n"),
        };
        if !tests.iter().all(|t| t.is_match(&hay)) {
            continue;
        }
        println!("{}{}", visible(&line(key, m, false)), laid.mark(key));
        if !titles {
            let lines: Vec<&str> = hay.lines().collect();
            let hits: Vec<usize> = (0..lines.len())
                .filter(|i| tests.iter().any(|t| t.is_match(lines[*i])))
                .collect();
            for i in hits.iter().take(6) {
                let from = i.saturating_sub(context);
                let to = i.saturating_add(context).saturating_add(1).min(lines.len());
                for l in &lines[from..to] {
                    let l: String = l.trim().chars().take(220).collect();
                    println!("    {}", visible(&l));
                }
            }
            if hits.len() > 6 {
                println!(
                    "    … {} more matching lines (lt issue view {key})",
                    hits.len() - 6
                );
            }
        }
        shown += 1;
        if f.limit.is_some_and(|l| shown >= l) {
            break;
        }
    }
    Ok((shown, skipped, unread))
}
