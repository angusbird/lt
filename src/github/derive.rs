// SPDX-License-Identifier: MIT OR Apache-2.0
//! The copy's model derived from what GitHub returned: each item's fields, and its references to others made links.

use std::collections::BTreeSet;

use regex::Regex;
use serde_json::{Value, json};

use super::fetch::{Repo, is_pr, nodes, number, s};
use crate::issues::model::{Comment, Item, Link};

// ---------------------------------------------------------------------------- linking

pub(super) struct Linker {
    url: Regex,
    hash: Regex,
    mdlink: Regex,
    fence: Regex,
}

impl Linker {
    pub(super) fn new(repo: &Repo) -> Linker {
        Linker {
            url: Regex::new(&format!(r"(?i)https?://github\.com/{}/(?:issues|pull)/(\d+)((?:/[A-Za-z]+)?(?:#[A-Za-z0-9_-]+)?)", regex::escape(&repo.full)))
                .expect("an escaped pattern"),
            hash: Regex::new(r"#(\d+)\b").expect("a fixed pattern"),
            mdlink: Regex::new(r#"(\[[^\]\n]*\])\(([^)\s]+)((?:\s+"[^"]*")?)\)"#).expect("a fixed pattern"),
            fence: Regex::new(r"^ {0,3}(`{3,}|~{3,})").expect("a fixed pattern"),
        }
    }

    /// `#n` and this repository's issue and pull addresses linked to the items' files, outside
    /// code spans and fenced blocks; everything else left as written.
    pub(super) fn text(&self, text: &str, known: &BTreeSet<u64>) -> String {
        let mut out = vec![];
        let mut fence: Option<String> = None;
        for line in text.split('\n') {
            if let Some(f) = &fence {
                out.push(line.to_string());
                let t = line.trim_start_matches(' ');
                if line.len() - t.len() <= 3 {
                    let run: String = t
                        .chars()
                        .take_while(|c| *c == f.chars().next().unwrap_or('`'))
                        .collect();
                    if run.len() >= f.len() && t[run.len()..].trim().is_empty() {
                        fence = None;
                    }
                }
                continue;
            }
            if let Some(m) = self.fence.captures(line) {
                fence = Some(m[1].to_string());
                out.push(line.to_string());
                continue;
            }
            out.push(self.line(line, known));
        }
        out.join("\n")
    }

    /// A line with its inline code spans (a run of n backticks to the next run of exactly n) left alone.
    pub(super) fn line(&self, line: &str, known: &BTreeSet<u64>) -> String {
        let bytes = line.as_bytes();
        let mut out = String::new();
        let (mut i, mut plain_from) = (0, 0);
        while i < bytes.len() {
            if bytes[i] != b'`' {
                i += 1;
                continue;
            }
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let n = i - start;
            // the closing run of exactly n
            let mut j = i;
            let mut close = None;
            while j < bytes.len() {
                if bytes[j] == b'`' {
                    let s = j;
                    while j < bytes.len() && bytes[j] == b'`' {
                        j += 1;
                    }
                    if j - s == n {
                        close = Some(j);
                        break;
                    }
                } else {
                    j += 1;
                }
            }
            if let Some(end) = close {
                out.push_str(&self.prose(&line[plain_from..start], known));
                out.push_str(&line[start..end]);
                plain_from = end;
                i = end;
            }
        }
        out.push_str(&self.prose(&line[plain_from..], known));
        out
    }

    pub(super) fn prose(&self, s: &str, known: &BTreeSet<u64>) -> String {
        let mut out = String::new();
        let mut i = 0;
        for m in self.mdlink.captures_iter(s) {
            let whole = m.get(0).expect("a match");
            out.push_str(&self.bare(&s[i..whole.start()], known));
            match self
                .url
                .captures(&m[2])
                .filter(|u| u.get(0).is_some_and(|g| g.as_str() == &m[2]))
            {
                Some(u) if u[1].parse::<u64>().is_ok_and(|n| known.contains(&n)) => {
                    out.push_str(&format!("{}({}{})", &m[1], target(&u), &m[3]));
                }
                _ => out.push_str(whole.as_str()),
            }
            i = whole.end();
        }
        out.push_str(&self.bare(&s[i..], known));
        out
    }

    pub(super) fn bare(&self, s: &str, known: &BTreeSet<u64>) -> String {
        let mut out = String::new();
        let mut i = 0;
        for u in self.url.captures_iter(s) {
            let whole = u.get(0).expect("a match");
            out.push_str(&self.hashes(&s[i..whole.start()], known));
            if u[1].parse::<u64>().is_ok_and(|n| known.contains(&n)) {
                out.push_str(&format!("[{}]({})", whole.as_str(), target(&u)));
            } else {
                out.push_str(whole.as_str());
            }
            i = whole.end();
        }
        out.push_str(&self.hashes(&s[i..], known));
        out
    }

    /// `#n` linked where it stands alone: not after a word character, `#`, `&`, `/` or `[`.
    pub(super) fn hashes(&self, s: &str, known: &BTreeSet<u64>) -> String {
        let mut out = String::new();
        let mut i = 0;
        for m in self.hash.captures_iter(s) {
            let whole = m.get(0).expect("a match");
            let prev = s[..whole.start()].chars().next_back();
            let alone =
                prev.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || "#&/[".contains(c)));
            let n: u64 = m[1].parse().unwrap_or(0);
            out.push_str(&s[i..whole.start()]);
            if alone && known.contains(&n) {
                out.push_str(&format!("[#{n}]({n}.md)"));
            } else {
                out.push_str(whole.as_str());
            }
            i = whole.end();
        }
        out.push_str(&s[i..]);
        out
    }

    /// Numbers an item's own text refers to.
    /// The numbers these texts mention: `#n` outside a word, and this repository's addresses.
    pub(super) fn references(&self, texts: &[&str]) -> BTreeSet<u64> {
        let mut found = BTreeSet::new();
        for t in texts {
            for m in self.hash.captures_iter(t) {
                let prev = t[..m.get(0).expect("a match").start()].chars().next_back();
                if prev.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || "#&/[".contains(c))) {
                    found.extend(m[1].parse::<u64>().ok());
                }
            }
            found.extend(
                self.url
                    .captures_iter(t)
                    .filter_map(|u| u[1].parse::<u64>().ok()),
            );
        }
        found
    }
}

pub(super) fn target(u: &regex::Captures) -> String {
    let rest = u.get(2).map_or("", |g| g.as_str());
    match rest.split_once('#') {
        Some((_, frag)) => format!("{}.md#{frag}", &u[1]),
        None => format!("{}.md", &u[1]),
    }
}

// ---------------------------------------------------------------------------- the model

pub(super) fn who(v: &Value) -> String {
    v.pointer("/author/login")
        .and_then(Value::as_str)
        .unwrap_or("ghost")
        .to_string()
}

pub(super) fn opt(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|x| !x.is_empty())
        .map(String::from)
}

/// GitHub's state in words: open, draft, merged, closed, closed (not planned).
pub(super) fn native_state(v: &Value) -> String {
    let open = s(v, "state") == "OPEN";
    if is_pr(v) {
        return if v.get("merged").and_then(Value::as_bool).unwrap_or(false) {
            "merged"
        } else if open {
            if v.get("isDraft").and_then(Value::as_bool).unwrap_or(false) {
                "draft"
            } else {
                "open"
            }
        } else {
            "closed"
        }
        .into();
    }
    if open {
        return "open".into();
    }
    let reason = s(v, "stateReason").to_lowercase().replace('_', " ");
    if reason.is_empty() || reason == "completed" {
        "closed".into()
    } else {
        format!("closed ({reason})")
    }
}

/// A reference to another item: in this repository by its number, elsewhere by name and
/// address.
pub(super) fn link(kind: &str, node: &Value, repo: &Repo) -> Link {
    let full = node
        .pointer("/repository/nameWithOwner")
        .and_then(Value::as_str)
        .unwrap_or(&repo.full);
    let n = number(node);
    if full == repo.full {
        Link {
            kind: kind.into(),
            key: n.to_string(),
            ..Link::default()
        }
    } else {
        Link {
            kind: kind.into(),
            key: String::new(),
            display: Some(format!("{full}#{n}")),
            url: Some(format!("https://github.com/{full}/issues/{n}")),
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one stanza a field of GitHub's item, each mapped to the model's"
)]
pub(super) fn derive_item(v: &Value, repo: &Repo) -> Item {
    let n = number(v);
    let pr = is_pr(v);
    let mut comments: Vec<Comment> = nodes(v, "comments")
        .iter()
        .map(|c| Comment {
            id: c
                .get("databaseId")
                .and_then(Value::as_u64)
                .map(|d| format!("issuecomment-{d}")),
            kind: "comment".into(),
            author: Some(who(c)),
            created_at: opt(c, "createdAt"),
            updated_at: opt(c, "updatedAt"),
            body: s(c, "body").to_string(),
            note: None,
            url: opt(c, "url"),
        })
        .collect();
    let mut facts: Vec<Value> = vec![];
    if pr {
        let merged = v.get("merged").and_then(Value::as_bool).unwrap_or(false);
        facts.push(json!([
            "Merged",
            if merged {
                format!("yes, {}", s(v, "mergedAt"))
            } else {
                "no".into()
            }
        ]));
        facts.push(json!(["Base", format!("`{}`", s(v, "baseRefName"))]));
        facts.push(json!(["Head", format!("`{}`", s(v, "headRefName"))]));
        if let Some(oid) = v.pointer("/mergeCommit/oid").and_then(Value::as_str) {
            facts.push(json!([
                "Merge commit",
                format!(
                    "[`{}`]({}/commit/{oid})",
                    // By characters: what the tracker sent may be anything.
                    oid.chars().take(10).collect::<String>(),
                    repo.web
                )
            ]));
        }
        for r in nodes(v, "reviews") {
            let when = opt(r, "submittedAt").or_else(|| opt(r, "createdAt"));
            comments.push(Comment {
                id: r
                    .get("databaseId")
                    .and_then(Value::as_u64)
                    .map(|d| format!("pullrequestreview-{d}")),
                kind: "review".into(),
                author: Some(who(r)),
                created_at: when,
                updated_at: opt(r, "updatedAt"),
                body: s(r, "body").to_string(),
                note: Some(s(r, "state").to_lowercase().replace('_', " ")),
                url: opt(r, "url"),
            });
            let mut rcs = nodes(r, "comments");
            rcs.sort_by_key(|c| {
                (
                    s(c, "createdAt").to_string(),
                    c.get("databaseId").and_then(Value::as_u64).unwrap_or(0),
                )
            });
            for rc in rcs {
                let at_line = rc
                    .get("line")
                    .and_then(Value::as_u64)
                    .or_else(|| rc.get("originalLine").and_then(Value::as_u64));
                comments.push(Comment {
                    id: rc
                        .get("databaseId")
                        .and_then(Value::as_u64)
                        .map(|d| format!("discussion_r{d}")),
                    kind: "review comment".into(),
                    author: Some(who(rc)),
                    created_at: opt(rc, "createdAt"),
                    updated_at: opt(rc, "updatedAt"),
                    body: s(rc, "body").to_string(),
                    note: Some(format!(
                        "on `{}`{}",
                        s(rc, "path"),
                        at_line.map(|x| format!(" line {x}")).unwrap_or_default()
                    )),
                    url: opt(rc, "url"),
                });
            }
        }
        for c in nodes(v, "commits") {
            let c = &c["commit"];
            comments.push(Comment {
                kind: "commit".into(),
                body: s(c, "messageHeadline").to_string(),
                note: opt(c, "abbreviatedOid"),
                url: opt(c, "url"),
                ..Comment::default()
            });
        }
    }
    let mut links: Vec<Link> = vec![];
    if pr {
        links.extend(
            nodes(v, "closingIssuesReferences")
                .iter()
                .map(|c| link("closes", c, repo)),
        );
    } else {
        links.extend(nodes(v, "subIssues").iter().map(|c| Link {
            kind: "sub-item".into(),
            key: number(c).to_string(),
            ..Link::default()
        }));
        links.extend(
            nodes(v, "closedByPullRequestsReferences")
                .iter()
                .map(|c| link("closed by", c, repo)),
        );
    }
    let mut seen = BTreeSet::new();
    for ev in nodes(v, "timelineItems") {
        let Some(src) = ev.get("source").filter(|x| x.get("number").is_some()) else {
            continue;
        };
        let l = link("mentioned in", src, repo);
        if l.key == n.to_string() || !seen.insert((l.key.clone(), l.display.clone())) {
            continue;
        }
        links.push(l);
    }
    links.sort();
    links.dedup();
    let open = s(v, "state") == "OPEN";
    let mut extra = serde_json::Map::new();
    if !facts.is_empty() {
        extra.insert("facts".into(), Value::Array(facts));
    }
    for key in [
        "merged",
        "mergedAt",
        "isDraft",
        "baseRefName",
        "headRefName",
        "stateReason",
    ] {
        if let Some(x) = v.get(key).filter(|x| !x.is_null()) {
            extra.insert(key.into(), x.clone());
        }
    }
    Item {
        key: n.to_string(),
        number: Some(n),
        kind: if pr { "pull request" } else { "issue" }.into(),
        title: s(v, "title").to_string(),
        state: if open { "open" } else { "closed" }.into(),
        native_state: native_state(v),
        author: Some(who(v)),
        created_at: opt(v, "createdAt"),
        updated_at: s(v, "updatedAt").to_string(),
        closed_at: opt(v, "closedAt"),
        labels: nodes(v, "labels")
            .iter()
            .map(|l| s(l, "name").to_string())
            .collect(),
        assignees: nodes(v, "assignees")
            .iter()
            .map(|a| s(a, "login").to_string())
            .collect(),
        milestone: v
            .pointer("/milestone/title")
            .and_then(Value::as_str)
            .map(String::from),
        parent: v
            .get("parent")
            .filter(|p| !p.is_null())
            .map(|p| number(p).to_string()),
        body: s(v, "body").to_string(),
        comments,
        links,
        url: opt(v, "url"),
        extra: if extra.is_empty() {
            Value::Null
        } else {
            Value::Object(extra)
        },
    }
}
