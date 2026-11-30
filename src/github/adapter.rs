// SPDX-License-Identifier: MIT OR Apache-2.0
//! GitHub, as one tracker of the cache: a repository's issues and pull requests, with their
//! labels, comments, reviews and commits, read through `gh api graphql` and written through
//! `gh`. What GitHub returned for each item is kept whole in the copy; the model is derived
//! from it here (`derive`), so an improvement to this adapter re-derives the copy without
//! fetching. `gh` holds the credential: nothing here reads, writes or prints a token.
//!
//! What changed is asked by GitHub's own `updatedAt`, never the clock: the next update asks from
//! the latest change a list held, never from an item fetched by number, which may be newer
//! than a change no list held.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::derive::{Linker, derive_item, opt};
use super::fetch::{
    Repo, fetch_issues, fetch_labels_and_milestones, fetch_numbers, fetch_pulls, s,
};
use crate::bail;
use crate::error::{Error, Result};
use crate::github::gh;
use crate::issues::model::{Item, Label, Lists, Milestone};
use crate::issues::tracker::{Capabilities, Changed, Edit, New, Tracker};
use crate::requests::{Failure, Limits};

// ---------------------------------------------------------------------------- the tracker

pub struct GitHub {
    repo: Repo,
    link: Linker,
    /// Items asked for in one query.
    batch: usize,
}

impl GitHub {
    /// What one query may ask for: GitHub limits a query's nodes and its cost, and an item
    /// here brings its comments, labels, reviews and commits.
    pub const LIMITS: Limits = Limits {
        batch: 50,
        at_once: 4,
    };

    pub fn new(full: &str) -> GitHub {
        let repo = Repo::new(full);
        let link = Linker::new(&repo);
        GitHub {
            repo,
            link,
            batch: 10,
        }
    }

    /// Asking for so many items a query (within `LIMITS`).
    #[must_use]
    pub fn batch(mut self, n: u32) -> GitHub {
        self.batch = n.clamp(1, Self::LIMITS.batch) as usize;
        self
    }

    pub(super) fn numbers(keys: &BTreeSet<String>) -> Result<BTreeSet<u64>> {
        keys.iter()
            .map(|k| {
                k.parse::<u64>()
                    .map_err(|_| Error(format!("{k:?}: a GitHub item's key is its number")))
            })
            .collect()
    }

    pub(super) fn run_write(args: &[String], input: Option<&str>) -> Result<String> {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        gh::run_write(&a, input)
    }
}

fn known_numbers(known: &BTreeSet<String>) -> BTreeSet<u64> {
    known.iter().filter_map(|k| k.parse().ok()).collect()
}

impl Tracker for GitHub {
    fn derived_by(&self) -> String {
        "github 1".into()
    }

    fn describe(&self) -> String {
        format!("{} on GitHub", self.repo.full)
    }

    /// Its web address, lower-cased: GitHub's names are the same in any case.
    fn address(&self) -> String {
        format!("github {}", self.repo.web.to_lowercase())
    }

    fn site(&self) -> Option<&str> {
        Some("GitHub")
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::ALL
    }

    fn limits(&self) -> Limits {
        Self::LIMITS
    }

    fn failure(&self, err: &str) -> Failure {
        super::gh::failure(err)
    }

    fn changed(&self, since: Option<&str>) -> Result<Changed> {
        let mut items = fetch_issues(&self.repo, since)?;
        items.extend(fetch_pulls(&self.repo, since)?);
        let mut newest = since.unwrap_or_default().to_string();
        for i in &items {
            if s(i, "updatedAt") > newest.as_str() {
                newest = s(i, "updatedAt").to_string();
            }
        }
        Ok(Changed {
            items,
            since: Some(newest).filter(|x| !x.is_empty()),
            passed_over: BTreeSet::new(),
        })
    }

    fn fetch(&self, keys: &BTreeSet<String>) -> Result<Vec<Value>> {
        fetch_numbers(&self.repo, &Self::numbers(keys)?, self.batch)
    }

    fn lists(&self) -> Result<Value> {
        let (labels, milestones) = fetch_labels_and_milestones(&self.repo)?;
        let labels: Vec<Value> = labels
            .iter()
            .map(|(name, (description, color))| {
                json!({"name": name, "description": description, "color": color})
            })
            .collect();
        let mut ms: Vec<&Value> = milestones.values().collect();
        ms.sort_by_key(|m| m.get("number").and_then(Value::as_u64).unwrap_or(0));
        Ok(json!({"labels": labels, "milestones": ms}))
    }

    fn derive(&self, raw: &Value) -> Result<Item> {
        if raw.get("number").and_then(Value::as_u64).is_none() {
            bail!("an item GitHub returned has no number");
        }
        Ok(derive_item(raw, &self.repo))
    }

    fn derive_lists(&self, raw: &Value) -> Lists {
        Lists {
            labels: nodes_of(raw, "labels")
                .iter()
                .map(|l| Label {
                    name: s(l, "name").to_string(),
                    description: s(l, "description").to_string(),
                    color: opt(l, "color"),
                })
                .collect(),
            milestones: nodes_of(raw, "milestones")
                .iter()
                .map(|m| Milestone {
                    title: s(m, "title").to_string(),
                    state: s(m, "state").to_lowercase(),
                    description: s(m, "description").to_string(),
                    due_on: opt(m, "dueOn"),
                    url: opt(m, "url"),
                })
                .collect(),
        }
    }

    fn mentions(&self, item: &Item) -> BTreeSet<String> {
        let mut texts = vec![item.body.as_str()];
        texts.extend(item.comments.iter().map(|c| c.body.as_str()));
        self.link
            .references(&texts)
            .into_iter()
            .map(|n| n.to_string())
            .collect()
    }

    fn local_text(&self, text: &str, known: &BTreeSet<String>) -> String {
        self.link.text(text, &known_numbers(known))
    }

    fn open_titles(&self) -> Result<Vec<(String, String)>> {
        let v = gh::json(
            &[
                "issue",
                "list",
                "-R",
                &self.repo.full,
                "--state",
                "open",
                "--limit",
                "1000",
                "--json",
                "number,title",
            ],
            None,
        )?;
        Ok(v.as_array()
            .map(|a| {
                a.iter()
                    .map(|i| {
                        (
                            i.get("number")
                                .and_then(Value::as_u64)
                                .unwrap_or(0)
                                .to_string(),
                            s(i, "title").to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn comment(&self, key: &str, body: &str) -> Result<()> {
        gh::run_write(
            &[
                "issue",
                "comment",
                key,
                "-R",
                &self.repo.full,
                "--body-file",
                "-",
            ],
            Some(body),
        )
        .map(|_| ())
    }

    fn create(&self, new: &New) -> Result<String> {
        let mut args: Vec<String> = [
            "issue",
            "create",
            "-R",
            &self.repo.full,
            "--title",
            new.title,
            "--body-file",
            "-",
        ]
        .iter()
        .map(ToString::to_string)
        .collect();
        for l in new.labels {
            args.extend(["--label".into(), l.clone()]);
        }
        for a in new.assignees {
            args.extend(["--assignee".into(), a.clone()]);
        }
        if let Some(m) = new.milestone {
            args.extend(["--milestone".into(), m.to_string()]);
        }
        let made = Self::run_write(&args, Some(new.body));
        let url = made
            .as_deref()
            .unwrap_or("")
            .trim()
            .lines()
            .last()
            .unwrap_or("")
            .to_string();
        if let Some(n) = url.rsplit('/').next().and_then(|x| x.parse::<u64>().ok()) {
            return Ok(n.to_string());
        }
        // The create may have been made though gh said otherwise: look before saying it failed.
        eprintln!(
            "the create returned: {}; looking for it before anything is retried",
            made.as_ref().err().map_or(url.clone(), ToString::to_string)
        );
        std::thread::sleep(std::time::Duration::from_secs(3));
        if let Some((k, _)) = self
            .open_titles()?
            .into_iter()
            .find(|(_, t)| t == new.title)
        {
            Ok(k)
        } else {
            // The cause kept, so whether waiting may mend it can still be read from it.
            {
                let cause = made.err().map_or(url, |e| e.0);
                if cause.contains(crate::requests::MAY_HAVE_POSTED) {
                    bail!(
                        "not found yet ({cause}): nothing open has this title now, but GitHub may still show it in a moment"
                    )
                }
                bail!(
                    "not created ({cause}): nothing open has this title. It is safe to run the same command again."
                )
            }
        }
    }

    fn edit(&self, key: &str, e: &Edit) -> Result<()> {
        let mut args: Vec<String> = ["issue", "edit", key, "-R", &self.repo.full]
            .iter()
            .map(ToString::to_string)
            .collect();
        if let Some(t) = &e.title {
            args.extend(["--title".into(), t.clone()]);
        }
        if e.body.is_some() {
            args.extend(["--body-file".into(), "-".into()]);
        }
        for (flag, values) in [
            ("--add-label", &e.add_labels),
            ("--remove-label", &e.remove_labels),
            ("--add-assignee", &e.add_assignees),
            ("--remove-assignee", &e.remove_assignees),
        ] {
            for v in values {
                args.extend([flag.to_string(), v.clone()]);
            }
        }
        if let Some(m) = &e.milestone {
            args.extend(["--milestone".into(), m.clone()]);
        }
        Self::run_write(&args, e.body.as_deref()).map(|_| ())
    }

    fn close(&self, key: &str, reason: &str) -> Result<()> {
        let reason = reason.replace(' ', "_");
        gh::run_write(
            &[
                "api",
                "-X",
                "PATCH",
                &format!("repos/{}/issues/{key}", self.repo.full),
                "-f",
                "state=closed",
                "-f",
                &format!("state_reason={reason}"),
            ],
            None,
        )
        .map(|_| ())
    }

    fn sub(&self, parent: &str, child: &str) -> Result<()> {
        let v = gh::json(
            &["api", &format!("repos/{}/issues/{child}", self.repo.full)],
            None,
        )?;
        let Some(id) = v.get("id").and_then(Value::as_u64) else {
            bail!("GitHub gave no id for #{child}")
        };
        gh::run_write(
            &[
                "api",
                "-X",
                "POST",
                &format!("repos/{}/issues/{parent}/sub_issues", self.repo.full),
                "-F",
                &format!("sub_issue_id={id}"),
            ],
            None,
        )
        .map(|_| ())
    }
}

/// A list kept as an array of objects (the lists' raw form).
fn nodes_of<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::derive::native_state;

    fn linker() -> Linker {
        Linker::new(&Repo::new("someone/thing"))
    }

    #[test]
    fn links_numbers_outside_code() {
        let known: BTreeSet<u64> = [3, 7].into_iter().collect();
        let l = linker();
        assert_eq!(
            l.text("see #3 and #9, a#3, `#3` and &#3;", &known),
            "see [#3](3.md) and #9, a#3, `#3` and &#3;"
        );
        assert_eq!(
            l.text("```\n#3\n```\n#7", &known),
            "```\n#3\n```\n[#7](7.md)"
        );
        assert_eq!(
            l.text("https://github.com/someone/thing/issues/7#issuecomment-1 and [x](https://github.com/someone/thing/pull/3)", &known),
            "[https://github.com/someone/thing/issues/7#issuecomment-1](7.md#issuecomment-1) and [x](3.md)"
        );
        assert_eq!(l.text("``a ` #3`` #3", &known), "``a ` #3`` [#3](3.md)");
    }

    #[test]
    fn references_found() {
        assert_eq!(
            linker().references(&[
                "about #4 and https://github.com/someone/thing/issues/9",
                "#5"
            ]),
            [4, 5, 9].into_iter().collect()
        );
    }

    #[test]
    fn states() {
        let mut v = json!({"state": "CLOSED", "stateReason": "NOT_PLANNED", "__typename": "Issue"});
        assert_eq!(native_state(&v), "closed (not planned)");
        v["__typename"] = json!("PullRequest");
        v["merged"] = json!(true);
        assert_eq!(native_state(&v), "merged");
    }

    /// What a tracker returned may be anything (and a copy of it a repository could have
    /// shipped once): a merge commit's id that is no hexadecimal is shown, never a panic.
    #[test]
    fn a_merge_commit_id_of_any_characters_is_shown() {
        let v = json!({"__typename": "PullRequest", "number": 3,
            "mergeCommit": {"oid": "日本語の文字列でございます"}});
        let item = derive_item(&v, &Repo::new("someone/thing"));
        let kept = serde_json::to_string(&item).unwrap();
        assert!(kept.contains("日本語の文字列でござ"), "{kept}");
    }

    /// No JSON a tracker returns panics the copy: its derivation, its page, the links in its
    /// text, the items it mentions, its lists. Objects take their keys from the fields the
    /// derivation reads, so every path is reached; every string may be any Unicode.
    mod props {
        use super::*;
        use proptest::prelude::*;

        const KEYS: &[&str] = &[
            "__typename",
            "abbreviatedOid",
            "actor",
            "assignees",
            "author",
            "baseRefName",
            "body",
            "closed",
            "closedByPullRequestsReferences",
            "closingIssuesReferences",
            "color",
            "comments",
            "commit",
            "commits",
            "createdAt",
            "databaseId",
            "description",
            "dueOn",
            "headRefName",
            "id",
            "isDraft",
            "labels",
            "line",
            "login",
            "merged",
            "mergeCommit",
            "mergedAt",
            "messageHeadline",
            "milestone",
            "milestones",
            "name",
            "nameWithOwner",
            "nodes",
            "number",
            "oid",
            "originalLine",
            "parent",
            "path",
            "repository",
            "reviews",
            "state",
            "stateReason",
            "subIssues",
            "submittedAt",
            "timelineItems",
            "title",
            "updatedAt",
            "url",
        ];

        fn leaf() -> impl Strategy<Value = Value> {
            prop_oneof![
                Just(Value::Null),
                any::<bool>().prop_map(Value::from),
                any::<i64>().prop_map(Value::from),
                (0u64..20).prop_map(Value::from),
                any::<f64>().prop_map(
                    |f| serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number)
                ),
                any::<String>().prop_map(Value::from),
                prop::sample::select(vec![
                    "PullRequest",
                    "Issue",
                    "OPEN",
                    "CLOSED",
                    "MERGED",
                    "COMPLETED",
                    "2031-03-03T08:00:00Z",
                    "#3 and #1",
                    "https://github.com/someone/thing/issues/1",
                ])
                .prop_map(Value::from),
            ]
        }

        fn json() -> impl Strategy<Value = Value> {
            leaf().prop_recursive(4, 48, 6, |inner| {
                prop_oneof![
                    prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
                    prop::collection::btree_map(prop::sample::select(KEYS), inner, 0..6).prop_map(
                        |m| Value::Object(m.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
                    ),
                ]
            })
        }

        /// An object of the given keys, each there or not, each value from `inner`.
        fn object(
            keys: &'static [&'static str],
            inner: BoxedStrategy<Value>,
        ) -> BoxedStrategy<Value> {
            prop::collection::vec(prop::option::of(inner), keys.len())
                .prop_map(move |vs| {
                    Value::Object(
                        keys.iter()
                            .zip(vs)
                            .filter_map(|(k, v)| Some(((*k).to_string(), v?)))
                            .collect(),
                    )
                })
                .boxed()
        }

        /// An item in the shape GitHub gives one, every field there or not and anything at
        /// its leaves; and, a quarter of the time, any JSON at all.
        fn item_like() -> impl Strategy<Value = Value> {
            let any_json = json().boxed();
            let node = object(KEYS, any_json.clone());
            let nodes = object(
                &["nodes"],
                prop::collection::vec(node, 0..4)
                    .prop_map(Value::Array)
                    .boxed(),
            );
            let typename = prop_oneof![
                Just(Value::from("PullRequest")),
                Just(Value::from("Issue")),
                leaf(),
            ]
            .boxed();
            let fields = (
                typename,
                object(&["oid", "abbreviatedOid"], leaf().boxed()),
                nodes.clone(),
                nodes.clone(),
                nodes.clone(),
                nodes,
                object(KEYS, any_json.clone()),
            )
                .prop_map(|(t, merge, comments, reviews, commits, timeline, rest)| {
                    let mut o = rest.as_object().cloned().unwrap_or_default();
                    o.insert("__typename".into(), t);
                    o.insert("mergeCommit".into(), merge);
                    o.insert("comments".into(), comments);
                    o.insert("reviews".into(), reviews);
                    o.insert("commits".into(), commits);
                    o.insert("timelineItems".into(), timeline);
                    Value::Object(o)
                });
            prop_oneof![3 => fields, 1 => any_json]
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(256))]
            #[test]
            fn nothing_a_tracker_returns_panics_the_copy(v in item_like(), lists in json()) {
                let g = GitHub::new("someone/thing");
                let item = derive_item(&v, &g.repo);
                let known: BTreeSet<String> = ["1", "3"].iter().map(ToString::to_string).collect();
                let page = crate::issues::render::render_item(
                    &item,
                    &known,
                    &g,
                    &crate::issues::copy::Times::Stored,
                );
                prop_assert!(page.starts_with("# "));
                let _ = g.mentions(&item);
                let _ = g.local_text(&item.body, &known);
                let _ = g.derive_lists(&lists);
                // Kept and read back: the copy's reader takes what its writer wrote.
                let back: std::result::Result<Item, _> =
                    serde_json::from_str(&serde_json::to_string(&item).unwrap());
                prop_assert!(back.is_ok());
            }
        }
    }
}
