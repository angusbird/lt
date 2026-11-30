// SPDX-License-Identifier: MIT OR Apache-2.0
//! The copy's markdown, rendered from its model: each item's page, linked to the others and to the tracker, and the indexes.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::copy::Times;
use super::model::{Item, Lists, Meta, display, order};
use super::tracker::Tracker;
use crate::name::CopyFile;

// ---------------------------------------------------------------------- rendering

pub fn esc_cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

/// The anchor a heading's text gets.
pub fn anchor(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-' || *c == ' ')
        .collect::<String>()
        .replace(' ', "-")
}

fn label_link(l: &str) -> String {
    format!("[{}](labels.md#{})", esc_cell(l), anchor(l))
}

fn number_of(key: &str) -> Option<u64> {
    key.parse().ok()
}

fn link_to(key: &str, known: &BTreeSet<String>) -> String {
    let shown = display(key, number_of(key));
    if known.contains(key) {
        format!("[{shown}]({key}.md)")
    } else {
        shown
    }
}

fn kind_title(kind: &str) -> String {
    let mut c = kind.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// A kind's section heading: `comment` gives Comments, `review comment` Review comments.
pub(super) fn section(kind: &str) -> String {
    format!("{}s", kind_title(kind))
}

/// One item as markdown, from its model, its times shown as `times` says.
#[expect(
    clippy::too_many_lines,
    reason = "one stanza a section of an item's page, in the order the page reads"
)]
pub fn render_item(
    item: &Item,
    known: &BTreeSet<String>,
    t: &dyn Tracker,
    times: &Times,
) -> String {
    let shown = display(&item.key, item.number);
    let kind = kind_title(&item.kind);
    let mut l: Vec<String> = vec![format!("# {shown}: {}", item.title), String::new()];
    if let Some(url) = &item.url {
        l.push(format!(
            "[{kind} {shown} on {}]({url})",
            t.site().unwrap_or("the tracker")
        ));
        l.push(String::new());
    }
    l.extend([
        "| | |".to_string(),
        "|---|---|".into(),
        format!("| Kind | {kind} |"),
        format!("| State | {} |", item.native_state),
    ]);
    for f in item
        .extra
        .get("facts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let (Some(k), Some(v)) = (
            f.get(0).and_then(Value::as_str),
            f.get(1).and_then(Value::as_str),
        ) {
            l.push(format!("| {} | {} |", esc_cell(k), times.within(v)));
        }
    }
    let or_none = |v: &[String]| {
        if v.is_empty() {
            "none".to_string()
        } else {
            v.join(", ")
        }
    };
    l.push(format!(
        "| Author | {} |",
        item.author.as_deref().unwrap_or("unknown")
    ));
    if let Some(c) = &item.created_at {
        l.push(format!("| Opened | {} |", times.show(c)));
    }
    if let Some(c) = &item.closed_at {
        l.push(format!("| Closed | {} |", times.show(c)));
    }
    l.push(format!("| Updated | {} |", times.show(&item.updated_at)));
    let labels: Vec<String> = item.labels.iter().map(|x| label_link(x)).collect();
    l.push(format!("| Labels | {} |", or_none(&labels)));
    l.push(format!(
        "| Milestone | {} |",
        item.milestone.as_ref().map_or_else(
            || "none".into(),
            |m| format!("[{}](milestones.md#{})", esc_cell(m), anchor(m))
        )
    ));
    l.push(format!("| Assignees | {} |", or_none(&item.assignees)));
    l.push(String::new());

    // Relations, grouped by kind in the order the model gives them.
    let mut rel: Vec<String> = vec![];
    if let Some(p) = &item.parent {
        rel.push(format!("- Parent: {}", link_to(p, known)));
    }
    let mut kinds: Vec<&str> = vec![];
    for link in &item.links {
        if link.kind != "parent" && !kinds.contains(&link.kind.as_str()) {
            kinds.push(&link.kind);
        }
    }
    for k in kinds {
        let mut these: Vec<&super::model::Link> =
            item.links.iter().filter(|x| x.kind == k).collect();
        these.sort_by_key(|x| (x.key.is_empty(), order(&x.key), x.display.clone()));
        let words: Vec<String> = these
            .iter()
            .map(|x| {
                if x.key.is_empty() {
                    let d = x.display.clone().unwrap_or_default();
                    x.url.as_ref().map_or(d.clone(), |u| format!("[{d}]({u})"))
                } else {
                    link_to(&x.key, known)
                }
            })
            .collect();
        let name = match k {
            "sub-item" => "Sub-items".to_string(),
            other => kind_title(other),
        };
        rel.push(format!("- {name}: {}", words.join(", ")));
    }
    l.push("## Relations".into());
    l.push(String::new());
    if rel.is_empty() {
        l.push("None.".into());
    } else {
        l.extend(rel);
    }
    l.push(String::new());

    let body = t.local_text(&item.body, known);
    l.extend([
        "## Body".into(),
        String::new(),
        if body.trim().is_empty() {
            "*No body.*".into()
        } else {
            body.trim_end().to_string()
        },
        String::new(),
    ]);

    // What was said, a section a kind, comments first.
    let mut kinds: Vec<&str> = vec!["comment"];
    for c in &item.comments {
        if !kinds.contains(&c.kind.as_str()) {
            kinds.push(&c.kind);
        }
    }
    for k in kinds {
        let these: Vec<&super::model::Comment> =
            item.comments.iter().filter(|c| c.kind == k).collect();
        l.push(format!("## {} ({})", section(k), these.len()));
        l.push(String::new());
        if k == "commit" {
            for c in &these {
                let id = c.note.clone().unwrap_or_default();
                l.push(match &c.url {
                    Some(u) => format!("- [`{id}`]({u}) {}", c.body.trim()),
                    None => format!("- `{id}` {}", c.body.trim()),
                });
            }
            l.push(String::new());
            continue;
        }
        for c in these {
            l.push("---".into());
            l.push(String::new());
            if let Some(id) = &c.id {
                l.push(format!("<a id=\"{id}\"></a>"));
                l.push(String::new());
            }
            let mut head = c.author.clone().unwrap_or_else(|| "unknown".into());
            if let Some(n) = &c.note {
                head.push_str(&format!(", {n}"));
            }
            if let Some(w) = &c.created_at {
                head.push_str(&format!(", {}", times.show(w)));
            }
            if let Some(u) = &c.url {
                head.push_str(&format!(
                    " · [on {}]({u})",
                    t.site().unwrap_or("the tracker")
                ));
            }
            l.push(format!("### {head}"));
            l.push(String::new());
            let body = t.local_text(&c.body, known);
            l.push(if body.trim().is_empty() {
                "*Empty.*".into()
            } else {
                body.trim_end().to_string()
            });
            l.push(String::new());
        }
    }
    format!("{}\n", l.join("\n").trim_end())
}

/// Open ones first, then closed, each newest first.
fn open_first<'a>(mut v: Vec<(&'a String, &'a Meta)>) -> Vec<(&'a String, &'a Meta)> {
    v.sort_by_key(|(k, m)| (!m.open(), std::cmp::Reverse(order(k))));
    v
}

pub(super) fn row(key: &str, m: &Meta, archived: &BTreeSet<String>) -> String {
    let labels: Vec<String> = m.labels.iter().map(|x| label_link(x)).collect();
    let kind = short_kind(&m.kind);
    // An archived item has no page on disk: the list says how to see it.
    let item = if archived.contains(key) {
        format!(
            "{} (archived: `lt issue view {key}`)",
            esc_cell(&display(key, m.number))
        )
    } else {
        format!("[{}]({key}.md)", display(key, m.number))
    };
    format!(
        "| {item} | {kind}{} | {} | {} |",
        m.native_state,
        esc_cell(&m.title),
        labels.join(", ")
    )
}

/// What a list line says of an item's kind: nothing for an issue, `PR ` for a pull request.
pub fn short_kind(kind: &str) -> String {
    match kind {
        "issue" => String::new(),
        "pull request" => "PR ".into(),
        other => format!("{other} "),
    }
}

pub(super) fn table(items: &[(&String, &Meta)], archived: &BTreeSet<String>) -> Vec<String> {
    if items.is_empty() {
        return vec!["None.".into(), String::new()];
    }
    let mut out = vec![
        "| Item | State | Title | Labels |".to_string(),
        "|---|---|---|---|".to_string(),
    ];
    out.extend(items.iter().map(|(k, m)| row(k, m, archived)));
    out.push(String::new());
    out
}

#[expect(
    clippy::too_many_lines,
    reason = "one stanza an index page, each written the same way"
)]
pub(super) fn render_indexes(
    items: &BTreeMap<String, Meta>,
    lists: &Lists,
    since: &str,
    t: &dyn Tracker,
    archived: &BTreeSet<String>,
) -> BTreeMap<CopyFile, String> {
    let mut files = BTreeMap::new();
    let mut newest: Vec<(&String, &Meta)> = items.iter().collect();
    newest.sort_by_key(|(k, _)| std::cmp::Reverse(order(k)));
    let pick = |f: &dyn Fn(&Meta) -> bool| {
        newest
            .iter()
            .filter(|(_, m)| f(m))
            .copied()
            .collect::<Vec<_>>()
    };
    let finish = |lines: Vec<String>| format!("{}\n", lines.join("\n").trim_end());
    let mut kinds: Vec<&str> = vec![];
    for m in items.values() {
        if !kinds.contains(&m.kind.as_str()) {
            kinds.push(&m.kind);
        }
    }
    kinds.sort_unstable();

    for (file, title, want_open) in [
        ("open.md", "Open items", true),
        ("closed.md", "Closed items", false),
    ] {
        let these = pick(&|m: &Meta| m.open() == want_open);
        let word = if want_open { "open" } else { "closed" };
        let mut l = vec![
            format!("# {title}"),
            String::new(),
            format!("{} {word}, newest first. [Index](README.md).", these.len()),
            String::new(),
        ];
        for k in &kinds {
            let mine: Vec<(&String, &Meta)> = these
                .iter()
                .filter(|(_, m)| m.kind == *k)
                .copied()
                .collect();
            l.push(format!("## {} ({})", section(k), mine.len()));
            l.push(String::new());
            l.extend(table(&mine, archived));
        }
        files.insert(CopyFile::own(file), finish(l));
    }

    let mut l = vec![
        "# Milestones".to_string(),
        String::new(),
        "Each milestone's items, open first, newest first. [Index](README.md).".into(),
        String::new(),
    ];
    for ms in &lists.milestones {
        let t_ = &ms.title;
        let mine = open_first(pick(&|m: &Meta| {
            m.milestone.as_deref() == Some(t_.as_str())
        }));
        let o = mine.iter().filter(|(_, m)| m.open()).count();
        l.push(format!("## {t_}"));
        l.push(String::new());
        let on = ms
            .url
            .as_ref()
            .map(|u| format!("[On {}]({u}) · ", t.site().unwrap_or("the tracker")))
            .unwrap_or_default();
        l.push(format!(
            "{on}{} · {o} open, {} closed",
            if ms.state.is_empty() {
                "open"
            } else {
                &ms.state
            },
            mine.len() - o
        ));
        l.push(String::new());
        if !ms.description.is_empty() {
            l.push(ms.description.trim().to_string());
            l.push(String::new());
        }
        l.extend(table(&mine, archived));
    }
    let none = open_first(pick(&|m: &Meta| m.milestone.is_none()));
    let o = none.iter().filter(|(_, m)| m.open()).count();
    l.extend([
        "## No milestone".into(),
        String::new(),
        format!("{o} open, {} closed.", none.len() - o),
        String::new(),
    ]);
    l.extend(table(&none, archived));
    files.insert(CopyFile::own("milestones.md"), finish(l));

    let mut labels = lists.labels.clone();
    labels.sort_by_key(|x| x.name.to_lowercase());
    let mut l = vec![
        "# Labels".to_string(),
        String::new(),
        format!("{} labels. [Index](README.md).", labels.len()),
        String::new(),
        "| Label | Description | Open | All |".into(),
        "|---|---|---|---|".into(),
    ];
    for label in &labels {
        let mine = pick(&|m: &Meta| m.labels.contains(&label.name));
        let o = mine.iter().filter(|(_, m)| m.open()).count();
        l.push(format!(
            "| {} | {} | {o} | {} |",
            esc_cell(&label.name),
            esc_cell(&label.description),
            mine.len()
        ));
    }
    l.push(String::new());
    for label in &labels {
        let mine = open_first(pick(&|m: &Meta| m.labels.contains(&label.name)));
        l.push(format!("## {}", label.name));
        l.push(String::new());
        if !label.description.is_empty() {
            l.push(label.description.clone());
            l.push(String::new());
        }
        l.extend(table(&mine, archived));
    }
    files.insert(CopyFile::own("labels.md"), finish(l));

    let count = |k: &str, want: bool| {
        items
            .values()
            .filter(|m| m.kind == k && m.open() == want)
            .count()
    };
    let ms_open = lists
        .milestones
        .iter()
        .filter(|m| m.state.is_empty() || m.state == "open")
        .count();
    let mut l = vec![
        format!("# {}", t.describe()),
        String::new(),
        format!(
            "A markdown copy of {}: one file for each item, named by its key, linked to one another{}. \
             The tracker is the source; nothing here is edited by hand. It is kept by `lt issue` (linear-time), \
             which refreshes what it writes and brings the rest up to date when a read finds it stale.",
            t.describe(),
            t.site().map(|s| format!(" and to {s}")).unwrap_or_default()
        ),
        String::new(),
        format!(
            "Up to date as of **{since}** (the latest change the tracker reported at the last update)."
        ),
        String::new(),
        "| | Open | Closed | All |".into(),
        "|---|---|---|---|".into(),
    ];
    for k in &kinds {
        l.push(format!(
            "| {} | {} | {} | {} |",
            section(k),
            count(k, true),
            count(k, false),
            count(k, true) + count(k, false)
        ));
    }
    l.push(format!("| Labels | | | {} |", lists.labels.len()));
    l.push(format!(
        "| Milestones | {ms_open} | {} | {} |",
        lists.milestones.len() - ms_open,
        lists.milestones.len()
    ));
    l.extend([
        String::new(),
        "## Indexes".into(),
        String::new(),
        "- [Open items](open.md)".into(),
        "- [Closed items](closed.md)".into(),
        "- [Milestones](milestones.md)".into(),
        "- [Labels](labels.md)".into(),
    ]);
    files.insert(CopyFile::own("README.md"), finish(l));
    files
}
