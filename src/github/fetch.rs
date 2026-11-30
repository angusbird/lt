// SPDX-License-Identifier: MIT OR Apache-2.0
//! What is asked of GitHub: the GraphQL queries, and a repository's items, labels and milestones fetched page by page through `gh api graphql`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::bail;
use crate::error::{Error, Result};
use crate::github::gh;

// Page sizes, small enough that one query's cost stays low (GraphQL charges by the nodes a
// query could return). Nested connections that overflow are fetched in full afterwards.
const ISSUE_PAGE: usize = 25;
const PR_PAGE: usize = 10;

const AUTHOR: &str = "author { login }";
const PAGE: &str = "pageInfo { hasNextPage endCursor }";
const RATE: &str = "rateLimit { cost remaining resetAt }";

fn comment_node() -> String {
    format!("id databaseId url createdAt updatedAt {AUTHOR} body")
}
fn reference() -> &'static str {
    "number repository { nameWithOwner }"
}
fn timeline_node() -> String {
    format!(
        "... on CrossReferencedEvent {{ createdAt willCloseTarget source {{ __typename ... on Issue {{ {r} }} ... on PullRequest {{ {r} }} }} }}",
        r = reference()
    )
}
fn review_comment_node() -> String {
    format!("databaseId url createdAt updatedAt {AUTHOR} body path line originalLine")
}
fn review_node() -> String {
    format!(
        "id databaseId url state submittedAt createdAt updatedAt {AUTHOR} body comments(first: 20) {{ {PAGE} nodes {{ {} }} }}",
        review_comment_node()
    )
}
const COMMIT_NODE: &str = "commit { oid abbreviatedOid messageHeadline url }";

pub(super) fn common() -> String {
    format!(
        "id number title url state createdAt updatedAt closedAt body {AUTHOR} \
         labels(first: 20, orderBy: {{field: NAME, direction: ASC}}) {{ {PAGE} nodes {{ name }} }} \
         milestone {{ title number }} assignees(first: 10) {{ nodes {{ login }} }} \
         comments(first: 40) {{ {PAGE} nodes {{ {} }} }} \
         timelineItems(itemTypes: [CROSS_REFERENCED_EVENT], first: 40) {{ {PAGE} nodes {{ {} }} }}",
        comment_node(),
        timeline_node()
    )
}
fn issue_fields() -> String {
    format!(
        "__typename {} stateReason parent {{ number }} subIssues(first: 40) {{ {PAGE} nodes {{ number }} }} \
         closedByPullRequestsReferences(first: 10, includeClosedPrs: true) {{ nodes {{ {} }} }}",
        common(),
        reference()
    )
}
fn pr_fields() -> String {
    format!(
        "__typename {} merged mergedAt isDraft baseRefName headRefName mergeCommit {{ oid }} \
         closingIssuesReferences(first: 10) {{ nodes {{ {} }} }} reviews(first: 15) {{ {PAGE} nodes {{ {} }} }} \
         commits(first: 40) {{ {PAGE} nodes {{ {COMMIT_NODE} }} }}",
        common(),
        reference(),
        review_node()
    )
}

pub(super) struct Repo {
    owner: String,
    name: String,
    pub(super) full: String,
    pub(super) web: String,
}

impl Repo {
    pub(super) fn new(full: &str) -> Repo {
        let (owner, name) = full.split_once('/').unwrap_or((full, ""));
        Repo {
            owner: owner.into(),
            name: name.into(),
            full: full.into(),
            web: format!("https://github.com/{full}"),
        }
    }
    pub(super) fn vars(&self) -> Value {
        json!({"owner": self.owner, "name": self.name})
    }
}

pub(super) fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(super) fn nodes<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
    v.get(key)
        .and_then(|c| c.get("nodes"))
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default()
}

fn has_next(conn: &Value) -> bool {
    conn.pointer("/pageInfo/hasNextPage")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn cursor(conn: &Value) -> Value {
    conn.pointer("/pageInfo/endCursor")
        .cloned()
        .unwrap_or(Value::Null)
}

pub(super) fn number(v: &Value) -> u64 {
    v.get("number").and_then(Value::as_u64).unwrap_or(0)
}

pub(super) fn is_pr(v: &Value) -> bool {
    s(v, "__typename") == "PullRequest"
}

// ---------------------------------------------------------------------------- fetching

/// A page with fewer nodes than asked for must be the last.
fn check_page(conn: &Value, asked: usize, what: &str) -> Result<()> {
    let got = conn
        .get("nodes")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if got < asked && has_next(conn) {
        bail!("{what}: a short page ({got} of {asked}) that is not the last");
    }
    Ok(())
}

/// The rest of one connection of a node, fifty to a page.
fn rest_of(
    id: &str,
    typename: &str,
    conn: &str,
    fields: &str,
    mut after: Value,
    what: &str,
) -> Result<Vec<Value>> {
    let open = if conn.ends_with('(') || conn.ends_with(", ") {
        conn.to_string()
    } else {
        format!("{conn}(")
    };
    let mut out = vec![];
    loop {
        let q = format!(
            "query($id: ID!, $after: String) {{ {RATE} node(id: $id) {{ ... on {typename} {{ c: {open}first: 50, after: $after) {{ {PAGE} nodes {{ {fields} }} }} }} }} }}"
        );
        let data = gh::graphql(&q, &json!({"id": id, "after": after}))?;
        let Some(c) = data.pointer("/node/c") else {
            bail!("{what}: no connection returned")
        };
        check_page(c, 50, what)?;
        out.extend(
            c.get("nodes")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        );
        if !has_next(c) {
            return Ok(out);
        }
        after = cursor(c);
    }
}

/// Every nested connection that overflowed its first page, filled in.
fn complete(mut item: Value) -> Result<Value> {
    let n = number(&item);
    let t = s(&item, "__typename").to_string();
    let id = s(&item, "id").to_string();
    let mut conns: Vec<(&str, String, String)> = vec![
        // An item past twenty labels was refused; its labels are paged as its comments.
        (
            "labels",
            "labels(orderBy: {field: NAME, direction: ASC}, ".into(),
            "name".into(),
        ),
        ("comments", "comments".into(), comment_node()),
        (
            "timelineItems",
            "timelineItems(itemTypes: [CROSS_REFERENCED_EVENT], ".into(),
            timeline_node(),
        ),
    ];
    if t == "Issue" {
        conns.push(("subIssues", "subIssues".into(), "number".into()));
    } else {
        conns.push(("reviews", "reviews".into(), review_node()));
        conns.push(("commits", "commits".into(), COMMIT_NODE.into()));
    }
    for (key, conn, fields) in conns {
        let Some(c) = item.get(key).cloned() else {
            continue;
        };
        if has_next(&c) {
            let more = rest_of(&id, &t, &conn, &fields, cursor(&c), &format!("#{n} {key}"))?;
            if let Some(arr) = item
                .get_mut(key)
                .and_then(|c| c.get_mut("nodes"))
                .and_then(Value::as_array_mut)
            {
                arr.extend(more);
            }
        }
    }
    if let Some(reviews) = item
        .get_mut("reviews")
        .and_then(|r| r.get_mut("nodes"))
        .and_then(Value::as_array_mut)
    {
        for r in reviews.iter_mut() {
            let rid = s(r, "id").to_string();
            if let Some(c) = r.get("comments").cloned()
                && has_next(&c)
            {
                let more = rest_of(
                    &rid,
                    "PullRequestReview",
                    "comments",
                    &review_comment_node(),
                    cursor(&c),
                    &format!("#{n} review comments"),
                )?;
                if let Some(arr) = r
                    .get_mut("comments")
                    .and_then(|c| c.get_mut("nodes"))
                    .and_then(Value::as_array_mut)
                {
                    arr.extend(more);
                }
            }
        }
    }
    Ok(item)
}

pub(super) fn fetch_issues(repo: &Repo, since: Option<&str>) -> Result<Vec<Value>> {
    let mut out = vec![];
    let mut after = Value::Null;
    // `$since` is declared only where it is used: GitHub refuses a query that declares a
    // variable it does not use, and lt sends exactly the variables it declares.
    let (decl, filt) = if since.is_some() {
        (", $since: DateTime", "filterBy: {since: $since}, ")
    } else {
        ("", "")
    };
    loop {
        let q = format!(
            "query($owner: String!, $name: String!, $after: String{decl}) {{ {RATE} repository(owner: $owner, name: $name) {{ \
             issues(first: {ISSUE_PAGE}, after: $after, {filt}orderBy: {{field: UPDATED_AT, direction: ASC}}) {{ totalCount {PAGE} nodes {{ {} }} }} }} }}",
            issue_fields()
        );
        let mut vars = repo.vars();
        vars["after"] = after.clone();
        if let Some(since) = since {
            vars["since"] = Value::from(since);
        }
        let data = gh::graphql(&q, &vars)?;
        let conn = data
            .pointer("/repository/issues")
            .cloned()
            .ok_or_else(|| Error("issues: none returned".into()))?;
        check_page(&conn, ISSUE_PAGE, "issues")?;
        out.extend(
            conn.get("nodes")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        );
        if !has_next(&conn) {
            let total = conn
                .get("totalCount")
                .and_then(Value::as_u64)
                .unwrap_or(out.len() as u64);
            if out.len() as u64 != total {
                bail!("issues: fetched {}, GitHub counts {total}", out.len());
            }
            return out.into_iter().map(complete).collect();
        }
        after = cursor(&conn);
    }
}

pub(super) fn fetch_pulls(repo: &Repo, since: Option<&str>) -> Result<Vec<Value>> {
    let mut out = vec![];
    let mut after = Value::Null;
    loop {
        let q = format!(
            "query($owner: String!, $name: String!, $after: String) {{ {RATE} repository(owner: $owner, name: $name) {{ \
             pullRequests(first: {PR_PAGE}, after: $after, orderBy: {{field: UPDATED_AT, direction: DESC}}) {{ totalCount {PAGE} nodes {{ {} }} }} }} }}",
            pr_fields()
        );
        let mut vars = repo.vars();
        vars["after"] = after.clone();
        let data = gh::graphql(&q, &vars)?;
        let conn = data
            .pointer("/repository/pullRequests")
            .cloned()
            .ok_or_else(|| Error("pull requests: none returned".into()))?;
        check_page(&conn, PR_PAGE, "pull requests")?;
        let mut done = false;
        for pr in conn
            .get("nodes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            if since.is_some_and(|since| s(&pr, "updatedAt") < since) {
                done = true;
                break;
            }
            out.push(pr);
        }
        if done || !has_next(&conn) {
            let total = conn
                .get("totalCount")
                .and_then(Value::as_u64)
                .unwrap_or(out.len() as u64);
            if since.is_none() && out.len() as u64 != total {
                bail!(
                    "pull requests: fetched {}, GitHub counts {total}",
                    out.len()
                );
            }
            return out.into_iter().map(complete).collect();
        }
        after = cursor(&conn);
    }
}

/// The named items, issue or pull request, `batch` to a query.
pub(super) fn fetch_numbers(
    repo: &Repo,
    numbers: &BTreeSet<u64>,
    batch: usize,
) -> Result<Vec<Value>> {
    let nums: Vec<u64> = numbers.iter().copied().collect();
    let mut out = vec![];
    for chunk in nums.chunks(batch.max(1)) {
        let parts: Vec<String> = chunk
            .iter()
            .map(|n| {
                format!("n{n}: issueOrPullRequest(number: {n}) {{ ... on Issue {{ {} }} ... on PullRequest {{ {} }} }}", issue_fields(), pr_fields())
            })
            .collect();
        let q = format!(
            "query($owner: String!, $name: String!) {{ {RATE} repository(owner: $owner, name: $name) {{ {} }} }}",
            parts.join(" ")
        );
        let data = gh::graphql(&q, &repo.vars())?;
        for n in chunk {
            if let Some(item) = data
                .pointer(&format!("/repository/n{n}"))
                .filter(|v| !v.is_null())
            {
                out.push(complete(item.clone())?);
            }
        }
    }
    Ok(out)
}

pub(super) type Labels = BTreeMap<String, (String, String)>;
pub(super) type Milestones = BTreeMap<String, Value>;

pub(super) fn fetch_labels_and_milestones(repo: &Repo) -> Result<(Labels, Milestones)> {
    let labels = every(
        repo,
        "labels(orderBy: {field: NAME, direction: ASC}, ",
        "name description color",
        "labels",
    )?;
    let milestones = every(
        repo,
        "milestones(orderBy: {field: NUMBER, direction: ASC}, ",
        "number title state description dueOn url",
        "milestones",
    )?;
    let r = json!({"labels": {"nodes": labels}, "milestones": {"nodes": milestones}});
    let labels = nodes(&r, "labels")
        .iter()
        .map(|l| {
            (
                s(l, "name").to_string(),
                (s(l, "description").to_string(), s(l, "color").to_string()),
            )
        })
        .collect();
    let milestones = nodes(&r, "milestones")
        .iter()
        .map(|m| (s(m, "title").to_string(), (*m).clone()))
        .collect();
    Ok((labels, milestones))
}

/// Every node of one of the repository's connections (its labels, its milestones), a hundred
/// to a page (a repository past a hundred of either was refused).
pub(super) fn every(repo: &Repo, conn: &str, fields: &str, what: &str) -> Result<Vec<Value>> {
    let mut out = vec![];
    let mut after = Value::Null;
    loop {
        let q = format!(
            "query($owner: String!, $name: String!, $after: String) {{ {RATE} repository(owner: $owner, name: $name) {{ \
             c: {conn}first: 100, after: $after) {{ {PAGE} nodes {{ {fields} }} }} }} }}"
        );
        let mut vars = repo.vars();
        vars["after"] = after;
        let data = gh::graphql(&q, &vars)?;
        let Some(c) = data.pointer("/repository/c") else {
            bail!("{what}: no connection returned")
        };
        check_page(c, 100, what)?;
        out.extend(
            c.get("nodes")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        );
        if !has_next(c) {
            return Ok(out);
        }
        after = cursor(c);
    }
}
