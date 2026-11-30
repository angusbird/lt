// SPDX-License-Identifier: MIT OR Apache-2.0
//! A made-up copy of a repository's issues, for measuring `lt issue sql` at sizes no test
//! fixture reaches: `cargo run --release --example made_up_copy -- <project dir> <items>`.
//!
//! It writes `linear-time.toml` (naming a made-up repository) and the copy as the cache keeps
//! it, in the user's state for that project (where `lt issue path` says, under the
//! `XDG_STATE_HOME` it is run with): what GitHub would return for each item
//! (`raw/`), the model GitHub's adapter derives from it (`items/`), and the state. Issues and
//! pull requests with labels,
//! assignees, comments and reviews, their sizes drawn from a seeded generator, so the same
//! arguments always make the same copy. Nothing in it is anyone's.

use std::path::Path;

use linear_time::issues::tracker::Tracker;
use serde_json::{Value, json};

const REPO: &str = "someone/made-up";
const WORDS: &[&str] = &[
    "the", "timer", "breaks", "when", "a", "run", "is", "longer", "than", "its", "estimate",
    "copy", "stale", "label", "window", "button", "parser", "config", "cache", "lock", "writer",
    "reader", "file", "path", "shell", "build", "test", "slow", "fast", "wrong", "zone", "clock",
    "query", "index", "chunk", "body", "comment", "review", "merge", "branch", "error", "panic",
    "missing", "extra", "field", "column", "table", "row", "page", "limit", "retry", "network",
];
const LABELS: &[&str] = &[
    "bug",
    "feature",
    "docs",
    "performance",
    "question",
    "good first issue",
    "wontfix",
    "duplicate",
    "help wanted",
    "ci",
    "refactor",
    "security",
];
const PEOPLE: &[&str] = &["someone", "maintainer", "contributor", "newcomer", "helper"];

/// xorshift64*: small, seeded and the same everywhere.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len() as u64) as usize]
    }

    fn words(&mut self, n: u64) -> String {
        (0..n.max(1))
            .map(|_| self.pick(WORDS))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Text of `min` and up to `spread` more characters.
    fn text_of(&mut self, min: u64, spread: u64) -> String {
        let n = min + self.below(spread);
        self.text(n)
    }

    fn words_of(&mut self, min: u64, spread: u64) -> String {
        let n = min + self.below(spread);
        self.words(n)
    }

    fn text(&mut self, chars: u64) -> String {
        let mut s = String::new();
        while (s.len() as u64) < chars {
            let w = 6 + self.below(10);
            s.push_str(&self.words(w));
            s.push_str(if self.below(5) == 0 { ".\n\n" } else { ". " });
        }
        s
    }
}

fn day(rng: &mut Rng, n: u64, items: u64) -> String {
    // Spread over about three years, later numbers later.
    let base = 1_900_000_000 + (n * 94_000_000 / items.max(1));
    let t = base + rng.below(86_400 * 20);
    jiff::Timestamp::from_second(t as i64)
        .map(|t| t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default()
}

fn conn(nodes: &[Value]) -> Value {
    json!({"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": nodes})
}

fn item(rng: &mut Rng, n: u64, items: u64) -> Value {
    let pr = rng.below(4) == 0;
    let created = day(rng, n, items);
    let updated = day(rng, n + items / 50, items).max(created.clone());
    let open = rng.below(3) == 0;
    let labels: Vec<Value> = (0..rng.below(4))
        .map(|_| rng.pick(LABELS))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|name| json!({"name": name}))
        .collect();
    let assignees: Vec<Value> = (0..rng.below(3))
        .map(|_| json!({"login": rng.pick(PEOPLE)}))
        .collect();
    let comments: Vec<Value> = (0..rng.below(9))
        .map(|k| {
            let id = n * 100 + k;
            json!({"id": format!("C{id}"), "databaseId": id,
                "url": format!("https://github.com/{REPO}/issues/{n}#issuecomment-{id}"),
                "createdAt": updated, "updatedAt": updated,
                "author": {"login": rng.pick(PEOPLE)}, "body": rng.text_of(100, 700)})
        })
        .collect();
    let body = rng.text_of(200, 1800);
    let title = rng.words_of(4, 7);
    let mut v = json!({"__typename": if pr { "PullRequest" } else { "Issue" },
        "id": format!("X{n}"), "number": n, "title": title,
        "url": format!("https://github.com/{REPO}/{}/{n}", if pr { "pull" } else { "issues" }),
        "createdAt": created, "updatedAt": updated, "body": body,
        "author": {"login": rng.pick(PEOPLE)}, "labels": conn(&labels), "milestone": null,
        "assignees": {"nodes": assignees}, "comments": conn(&comments), "timelineItems": conn(&[])});
    if pr {
        let merged = !open && rng.below(4) != 0;
        v["state"] = json!(if open {
            "OPEN"
        } else if merged {
            "MERGED"
        } else {
            "CLOSED"
        });
        v["merged"] = json!(merged);
        v["mergedAt"] = if merged { json!(updated) } else { Value::Null };
        v["closedAt"] = if open { Value::Null } else { json!(updated) };
        v["isDraft"] = json!(open && rng.below(5) == 0);
        v["baseRefName"] = json!("main");
        v["headRefName"] = json!(format!("change-{n}"));
        let reviews: Vec<Value> = (0..rng.below(3))
            .map(|k| {
                json!({"id": format!("R{n}{k}"), "databaseId": n * 1000 + k, "state": "COMMENTED",
                "url": format!("https://github.com/{REPO}/pull/{n}#pullrequestreview-{}", n * 1000 + k),
                "submittedAt": updated, "createdAt": updated, "author": {"login": rng.pick(PEOPLE)},
                "body": rng.text_of(0, 300), "comments": conn(&[])})
            })
            .collect();
        v["reviews"] = conn(&reviews);
        v["commits"] = conn(&[]);
        if n > 1 && rng.below(2) == 0 {
            let closes = 1 + rng.below(n - 1);
            v["closingIssuesReferences"] =
                json!({"nodes": [{"number": closes, "repository": {"nameWithOwner": REPO}}]});
        }
    } else {
        v["state"] = json!(if open { "OPEN" } else { "CLOSED" });
        v["stateReason"] = if open {
            Value::Null
        } else {
            json!("COMPLETED")
        };
        v["closedAt"] = if open { Value::Null } else { json!(updated) };
        v["parent"] = Value::Null;
        v["subIssues"] = conn(&[]);
        v["closedByPullRequestsReferences"] = json!({"nodes": []});
    }
    v
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(dir), Some(items)) = (
        args.first(),
        args.get(1).and_then(|n| n.parse::<u64>().ok()),
    ) else {
        eprintln!("usage: made_up_copy <project dir> <items>");
        std::process::exit(2);
    };
    let root = Path::new(dir)
        .canonicalize()
        .expect("the project's directory is there");
    let root = root.as_path();
    std::fs::write(
        root.join("linear-time.toml"),
        format!(
            "[time]\nzone = \"UTC\"\n[trackers.github]\nkind = \"github\"\nrepo = \"{REPO}\"\nstale_minutes = 1000000000\n"
        ),
    )
    .expect("the configuration written");
    linear_time::state::ensure(root).expect("the project's state made");
    let copy = linear_time::state::project_dir(root)
        .expect("a state directory")
        .join("issues/github");
    let (raw_dir, json_dir) = (copy.join("raw"), copy.join("items"));
    for d in [&raw_dir, &json_dir] {
        std::fs::create_dir_all(d).expect("the copy's directories made");
    }
    let gh = linear_time::github::adapter::GitHub::new(REPO);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ items);
    let mut state = serde_json::Map::new();
    for n in 1..=items {
        let v = item(&mut rng, n, items);
        let model = gh.derive(&v).expect("a model derived");
        state.insert(
            n.to_string(),
            serde_json::to_value(model.meta()).expect("JSON"),
        );
        let text = serde_json::to_string_pretty(&v).expect("JSON") + "\n";
        std::fs::write(raw_dir.join(format!("{n}.json")), text).expect("an item written");
        let text = serde_json::to_string_pretty(&model).expect("JSON") + "\n";
        std::fs::write(json_dir.join(format!("{n}.json")), text).expect("a model written");
    }
    let state =
        json!({"since": null, "derived_by": gh.derived_by(), "for": gh.address(), "items": state});
    std::fs::write(
        copy.join(".state.json"),
        serde_json::to_string_pretty(&state).expect("JSON"),
    )
    .expect("the state written");
    // Synced "now" as far as the copy is concerned: the configuration's stale_minutes is huge.
    std::fs::write(copy.join(".synced"), "1900000000\n").expect("the sync time written");
    println!("{items} items in {}", json_dir.display());
}
