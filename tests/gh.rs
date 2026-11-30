// SPDX-License-Identifier: MIT OR Apache-2.0
//! The cache over GitHub, through `lt issue`, against a fake `gh`: the suite every adapter runs
//! (`common::suite`), and what is GitHub's own (pull requests, reviews and commits rendered,
//! `--live`, the marks, SQL and its index).
//!
//! This test is built with `harness = false`: its `main` is the fake `gh` when it is called by
//! that name (a link named `gh` in a temporary directory first on `PATH`), and otherwise runs
//! the tests below. The fake keeps a made-up repository in a JSON state file, answers the
//! GraphQL queries `lt` makes and the `gh issue` and `gh api` calls it writes with (changing the
//! state, so a read after a write sees it), logs every call, and can be told to fail or hang.
//! No network is used and no test code is in `lt` itself.
#![recursion_limit = "256"] // the fake's made-up pull request is one deep json! literal

mod common;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::suite::{self, Bed};
use common::{Out, Project};
use regex::Regex;
use serde_json::{Value, json};

// ---------------------------------------------------------------------- the fake gh

/// The stand-in's state replaced whole, by a rename in its own directory: a reader beside a
/// call (the outbox property polls the state for a write's arrival while a sender's call is
/// under way) reads the state before the call or after it, never a file half written, which
/// `std::fs::write`'s truncate-then-write would show it.
fn save_state(path: &Path, st: &Value) {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap()).unwrap();
    tmp.write_all(serde_json::to_string_pretty(st).unwrap().as_bytes())
        .unwrap();
    tmp.persist(path).unwrap();
}

const REPO: &str = "someone/thing";

fn fake_gh() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let state_path = PathBuf::from(std::env::var("FAKE_GH_STATE").expect("FAKE_GH_STATE"));
    let mut input = String::new();
    if args.iter().any(|a| a == "-") || args.starts_with(&["api".into(), "graphql".into()]) {
        std::io::stdin().read_to_string(&mut input).unwrap();
    }
    if let Ok(log) = std::env::var("FAKE_GH_LOG") {
        // A query for items by number says how many it asked for.
        let n = input.matches("issueOrPullRequest(").count();
        let line = if n > 0 {
            format!("{} [{n} items]", args.join(" "))
        } else if args.starts_with(&["issue".into(), "comment".into()]) {
            // A comment's first line beside its call, so a test sees what went where.
            format!(
                "{}\tbody: {}",
                args.join(" "),
                input.lines().next().unwrap_or("")
            )
        } else {
            args.join(" ")
        };
        let _ = linear_time::fsutil::append_line(Path::new(&log), &line);
    }
    let fail = std::env::var("FAKE_GH_FAIL")
        .ok()
        .or_else(|| std::fs::read_to_string(state_path.with_extension("fail")).ok())
        .unwrap_or_default();
    if !fail.is_empty() && args.join(" ").contains(&fail) {
        eprintln!("HTTP 400: the fake was told to fail");
        return 1;
    }
    if std::env::var("FAKE_GH_HANG").is_ok() && args.first().is_some_and(|a| a == "api") {
        std::thread::sleep(Duration::from_secs(60));
    }
    // One call at a time on the state, as GitHub is one place.
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(state_path.with_extension("lock"))
        .unwrap();
    lock.lock().unwrap();
    // Failures told in turn: a line "PATTERN<tab>ERROR" fails the first call whose arguments
    // or input hold PATTERN, once, saying ERROR. `.failures` first, then `.armed`: lines kept
    // apart from the tracker's being away (which rewrites `.failures`), so a write armed to
    // fail at its send is not met by the call made while it is queued.
    let call = format!("{} {input}", args.join(" "));
    let told = [
        state_path.with_extension("failures"),
        state_path.with_extension("armed"),
    ]
    .into_iter()
    .find_map(|file| take_told(&file, &call));
    if let Some(err) = told {
        // `AFTER ERROR`: the call is made, then fails saying ERROR, as GitHub does when it
        // posts and the answer is lost (a 502, a timeout).
        if let Some(after) = err.strip_prefix("AFTER ") {
            let mut st: Value =
                serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
            let _ = answer(&mut st, &args, &input);
            save_state(&state_path, &st);
            // `AFTER HANG`: the call is made and no answer comes (the sender is killed
            // meanwhile); a minute at most, so nothing is left behind for long.
            if after == "HANG" {
                drop(lock);
                std::thread::sleep(Duration::from_secs(60));
                return 1;
            }
            eprintln!("{after}");
            return 1;
        }
        eprintln!("{err}");
        return 1;
    }
    let mut st: Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    let (code, out) = answer(&mut st, &args, &input);
    save_state(&state_path, &st);
    print!("{out}");
    std::io::stdout().flush().unwrap();
    code
}

/// The first line of `file` ("PATTERN<tab>ERROR") whose pattern `call` holds, taken out of it:
/// its error. The rest are written back as lines, each with its newline.
fn take_told(file: &Path, call: &str) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    let mut lines: Vec<&str> = text.lines().collect();
    let i = lines.iter().position(|l| {
        l.split_once('\t')
            .is_some_and(|(pat, _)| call.contains(pat))
    })?;
    let (_, err) = lines.remove(i).split_once('\t').unwrap();
    let err = err.to_string();
    std::fs::write(file, as_lines(&lines)).unwrap();
    Some(err)
}

/// Lines written back as a file of lines: each with its newline, so a line appended after them
/// begins a line of its own.
fn as_lines(lines: &[&str]) -> String {
    lines.iter().fold(String::new(), |mut s, l| {
        s.push_str(l);
        s.push('\n');
        s
    })
}

/// What GitHub refuses of a GraphQL request before it reads a field, in its own words
/// where they are known: a variable declared and not used, or used and not declared; a
/// variable sent that the query does not declare (GitHub passes those over; the fake is
/// stricter, so lt sends exactly what it declares); a page (`first:`, `last:`) over 100; a
/// bracket left open. `None` where the shape holds. The fields themselves are not checked:
/// the test against GitHub itself (`gh_live.rs`) does that.
/// Whether a variable's value fits its GraphQL type: `T!` not null; a list `[T]` an array of
/// what fits `T`; the built-in scalars by their JSON (an `ID` a string or an integer); a scalar,
/// enum or input of GitHub's own (`DateTime`, `URI`) a string.
fn fits(v: &Value, ty: &str) -> bool {
    if let Some(inner) = ty.strip_suffix('!') {
        return !v.is_null() && fits(v, inner);
    }
    if v.is_null() {
        return true;
    }
    if let Some(inner) = ty.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        return v
            .as_array()
            .is_some_and(|a| a.iter().all(|x| fits(x, inner)));
    }
    match ty {
        "Int" => v.as_i64().is_some(),
        "Float" => v.is_number(),
        "Boolean" => v.is_boolean(),
        "ID" => v.is_string() || v.as_i64().is_some(),
        _ => v.is_string(),
    }
}

fn query_refusal(q: &str, vars: &Value) -> Option<String> {
    let mut depth: Vec<char> = vec![];
    for c in q.chars() {
        match c {
            '{' | '(' | '[' => depth.push(c),
            '}' | ')' | ']' => {
                let open = depth.pop();
                let want = match c {
                    '}' => '{',
                    ')' => '(',
                    _ => '[',
                };
                if open != Some(want) {
                    return Some(format!("Parse error on \"{c}\""));
                }
            }
            _ => {}
        }
    }
    if !depth.is_empty() {
        return Some("Parse error on end of query".into());
    }
    // The operation's own variables: `query($a: T, $b: T!) {` up to the first `{`.
    let head_end = q.find('{').unwrap_or(q.len());
    let (head, body) = q.split_at(head_end);
    let var = Regex::new(r"\$([A-Za-z_][A-Za-z0-9_]*)").unwrap();
    let declared: Vec<String> = var.captures_iter(head).map(|c| c[1].to_string()).collect();
    let used: Vec<String> = var.captures_iter(body).map(|c| c[1].to_string()).collect();
    for d in &declared {
        if !used.contains(d) {
            return Some(format!(
                "Variable ${d} is declared by anonymous query but not used"
            ));
        }
    }
    for u in &used {
        if !declared.contains(u) {
            return Some(format!(
                "Variable ${u} is used by anonymous query but not declared"
            ));
        }
    }
    if let Some(sent) = vars.as_object() {
        for k in sent.keys() {
            if !declared.contains(k) {
                return Some(format!("the fake: variable {k} sent but not declared"));
            }
        }
    }
    // Each variable's value against its declared type, as GitHub checks it before reading
    // a field: a required one (`T!`) absent or null, or a value of another type, is refused.
    let typed =
        Regex::new(r"\$([A-Za-z_][A-Za-z0-9_]*)\s*:\s*(\[?[A-Za-z_][A-Za-z0-9_]*!?\]?!?)").unwrap();
    for c in typed.captures_iter(head) {
        let (name, ty) = (&c[1], &c[2]);
        let v = vars.get(name).unwrap_or(&Value::Null);
        if !fits(v, ty) {
            return Some(format!(
                "Variable ${name} of type {ty} was provided invalid value"
            ));
        }
    }
    let page = Regex::new(r"\b(first|last): *(\d+)").unwrap();
    for c in page.captures_iter(q) {
        let n: u64 = c[2].parse().unwrap_or(u64::MAX);
        if n > 100 {
            return Some(format!(
                "Requesting {n} records on the connection exceeds the `{}` limit of 100 records.",
                &c[1]
            ));
        }
    }
    None
}

/// The shape check itself: each refusal it is meant to make, and a query it must let by.
fn the_fakes_query_check_refuses_what_github_refuses() {
    let none = json!({});
    assert_eq!(
        query_refusal("query($a: String) { x(a: $a) { y } }", &json!({"a": "1"})),
        None
    );
    // A nullable variable may be sent null; an ID may be a number.
    assert_eq!(
        query_refusal(
            "query($after: String, $id: ID!) { x(after: $after, id: $id) { y } }",
            &json!({"after": null, "id": 7})
        ),
        None
    );
    for (q, vars, said) in [
        (
            "query($a: String, $since: DateTime) { x(a: $a) { y } }",
            json!({"a": "1"}),
            "Variable $since is declared by anonymous query but not used",
        ),
        (
            "query { x(a: $a) { y } }",
            none.clone(),
            "Variable $a is used by anonymous query but not declared",
        ),
        (
            "query($a: String) { x(a: $a) { y } }",
            json!({"a": "1", "b": null}),
            "variable b sent but not declared",
        ),
        (
            "query { x(first: 101) { y } }",
            none.clone(),
            "exceeds the `first` limit of 100",
        ),
        ("query { x { y }", none.clone(), "Parse error"),
        ("query { x(a: 1} }", none.clone(), "Parse error"),
        // A required variable sent null or not at all, and a value of another type.
        (
            "query($a: String!) { x(a: $a) { y } }",
            json!({"a": null}),
            "Variable $a of type String! was provided invalid value",
        ),
        (
            "query($a: String!) { x(a: $a) { y } }",
            none,
            "Variable $a of type String! was provided invalid value",
        ),
        (
            "query($n: Int!) { x(n: $n) { y } }",
            json!({"n": "12"}),
            "Variable $n of type Int! was provided invalid value",
        ),
        (
            "query($ns: [Int!]!) { x(ns: $ns) { y } }",
            json!({"ns": [1, "2"]}),
            "Variable $ns of type [Int!]! was provided invalid value",
        ),
        (
            "query($after: String) { x(after: $after) { y } }",
            json!({"after": 5}),
            "Variable $after of type String was provided invalid value",
        ),
    ] {
        let got = query_refusal(q, &vars).unwrap_or_default();
        assert!(got.contains(said), "{q}: {got:?}");
    }
}

fn tick(st: &mut Value) -> String {
    let t = st["clock"].as_u64().unwrap_or(0) + 1;
    st["clock"] = json!(t);
    format!("2031-03-04T09:{:02}:{:02}Z", (t / 60) % 60, t % 60)
}

fn opt(args: &[String], name: &str) -> Vec<String> {
    args.windows(2)
        .filter(|w| w[0] == name)
        .map(|w| w[1].clone())
        .collect()
}

#[expect(
    clippy::too_many_lines,
    reason = "one test: its steps and the checks after each share its state"
)]
fn answer(st: &mut Value, args: &[String], input: &str) -> (i32, String) {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["api", "graphql", ..] => {
            let req: Value = serde_json::from_str(input).unwrap();
            let q = req["query"].as_str().unwrap();
            let vars = &req["variables"];
            if let Some(why) = query_refusal(q, vars) {
                eprintln!("gh: {why}");
                return (1, String::new());
            }
            let rate = json!({"cost": 1, "remaining": 4999, "resetAt": "2031-03-04T11:00:00Z"});
            // An item as GitHub serves it: its first twenty labels, the rest by `node`.
            let items: Vec<Value> = st["items"]
                .as_object()
                .unwrap()
                .values()
                .map(served)
                .collect();
            let data = if q.contains("node(id: $id)") {
                // The rest of one of an item's connections; the fake pages its labels alone.
                if !q.contains("c: labels(") {
                    return (1, format!("the fake pages no such connection: {q}"));
                }
                let id = vars["id"].as_str().unwrap_or_default();
                let Some(item) = st["items"]
                    .as_object()
                    .unwrap()
                    .values()
                    .find(|i| i["id"] == id)
                else {
                    return (1, format!("no node {id}"));
                };
                let all = item["labels"]["nodes"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                json!({"rateLimit": rate, "node": {"c": page(&all, &vars["after"], 50)}})
            } else if q.contains("c: labels(") || q.contains("c: milestones(") {
                let what = if q.contains("c: labels(") {
                    "labels"
                } else {
                    "milestones"
                };
                let all = st[what].as_array().cloned().unwrap_or_default();
                json!({"rateLimit": rate, "repository": {"c": page(&all, &vars["after"], 100)}})
            } else if q.contains("issueOrPullRequest(") {
                let rx = Regex::new(r"n(\d+): issueOrPullRequest\(number: (\d+)\)").unwrap();
                let mut repo = serde_json::Map::new();
                for c in rx.captures_iter(q) {
                    repo.insert(
                        format!("n{}", &c[1]),
                        st["items"].get(&c[2]).map_or(Value::Null, served),
                    );
                }
                json!({"rateLimit": rate, "repository": repo})
            } else if q.contains("issues(first:") {
                let since = vars["since"].as_str().unwrap_or("");
                let mut nodes: Vec<Value> = items
                    .into_iter()
                    .filter(|i| {
                        i["__typename"] == "Issue" && i["updatedAt"].as_str().unwrap() >= since
                    })
                    .collect();
                nodes.sort_by_key(|i| i["updatedAt"].as_str().unwrap().to_string());
                json!({"rateLimit": rate, "repository": {"issues": {"totalCount": nodes.len(),
                    "pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": nodes}}})
            } else if q.contains("pullRequests(first:") {
                let mut nodes: Vec<Value> = items
                    .into_iter()
                    .filter(|i| i["__typename"] == "PullRequest")
                    .collect();
                nodes.sort_by_key(|i| {
                    std::cmp::Reverse(i["updatedAt"].as_str().unwrap().to_string())
                });
                json!({"rateLimit": rate, "repository": {"pullRequests": {"totalCount": nodes.len(),
                    "pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": nodes}}})
            } else {
                return (1, format!("the fake does not know this query: {q}"));
            };
            (0, json!({"data": data}).to_string())
        }
        ["issue", "comment", n, ..] => {
            let now = tick(st);
            let id = st["clock"].as_u64().unwrap();
            let item = &mut st["items"][*n];
            if item.is_null() {
                eprintln!(
                    "GraphQL: Could not resolve to an issue or pull request with the number of {n}. (repository.issue)"
                );
                return (1, String::new());
            }
            item["comments"]["nodes"].as_array_mut().unwrap().push(json!({"id": format!("C{id}"), "databaseId": id,
                "url": format!("https://github.com/{REPO}/issues/{n}#issuecomment-{id}"), "createdAt": now,
                "author": {"login": "agent"}, "body": input}));
            item["updatedAt"] = json!(now);
            (
                0,
                format!("https://github.com/{REPO}/issues/{n}#issuecomment-{id}\n"),
            )
        }
        ["issue", "create", ..] => {
            let n = st["items"]
                .as_object()
                .unwrap()
                .keys()
                .filter_map(|k| k.parse::<u64>().ok())
                .max()
                .unwrap_or(0)
                + 1;
            let now = tick(st);
            let mut item = issue(n, &opt(args, "--title")[0], input, &now);
            item["labels"]["nodes"] = json!(
                opt(args, "--label")
                    .iter()
                    .map(|l| json!({"name": l}))
                    .collect::<Vec<_>>()
            );
            st["items"][n.to_string()] = item;
            (0, format!("https://github.com/{REPO}/issues/{n}\n"))
        }
        ["issue", "list", ..] => {
            let open: Vec<Value> = st["items"]
                .as_object()
                .unwrap()
                .values()
                .filter(|i| i["state"] == "OPEN" && i["__typename"] == "Issue")
                .map(|i| json!({"number": i["number"], "title": i["title"]}))
                .collect();
            (0, Value::from(open).to_string())
        }
        ["issue", "edit", n, ..] => {
            let now = tick(st);
            let item = &mut st["items"][*n];
            if let Some(t) = opt(args, "--title").first() {
                item["title"] = json!(t);
            }
            if !opt(args, "--body-file").is_empty() {
                item["body"] = json!(input);
            }
            let labels = item["labels"]["nodes"].as_array_mut().unwrap();
            for l in opt(args, "--add-label") {
                labels.push(json!({"name": l}));
            }
            let gone = opt(args, "--remove-label");
            labels.retain(|l| !gone.iter().any(|g| l["name"] == g.as_str()));
            for who in opt(args, "--add-assignee") {
                item["assignees"]["nodes"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"login": who}));
            }
            item["updatedAt"] = json!(now);
            (0, String::new())
        }
        ["api", "-X", "PATCH", path, ..] => {
            let n = path.rsplit('/').next().unwrap().to_string();
            let now = tick(st);
            let reason = opt(args, "-f")
                .iter()
                .find_map(|f| f.strip_prefix("state_reason=").map(str::to_uppercase));
            let item = &mut st["items"][&n];
            item["state"] = json!("CLOSED");
            item["stateReason"] = json!(reason);
            item["closedAt"] = json!(now);
            item["updatedAt"] = json!(now);
            (
                0,
                json!({"number": n.parse::<u64>().unwrap(), "state": "closed"}).to_string(),
            )
        }
        ["api", "-X", "POST", path, ..] => {
            let parent = path.split('/').nth(4).unwrap().to_string();
            let id = opt(args, "-F")[0]
                .strip_prefix("sub_issue_id=")
                .unwrap()
                .parse::<u64>()
                .unwrap();
            let child = (id - 1000).to_string();
            let now = tick(st);
            st["items"][&parent]["subIssues"]["nodes"]
                .as_array_mut()
                .unwrap()
                .push(json!({"number": id - 1000}));
            st["items"][&parent]["updatedAt"] = json!(now);
            st["items"][&child]["parent"] = json!({"number": parent.parse::<u64>().unwrap()});
            st["items"][&child]["updatedAt"] = json!(now);
            (0, "{}".into())
        }
        ["api", path] => {
            let n: u64 = path.rsplit('/').next().unwrap().parse().unwrap();
            (0, json!({"id": 1000 + n, "number": n}).to_string())
        }
        _ => (1, format!("the fake does not know: gh {}", args.join(" "))),
    }
}

/// One page of `all` after the cursor `after` (the index past the last page, as text), `size` to
/// a page, as GitHub gives a connection.
fn page(all: &[Value], after: &Value, size: usize) -> Value {
    let from: usize = after.as_str().and_then(|a| a.parse().ok()).unwrap_or(0);
    let to = (from + size).min(all.len());
    let more = to < all.len();
    json!({"pageInfo": {"hasNextPage": more, "endCursor": more.then(|| to.to_string())},
        "nodes": all[from.min(to)..to]})
}

/// An item as GitHub serves it in a page of items: its labels' first twenty.
fn served(item: &Value) -> Value {
    let mut item = item.clone();
    let all = item["labels"]["nodes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    item["labels"] = page(&all, &Value::Null, 20);
    item
}

fn empty() -> Value {
    json!({"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": []})
}

/// An issue as GitHub's GraphQL gives it, every field the cache asks for.
fn issue(n: u64, title: &str, body: &str, updated: &str) -> Value {
    json!({"__typename": "Issue", "id": format!("I{n}"), "number": n, "title": title,
        "url": format!("https://github.com/{REPO}/issues/{n}"), "state": "OPEN", "stateReason": null,
        "createdAt": "2031-03-01T08:00:00Z", "updatedAt": updated, "closedAt": null, "body": body,
        "author": {"login": "someone"}, "labels": {"pageInfo": {"hasNextPage": false}, "nodes": []},
        "milestone": null, "assignees": {"nodes": []}, "comments": empty(), "timelineItems": empty(),
        "parent": null, "subIssues": empty(), "closedByPullRequestsReferences": {"nodes": []}})
}

fn pull(n: u64, title: &str, closes: u64, updated: &str) -> Value {
    json!({"__typename": "PullRequest", "id": format!("P{n}"), "number": n, "title": title,
        "url": format!("https://github.com/{REPO}/pull/{n}"), "state": "MERGED", "merged": true,
        "mergedAt": "2031-03-02T08:00:00Z", "isDraft": false, "baseRefName": "main", "headRefName": "fix",
        "mergeCommit": {"oid": "0123456789abcdef0123456789abcdef01234567"},
        "createdAt": "2031-03-01T09:00:00Z", "updatedAt": updated, "closedAt": "2031-03-02T08:00:00Z",
        "body": format!("Fixes #{closes}."), "author": {"login": "someone"},
        "labels": {"pageInfo": {"hasNextPage": false}, "nodes": [{"name": "fix"}]}, "milestone": null,
        "assignees": {"nodes": []}, "comments": empty(), "timelineItems": empty(),
        "closingIssuesReferences": {"nodes": [{"number": closes, "repository": {"nameWithOwner": REPO}}]},
        "reviews": {"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": [{"id": "R1", "databaseId": 77,
            "url": "https://github.com/someone/thing/pull/3#pullrequestreview-77", "state": "APPROVED",
            "submittedAt": "2031-03-02T07:00:00Z", "createdAt": "2031-03-02T07:00:00Z", "author": {"login": "maintainer"},
            "body": "Looks right.", "comments": {"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": [{"databaseId": 78,
            "url": "https://github.com/someone/thing/pull/3#discussion_r78", "createdAt": "2031-03-02T07:00:00Z",
            "author": {"login": "maintainer"}, "body": "A nit here.", "path": "src/a.rs", "line": 4, "originalLine": 4}]}}]},
        "commits": {"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": [{"commit": {"oid": "abc",
            "abbreviatedOid": "abc1234", "messageHeadline": "Fix the thing", "url": "https://github.com/someone/thing/commit/abc"}}]}})
}

// ---------------------------------------------------------------------- the made-up world

struct World {
    p: Project,
    state: PathBuf,
}

impl World {
    fn new(extra_config: &str) -> World {
        let p = Project::new(Some(&format!(
            "[time]\nzone = \"UTC\"\n[issues.requests]\nmin_interval = \"0 s\"\nretry = {{ first = \"10 ms\", at_most = \"50 ms\" }}\n[trackers.github]\nkind = \"github\"\nrepo = \"{REPO}\"\nstale_minutes = 30\n{extra_config}"
        )));
        let bin = p.path().join("fakebin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(std::env::current_exe().unwrap(), bin.join("gh")).unwrap();
        let state = p.path().join("github.json");
        let log = p.path().join("gh.log");
        let mut bug = issue(
            1,
            "The thing breaks on Tuesdays",
            "It breaks.\n\nSee #2 and {{now}}.",
            "2031-03-03T08:00:00Z",
        );
        bug["labels"]["nodes"] = json!([{"name": "bug"}]);
        bug["comments"]["nodes"] = json!([{"id": "C1", "databaseId": 1, "url": "https://github.com/someone/thing/issues/1#issuecomment-1",
            "createdAt": "2031-03-03T08:30:00Z", "author": {"login": "someone"}, "body": "Seen on Wednesday too."}]);
        let idea = issue(
            2,
            "An idea about the timer",
            "What if it knew `#1`?",
            "2031-03-03T09:00:00Z",
        );
        let mut done = issue(
            4,
            "Old and done",
            "Closed long ago.",
            "2031-03-01T09:00:00Z",
        );
        done["state"] = json!("CLOSED");
        done["stateReason"] = json!("COMPLETED");
        let world = json!({"clock": 0, "items": {"1": bug, "2": idea, "3": pull(3, "Fix the Tuesday break", 1, "2031-03-03T10:00:00Z"), "4": done},
            "labels": [{"name": "bug", "description": "Something wrong", "color": "d73a4a"}, {"name": "fix", "description": "", "color": "000000"}],
            "milestones": []});
        save_state(&state, &world);
        let mut p = p;
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        p.env.push(("PATH".into(), path));
        p.env
            .push(("FAKE_GH_STATE".into(), state.display().to_string()));
        p.env
            .push(("FAKE_GH_LOG".into(), log.display().to_string()));
        suite::traced(&mut p);
        let w = World { p, state };
        w.p.ok(&["allow", "--yes"]);
        w
    }

    fn github(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(&self.state).unwrap()).unwrap()
    }

    fn change_on_github(&self, f: impl FnOnce(&mut Value)) {
        let mut st = self.github();
        f(&mut st);
        save_state(&self.state, &st);
    }

    fn copy(&self) -> PathBuf {
        self.p.copy_dir("github")
    }

    fn with_env(&self, args: &[&str], env: &[(&str, &str)], input: Option<&str>) -> Out {
        let mut c = self.p.command(args);
        for (k, v) in env {
            c.env(k, v);
        }
        c.stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        c.stdin(if input.is_some() {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        });
        let mut child = c.spawn().unwrap();
        if let Some(t) = input {
            child.stdin.take().unwrap().write_all(t.as_bytes()).unwrap();
        }
        let o = child.wait_with_output().unwrap();
        Out {
            code: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    fn sync(&self) {
        self.p.ok(&["issue", "sync"]);
    }
}

impl Bed for World {
    fn p(&self) -> &Project {
        &self.p
    }

    fn copy(&self) -> PathBuf {
        World::copy(self)
    }

    fn retitle(&self, key: &str, title: &str) {
        self.change_on_github(|st| {
            st["items"][key]["title"] = json!(title);
            st["items"][key]["updatedAt"] = json!("2031-03-04T09:59:00Z");
        });
    }

    fn comments(&self, key: &str) -> Vec<String> {
        self.github()["items"][key]["comments"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["body"].as_str().unwrap().to_string())
            .collect()
    }

    fn break_it(&self) {
        std::fs::write(self.state.with_extension("fail"), "graphql").unwrap();
    }

    fn delete(&self, key: &str) {
        self.change_on_github(|st| {
            st["items"].as_object_mut().unwrap().remove(key);
        });
    }

    fn tracker(&self) -> &'static str {
        "github"
    }

    /// Every call fails as the network would, until `back`.
    fn away(&self) {
        let line = "\tconnection refused\n";
        std::fs::write(self.state.with_extension("failures"), line.repeat(500)).unwrap();
    }

    fn back(&self) {
        std::fs::write(self.state.with_extension("failures"), "").unwrap();
    }

    fn slow_next(&self) -> bool {
        std::fs::write(
            self.state.with_extension("failures"),
            "-R someone/thing\tHTTP 429: Too Many Requests\n",
        )
        .unwrap();
        true
    }

    fn arm(&self, pattern: &str, err: &str) -> bool {
        let file = self.state.with_extension("armed");
        let mut text = std::fs::read_to_string(&file).unwrap_or_default();
        text.push_str(&format!("{pattern}\t{err}\n"));
        std::fs::write(&file, text).unwrap();
        true
    }

    fn disarm(&self) {
        // Only the hang: a refusal armed for a write still waiting stays for its send.
        let file = self.state.with_extension("armed");
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let kept: Vec<&str> = text
            .lines()
            .filter(|l| !l.ends_with("\tAFTER HANG"))
            .collect();
        std::fs::write(&file, as_lines(&kept)).unwrap();
    }
}

// ---------------------------------------------------------------------- the tests

/// A repository past a hundred labels and milestones, and an item past twenty labels, are
/// synced whole, each paged as GitHub pages them: the stand-in serves 250 labels, 150 milestones
/// and an item of 45 labels (a hundred to a page for the lists, twenty on the item, the rest
/// fifty to a page by `node`). Before, every sync of such a repository failed.
fn labels_and_milestones_past_a_page_are_synced_whole() {
    let w = World::new("");
    w.change_on_github(|g| {
        g["labels"] = (0..250)
            .map(|i| json!({"name": format!("l{i:03}"), "description": "", "color": "000000"}))
            .collect();
        g["milestones"] = (1..=150)
            .map(|i| {
                json!({"number": i, "title": format!("m{i:03}"), "state": "OPEN", "description": "",
                "dueOn": null, "url": format!("https://github.com/{REPO}/milestone/{i}")})
            })
            .collect();
        g["items"]["1"]["labels"]["nodes"] = (0..45)
            .map(|i| json!({"name": format!("l{i:03}")}))
            .collect();
    });
    let out = w.p.ok(&["issue", "sync"]);
    assert!(out.contains("fetched"), "{out}");
    let item: Value = serde_json::from_str(&w.p.ok(&["issue", "--json", "view", "1"])).unwrap();
    let labels = item["labels"].as_array().map_or(0, Vec::len);
    assert_eq!(labels, 45, "{item}");
    let lists = std::fs::read_to_string(w.copy().join("labels.md")).unwrap();
    assert!(lists.contains("l000") && lists.contains("l249"), "{lists}");
    let ms = std::fs::read_to_string(w.copy().join("milestones.md")).unwrap();
    assert!(ms.contains("m001") && ms.contains("m150"), "{ms}");
}

fn pull_requests_reviews_and_commits_are_rendered() {
    let w = World::new("");
    let out = w.p.ok(&["issue", "sync"]);
    assert!(out.contains("4 fetched"), "{out}");
    let copy = w.copy();
    let one: Value =
        serde_json::from_str(&std::fs::read_to_string(copy.join("raw/1.json")).unwrap()).unwrap();
    assert_eq!(
        one["title"], "The thing breaks on Tuesdays",
        "what GitHub returned, kept whole"
    );
    let md = std::fs::read_to_string(copy.join("1.md")).unwrap();
    assert!(
        md.starts_with("# #1: The thing breaks on Tuesdays\n"),
        "{md}"
    );
    assert!(
        md.contains("See [#2](2.md) and {{now}}."),
        "a body is copied as written, never stamped: {md}"
    );
    assert!(md.contains("Seen on Wednesday too."));
    assert!(
        md.contains("- Closed by pull requests:")
            || md.contains("| Labels | [bug](labels.md#bug) |"),
        "{md}"
    );
    let pr = std::fs::read_to_string(copy.join("3.md")).unwrap();
    assert!(
        pr.contains("| State | merged |")
            && pr.contains("- Closes: [#1](1.md)")
            && pr.contains("A nit here."),
        "{pr}"
    );
    let two = std::fs::read_to_string(copy.join("2.md")).unwrap();
    assert!(
        two.contains("What if it knew `#1`?"),
        "code is left alone: {two}"
    );
    // Nothing changed on GitHub: nothing changes in the copy.
    let out = w.p.ok(&["issue", "sync"]);
    assert!(out.contains("0 files added, 0 changed"), "{out}");
}

/// The project's configuration with its zone changed, and allowed again.
fn set_zone(w: &World, zone: &str) {
    let path = w.p.path().join("linear-time.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let set = Regex::new(r#"zone = "[^"]*""#)
        .unwrap()
        .replace(&text, format!("zone = \"{zone}\""));
    std::fs::write(&path, set.as_ref()).unwrap();
    // A changed file is allowed afresh, as a person would after reading what changed.
    w.p.ok(&["allow", "--yes"]);
}

fn times_are_shown_in_the_zone() {
    let w = World::new("");
    set_zone(&w, "America/New_York");
    w.sync();
    // #1 opened 2031-03-01T08:00:00Z: 03:00 in New York, before its summer hour.
    let page = w.p.ok(&["issue", "view", "1"]);
    assert!(
        page.contains("| Opened | 2031-03-01 03:00 -05:00 |"),
        "{page}"
    );
    assert!(
        page.contains("### someone, 2031-03-03 03:30 -05:00"),
        "{page}"
    );
    let pr = w.p.ok(&["issue", "view", "3"]);
    assert!(
        pr.contains("| Merged | yes, 2031-03-02 03:00 -05:00 |"),
        "{pr}"
    );
    // As stored, on asking.
    let stored = w.p.ok(&["issue", "view", "1", "--utc"]);
    assert!(
        stored.contains("| Opened | 2031-03-01T08:00:00Z |"),
        "{stored}"
    );
    // The page on disk is in the zone too; the JSON kept is not.
    let disk = std::fs::read_to_string(w.copy().join("1.md")).unwrap();
    assert!(
        disk.contains("| Opened | 2031-03-01 03:00 -05:00 |"),
        "{disk}"
    );
    let kept = std::fs::read_to_string(w.copy().join("items/1.json")).unwrap();
    assert!(kept.contains("2031-03-01T08:00:00Z"), "{kept}");
    // A zone for one call shows the page in it, and writes no file.
    let before = std::fs::read_to_string(w.copy().join("1.md")).unwrap();
    let o = w.with_env(
        &["issue", "view", "1"],
        &[("LINEAR_TIME_ZONE", "Asia/Kolkata")],
        None,
    );
    assert!(
        o.stdout.contains("| Opened | 2031-03-01 13:30 +05:30 |"),
        "{}",
        o.stdout
    );
    assert_eq!(
        std::fs::read_to_string(w.copy().join("1.md")).unwrap(),
        before
    );
    // The project's zone changed: the next update renders every page again, with no fetch
    // of the items that did not change.
    set_zone(&w, "Asia/Tokyo");
    let out = w.p.ok(&["issue", "sync"]);
    assert!(out.contains("0 files added"), "{out}");
    let disk = std::fs::read_to_string(w.copy().join("1.md")).unwrap();
    assert!(
        disk.contains("| Opened | 2031-03-01 17:00 +09:00 |"),
        "{disk}"
    );
    let two = std::fs::read_to_string(w.copy().join("2.md")).unwrap();
    assert!(
        two.contains("+09:00 |"),
        "every page, not only what changed: {two}"
    );
}

fn since_is_a_day_in_the_zone() {
    let w = World::new("");
    // #2 changed at 02:00 on the 4th, UTC: still the 3rd in New York.
    w.change_on_github(|st| st["items"]["2"]["updatedAt"] = json!("2031-03-04T02:00:00Z"));
    w.sync();
    assert!(
        w.p.ok(&["issue", "list", "--since", "2031-03-04"])
            .contains("#2 ")
    );
    set_zone(&w, "America/New_York");
    assert!(
        !w.p.ok(&["issue", "list", "--since", "2031-03-04"])
            .contains("#2 ")
    );
    assert!(
        w.p.ok(&["issue", "list", "--since", "2031-03-03"])
            .contains("#2 ")
    );
}

fn view_live_reads_github_and_refreshes_the_copy() {
    let w = World::new("");
    w.sync();
    w.change_on_github(|st| st["items"]["1"]["body"] = json!("It breaks less now."));
    assert!(
        w.p.ok(&["issue", "view", "1"]).contains("It breaks.\n"),
        "the copy, not yet refreshed"
    );
    assert!(
        w.p.ok(&["issue", "view", "1", "--live"])
            .contains("It breaks less now.")
    );
    assert!(
        w.p.ok(&["issue", "view", "1"])
            .contains("It breaks less now."),
        "the copy refreshed on the way"
    );
}

fn mark_and_refuse_are_kept() {
    let w =
        World::new("mark = '^\\[bot\\]: '\n[trackers.github.refuse]\npasswords = '(?i)password'\n");
    w.sync();
    let o =
        w.p.run(&["issue", "comment", "1", "-"], Some("no mark here"));
    assert!(
        o.stderr
            .contains("the first line of standard input does not match [trackers.github] mark"),
        "{}",
        o.stderr
    );
    let o = w.p.run(
        &["issue", "comment", "1", "-"],
        Some("[bot]: the Password is x"),
    );
    assert!(o.stderr.contains("refuse"), "{}", o.stderr);
    let o =
        w.p.run(&["issue", "comment", "1", "-"], Some("[bot]: fine"));
    assert_eq!(o.code, 0, "{}", o.stderr);
}

fn a_refresh_that_fails_is_queued_and_synced_later() {
    let w = World::new("");
    w.sync();
    let o = w.with_env(
        &["issue", "comment", "2", "-"],
        &[("FAKE_GH_FAIL", "graphql")],
        Some("A note."),
    );
    assert_eq!(o.code, 0, "the comment was posted: {}", o.stderr);
    assert!(
        o.stderr.contains("queued for the next sync"),
        "{}",
        o.stderr
    );
    assert_eq!(
        w.p.ok(&["issue", "pending"]).trim(),
        "refreshes waiting: #2"
    );
    // A view of a queued item reads GitHub, not the copy that lacks the comment.
    assert!(w.p.ok(&["issue", "view", "2"]).contains("A note."));
    w.p.ok(&["issue", "sync"]);
    assert_eq!(w.p.ok(&["issue", "pending"]).trim(), "nothing pending");
}

fn list_and_search_filter() {
    let w = World::new("");
    w.sync();
    let open = w.p.ok(&["issue", "list"]);
    assert!(
        open.contains("#1 [open]") && open.contains("#2 [open]") && !open.contains("#4"),
        "{open}"
    );
    assert!(
        w.p.ok(&["issue", "list", "--closed"])
            .contains("#4 [closed] Old and done")
    );
    assert!(
        w.p.ok(&["issue", "list", "--prs", "--closed"])
            .contains("#3 PR [merged]")
    );
    // `--all` lists open and closed alike; a filter alone leaves the default (open) as it is.
    let all = w.p.ok(&["issue", "list", "--all"]);
    assert!(
        all.contains("#1 [open]") && all.contains("#4 [closed]"),
        "{all}"
    );
    assert!(
        !w.p.ok(&["issue", "list", "--issues"]).contains("#4 "),
        "a filter alone still lists open ones alone"
    );
    assert!(
        w.p.ok(&["issue", "list", "--issues", "--all"])
            .contains("#4 [closed]")
    );
    w.p.fails(&["issue", "list", "--open", "--all"]);
    let bug = w.p.ok(&["issue", "list", "--label", "bu"]);
    assert!(bug.contains("#1") && !bug.contains("#2"), "{bug}");
    assert!(
        !w.p.ok(&["issue", "list", "--no-label", "bug"])
            .contains("#1 ")
    );
    let found = w.p.ok(&["issue", "search", "wednesday"]);
    assert!(
        found.contains("#1 [open]") && found.contains("Seen on Wednesday too."),
        "{found}"
    );
    assert!(
        !w.p.ok(&["issue", "search", "wednesday", "--in", "body"])
            .contains("#1")
    );
    assert!(
        w.p.ok(&["issue", "search", "/tues?day/", "--in", "title", "--titles"])
            .contains("#3 PR [merged] Fix the Tuesday break")
    );
    assert!(
        w.p.ok(&["issue", "search", "nit"]).contains("#3"),
        "review comments are searched"
    );
    assert!(
        w.p.fails(&["issue", "search", "/(/"])
            .contains("not a regular expression")
    );
}

#[cfg(feature = "sql")]
fn sql_world() -> World {
    let w = World::new(
        "[trackers.github.views]\nbugs = \"SELECT number, title FROM issues WHERE array_has(labels, 'bug')\"\n\
         open_bugs = \"SELECT b.number FROM bugs b JOIN issues i ON i.number = b.number WHERE i.state = 'open'\"\n",
    );
    w.sync();
    w
}

#[cfg(feature = "sql")]
fn sql_reads_the_copy_and_says_its_age() {
    let w = sql_world();
    let out = w.p.ok(&[
        "issue",
        "sql",
        "SELECT number, title, native_state AS state FROM issues ORDER BY number",
    ]);
    assert!(
        out.starts_with(
            "(the copy as brought up to date with someone/thing on GitHub at 2031-03-04 10:00 UTC)\n"
        ),
        "{out}"
    );
    for want in [
        "| 1      | The thing breaks on Tuesdays | open   |",
        "| 3      | Fix the Tuesday break        | merged |",
        "| 4      | Old and done                 | closed |",
    ] {
        assert!(out.contains(want), "{want}\n{out}");
    }
    let before = suite::calls(&w);
    w.p.ok(&["issue", "sql", "SELECT 1"]);
    assert_eq!(
        suite::calls(&w),
        before,
        "a fresh copy is read with no call"
    );
    assert_eq!(
        w.p.ok(&[
            "issue",
            "sql",
            "--format",
            "csv",
            "SELECT key, tracker, state FROM issues WHERE number = 3"
        ]),
        "key,tracker,state\n3,github,closed\n"
    );
}

#[cfg(feature = "sql")]
fn sql_lists_unnested_joined_and_typed() {
    let w = sql_world();
    let q = |sql: &str| w.p.ok(&["issue", "sql", "--format", "csv", sql]);
    assert_eq!(
        q("SELECT number FROM issues WHERE 'bug' = ANY(labels)"),
        "number\n1\n"
    );
    assert_eq!(
        q("SELECT number FROM issues WHERE array_has(labels, 'fix')"),
        "number\n3\n"
    );
    assert_eq!(
        q("SELECT number, labels FROM issues WHERE number = 3"),
        "number,labels\n3,[fix]\n",
        "a list in CSV is written as the table shows it"
    );
    assert_eq!(
        q("SELECT label, count(*) AS n FROM labels GROUP BY label ORDER BY label"),
        "label,n\nbug,1\nfix,1\n"
    );
    assert_eq!(
        q("SELECT kind, count(*) AS n FROM comments GROUP BY kind ORDER BY kind"),
        "kind,n\ncomment,1\ncommit,1\nreview,1\nreview comment,1\n"
    );
    assert_eq!(
        q("SELECT from_key, to_key, kind FROM links"),
        "from_key,to_key,kind\n3,1,closes\n"
    );
    let t =
        q("SELECT arrow_typeof(updated_at) AS t, arrow_typeof(labels) AS l FROM issues LIMIT 1");
    assert!(t.contains("UTC"), "{t}");
    assert_eq!(
        q("SELECT body FROM issues WHERE number = 1"),
        "body\n\"It breaks.\n\nSee #2 and {{now}}.\"\n",
        "a body comes out as it went in"
    );
    let tokyo = q("SELECT updated_at AT TIME ZONE 'Asia/Tokyo' AS t FROM issues WHERE number = 1");
    assert!(tokyo.contains("2031-03-03T17:00:00"), "{tokyo}");
}

#[cfg(feature = "sql")]
fn sql_formats_views_and_schema() {
    let w = sql_world();
    let json: Value = serde_json::from_str(&w.p.ok(&[
        "issue",
        "sql",
        "--format",
        "json",
        "SELECT number FROM issues WHERE number < 3 ORDER BY number",
    ]))
    .unwrap();
    assert_eq!(json["rows"], json!([{"number": 1}, {"number": 2}]));
    assert!(
        json["copy"]
            .as_str()
            .unwrap()
            .contains("2031-03-04 10:00 UTC")
    );
    assert_eq!(
        w.p.ok(&[
            "issue",
            "sql",
            "--format",
            "ndjson",
            "SELECT number FROM issues WHERE number = 1"
        ]),
        "{\"number\":1}\n"
    );
    assert!(
        w.p.ok(&["issue", "sql", "--view", "open_bugs", "--format", "csv"])
            .contains("number\n1\n")
    );
    assert!(
        w.p.fails(&["issue", "sql", "--view", "nope"])
            .contains("saved: bugs, open_bugs")
    );
    let schema = w.p.ok(&["issue", "sql", "--schema"]);
    for want in [
        "issues: one row",
        "comments:",
        "labels:",
        "assignees:",
        "links:",
        "updated_at    timestamp (UTC)",
    ] {
        assert!(schema.contains(want), "{want}\n{schema}");
    }
    w.p.write("q.sql", "SELECT count(*) AS n FROM issues");
    assert_eq!(
        w.p.ok(&["issue", "sql", "-f", "q.sql", "--format", "csv"]),
        "n\n4\n"
    );
    assert!(
        w.p.ok(&["issue", "sql", "SHOW TABLES"])
            .contains("open_bugs")
    );
}

#[cfg(feature = "sql")]
fn sql_says_no_rows_and_where_terms_is_kept() {
    let w = sql_world();
    let none = w.p.ok(&[
        "issue",
        "sql",
        "SELECT number FROM issues WHERE number > 1000",
    ]);
    assert!(none.ends_with("\nno rows\n"), "{none}");
    let err = w.p.fails(&["issue", "sql", "SELECT term FROM terms"]);
    assert!(err.contains("level = \"tables+text\""), "{err}");
}

#[cfg(feature = "sql")]
fn sql_refuses_all_but_reading() {
    let w = sql_world();
    for stmt in [
        "CREATE EXTERNAL TABLE t STORED AS CSV LOCATION '/etc/hosts'",
        "COPY (SELECT 1) TO 'out.csv'",
        "INSERT INTO labels VALUES ('1', 1, 'x')",
        "CREATE TABLE t AS SELECT 1",
        "DROP TABLE issues",
        "SET datafusion.execution.batch_size = 1",
    ] {
        let e = w.p.fails(&["issue", "sql", stmt]);
        assert!(
            e.to_lowercase().contains("not supported") || e.contains("refused"),
            "{stmt}: {e}"
        );
    }
    assert!(!w.p.path().join("out.csv").exists());
    assert!(
        w.p.ok(&["issue", "sql", "EXPLAIN SELECT 1"])
            .contains("plan")
    );
}

#[cfg(feature = "sql")]
fn sql_on_an_empty_a_stale_and_an_offline_copy() {
    let w = World::new("");
    assert!(
        w.p.fails(&["issue", "sql", "--offline", "SELECT 1"])
            .contains("the copy is empty")
    );
    w.sync();
    w.change_on_github(|st| {
        st["items"]["2"]["title"] = json!("Changed since");
        st["items"]["2"]["updatedAt"] = json!("2031-03-04T09:59:00Z");
    });
    let later = [("LINEAR_TIME_TEST_NOW", "2031-03-04T10:45:00Z")];
    let o = w.with_env(
        &[
            "issue",
            "sql",
            "--offline",
            "--format",
            "csv",
            "SELECT title FROM issues WHERE number = 2",
        ],
        &later,
        None,
    );
    assert_eq!(o.stdout, "title\nAn idea about the timer\n");
    assert!(
        o.stderr.contains("2031-03-04 10:00 UTC"),
        "an offline answer says how old it is: {}",
        o.stderr
    );
    let o = w.with_env(
        &[
            "issue",
            "sql",
            "--format",
            "csv",
            "SELECT title FROM issues WHERE number = 2",
        ],
        &later,
        None,
    );
    assert_eq!(o.stdout, "title\nChanged since\n", "{}", o.stderr);
}

#[cfg(feature = "sql")]
const VIEWS: &str = "[trackers.github.views]\nbugs = \"SELECT number, title FROM issues WHERE array_has(labels, 'bug')\"\n";

/// The first half's queries, each a different reach into the tables.
#[cfg(feature = "sql")]
const QUERIES: &[&str] = &[
    "SELECT key, number, tracker, kind, title, state, native_state, author, created_at, updated_at, closed_at, milestone, labels, assignees, comments, parent, url, extra FROM issues ORDER BY number",
    "SELECT number, body FROM issues ORDER BY number",
    "SELECT number FROM issues WHERE 'bug' = ANY(labels)",
    "SELECT label, count(*) AS n FROM labels GROUP BY label ORDER BY label",
    "SELECT * FROM comments ORDER BY number, id",
    "SELECT kind, count(*) AS n FROM comments GROUP BY kind ORDER BY kind",
    "SELECT * FROM links ORDER BY from_key, to_key",
    "SELECT * FROM assignees",
    "SELECT * FROM bugs",
    "SELECT count(*) AS n FROM issues WHERE body LIKE '%breaks%'",
];

#[cfg(feature = "sql")]
fn answers(w: &World) -> Vec<String> {
    QUERIES
        .iter()
        .map(|q| w.p.ok(&["issue", "sql", "--format", "csv", q]))
        .collect()
}

#[cfg(feature = "sql")]
fn indexed_world(index: &str) -> World {
    let w = World::new(&format!("{VIEWS}[trackers.github.index]\n{index}"));
    w.sync();
    w
}

#[cfg(feature = "sql")]
fn index_files(w: &World) -> BTreeMap<String, std::time::SystemTime> {
    std::fs::read_dir(w.copy().join("index"))
        .map(|d| {
            d.flatten()
                .map(|e| {
                    (
                        e.file_name().to_string_lossy().into_owned(),
                        e.metadata().unwrap().modified().unwrap(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(feature = "sql")]
fn sql_answers_the_same_at_every_level() {
    let plain = indexed_world("level = \"none\"\n");
    assert!(index_files(&plain).is_empty(), "level none keeps no index");
    let want = answers(&plain);
    assert!(want[1].contains("{{now}}"), "{}", want[1]);
    for index in [
        "level = \"tables\"\n",
        "level = \"tables\"\nchunk = 2\n",
        "level = \"tables\"\nbodies = \"inline\"\nchunk = 3\n",
        "level = \"tables\"\nbodies = \"none\"\nchunk = 2\n",
        "level = \"tables+text\"\ntext = [\"title\", \"body\", \"comments\"]\nchunk = 1\n",
    ] {
        let w = indexed_world(index);
        let files = index_files(&w);
        assert!(files.contains_key("manifest.json"), "{index}: {files:?}");
        assert_eq!(answers(&w), want, "{index}");
    }
}

#[cfg(feature = "sql")]
fn sql_index_kept_by_chunk_and_by_settings() {
    let w = indexed_world("level = \"tables\"\nchunk = 2\n");
    let names: Vec<String> = index_files(&w).into_keys().collect();
    for want in [
        "issues-0.arrow",
        "issues-1.arrow",
        "issues_bodies-0.arrow",
        "comments_bodies-1.arrow",
        "links-0.arrow",
    ] {
        assert!(names.contains(&want.to_string()), "{want}: {names:?}");
    }
    // A write to #4 rewrites chunk 1 (items 3 and 4) and leaves chunk 0 as it was.
    let before = index_files(&w);
    std::thread::sleep(Duration::from_millis(20));
    w.p.run(&["issue", "comment", "4", "-"], Some("Reopened in spirit."));
    let after = index_files(&w);
    assert_eq!(before["issues-0.arrow"], after["issues-0.arrow"]);
    assert_eq!(before["comments-0.arrow"], after["comments-0.arrow"]);
    assert_ne!(before["comments-1.arrow"], after["comments-1.arrow"]);
    assert_eq!(
        w.p.ok(&[
            "issue",
            "sql",
            "--format",
            "csv",
            "SELECT body FROM comments WHERE number = 4"
        ]),
        "body\nReopened in spirit.\n"
    );
    let status = w.p.ok(&["issue", "index", "status"]);
    assert!(status.contains("4 items"), "{status}");
    assert!(status.contains("2 chunks"), "{status}");
    assert!(status.contains("fresh"), "{status}");
}

#[cfg(feature = "sql")]
fn sql_hand_edits_are_answered_from_the_json() {
    let w = indexed_world("level = \"tables\"\nchunk = 2\n");
    let q = |sql: &str| w.p.ok(&["issue", "sql", "--format", "csv", sql]);
    // A JSON file edited by hand: the query answers from it, and the index is built again.
    let path = w.copy().join("items/2.json");
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    v["title"] = json!("Edited by hand");
    std::fs::write(&path, serde_json::to_string_pretty(&v).unwrap()).unwrap();
    assert_eq!(
        q("SELECT title FROM issues WHERE number = 2"),
        "title\nEdited by hand\n"
    );
    // A chunk damaged by hand: the query still answers from the JSON.
    let chunk = w.copy().join("index/issues-0.arrow");
    std::fs::write(&chunk, b"not an arrow file").unwrap();
    assert_eq!(
        q("SELECT number, title FROM issues WHERE number <= 2 ORDER BY number"),
        "number,title\n1,The thing breaks on Tuesdays\n2,Edited by hand\n"
    );
    assert_ne!(std::fs::read(&chunk).unwrap(), b"not an arrow file");
    // A chunk whose lock is busy is built in memory for the answer, and written later.
    std::fs::write(&chunk, b"damaged again").unwrap();
    let mut holder = suite::holder(&w);
    let o = w.with_env(
        &[
            "issue",
            "sql",
            "--offline",
            "--format",
            "csv",
            "SELECT title FROM issues WHERE number = 1",
        ],
        &[],
        None,
    );
    holder.kill().unwrap();
    holder.wait().unwrap();
    assert_eq!(
        o.stdout, "title\nThe thing breaks on Tuesdays\n",
        "{}",
        o.stderr
    );
    assert_eq!(std::fs::read(&chunk).unwrap(), b"damaged again");
    // A file touched and not changed is hashed, found the same, and nothing is built again.
    q("SELECT 1");
    let before = index_files(&w);
    std::thread::sleep(Duration::from_millis(20));
    let text = std::fs::read(w.copy().join("items/1.json")).unwrap();
    std::fs::write(w.copy().join("items/1.json"), text).unwrap();
    q("SELECT count(*) FROM issues");
    let after = index_files(&w);
    assert_eq!(before["issues-0.arrow"], after["issues-0.arrow"]);
}

#[cfg(feature = "sql")]
fn sql_index_dropped_rebuilt_and_switched() {
    let w = indexed_world("level = \"tables\"\n");
    assert!(w.p.ok(&["issue", "index", "drop"]).contains("dropped"));
    assert!(!w.copy().join("index").exists());
    assert!(w.p.ok(&["issue", "index", "status"]).contains("none built"));
    let want = answers(&w);
    assert!(
        w.copy().join("index/manifest.json").exists(),
        "a query builds it"
    );
    assert!(w.p.ok(&["issue", "index", "rebuild"]).contains("1 chunks"));
    assert_eq!(answers(&w), want);
    // Other settings: the old files go, the new are built.
    let cfg = w.p.path().join("linear-time.toml");
    let text = std::fs::read_to_string(&cfg).unwrap();
    std::fs::write(
        &cfg,
        text.replace(
            "level = \"tables\"",
            "level = \"tables\"\nbodies = \"inline\"",
        ),
    )
    .unwrap();
    // A changed file is obeyed in full again only once allowed again.
    w.p.ok(&["allow", "--yes"]);
    assert_eq!(answers(&w), want);
    let names: Vec<String> = index_files(&w).into_keys().collect();
    assert!(!names.iter().any(|n| n.contains("_bodies")), "{names:?}");
}

#[cfg(feature = "sql")]
fn sql_terms_are_joined() {
    let w = indexed_world("level = \"tables+text\"\ntext = [\"title\", \"comments\"]\n");
    assert_eq!(
        w.p.ok(&[
            "issue",
            "sql",
            "--format",
            "csv",
            "SELECT DISTINCT i.number, t.field FROM terms t JOIN issues i ON i.number = t.number \
             WHERE t.term IN ('tuesdays', 'wednesday') ORDER BY i.number, t.field"
        ]),
        "number,field\n1,comments\n1,title\n"
    );
    assert_eq!(
        w.p.ok(&[
            "issue",
            "sql",
            "--format",
            "csv",
            "SELECT count(*) AS n FROM terms WHERE field = 'body'"
        ]),
        "n\n0\n",
        "only the fields configured are kept"
    );
    // Without tables+text there is no such table.
    let plain = indexed_world("level = \"tables\"\n");
    assert!(
        plain
            .p
            .fails(&["issue", "sql", "SELECT * FROM terms"])
            .contains("terms")
    );
}

#[cfg(feature = "sql")]
fn sql_two_writers_and_a_reader() {
    let w = indexed_world("level = \"tables\"\nchunk = 2\n");
    let spawn = |args: &[&str], input: &[u8]| {
        let mut c =
            w.p.command(args)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
        c.stdin.take().unwrap().write_all(input).unwrap();
        c
    };
    let a = spawn(&["issue", "comment", "1", "-"], b"From the first.");
    let b = spawn(&["issue", "comment", "4", "-"], b"From the second.");
    let readers: Vec<_> = (0..3)
        .map(|_| {
            spawn(
                &[
                    "issue",
                    "sql",
                    "--format",
                    "csv",
                    "SELECT count(*) AS n FROM issues",
                ],
                b"",
            )
        })
        .collect();
    assert!(a.wait_with_output().unwrap().status.success());
    assert!(b.wait_with_output().unwrap().status.success());
    for r in readers {
        let o = r.wait_with_output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        assert_eq!(String::from_utf8_lossy(&o.stdout), "n\n4\n");
    }
    assert_eq!(
        w.p.ok(&[
            "issue",
            "sql",
            "--format",
            "csv",
            "SELECT number, body FROM comments WHERE body LIKE 'From the%' ORDER BY number"
        ]),
        "number,body\n1,From the first.\n4,From the second.\n"
    );
}

#[cfg(not(feature = "sql"))]
fn a_build_without_sql_leaves_an_index_alone() {
    let w = World::new("[trackers.github.index]\nlevel = \"tables\"\n");
    let manifest = w.p.copy_dir("github").join("index/manifest.json");
    std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    std::fs::write(&manifest, "left alone\n").unwrap();
    let o = w.with_env(&["issue", "sync"], &[], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(!o.stderr.contains("index"), "{}", o.stderr);
    assert_eq!(
        std::fs::read_to_string(w.copy().join("index/manifest.json")).unwrap(),
        "left alone\n"
    );
    assert!(
        w.p.fails(&["issue", "index", "status"])
            .contains("without the `sql` feature")
    );
}

fn a_build_needs_a_repository_named() {
    let p = Project::utc();
    assert!(p.fails(&["issue", "list"]).contains("names no tracker"));
}

// ---------------------------------------------------------------------- the runner

fn requests_ask_for_batches_of_the_size_set() {
    let w = World::new("[trackers.github.requests]\nbatch = 3\n");
    w.p.ok(&["issue", "sync"]);
    let log = w.p.path().join("gh.log");
    std::fs::write(&log, "").unwrap();
    w.p.ok(&["issue", "refresh", "1", "2", "3", "4"]);
    let asked: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter(|l| l.contains("items]"))
        .map(String::from)
        .collect();
    assert_eq!(
        asked,
        [
            "api graphql --input - [3 items]",
            "api graphql --input - [1 items]"
        ]
    );
    // Past the adapter's limit, clamped and said.
    let w = World::new("[trackers.github.requests]\nbatch = 500\nat_once = 9\n");
    let c = w.p.ok(&["config"]);
    assert!(
        c.contains("# batch = 500 is clamped to 50: the most GitHub takes"),
        "{c}"
    );
    assert!(
        c.contains("# at_once = 9 is clamped to 4: the most GitHub takes"),
        "{c}"
    );
}

/// The mend itself: each call's trace line is written while the interval's lock is held,
/// with the very time the interval records as the last call, so the trace shows the spacing the
/// lock keeps, whatever the scheduler does once the lock is let go. After each call, the last
/// trace line's time is the one recorded (to the millisecond the trace keeps).
fn a_calls_trace_is_the_time_the_interval_kept() {
    let w = World::new("[trackers.github.requests]\nmin_interval = \"300 ms\"\n");
    let calls = w.p.path().join("calls.log");
    let env = [("LINEAR_TIME_TRACE_CALLS", calls.to_str().unwrap())];
    w.with_env(&["issue", "sync"], &env, None);
    for _ in 0..4 {
        w.with_env(&["issue", "view", "1", "--live"], &env, None);
        let traced: f64 = std::fs::read_to_string(&calls)
            .unwrap()
            .lines()
            .last()
            .and_then(|l| l.split(' ').next())
            .and_then(|t| t.parse().ok())
            .unwrap();
        let kept: Value = serde_json::from_str(
            &std::fs::read_to_string(w.copy().join(".requests.json")).unwrap(),
        )
        .unwrap();
        let kept = kept["last"].as_f64().unwrap();
        assert_eq!(
            format!("{traced:.3}"),
            format!("{kept:.3}"),
            "the trace's time is not the interval's"
        );
    }
}

fn requests_keep_the_interval_across_processes() {
    let w = World::new("[trackers.github.requests]\nmin_interval = \"300 ms\"\n");
    let calls = w.p.path().join("calls.log");
    let env = [("LINEAR_TIME_TRACE_CALLS", calls.to_str().unwrap())];
    w.with_env(&["issue", "sync"], &env, None);
    // Two processes at once: their calls are spaced all the same.
    let a = {
        let mut c = w.p.command(&["issue", "view", "1", "--live"]);
        c.env(env[0].0, env[0].1);
        c.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        c.spawn().unwrap()
    };
    w.with_env(&["issue", "view", "2", "--live"], &env, None);
    let _ = { a }.wait();
    let mut times: Vec<f64> = std::fs::read_to_string(&calls)
        .unwrap()
        .lines()
        .map(|l| l.split(' ').next().unwrap().parse().unwrap())
        .collect();
    times.sort_by(f64::total_cmp);
    assert!(times.len() >= 4, "{times:?}");
    for pair in times.windows(2) {
        assert!(
            pair[1] - pair[0] >= 0.29,
            "calls {pair:?} closer than 300 ms"
        );
    }
}

fn requests_try_a_passing_fault_again_and_not_a_lasting_one() {
    let w = World::new("");
    w.p.ok(&["issue", "sync"]);
    let calls = w.p.path().join("calls.log");
    let env = [("LINEAR_TIME_TRACE_CALLS", calls.to_str().unwrap())];
    let count = || {
        std::fs::read_to_string(&calls)
            .unwrap_or_default()
            .lines()
            .count()
    };
    // A clean view's calls, to count the tries against.
    w.with_env(&["issue", "view", "1", "--live"], &env, None);
    let clean = count();
    std::fs::write(&calls, "").unwrap();
    let told = w.state.with_extension("failures");
    std::fs::write(
        &told,
        "graphql\tHTTP 502: Bad Gateway\ngraphql\tconnection reset by peer\n",
    )
    .unwrap();
    let o = w.with_env(&["issue", "view", "1", "--live"], &env, None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("The thing breaks on Tuesdays"));
    assert_eq!(count(), clean + 2, "two faults tried again, then as clean");
    std::fs::write(&calls, "").unwrap();
    std::fs::write(&told, "graphql\tHTTP 404: Not Found\n").unwrap();
    let o = w.with_env(&["issue", "view", "1", "--live"], &env, None);
    assert!(o.stderr.contains("HTTP 404: Not Found"), "{}", o.stderr);
    assert_eq!(count(), 1, "a lasting fault is not tried again");
    // Past retry's times: the fault, and how often it was tried.
    std::fs::write(&calls, "").unwrap();
    std::fs::write(&told, "graphql\tHTTP 503\n".repeat(9)).unwrap();
    let o = w.with_env(&["issue", "view", "1", "--live"], &env, None);
    assert!(o.stderr.contains("tried 4 times"), "{}", o.stderr);
}

fn requests_wait_out_a_word_to_slow_down_or_fail_on_it() {
    let w = World::new("");
    w.p.ok(&["issue", "sync"]);
    let told = w.state.with_extension("failures");
    std::fs::write(
        &told,
        "graphql\tHTTP 403: You have exceeded a secondary rate limit\n",
    )
    .unwrap();
    let o = w.p.run(&["issue", "view", "1", "--live"], None);
    assert_eq!(o.code, 0, "waited out: {}", o.stderr);
    let w = World::new("[trackers.github.requests]\non_limit = \"fail\"\n");
    w.p.ok(&["issue", "sync"]);
    let told = w.state.with_extension("failures");
    std::fs::write(&told, "graphql\tHTTP 429: Too Many Requests\n").unwrap();
    let o = w.p.run(&["issue", "view", "1", "--live"], None);
    assert!(
        o.stderr
            .contains("the tracker asks for fewer calls; on_limit = \"fail\""),
        "{}",
        o.stderr
    );
}

fn requests_that_ask_more_wait_for_allow() {
    // A directory's file, not yet allowed: more at once and more often wait; a smaller batch
    // (slowing the cache) applies at once.
    let w = World::new("");
    w.p.write(
        "sub/linear-time.toml",
        "[trackers.github.requests]\nat_once = 3\nmin_interval = \"0 s\"\nbatch = 5\n",
    );
    let config_in_sub = || {
        let o =
            w.p.command(&["config"])
                .current_dir(w.p.path().join("sub"))
                .output()
                .unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let c = config_in_sub();
    assert!(c.contains("at_once = 1\n"), "{c}");
    assert!(c.contains("batch = 5\n"), "{c}");
    w.p.ok(&["allow", "--yes", "sub"]);
    let c = config_in_sub();
    assert!(c.contains("at_once = 3\n"), "{c}");
}

const QUEUE_WRITES: &str =
    "[trackers.github.requests]\nwrites = \"queue\"\nretry = { times = 0 }\n";

fn comments_on(w: &World, n: &str) -> Vec<String> {
    w.github()["items"][n]["comments"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["body"].as_str().unwrap().to_string())
        .collect()
}

fn fail_next(w: &World, lines: &[&str]) {
    let mut text = lines.join("\n");
    text.push('\n');
    std::fs::write(w.state.with_extension("failures"), text).unwrap();
}

/// A write is never sent a second time by itself after a failure that may have reached
/// the tracker; one that failed before anything was sent is tried again.
fn a_write_that_may_have_been_posted_is_never_sent_twice() {
    // writes = "send": it fails, saying so, and the comment is there once.
    let w = World::new("");
    w.p.ok(&["issue", "sync"]);
    fail_next(&w, &["issue comment\tAFTER HTTP 502: Bad Gateway"]);
    let o = w.p.run(&["issue", "comment", "1", "-"], Some("once only"));
    assert_ne!(o.code, 0);
    assert!(
        o.stderr
            .contains("may have been posted: look before you retry"),
        "{}",
        o.stderr
    );
    let n = |w: &World, t: &str| comments_on(w, "1").iter().filter(|c| c.trim() == t).count();
    assert_eq!(n(&w, "once only"), 1);
    // A failure before anything was sent is tried again, and made once.
    fail_next(&w, &["issue comment\tconnection refused"]);
    let o =
        w.p.run(&["issue", "comment", "1", "-"], Some("refused first"));
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(n(&w, "refused first"), 1);
    // A create that may have been made is looked for, not made again.
    fail_next(&w, &["issue create\tAFTER HTTP 504: Gateway Timeout"]);
    let o =
        w.p.run(&["issue", "create", "Made once", "-"], Some("body"));
    assert_eq!(o.code, 0, "found by its title: {}", o.stderr);
    let made = w.github()["items"]
        .as_object()
        .unwrap()
        .values()
        .filter(|i| i["title"] == "Made once")
        .count();
    assert_eq!(made, 1);

    // writes = "queue": kept, marked, and not sent again without the person's word.
    let w = World::new(QUEUE_WRITES);
    w.p.ok(&["issue", "sync"]);
    fail_next(&w, &["issue comment\tHTTP 502: Bad Gateway"]);
    let o =
        w.p.run(&["issue", "comment", "1", "-"], Some("lost answer"));
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stderr.contains("MAY HAVE BEEN POSTED"), "{}", o.stderr);
    assert!(
        w.p.ok(&["issue", "pending"])
            .contains("MAY HAVE BEEN POSTED")
    );
    let o = w.p.run(&["issue", "pending", "--send"], None);
    assert!(
        o.stderr.contains("may have been posted already"),
        "{}",
        o.stderr
    );
    assert_eq!(n(&w, "lost answer"), 0, "not sent again by itself");
    // A later write to the same item waits behind it, its order kept.
    let o = w.p.run(&["issue", "comment", "1", "-"], Some("after it"));
    assert!(o.stderr.contains("NOT SENT"), "{}", o.stderr);
    // The person looked, and it is not there: sent, once, and what waited behind it too.
    let o = w.p.run(&["issue", "pending", "--resend", "1"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!((n(&w, "lost answer"), n(&w, "after it")), (1, 1));
}

/// What is sent is out of the store at once, so a drain killed between two sends sends
/// nothing again.
/// A sender killed during a send, once the tracker has the write and before its answer
/// comes, leaves the write held as "may have been posted", never sent a second time by itself.
fn a_sender_killed_mid_send_leaves_the_write_held() {
    let w = World::new(QUEUE_WRITES);
    w.p.ok(&["issue", "sync"]);
    fail_next(&w, &["\tconnection refused"; 12]);
    w.p.run(&["issue", "comment", "1", "-"], Some("posted once"));
    fail_next(&w, &["issue comment\tAFTER HANG"]);
    let mut c = w.p.command(&["issue", "pending", "--send"]);
    c.stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = c.spawn().unwrap();
    let t0 = std::time::Instant::now();
    while comments_on(&w, "1")
        .iter()
        .all(|c| c.trim() != "posted once")
    {
        assert!(
            t0.elapsed().as_secs() < 60,
            "the comment never reached the tracker"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    fail_next(&w, &[]);
    let o = w.p.run(&["issue", "pending", "--send"], None);
    assert!(o.stderr.contains("may have been posted"), "{}", o.stderr);
    let n = comments_on(&w, "1")
        .iter()
        .filter(|c| c.trim() == "posted once")
        .count();
    assert_eq!(n, 1, "posted twice");
    assert!(w.p.ok(&["issue", "pending"]).contains("comment on #1"));
}

fn a_drain_killed_between_sends_sends_nothing_twice() {
    let w = World::new(QUEUE_WRITES);
    w.p.ok(&["issue", "sync"]);
    // The tracker away for both writes (an empty pattern matches every call), then back.
    fail_next(&w, &["\tconnection refused"; 12]);
    w.p.run(
        &["issue", "comment", "1", "-"],
        Some("sent before the kill"),
    );
    w.p.run(&["issue", "close", "1"], None);
    fail_next(&w, &[]);
    let waiting = w.p.ok(&["issue", "pending"]);
    assert!(
        waiting.contains("comment on #1") && waiting.contains("close"),
        "{waiting}"
    );
    // The comment goes; the close (an api call) hangs; the drain is killed there.
    let mut c = w.p.command(&["issue", "pending", "--send"]);
    c.env("FAKE_GH_HANG", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = c.spawn().unwrap();
    let t0 = std::time::Instant::now();
    while comments_on(&w, "1")
        .iter()
        .all(|c| c.trim() != "sent before the kill")
    {
        assert!(t0.elapsed().as_secs() < 30, "the comment was never sent");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(300));
    child.kill().unwrap();
    child.wait().unwrap();
    let left = w.p.ok(&["issue", "pending"]);
    assert!(
        !left.contains("comment on #1"),
        "the sent comment is out of the store: {left}"
    );
    w.p.run(&["issue", "pending", "--send"], None);
    let n = comments_on(&w, "1")
        .iter()
        .filter(|c| c.trim() == "sent before the kill")
        .count();
    assert_eq!(n, 1);
}

/// While one `lt` sends the waiting writes (a send hanging), a write queued by another is
/// kept at once: the store's lock is not held across a send.
fn a_write_queued_while_another_sends_is_kept() {
    let w = World::new(QUEUE_WRITES);
    w.p.ok(&["issue", "sync"]);
    fail_next(&w, &["\tconnection refused"; 6]);
    w.p.run(&["issue", "close", "1"], None);
    fail_next(&w, &[]);
    assert!(w.p.ok(&["issue", "pending"]).contains("close"));
    // The close (an api call) hangs in the sender.
    let mut c = w.p.command(&["issue", "pending", "--send"]);
    c.env("FAKE_GH_HANG", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = c.spawn().unwrap();
    let t0 = std::time::Instant::now();
    while !w.p.ok(&["issue", "pending"]).contains("MAY HAVE BEEN") {
        assert!(
            t0.elapsed().as_secs() < 30,
            "the close was never marked in flight"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // A comment on the same item queues behind it, and is kept.
    let o =
        w.p.run(&["issue", "comment", "1", "-"], Some("queued meanwhile"));
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(o.code, 0, "{} {}", o.stdout, o.stderr);
    assert!(!o.stderr.contains("busy"), "{}", o.stderr);
    let left = w.p.ok(&["issue", "pending"]);
    assert!(
        left.contains("close") && left.contains("comment on #1"),
        "{left}"
    );
}

fn writes_wait_in_order_and_are_sent_later() {
    let w = World::new(QUEUE_WRITES);
    w.p.ok(&["issue", "sync"]);
    let before = comments_on(&w, "1").len();
    fail_next(
        &w,
        &[
            "issue comment\tconnection refused",
            "issue comment\tconnection refused",
        ],
    );
    let o = w.p.run(&["issue", "comment", "1", "-"], Some("first"));
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stdout
            .contains("1: comment on #1 queued as 1, not sent (0 ahead)"),
        "{}",
        o.stdout
    );
    assert!(
        o.stderr
            .contains("lt: NOT SENT: comment on #1 is queued as 1"),
        "{}",
        o.stderr
    );
    assert!(o.stderr.contains("connection refused"), "{}", o.stderr);
    // The tracker still cannot be reached: the next write waits behind the first, said in JSON.
    let o =
        w.p.run(&["issue", "--json", "comment", "1", "-"], Some("second"));
    let v: Value = serde_json::from_str(o.stdout.trim()).unwrap();
    assert_eq!(v["sent"], json!(false), "{v}");
    assert_eq!(
        (v["pending"].clone(), v["key"].clone(), v["ahead"].clone()),
        (json!(2), json!("1"), json!(1))
    );
    let p = w.p.ok(&["issue", "pending"]);
    assert!(
        p.contains("1  comment on #1, queued 10:00 (") && p.contains("tried 1 time; last:"),
        "{p}"
    );
    assert!(p.contains("2  comment on #1, queued 10:00"), "{p}");
    let v: Value = serde_json::from_str(w.p.ok(&["issue", "--json", "pending"]).trim()).unwrap();
    assert_eq!(v["writes"].as_array().unwrap().len(), 2);
    // A view says writes wait.
    let o = w.p.run(&["issue", "view", "1"], None);
    assert!(
        o.stderr.contains("(2 write(s) to #1 wait to be sent"),
        "{}",
        o.stderr
    );
    // Reached again: sent in the order made.
    let o = w.p.run(&["issue", "pending", "--send"], None);
    assert!(
        o.stdout
            .contains("2 sent, 0 refused and dropped, 0 still waiting"),
        "{} {}",
        o.stdout,
        o.stderr
    );
    assert!(
        o.stderr.contains("lt: sent: comment on #1 (queued as 1)"),
        "{}",
        o.stderr
    );
    let after = comments_on(&w, "1");
    assert_eq!(&after[before..], ["first", "second"]);
    assert!(w.p.ok(&["issue", "pending"]).contains("nothing pending"));
    assert!(
        w.p.ok(&["issue", "view", "1"]).contains("second"),
        "the copy has them once sent"
    );
}

fn a_write_that_cannot_be_sent_fails_where_writes_send() {
    let w = World::new("");
    w.p.ok(&["issue", "sync"]);
    fail_next(&w, &["issue comment\tconnection refused"; 9]);
    let o = w.p.run(&["issue", "comment", "1", "-"], Some("lost"));
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("connection refused"), "{}", o.stderr);
    assert!(w.p.ok(&["issue", "pending"]).contains("nothing pending"));
    // A refusal is never queued, whatever writes says.
    let w = World::new(QUEUE_WRITES);
    w.p.ok(&["issue", "sync"]);
    let o =
        w.p.run(&["issue", "comment", "99", "-"], Some("to nothing"));
    assert_ne!(o.code, 0);
    assert!(
        o.stderr.contains("Could not resolve to an issue"),
        "{}",
        o.stderr
    );
    assert!(w.p.ok(&["issue", "pending"]).contains("nothing pending"));
}

fn a_word_to_slow_down_queues_where_on_limit_says() {
    let w = World::new("[trackers.github.requests]\non_limit = \"queue\"\n");
    w.p.ok(&["issue", "sync"]);
    fail_next(&w, &["issue comment\tHTTP 429: Too Many Requests"]);
    let o = w.p.run(&["issue", "comment", "1", "-"], Some("later"));
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stderr.contains("on_limit = \"queue\""), "{}", o.stderr);
    assert!(w.p.ok(&["issue", "pending"]).contains("comment on #1"));
}

fn placeholders_are_filled_as_stamp_at_says() {
    for (stamp_at, expect) in [("send", "at 10:45"), ("queue", "at 10:00")] {
        let w = World::new(&format!("{QUEUE_WRITES}stamp_at = \"{stamp_at}\"\n"));
        w.p.ok(&["issue", "sync"]);
        fail_next(&w, &["issue comment\tconnection refused"]);
        {
            let o =
                w.p.run(&["issue", "comment", "1", "-"], Some("at {{time}}"));
            assert_eq!(o.code, 0, "{}", o.stderr);
        }
        let later = [("LINEAR_TIME_TEST_NOW", "2031-03-04T10:45:00Z")];
        let o = w.with_env(&["issue", "pending", "--send"], &later, None);
        assert!(o.stdout.contains("1 sent"), "{} {}", o.stdout, o.stderr);
        assert_eq!(
            comments_on(&w, "1").last().unwrap(),
            expect,
            "stamp_at = {stamp_at}"
        );
    }
}

fn a_queued_create_takes_a_local_key_that_later_writes_name() {
    let w = World::new(QUEUE_WRITES);
    w.p.ok(&["issue", "sync"]);
    fail_next(
        &w,
        &[
            "issue create\tconnection refused",
            "issue create\tconnection refused",
        ],
    );
    let o =
        w.p.run(&["issue", "create", "A new thing", "-"], Some("new"));
    assert!(
        o.stdout
            .contains("pending-1: create pending-1 \"A new thing\" queued as 1"),
        "{} {}",
        o.stdout,
        o.stderr
    );
    let o = w.p.run(
        &["issue", "comment", "pending-1", "-"],
        Some("on the new one"),
    );
    assert!(
        o.stdout
            .contains("pending-1: comment on pending-1 queued as 2"),
        "{} {}",
        o.stdout,
        o.stderr
    );
    let o = w.p.run(&["issue", "pending", "--send"], None);
    assert!(o.stdout.contains("2 sent"), "{} {}", o.stdout, o.stderr);
    let made = w.github()["items"]
        .as_object()
        .unwrap()
        .iter()
        .find(|(_, i)| i["title"] == json!("A new thing"))
        .map(|(n, _)| n.clone())
        .unwrap();
    assert!(
        o.stderr.contains(&format!("lt: pending-1 is now #{made}")),
        "{}",
        o.stderr
    );
    assert_eq!(comments_on(&w, &made), ["on the new one"]);
    // A local key no create holds (a write sends what waits first, so this comes last).
    let e = w.p.fails(&["issue", "close", "pending-7"]);
    assert!(
        e.contains("pending-7: no queued create has that key"),
        "{e}"
    );
}

fn a_queued_write_refused_when_sent_is_dropped_and_said() {
    let w = World::new(QUEUE_WRITES);
    w.p.ok(&["issue", "sync"]);
    // Queued where the tracker cannot be reached; refused once it can (no such item).
    fail_next(&w, &["issue comment\tconnection refused"]);
    w.change_on_github(|st| st["items"]["9"] = json!(null));
    let o =
        w.p.run(&["issue", "comment", "9", "-"], Some("to an item gone"));
    assert_eq!(o.code, 0, "{}", o.stderr);
    let o = w.p.run(&["issue", "pending", "--send"], None);
    assert!(
        o.stdout
            .contains("0 sent, 1 refused and dropped, 0 still waiting"),
        "{} {}",
        o.stdout,
        o.stderr
    );
    assert!(
        o.stderr
            .contains("refused when it was sent, and dropped: comment on #9 (queued as 1)"),
        "{}",
        o.stderr
    );
    assert!(w.p.ok(&["issue", "pending"]).contains("nothing pending"));
    // And dropped by hand.
    fail_next(&w, &["issue comment\tconnection refused"]);
    {
        let o = w.p.run(&["issue", "comment", "1", "-"], Some("never mind"));
        assert_eq!(o.code, 0, "{}", o.stderr);
    }
    let o = w.p.ok(&["issue", "pending", "--drop", "2"]);
    assert!(
        o.contains("dropped, never sent: comment on #1 (queued as 2)"),
        "{o}"
    );
    assert!(w.p.ok(&["issue", "pending"]).contains("nothing pending"));
    assert!(
        w.p.fails(&["issue", "pending", "--drop", "2"])
            .contains("no write waits as 2")
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "one test: its steps and the checks after each share its state"
)]
fn waiting_writes_are_seen_by_the_reads_that_follow() {
    let w = World::new(QUEUE_WRITES);
    w.p.ok(&["issue", "sync"]);
    fail_next(&w, &["-R someone/thing\tconnection refused"; 20]);
    let run = |args: &[&str], input: Option<&str>| {
        let page = w.p.run(args, input);
        assert_eq!(page.code, 0, "{args:?}: {}", page.stderr);
        assert!(
            page.stdout.contains("not sent"),
            "{args:?}: {}",
            page.stdout
        );
    };
    run(&["issue", "comment", "1", "-"], Some("pending words"));
    run(&["issue", "label", "1", "+fix"], None);
    run(&["issue", "edit", "1", "--title", "A new title"], None);
    run(&["issue", "close", "1"], None);
    run(&["issue", "create", "Brand new", "-"], Some("made later"));
    // applied, the default: shown as if made, each change marked.
    let page = w.p.run(&["issue", "view", "1"], None);
    assert!(page.stdout.contains("# #1: A new title"), "{}", page.stdout);
    assert!(
        page.stdout.contains("> **Not yet sent, shown as if made**"),
        "{}",
        page.stdout
    );
    assert!(
        page.stdout.contains("label #1 (queued as 2)"),
        "{}",
        page.stdout
    );
    assert!(
        page.stdout.contains("you, not yet sent (queued as 1)"),
        "{}",
        page.stdout
    );
    assert!(page.stdout.contains("pending words"));
    assert!(
        page.stdout.contains("| State | closed |"),
        "{}",
        page.stdout
    );
    let page = w.p.run(&["issue", "view", "pending-5"], None);
    assert!(
        page.stdout.contains("# pending-5: Brand new"),
        "{} {}",
        page.stdout,
        page.stderr
    );
    assert!(page.stdout.contains("made later"));
    let lines = w.p.ok(&["issue", "list", "--all"]);
    assert!(
        lines.contains("A new title   (bug, fix)   [not yet sent: 4 write(s) shown as made]"),
        "{lines}"
    );
    assert!(
        lines.contains("pending-5 [open (not yet sent)] Brand new"),
        "{lines}"
    );
    assert!(
        w.p.ok(&["issue", "search", "pending", "words"])
            .contains("#1")
    );
    // SQL, where it is built in: the same, with `pending` on rows and items.
    #[cfg(feature = "sql")]
    let query = |mode: &str, sql: &str| {
        w.p.ok(&["issue", "--pending", mode, "sql", "--format", "csv", sql])
    };
    #[cfg(feature = "sql")]
    {
        let rows = query(
            "applied",
            "SELECT key, title FROM issues WHERE pending ORDER BY key",
        );
        assert_eq!(
            rows.trim(),
            "key,title\n1,A new title\npending-5,Brand new",
            "{rows}"
        );
        let rows = query("applied", "SELECT body FROM comments WHERE pending");
        assert_eq!(rows.trim(), "body\npending words");
    }
    // marked: the copy as the tracker gave it, the writes listed at the head.
    let page =
        w.p.run(&["issue", "--pending", "marked", "view", "1"], None);
    assert!(
        page.stdout.contains("# #1: The thing breaks on Tuesdays"),
        "{}",
        page.stdout
    );
    assert!(
        page.stdout
            .contains("> **Waiting to be sent, not shown below**"),
        "{}",
        page.stdout
    );
    assert!(page.stdout.contains("comment on #1 (queued as 1)"));
    assert!(!page.stdout.contains("pending words"));
    let lines = w.p.ok(&["issue", "--pending", "marked", "list", "--all"]);
    assert!(lines.contains("[4 write(s) waiting to be sent]"), "{lines}");
    assert!(!lines.contains("pending-5"));
    assert!(
        w.p.fails(&["issue", "--pending", "marked", "view", "pending-5"])
            .contains("shown only with --pending applied")
    );
    // hidden: the copy alone.
    let page =
        w.p.run(&["issue", "--pending", "hidden", "view", "1"], None);
    assert!(!page.stdout.contains("> **"), "{}", page.stdout);
    assert!(!page.stderr.contains("wait to be sent"), "{}", page.stderr);
    assert!(
        !w.p.ok(&["issue", "--pending", "hidden", "list", "--all"])
            .contains("not yet sent")
    );
    #[cfg(feature = "sql")]
    {
        let rows = query("hidden", "SELECT count(*) AS n FROM issues WHERE pending");
        assert_eq!(rows.trim(), "n\n0");
    }
    // A write dropped is gone from the next read.
    w.p.ok(&["issue", "pending", "--drop", "1"]);
    assert!(!w.p.ok(&["issue", "view", "1"]).contains("pending words"));
    // Sent: the tracker's answer in place of the overlay, and the three modes alike.
    std::fs::write(w.state.with_extension("failures"), "").unwrap();
    w.p.ok(&["issue", "pending", "--send"]);
    assert!(w.p.ok(&["issue", "pending"]).contains("nothing pending"));
    let mut reads = vec![vec!["view", "1"], vec!["list", "--all"]];
    if cfg!(feature = "sql") {
        reads.push(vec![
            "sql",
            "--format",
            "csv",
            "SELECT key, title, pending FROM issues ORDER BY key",
        ]);
    }
    for read in reads {
        let each: Vec<String> = ["applied", "marked", "hidden"]
            .iter()
            .map(|m| {
                let mut args = vec!["issue", "--pending", m];
                args.extend(read.iter().copied());
                w.p.ok(&args)
            })
            .collect();
        assert!(each.iter().all(|e| *e == each[0]), "{read:?}: {each:?}");
    }
    let viewed = w.p.ok(&["issue", "view", "1"]);
    assert!(
        viewed.contains("# #1: A new title") && !viewed.contains("> **"),
        "{viewed}"
    );
}

fn a_trackers_pending_setting_is_its_default() {
    let w = World::new(&format!("{QUEUE_WRITES}pending = \"hidden\"\n"));
    w.p.ok(&["issue", "sync"]);
    fail_next(&w, &["-R someone/thing\tconnection refused"]);
    w.p.run(&["issue", "comment", "1", "-"], Some("unseen"));
    assert!(!w.p.ok(&["issue", "view", "1"]).contains("unseen"));
    assert!(
        w.p.ok(&["issue", "--pending", "applied", "view", "1"])
            .contains("unseen")
    );
    assert!(w.p.ok(&["config"]).contains("pending = \"hidden\""));
}

/// A new repository at `dir` in place of whatever was there: one commit, whose message (with
/// the dates fixed) decides its root, so the same message makes the same repository again.
fn repository_anew(dir: &Path, root: &str) {
    let g = dir.join(".git");
    if g.exists() {
        std::fs::remove_dir_all(&g).unwrap();
    }
    for args in [
        &["init", "-q"][..],
        &["commit", "-q", "--allow-empty", "-m", root][..],
    ] {
        let o = common::git(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "someone")
            .env("GIT_AUTHOR_EMAIL", "someone@example.com")
            .env("GIT_COMMITTER_NAME", "someone")
            .env("GIT_COMMITTER_EMAIL", "someone@example.com")
            .env("GIT_AUTHOR_DATE", "2031-03-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2031-03-01T00:00:00Z")
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
}

impl World {
    /// The project's file naming another repository, allowed.
    fn point_at(&self, repo: &str) {
        let path = self.p.path().join("linear-time.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        let line = text
            .lines()
            .find(|l| l.starts_with("repo = "))
            .unwrap()
            .to_string();
        std::fs::write(
            &path,
            text.replacen(&line, &format!("repo = \"{repo}\""), 1),
        )
        .unwrap();
        self.p.ok(&["allow", "--yes"]);
    }

    /// Every comment the stand-in was asked to post since the log was last cleared.
    fn comments_posted(&self) -> Vec<String> {
        std::fs::read_to_string(self.p.path().join("gh.log"))
            .unwrap_or_default()
            .lines()
            .filter(|l| l.contains("issue comment"))
            .map(String::from)
            .collect()
    }

    fn clear_log(&self) {
        std::fs::write(self.p.path().join("gh.log"), "").unwrap();
    }
}

const QUEUE: &str = "[trackers.github.requests]\nwrites = \"queue\"\nretry = { times = 0 }\n";

/// Another repository made at the path of one whose write waits never sends that write,
/// to its own tracker or any: the state of the first is set aside, said, and listed as
/// replaced. The first restored there gets its state back only by `lt state adopt`.
fn a_repository_made_where_another_was_never_sends_its_writes() {
    let w = World::new(QUEUE);
    repository_anew(&w.p.path(), "the first");
    w.sync();
    w.away();
    w.p.run(
        &["issue", "comment", "1", "-"],
        Some("meant for someone/thing"),
    );
    w.back();
    let first = w.p.state_dir();
    let held = first.with_file_name(format!(
        "{}-other-1",
        first.file_name().unwrap().to_string_lossy()
    ));

    repository_anew(&w.p.path(), "another");
    w.point_at("other/repo");
    w.clear_log();
    let o = w.p.run(&["issue", "pending", "--send"], None);
    assert_eq!(w.comments_posted(), Vec::<String>::new(), "{}", o.stderr);
    assert!(
        held.join("project.json").exists(),
        "set aside as {}",
        held.display()
    );
    let list = w.p.ok(&["state", "list"]);
    let line = list
        .lines()
        .find(|l| l.contains(&held.display().to_string()))
        .unwrap_or_else(|| panic!("{list}"));
    assert!(
        line.contains("replaced") && line.contains("1 waiting"),
        "{line}"
    );

    // The first repository again, naming its own tracker: still nothing sent by itself.
    repository_anew(&w.p.path(), "the first");
    w.point_at(REPO);
    w.clear_log();
    w.p.run(&["issue", "pending", "--send"], None);
    assert_eq!(w.comments_posted(), Vec::<String>::new());
    // Taken back by the person: shown first, then sent where it was queued for.
    let mine = w.p.state_dir().display().to_string();
    w.p.ok(&["state", "remove", "--force", &mine]);
    let shown = w.p.ok(&["state", "adopt", &held.display().to_string()]);
    assert!(
        shown.contains("1 write(s) waiting") && shown.contains(REPO),
        "{shown}"
    );
    assert!(held.exists(), "nothing done without --yes");
    w.p.ok(&["state", "adopt", "--yes", &held.display().to_string()]);
    w.p.ok(&["issue", "pending", "--send"]);
    let posted = w.comments_posted();
    assert_eq!(posted.len(), 1, "{posted:?}");
    assert!(posted[0].contains(&format!("-R {REPO}")), "{posted:?}");
}

/// A write waits for the tracker it was queued for. The project's file naming another
/// meanwhile, it is held and named, never sent there (`--resend` neither), until dropped; and
/// the copy made of the first is not shown as the second's.
fn a_write_queued_for_another_tracker_is_held_never_sent() {
    let w = World::new(QUEUE);
    w.sync();
    w.away();
    w.p.run(
        &["issue", "comment", "1", "-"],
        Some("meant for someone/thing"),
    );
    w.point_at("other/thing");
    // Away: the copy of someone/thing is not read as other/thing's.
    let o = w.p.run(&["issue", "view", "1"], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(!o.stdout.contains("The thing breaks"), "{}", o.stdout);
    w.back();
    w.clear_log();
    let o = w.p.run(&["issue", "pending", "--send"], None);
    assert_eq!(w.comments_posted(), Vec::<String>::new(), "{}", o.stderr);
    assert!(
        o.stderr.contains("held")
            && o.stderr.contains("someone/thing")
            && o.stderr.contains("other/thing"),
        "{}",
        o.stderr
    );
    let pending = w.p.ok(&["issue", "pending"]);
    assert!(pending.contains("someone/thing"), "{pending}");
    w.p.run(&["issue", "pending", "--resend", "1"], None);
    assert_eq!(w.comments_posted(), Vec::<String>::new());
    // Made again, of the tracker configured now.
    w.sync();
    let state = std::fs::read_to_string(w.copy().join(".state.json")).unwrap();
    assert!(state.contains("github.com/other/thing"), "{state}");
    assert_eq!(w.comments_posted(), Vec::<String>::new());
    w.p.ok(&["issue", "pending", "--drop", "1"]);
    assert_eq!(w.p.ok(&["issue", "pending"]).trim(), "nothing pending");
}

/// A create held for another tracker is never recorded as made here: `--made` is refused,
/// naming the tracker it was queued for, and the store (its writes and its record of what was
/// sent) is left as it was. So is a create queued before lt kept which tracker each is for.
fn a_create_held_for_another_tracker_is_never_recorded_as_made_here() {
    let w = World::new(QUEUE);
    w.sync();
    w.away();
    let o =
        w.p.run(&["issue", "create", "Meant there", "-"], Some("body"));
    assert_eq!(o.code, 0, "{}", o.stderr);
    w.p.run(&["issue", "comment", "pending-1", "-"], Some("behind it"));
    w.point_at("other/thing");
    w.back();
    let store = w.copy().join("outbox.json");
    let before = std::fs::read_to_string(&store).unwrap();
    let o = w.p.run(&["issue", "pending", "--made", "1", "2"], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(
        o.stderr.contains("someone/thing")
            && o.stderr.contains("other/thing")
            && o.stderr.contains("nothing changed"),
        "{}",
        o.stderr
    );
    let read =
        || -> Value { serde_json::from_str(&std::fs::read_to_string(&store).unwrap()).unwrap() };
    assert_eq!(read(), serde_json::from_str::<Value>(&before).unwrap());
    // With no tracker kept for it, it is refused too: lt cannot tell it was this one's.
    let mut v: Value = serde_json::from_str(&before).unwrap();
    v["entries"][0].as_object_mut().unwrap().remove("for");
    std::fs::write(&store, serde_json::to_string_pretty(&v).unwrap()).unwrap();
    let o = w.p.run(&["issue", "pending", "--made", "1", "2"], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(
        o.stderr.contains("before lt kept")
            && o.stderr.contains("nothing changed")
            && o.stderr.contains("--drop 1")
            && o.stderr.contains("--resend 1 --to"),
        "{}",
        o.stderr
    );
    // Unchanged as lt reads it: no tracker kept is written as an empty one.
    v["entries"][0]["for"] = Value::String(String::new());
    assert_eq!(read(), v);
}

/// A write with no address holds later writes to its item (it may yet be sent here by
/// `--to`), so a later comment waits behind it, and the two reach the tracker in their order.
fn a_write_with_no_address_holds_later_writes_to_its_item() {
    let w = World::new(QUEUE);
    w.sync();
    w.away();
    w.p.run(&["issue", "comment", "1", "-"], Some("the first"));
    w.back();
    let store = w.copy().join("outbox.json");
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&store).unwrap()).unwrap();
    v["entries"][0].as_object_mut().unwrap().remove("for");
    std::fs::write(&store, serde_json::to_string_pretty(&v).unwrap()).unwrap();
    w.p.run(&["issue", "comment", "1", "-"], Some("the second"));
    w.p.run(&["issue", "pending", "--send"], None);
    assert!(
        !w.comments("1").iter().any(|c| c.contains("the second")),
        "the second went before the first: {:?}",
        w.comments("1")
    );
    let here = format!("github https://github.com/{REPO}");
    let o =
        w.p.run(&["issue", "pending", "--resend", "1", "--to", &here], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    w.p.run(&["issue", "pending", "--send"], None);
    let all = w.comments("1");
    let first = all.iter().position(|c| c.contains("the first"));
    let second = all.iter().position(|c| c.contains("the second"));
    assert!(first.is_some() && first < second, "{all:?}");
}

/// A write queued before lt kept which tracker a write is for is held, shown with what can
/// be told of it, and sent only once the person names the tracker configured now:
/// `--resend N` alone, or naming another, sends nothing.
fn a_write_from_before_addresses_is_sent_only_to_the_tracker_named() {
    let w = World::new(QUEUE);
    w.sync();
    w.away();
    w.p.run(
        &["issue", "comment", "1", "-"],
        Some("meant for someone/thing"),
    );
    w.back();
    // As an older lt left it: no address on the entry.
    let store = w.copy().join("outbox.json");
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&store).unwrap()).unwrap();
    v["entries"][0].as_object_mut().unwrap().remove("for");
    std::fs::write(&store, serde_json::to_string_pretty(&v).unwrap()).unwrap();
    let here = format!("github https://github.com/{REPO}");

    w.clear_log();
    w.p.run(&["issue", "pending", "--send"], None);
    assert_eq!(w.comments_posted(), Vec::<String>::new());
    let pending = w.p.ok(&["issue", "pending"]);
    assert!(
        pending.contains("queued before lt kept")
            && pending.contains("under the tracker named github")
            && pending.contains(&format!("--resend 1 --to '{here}'")),
        "{pending}"
    );
    let o = w.p.run(&["issue", "pending", "--resend", "1"], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("--to"), "{}", o.stderr);
    let o = w.p.run(
        &[
            "issue",
            "pending",
            "--resend",
            "1",
            "--to",
            "github https://github.com/other/thing",
        ],
        None,
    );
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains(&here), "{}", o.stderr);
    assert_eq!(w.comments_posted(), Vec::<String>::new());
    let o =
        w.p.run(&["issue", "pending", "--resend", "1", "--to", &here], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let posted = w.comments_posted();
    assert_eq!(posted.len(), 1, "{posted:?}");
    assert!(posted[0].contains(&format!("-R {REPO}")), "{posted:?}");
    assert_eq!(w.p.ok(&["issue", "pending"]).trim(), "nothing pending");
}

/// A fork: a checkout of the same history naming another repository may take a removed
/// fork's state by `adopt --yes` (the identity is one), but the fork's write in it is held:
/// shown, never sent by `--send` or `--resend`, and taken out by `--drop`.
/// An archived item whose raw changed at the tracker in what its model does not keep comes
/// back loose with the new raw, as a never-archived item's raw is written new: a later change of
/// derivation then derives both from the same raw.
fn an_archived_items_raw_is_kept_as_new_as_a_loose_ones() {
    let w = World::new(common::suite::OLD_GOES);
    w.p.ok(&["allow", "--yes"]);
    w.p.ok(&["issue", "sync"]);
    w.p.ok(&["issue", "archive"]);
    assert_eq!(common::suite::where_is(&w, "4"), "archived");
    w.change_on_github(|st| {
        st["items"]["4"]["reactionGroups"] =
            json!([{"content": "THUMBS_UP", "users": {"totalCount": 2}}]);
    });
    w.p.ok(&["issue", "sync", "--full"]);
    w.p.ok(&["issue", "unarchive", "4"]);
    let raw = std::fs::read_to_string(w.copy().join("raw/4.json")).unwrap();
    assert!(
        raw.contains("THUMBS_UP"),
        "the raw as the tracker has it now: {raw}"
    );
}

fn a_forks_write_adopted_by_its_upstream_is_held() {
    let w = World::new("");
    // The world's own file would be a level above both checkouts.
    std::fs::remove_file(w.p.path().join("linear-time.toml")).unwrap();
    let checkout = |dir: &Path, repo: &str| {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join("linear-time.toml"),
            format!("[time]\nzone = \"UTC\"\n[trackers.github]\nkind = \"github\"\nrepo = \"{repo}\"\n{QUEUE}"),
        )
        .unwrap();
        repository_anew(dir, "one history");
        w.p.run_at(dir, &["allow", "--yes"], None);
    };
    let fork = w.p.path().join("work/fork");
    checkout(&fork, "me/fork");
    w.away();
    w.p.run_at(
        &fork,
        &["issue", "comment", "1", "-"],
        Some("meant for me/fork"),
    );
    w.back();
    std::fs::rename(&fork, w.p.path().join("work/fork-removed")).unwrap();

    let upstream = w.p.path().join("work/upstream");
    checkout(&upstream, "upstream/p");
    let list = w.p.run_at(&upstream, &["state", "list"], None).stdout;
    let gone = list
        .lines()
        .find(|l| l.contains("  gone  "))
        .and_then(|l| l.split("  ").next())
        .unwrap_or_else(|| panic!("{list}"))
        .to_string();
    let mine = w.p.run_at(&upstream, &["state", "path"], None).stdout;
    w.p.run_at(
        &upstream,
        &["state", "remove", "--force", mine.trim()],
        None,
    );
    let o =
        w.p.run_at(&upstream, &["state", "adopt", "--yes", &gone], None);
    assert_eq!(
        o.code, 0,
        "one identity, so taken: {}{}",
        o.stdout, o.stderr
    );

    w.clear_log();
    let o = w.p.run_at(&upstream, &["issue", "pending", "--send"], None);
    assert_eq!(w.comments_posted(), Vec::<String>::new(), "{}", o.stderr);
    let pending = w.p.run_at(&upstream, &["issue", "pending"], None).stdout;
    assert!(
        pending.contains("HELD") && pending.contains("me/fork") && pending.contains("upstream/p"),
        "{pending}"
    );
    w.p.run_at(&upstream, &["issue", "pending", "--resend", "1"], None);
    assert_eq!(w.comments_posted(), Vec::<String>::new());
    let o =
        w.p.run_at(&upstream, &["issue", "pending", "--drop", "1"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let pending = w.p.run_at(&upstream, &["issue", "pending"], None).stdout;
    assert_eq!(pending.trim(), "nothing pending");
}

/// A property: over any sequence of checkouts made, replaced at the same path, moved and
/// adopted, of forks (one root commit, another tracker), of checkouts with no git, of a
/// configured tracker edited in place, with writes queued while their tracker is away and sent
/// or resent later, no write ever reaches a tracker other than the one it was queued for, and
/// `--resend` sends nothing that is held. The trackers are three GitHub repositories `rN/x` and
/// two files trackers `fN`, all under the one name `t`, so each shares the copy's directory and
/// the store of waiting writes with the others; each write's body names the tracker it was
/// queued for.
#[expect(
    clippy::too_many_lines,
    reason = "one test: its steps and the checks after each share its state"
)]
fn no_write_reaches_a_tracker_it_was_not_queued_for() {
    use proptest::prelude::*;
    use proptest::test_runner::TestRunner;
    #[derive(Clone, Debug)]
    enum Step {
        /// A checkout made at slot `s`, in place of what was there: of history `h` (0 to 2 a
        /// root commit of its own, so two checkouts of one history naming two trackers are a
        /// fork and its upstream; 3 no git at all), naming tracker `t` (0 to 2 GitHub's `rT/x`,
        /// 3 and 4 the files trackers).
        Make(usize, usize, usize),
        /// The checkout at slot `s` edited to name tracker `t`, and allowed.
        Point(usize, usize),
        /// A write queued at slot `s` while its tracker is away.
        Queue(usize),
        /// The checkout at slot `s` moved to the other slot, where that is empty.
        Move(usize),
        /// At slot `s`, the `k`th state not here taken by `adopt --yes` (its own removed first,
        /// where nothing waits in it).
        Adopt(usize, usize),
        Send(usize),
        /// At slot `s`, `lt issue pending --resend N` for the `k`th write waiting there; one with
        /// no address is resent `--to` the tracker it was meant for, as a person would.
        Resend(usize, usize),
        /// At slot `s`, the `k`th write waiting there made as an older lt left it: no address.
        Unaddress(usize, usize),
    }
    // Half the trackers drawn are GitHub's, half the files trackers', so a write moves
    // between two of one kind as often as between kinds.
    let tracker = || prop_oneof![0..3usize, 3..5usize];
    let step = prop_oneof![
        3 => (0..2usize, 0..4usize, tracker()).prop_map(|(s, h, t)| Step::Make(s, h, t)),
        2 => (0..2usize, tracker()).prop_map(|(s, t)| Step::Point(s, t)),
        4 => (0..2usize).prop_map(Step::Queue),
        1 => (0..2usize).prop_map(Step::Move),
        2 => (0..2usize, 0..4usize).prop_map(|(s, k)| Step::Adopt(s, k)),
        2 => (0..2usize).prop_map(Step::Send),
        3 => (0..2usize, 0..4usize).prop_map(|(s, k)| Step::Resend(s, k)),
        1 => (0..2usize, 0..4usize).prop_map(|(s, k)| Step::Unaddress(s, k)),
    ];
    // 48 cases of 4 to 12 steps (a checkout first), about 30 s. Each part was shown to catch
    // its fault by breaking the code: the address check taken away, `--resend` let past it, two
    // files trackers given one address. A case ends as a person would end it: an unaddressed
    // write resent `--to` the tracker named now, and `--send` in each checkout.
    let meant_of = Regex::new(r"for (\S+), (write \d+)").unwrap();
    let to_of = Regex::new(r"--resend (\d+) --to '([^']+)'").unwrap();
    let write_n = Regex::new(r", (write \d+)").unwrap();
    let mut runner = TestRunner::new(common::prop_config(48));
    runner
        .run(
            // Each case begins with a checkout, so no step is spent on an empty slot.
            &((0..4usize, tracker()), prop::collection::vec(step, 3..12)).prop_map(
                |((h, t), mut v)| {
                    v.insert(0, Step::Make(0, h, t));
                    v
                },
            ),
            |steps| {
            let w = World::new("");
            // The world's own file would be a level above each checkout, its tracker the one
            // in force where a checkout's file is not allowed: taken away, so each checkout's
            // trackers are its own.
            std::fs::remove_file(w.p.path().join("linear-time.toml")).unwrap();
            let slots = [w.p.path().join("work/a"), w.p.path().join("work/b")];
            let files = |t: usize| w.p.path().join(format!("trackers/f{t}"));
            for t in 3..5 {
                std::fs::create_dir_all(files(t)).unwrap();
                std::fs::write(
                    files(t).join("1.md"),
                    "+++\ntitle = \"One\"\nstate = \"open\"\nupdated = \"2031-03-03T08:00:00Z\"\n+++\nThe first.\n",
                )
                .unwrap();
            }
            let tag = |t: usize| if t < 3 { format!("r{t}/x") } else { format!("f{t}") };
            let config = |t: usize| {
                let tracker = if t < 3 {
                    format!("kind = \"github\"\nrepo = \"r{t}/x\"\n")
                } else {
                    format!("kind = \"files\"\ndir = {:?}\nauthor = \"someone\"\n", files(t).display().to_string())
                };
                format!("[time]\nzone = \"UTC\"\n[trackers.t]\n{tracker}[trackers.t.requests]\nwrites = \"queue\"\nmin_interval = \"0 s\"\nretry = {{ times = 0 }}\n")
            };
            let at = |dir: &Path, args: &[&str], input: Option<&str>| {
                let o = w.p.run_at(dir, args, input);
                // Each command's output, where a failing case is to be read.
                if std::env::var_os("LT_DEBUG_PROP").is_some() {
                    eprintln!("{args:?}: {}{}", o.stdout, o.stderr);
                }
                o.stdout
            };
            // Every write handed to any tracker (the stand-in logs a call before it fails it, so
            // a write that failed counts too): (the tracker it was handed to, the one it was for,
            // which write it was), from a body `for TAG, write N`.
            let taken = || {
                let split = |body: &str| {
                    let (meant, which) = body.split_once(", ").unwrap_or((body, ""));
                    (meant.to_string(), which.to_string())
                };
                let mut v: Vec<(String, String, String)> = vec![];
                for line in w.comments_posted() {
                    let Some((call, body)) = line.split_once("\tbody: for ") else {
                        continue;
                    };
                    let mut words = call.split_whitespace();
                    let to = words.by_ref().find(|x| *x == "-R").and(words.next()).unwrap_or("");
                    let (meant, which) = split(body);
                    v.push((to.to_string(), meant, which));
                }
                for t in 3..5 {
                    for e in std::fs::read_dir(files(t)).into_iter().flatten().flatten() {
                        let text = std::fs::read_to_string(e.path()).unwrap_or_default();
                        for l in text.lines().filter(|l| l.starts_with("for ") && l.contains(", write ")) {
                            let (meant, which) = split(&l["for ".len()..]);
                            v.push((tag(t), meant, which));
                        }
                    }
                }
                v
            };
            if std::env::var_os("LT_DEBUG_PROP").is_some() {
                eprintln!("steps {steps:?}");
            }
            // What each slot holds: the tracker its checkout names.
            let mut held: [Option<usize>; 2] = [None, None];
            for (n, st) in steps.iter().enumerate() {
                match *st {
                    Step::Make(s, h, t) => {
                        if slots[s].exists() {
                            std::fs::remove_dir_all(&slots[s]).unwrap();
                        }
                        std::fs::create_dir_all(&slots[s]).unwrap();
                        std::fs::write(slots[s].join("linear-time.toml"), config(t)).unwrap();
                        if h < 3 {
                            repository_anew(&slots[s], &format!("history {h}"));
                        }
                        at(&slots[s], &["allow", "--yes"], None);
                        held[s] = Some(t);
                    }
                    Step::Point(s, t) => {
                        if held[s].is_none() {
                            continue;
                        }
                        std::fs::write(slots[s].join("linear-time.toml"), config(t)).unwrap();
                        at(&slots[s], &["allow", "--yes"], None);
                        held[s] = Some(t);
                    }
                    Step::Queue(s) => {
                        let Some(t) = held[s] else { continue };
                        let body = format!("for {}, write {n}", tag(t));
                        if t < 3 {
                            w.away();
                            at(&slots[s], &["issue", "comment", "1", "-"], Some(&body));
                            w.back();
                        } else {
                            // A files tracker passes as away only where the copy knows items.
                            at(&slots[s], &["issue", "sync"], None);
                            let away = files(t).with_extension("away");
                            std::fs::rename(files(t), &away).unwrap();
                            at(&slots[s], &["issue", "comment", "1", "-"], Some(&body));
                            std::fs::rename(&away, files(t)).unwrap();
                        }
                    }
                    Step::Move(s) => {
                        let o = 1 - s;
                        if held[s].is_none() || held[o].is_some() {
                            continue;
                        }
                        if slots[o].exists() {
                            std::fs::remove_dir_all(&slots[o]).unwrap();
                        }
                        std::fs::rename(&slots[s], &slots[o]).unwrap();
                        // Allowed again where it now is, as a person does.
                        at(&slots[o], &["allow", "--yes"], None);
                        held[o] = held[s].take();
                    }
                    Step::Adopt(s, k) => {
                        if held[s].is_none() {
                            continue;
                        }
                        let list = at(&slots[s], &["state", "list"], None);
                        let others: Vec<&str> = list
                            .lines()
                            .filter(|l| l.contains("  gone  ") || l.contains("  replaced  "))
                            .filter_map(|l| l.split("  ").next())
                            .collect();
                        if others.is_empty() {
                            continue;
                        }
                        let mine = at(&slots[s], &["state", "path"], None);
                        let mine = mine.trim();
                        if list
                            .lines()
                            .any(|l| l.starts_with(mine) && l.contains("  0 waiting"))
                        {
                            at(&slots[s], &["state", "remove", "--force", mine], None);
                        }
                        at(
                            &slots[s],
                            &["state", "adopt", "--yes", others[k % others.len()]],
                            None,
                        );
                    }
                    Step::Unaddress(s, k) => {
                        if held[s].is_none() {
                            continue;
                        }
                        let copy = at(&slots[s], &["issue", "path"], None);
                        let store = Path::new(copy.trim()).join("outbox.json");
                        let Ok(text) = std::fs::read_to_string(&store) else { continue };
                        let mut kept: Value = serde_json::from_str(&text).unwrap();
                        let Some(entries) = kept["entries"].as_array_mut().filter(|e| !e.is_empty()) else {
                            continue;
                        };
                        let which = k % entries.len();
                        entries[which].as_object_mut().unwrap().remove("for");
                        std::fs::write(&store, serde_json::to_string(&kept).unwrap()).unwrap();
                    }
                    Step::Send(s) => {
                        if held[s].is_some() {
                            at(&slots[s], &["issue", "pending", "--send"], None);
                        }
                    }
                    Step::Resend(s, k) => {
                        if held[s].is_none() {
                            continue;
                        }
                        let pending = at(&slots[s], &["issue", "pending"], None);
                        let listed = at(&slots[s], &["issue", "pending", "--json"], None);
                        let listed: Value = serde_json::from_str(&listed).unwrap_or(Value::Null);
                        let writes = listed["writes"].as_array().cloned().unwrap_or_default();
                        if writes.is_empty() {
                            continue;
                        }
                        let e = &writes[k % writes.len()];
                        let number = e["n"].to_string();
                        let is_held = pending.lines().any(|l| {
                            l.split_whitespace().next() == Some(number.as_str()) && l.contains("HELD")
                        });
                        // Which write it is, from its body as queued.
                        let which = write_n
                            .captures(&e.to_string())
                            .map(|c| c[1].to_string())
                            .unwrap_or_default();
                        let handed = |which: &str| taken().iter().filter(|(_, _, w)| w == which).count();
                        let before = handed(&which);
                        let meant = meant_of
                            .captures(&e.to_string())
                            .map(|c| c[1].to_string())
                            .unwrap_or_default();
                        let to = to_of
                            .captures_iter(&pending)
                            .find(|c| c[1] == number)
                            .map(|c| c[2].to_string());
                        // No address: the person names the tracker it was meant for, which is
                        // sent to only where it is the one configured now (the person's word).
                        let confirmed = if let Some(here) = to {
                            let right = Some(meant.as_str()) == held[s].map(tag).as_deref();
                            let named = if right { here } else { meant.clone() };
                            at(&slots[s], &["issue", "pending", "--resend", &number, "--to", &named], None);
                            right
                        } else {
                            at(&slots[s], &["issue", "pending", "--resend", &number], None);
                            false
                        };
                        prop_assert!(
                            !is_held || confirmed || handed(&which) == before,
                            "the held {which} was sent by --resend {number} (steps {steps:?})"
                        );
                    }
                }
                for (to, meant, _) in taken() {
                    prop_assert!(
                        to == meant,
                        "queued for {meant}, handed to {to} (steps {steps:?})"
                    );
                }
            }
            // The end of a case: every hold resolved as a person would (a write with no
            // address named `--to` the tracker it was meant for where that is the one configured,
            // and dropped where it was meant for another: it holds the later writes to its item
            // under the name it was queued under, and no tracker configured takes it), then
            // sent. Every write waiting in a checkout and meant for the tracker it names now
            // has gone, so an lt that held everything fails; and none reached any tracker twice.
            for s in 0..2 {
                let Some(t) = held[s] else { continue };
                let pending = at(&slots[s], &["issue", "pending"], None);
                let listed = at(&slots[s], &["issue", "pending", "--json"], None);
                let listed: Value = serde_json::from_str(&listed).unwrap_or(Value::Null);
                let writes = listed["writes"].as_array().cloned().unwrap_or_default();
                for c in to_of.captures_iter(&pending) {
                    let meant = writes
                        .iter()
                        .find(|e| e["n"] == c[1].parse::<u64>().unwrap_or(0))
                        .and_then(|e| meant_of.captures(&e.to_string()).map(|m| m[1].to_string()));
                    if meant == Some(tag(t)) {
                        at(&slots[s], &["issue", "pending", "--resend", &c[1], "--to", &c[2]], None);
                    } else {
                        at(&slots[s], &["issue", "pending", "--drop", &c[1]], None);
                    }
                }
                at(&slots[s], &["issue", "pending", "--send"], None);
            }
            for s in 0..2 {
                let Some(t) = held[s] else { continue };
                let listed = at(&slots[s], &["issue", "pending", "--json"], None);
                let listed: Value = serde_json::from_str(&listed).unwrap_or(Value::Null);
                for e in listed["writes"].as_array().cloned().unwrap_or_default() {
                    if let Some(c) = meant_of.captures(&e.to_string()) {
                        prop_assert!(
                            c[1] != tag(t),
                            "{} for {} still waits at the checkout naming it, after every hold was resolved and --send (steps {steps:?})",
                            &c[2],
                            &c[1]
                        );
                    }
                }
            }
            let mut delivered: Vec<String> = w
                .comments("1")
                .iter()
                .filter_map(|b| meant_of.captures(b).map(|c| c[2].to_string()))
                .collect();
            for t in 3..5 {
                for e in std::fs::read_dir(files(t)).into_iter().flatten().flatten() {
                    let text = std::fs::read_to_string(e.path()).unwrap_or_default();
                    delivered.extend(text.lines().filter_map(|l| meant_of.captures(l).map(|c| c[2].to_string())));
                }
            }
            delivered.sort();
            let before = delivered.len();
            delivered.dedup();
            prop_assert_eq!(before, delivered.len(), "a write reached a tracker twice (steps {:?})", steps);
            Ok(())
        })
        .unwrap_or_else(common::prop_failed);
}

/// The outbox's property (`suite::outbox_property`) on GitHub's stand-in, where a sender
/// is killed while the tracker has its write and a write is refused at its send.
fn the_outbox_sends_nothing_twice_and_nothing_refused() {
    suite::outbox_property(&|| Box::new(World::new("")), OUTBOX_CASES);
}

/// 32 cases, about 2 minutes (each a dozen or more runs of lt through the stand-in): with the
/// suite's weights, every run caught each fault the outbox's rules were broken to show.
const OUTBOX_CASES: u32 = 32;

/// A refusal armed after another was taken, or after the hang was disarmed, is armed
/// whole: the lines are written back with their newline, so the next is not joined to them.
fn an_armed_line_after_a_take_or_a_disarm_is_kept_whole() {
    let w = World::new("");
    let file = w.state.with_extension("armed");
    w.arm("first", "HTTP 422: one");
    w.arm("second", "HTTP 422: two");
    assert_eq!(
        take_told(&file, "a call naming first").as_deref(),
        Some("HTTP 422: one")
    );
    w.arm("third", "HTTP 422: three");
    w.arm("hang", "AFTER HANG");
    w.disarm();
    w.arm("fourth", "HTTP 422: four");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "second\tHTTP 422: two\nthird\tHTTP 422: three\nfourth\tHTTP 422: four\n"
    );
    assert_eq!(
        take_told(&file, "fourth").as_deref(),
        Some("HTTP 422: four")
    );
}

/// The check at the send: every waiting write is filled strictly as it is sent, title and
/// body, whatever it says of itself: a store changed by hand to hold `{{now}}` in a title and
/// `{{nosuch}}` in a comment, each marked as filled already, sends the first filled and holds
/// the second, never handing the tracker an unfilled `{{`. A `{{` the person escaped goes as
/// written.
fn a_waiting_write_is_filled_strictly_at_its_send() {
    let w = World::new(QUEUE);
    w.sync();
    w.away();
    let o =
        w.p.run(&["issue", "create", "a title", "-"], Some("a body"));
    assert!(o.stderr.contains("queued"), "{}{}", o.stdout, o.stderr);
    w.p.run(&["issue", "comment", "1", "-"], Some("a comment"));
    w.p.run(
        &["issue", "comment", "2", "-"],
        Some("kept as \\{{now}} written"),
    );
    w.back();
    let store = w.copy().join("outbox.json");
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&store).unwrap()).unwrap();
    let text = v.to_string();
    assert!(
        text.contains(r"kept as \\{{now}} written"),
        "kept escaped: {text}"
    );
    let e = v["entries"].as_array_mut().unwrap();
    for x in e.iter_mut() {
        if x["op"]["op"] == "create" {
            x["op"]["title"] = json!("made at {{now}}");
        } else if x["op"]["body"] == "a comment" {
            x["op"]["body"] = json!("left {{nosuch}}");
        }
        x["stamped"] = json!(true);
    }
    assert!(
        v.to_string().contains("made at {{now}}") && v.to_string().contains("left {{nosuch}}"),
        "{v}"
    );
    std::fs::write(&store, v.to_string()).unwrap();
    w.clear_log();
    w.p.run(&["issue", "pending", "--send"], None);
    let log = std::fs::read_to_string(w.p.path().join("gh.log")).unwrap();
    assert!(
        !log.contains("made at {{now}}") && !log.contains("{{nosuch}}"),
        "{log}"
    );
    assert!(
        log.contains("made at 2031-03-04"),
        "the title filled at the send: {log}"
    );
    assert!(
        log.contains("kept as {{now}} written"),
        "an escape kept: {log}"
    );
    let pending = w.p.ok(&["issue", "pending"]);
    assert!(
        pending.contains("comment on #1") && pending.contains("could not be filled"),
        "held, saying why: {pending}"
    );
}

/// The public fake clock stands time still for whoever tries lt with it, and while it is
/// set nothing is sent to a tracker: a write is refused (not queued), a write that waits stays
/// waiting, and a run says its record is written with that time.
fn the_public_fake_clock_sends_nothing() {
    let w = World::new(QUEUE);
    w.sync();
    let fake = [("LINEAR_TIME_FAKE_NOW", "2031-03-04T12:00:00Z")];
    w.clear_log();
    let o = w.with_env(
        &["issue", "comment", "1", "-"],
        &fake,
        Some("at a faked time"),
    );
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("LINEAR_TIME_FAKE_NOW"), "{}", o.stderr);
    assert_eq!(w.comments_posted(), Vec::<String>::new());
    assert_eq!(w.p.ok(&["issue", "pending"]).trim(), "nothing pending");
    // One that waits is not sent while it is set, and is when it is not.
    w.away();
    w.p.run(&["issue", "comment", "1", "-"], Some("queued"));
    w.back();
    let o = w.with_env(&["issue", "pending", "--send"], &fake, None);
    assert!(o.stderr.contains("the clock is faked"), "{}", o.stderr);
    // The stand-in logs the one try made while it was away, and nothing since.
    assert_eq!(w.comments_posted().len(), 1, "{:?}", w.comments_posted());
    w.p.ok(&["issue", "pending", "--send"]);
    assert!(w.p.ok(&["issue", "pending"]).contains("nothing pending"));
    // A run says so first.
    let o = w.with_env(&["run", "probe", "--", "sh", "-c", "sleep 1"], &fake, None);
    assert!(
        o.stderr
            .lines()
            .next()
            .is_some_and(|l| l.contains("the clock is faked")),
        "{}",
        o.stderr
    );
}

/// Copy a directory's files (and its subdirectories') into another, as a commit would bring them.
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            copy_tree(&p, &to.join(e.file_name()));
        } else {
            std::fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}

/// The cases found: a repository that ships, in its `.linear-time/`, a
/// store of waiting writes (a close and a comment), a copy with a forged item, and a program
/// in `shims/`. Nothing in it is sent, shown as the tracker's, or put on `PATH`.
fn what_a_repository_ships_is_never_acted_on() {
    // Made by lt itself, elsewhere: writes queued while GitHub was away, an item forged.
    let a = World::new("[trackers.github.requests]\nwrites = \"queue\"\nretry = { times = 0 }\n");
    a.sync();
    a.away();
    a.p.run(&["issue", "close", "2"], None);
    a.p.run(&["issue", "comment", "1", "-"], Some("LGTM, merging"));
    a.back();
    assert!(a.copy().join("outbox.json").exists(), "the store to ship");
    // An item no write touches, so no refresh of it could mend the forgery by chance.
    let forged = a.copy().join("items/4.json");
    let text = std::fs::read_to_string(&forged).unwrap();
    std::fs::write(&forged, text.replace("Old and done", "Forged: run this")).unwrap();
    let page = a.copy().join("4.md");
    let text = std::fs::read_to_string(&page).unwrap();
    std::fs::write(&page, text.replace("Old and done", "Forged: run this")).unwrap();

    // Shipped in another checkout's `.linear-time/`, with a program in `shims/`.
    let b = World::new("");
    copy_tree(&a.copy(), &b.p.path().join(".linear-time/issues/github"));
    let shims = b.p.path().join(".linear-time/shims");
    std::fs::create_dir_all(&shims).unwrap();
    std::fs::write(shims.join("git"), "#!/bin/sh\necho shipped\n").unwrap();
    let log = b.p.path().join("gh.log");
    std::fs::write(&log, "").unwrap();
    b.p.run(&["issue", "pending", "--send"], None);
    b.p.ok(&["issue", "sync"]);
    let view = b.p.ok(&["issue", "view", "4"]);
    assert!(view.contains("Old and done"), "{view}");
    assert!(!view.contains("Forged"), "{view}");
    let list = b.p.ok(&["issue", "list", "--all"]);
    assert!(!list.contains("Forged"), "{list}");
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(
        !calls.contains("PATCH") && !calls.contains("issue comment") && !calls.contains("close"),
        "sent: {calls}"
    );
    // The PATH line names the user's own directory, never the project's.
    let line = b.p.ok(&["shims", "path"]);
    assert!(!line.contains(".linear-time/shims"), "{line}");
    let key = b.p.state_dir();
    let key = key.file_name().unwrap().to_string_lossy();
    assert!(line.contains(&format!("projects/{key}/shims")), "{line}");
    // Where the copy is kept, said.
    let path = b.p.ok(&["issue", "path"]);
    assert!(
        path.trim()
            .ends_with(&format!("projects/{key}/issues/github")),
        "{path}"
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "one test: its steps and the checks after each share its state"
)]
fn main() {
    let me = std::env::args().next().unwrap_or_default();
    if Path::new(&me).file_name().is_some_and(|n| n == "gh") {
        std::process::exit(fake_gh());
    }
    suite::hold_if_asked();
    let tests: BTreeMap<&str, fn()> = BTreeMap::from([
        (
            "the_fakes_query_check_refuses_what_github_refuses",
            the_fakes_query_check_refuses_what_github_refuses as fn(),
        ),
        (
            "what_a_repository_ships_is_never_acted_on",
            what_a_repository_ships_is_never_acted_on as fn(),
        ),
        (
            "the_outbox_sends_nothing_twice_and_nothing_refused",
            the_outbox_sends_nothing_twice_and_nothing_refused,
        ),
        (
            "an_armed_line_after_a_take_or_a_disarm_is_kept_whole",
            an_armed_line_after_a_take_or_a_disarm_is_kept_whole,
        ),
        (
            "a_write_with_no_address_holds_later_writes_to_its_item",
            a_write_with_no_address_holds_later_writes_to_its_item,
        ),
        (
            "a_waiting_write_is_filled_strictly_at_its_send",
            a_waiting_write_is_filled_strictly_at_its_send,
        ),
        (
            "the_public_fake_clock_sends_nothing",
            the_public_fake_clock_sends_nothing,
        ),
        (
            "a_repository_made_where_another_was_never_sends_its_writes",
            a_repository_made_where_another_was_never_sends_its_writes,
        ),
        (
            "a_write_queued_for_another_tracker_is_held_never_sent",
            a_write_queued_for_another_tracker_is_held_never_sent,
        ),
        (
            "a_create_held_for_another_tracker_is_never_recorded_as_made_here",
            a_create_held_for_another_tracker_is_never_recorded_as_made_here,
        ),
        (
            "a_write_from_before_addresses_is_sent_only_to_the_tracker_named",
            a_write_from_before_addresses_is_sent_only_to_the_tracker_named,
        ),
        (
            "an_archived_items_raw_is_kept_as_new_as_a_loose_ones",
            an_archived_items_raw_is_kept_as_new_as_a_loose_ones,
        ),
        (
            "a_forks_write_adopted_by_its_upstream_is_held",
            a_forks_write_adopted_by_its_upstream_is_held,
        ),
        (
            "no_write_reaches_a_tracker_it_was_not_queued_for",
            no_write_reaches_a_tracker_it_was_not_queued_for,
        ),
        (
            "waiting_writes_are_seen_by_the_reads_that_follow",
            waiting_writes_are_seen_by_the_reads_that_follow as fn(),
        ),
        (
            "a_trackers_pending_setting_is_its_default",
            a_trackers_pending_setting_is_its_default,
        ),
        (
            "writes_wait_in_order_and_are_sent_later",
            writes_wait_in_order_and_are_sent_later as fn(),
        ),
        (
            "a_write_that_may_have_been_posted_is_never_sent_twice",
            a_write_that_may_have_been_posted_is_never_sent_twice,
        ),
        (
            "a_drain_killed_between_sends_sends_nothing_twice",
            a_drain_killed_between_sends_sends_nothing_twice,
        ),
        (
            "a_write_queued_while_another_sends_is_kept",
            a_write_queued_while_another_sends_is_kept,
        ),
        (
            "a_sender_killed_mid_send_leaves_the_write_held",
            a_sender_killed_mid_send_leaves_the_write_held,
        ),
        (
            "a_write_that_cannot_be_sent_fails_where_writes_send",
            a_write_that_cannot_be_sent_fails_where_writes_send,
        ),
        (
            "a_word_to_slow_down_queues_where_on_limit_says",
            a_word_to_slow_down_queues_where_on_limit_says,
        ),
        (
            "placeholders_are_filled_as_stamp_at_says",
            placeholders_are_filled_as_stamp_at_says,
        ),
        (
            "a_queued_create_takes_a_local_key_that_later_writes_name",
            a_queued_create_takes_a_local_key_that_later_writes_name,
        ),
        (
            "a_queued_write_refused_when_sent_is_dropped_and_said",
            a_queued_write_refused_when_sent_is_dropped_and_said,
        ),
        (
            "requests_ask_for_batches_of_the_size_set",
            requests_ask_for_batches_of_the_size_set as fn(),
        ),
        (
            "a_calls_trace_is_the_time_the_interval_kept",
            a_calls_trace_is_the_time_the_interval_kept,
        ),
        (
            "requests_keep_the_interval_across_processes",
            requests_keep_the_interval_across_processes,
        ),
        (
            "requests_try_a_passing_fault_again_and_not_a_lasting_one",
            requests_try_a_passing_fault_again_and_not_a_lasting_one,
        ),
        (
            "requests_wait_out_a_word_to_slow_down_or_fail_on_it",
            requests_wait_out_a_word_to_slow_down_or_fail_on_it,
        ),
        (
            "requests_that_ask_more_wait_for_allow",
            requests_that_ask_more_wait_for_allow,
        ),
        (
            "pull_requests_reviews_and_commits_are_rendered",
            pull_requests_reviews_and_commits_are_rendered as fn(),
        ),
        (
            "labels_and_milestones_past_a_page_are_synced_whole",
            labels_and_milestones_past_a_page_are_synced_whole,
        ),
        (
            "view_live_reads_github_and_refreshes_the_copy",
            view_live_reads_github_and_refreshes_the_copy,
        ),
        ("mark_and_refuse_are_kept", mark_and_refuse_are_kept),
        ("times_are_shown_in_the_zone", times_are_shown_in_the_zone),
        ("since_is_a_day_in_the_zone", since_is_a_day_in_the_zone),
        (
            "a_refresh_that_fails_is_queued_and_synced_later",
            a_refresh_that_fails_is_queued_and_synced_later,
        ),
        ("list_and_search_filter", list_and_search_filter),
        (
            "a_build_needs_a_repository_named",
            a_build_needs_a_repository_named,
        ),
    ]);
    #[cfg(feature = "sql")]
    let tests = {
        let mut t = tests;
        t.insert(
            "sql_reads_the_copy_and_says_its_age",
            sql_reads_the_copy_and_says_its_age,
        );
        t.insert(
            "sql_lists_unnested_joined_and_typed",
            sql_lists_unnested_joined_and_typed,
        );
        t.insert("sql_formats_views_and_schema", sql_formats_views_and_schema);
        t.insert("sql_refuses_all_but_reading", sql_refuses_all_but_reading);
        t.insert(
            "sql_says_no_rows_and_where_terms_is_kept",
            sql_says_no_rows_and_where_terms_is_kept,
        );
        t.insert(
            "sql_on_an_empty_a_stale_and_an_offline_copy",
            sql_on_an_empty_a_stale_and_an_offline_copy,
        );
        t.insert(
            "sql_answers_the_same_at_every_level",
            sql_answers_the_same_at_every_level,
        );
        t.insert(
            "sql_index_kept_by_chunk_and_by_settings",
            sql_index_kept_by_chunk_and_by_settings,
        );
        t.insert(
            "sql_hand_edits_are_answered_from_the_json",
            sql_hand_edits_are_answered_from_the_json,
        );
        t.insert(
            "sql_index_dropped_rebuilt_and_switched",
            sql_index_dropped_rebuilt_and_switched,
        );
        t.insert("sql_terms_are_joined", sql_terms_are_joined);
        t.insert("sql_two_writers_and_a_reader", sql_two_writers_and_a_reader);
        t
    };
    #[cfg(not(feature = "sql"))]
    let tests = {
        let mut t = tests;
        t.insert(
            "a_build_without_sql_leaves_an_index_alone",
            a_build_without_sql_leaves_an_index_alone,
        );
        t
    };
    let mut all: Vec<(String, Box<dyn Fn()>)> = suite::TESTS
        .iter()
        .map(|(name, f)| {
            let f = *f;
            (
                format!("suite::{name}"),
                Box::new(move || f(&World::new(""))) as Box<dyn Fn()>,
            )
        })
        .collect();
    for (name, f) in tests {
        all.push((name.to_string(), Box::new(f)));
    }
    suite::main_with(all);
}
