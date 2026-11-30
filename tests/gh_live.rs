// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt issue` against GitHub itself, through the real `gh`. The fake `gh` of `gh.rs`
//! checks a query's shape (its variables declared against used, its page sizes); only GitHub
//! knows its own fields, so every query lt makes is sent here once to GitHub before a release.
//!
//! No test of the suite goes to the network by default: both are `#[ignore]`d, and each fails
//! (never passes) when run without the repository it needs. Run by hand, signed in to `gh`:
//!
//! ```text
//! LT_LIVE_REPO=owner/name cargo test --test gh_live -- --ignored reads
//! LT_LIVE_SCRATCH_REPO=owner/scratch cargo test --test gh_live -- --ignored writes
//! ```
//!
//! `reads` only reads (a public repository with issues, pull requests and reviews is the best
//! test). `writes` opens, comments on, edits, links and closes issues: give it only a
//! repository made to be written to.

mod common;

use std::process::Command;

use common::Project;

/// The repository a test was given, or a failure saying how to give it.
fn repo(var: &str) -> String {
    std::env::var(var).unwrap_or_else(|_| {
        panic!("{var}=owner/name names the repository this test reaches (see this file's head)")
    })
}

/// A project of its own whose tracker is `repo` on GitHub, with the real clock (a faked one
/// would ask GitHub for what changed since a time to come) and the real `gh` signed in: its
/// token is handed to `gh` in the environment, as the test's own `HOME` hides the user's.
fn project(repo: &str) -> Project {
    let token = gh(&["auth", "token"], None);
    let mut p = Project::new(Some(&format!(
        "[time]\nzone = \"UTC\"\n[trackers.github]\nkind = \"github\"\nrepo = \"{repo}\"\n"
    )));
    p.env.retain(|(k, _)| k != "LINEAR_TIME_TEST_NOW");
    p.env.push(("GH_TOKEN".into(), token));
    p.ok(&["allow", "--yes"]);
    p
}

/// The real `gh`, signed in as it is, with the person's own environment (nothing of lt's is
/// read): its standard output, which must be a success. The token it prints for `project` is
/// handed on, never printed.
fn gh(args: &[&str], input: Option<&str>) -> String {
    use std::io::Write;
    let mut c = Command::new("gh");
    c.args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = c.spawn().expect("gh is on PATH");
    let mut stdin = child.stdin.take().expect("piped");
    if let Some(text) = input {
        stdin.write_all(text.as_bytes()).expect("gh's input");
    }
    drop(stdin);
    let o = child.wait_with_output().expect("gh ends");
    assert!(
        o.status.success(),
        "gh {} failed (signed in? gh auth login): {}",
        args.first().unwrap_or(&""),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// The keys `lt issue list --all` prints, with whether each is a pull request.
fn keys(p: &Project) -> Vec<(String, bool)> {
    p.ok(&["issue", "list", "--all"])
        .lines()
        .filter_map(|l| {
            let key = l.split_whitespace().next()?.trim_start_matches('#');
            key.parse::<u64>().ok()?;
            Some((key.to_string(), l.contains("PR") || l.contains("pull")))
        })
        .collect()
}

/// Every read lt makes of GitHub: the first sync (every issue, pull request, label and
/// milestone, each nested connection's further pages), a sync since it, a full sync, a
/// refresh by number (issues and pull requests asked for together), `view --live`.
#[test]
#[ignore = "reaches GitHub: LT_LIVE_REPO=owner/name, see the file's head"]
fn reads() {
    let repo = repo("LT_LIVE_REPO");
    let p = project(&repo);
    let first = p.ok(&["issue", "sync"]);
    eprintln!("first sync: {first}");
    let again = p.ok(&["issue", "sync"]);
    eprintln!("sync since: {again}");
    let full = p.ok(&["issue", "sync", "--full"]);
    eprintln!("full sync: {full}");
    let all = keys(&p);
    assert!(
        !all.is_empty(),
        "{repo} has no issues or pull requests to read"
    );
    let mut some: Vec<&str> = all.iter().take(3).map(|(k, _)| k.as_str()).collect();
    if let Some((k, _)) = all.iter().find(|(_, pr)| *pr) {
        some.push(k);
    }
    let mut args = vec!["issue", "refresh"];
    args.extend(&some);
    p.ok(&args);
    for k in &some {
        let view = p.ok(&["issue", "view", k, "--live"]);
        assert!(view.contains(&format!("#{k}")), "{view}");
    }
    p.ok(&["issue", "status"]);
}

/// Every write lt makes to GitHub, each read back through the copy: create (with a label),
/// comment, edit, label, sub, close.
#[test]
#[ignore = "writes to GitHub: LT_LIVE_SCRATCH_REPO=owner/name, see the file's head"]
fn writes() {
    let repo = repo("LT_LIVE_SCRATCH_REPO");
    let p = project(&repo);
    p.ok(&["issue", "sync"]);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let made = |title: &str| -> String {
        let o = p.run(
            &["issue", "create", title, "-"],
            Some("made by lt's live test\n"),
        );
        assert_eq!(o.code, 0, "create: {}", o.stderr);
        let out = o.stdout;
        out.split(|c: char| !c.is_ascii_digit())
            .find(|w| !w.is_empty())
            .unwrap_or_else(|| panic!("no number in: {out}"))
            .to_string()
    };
    let parent = made(&format!("lt live test {stamp}: parent"));
    let child = made(&format!("lt live test {stamp}: child"));
    let o = p.run(
        &["issue", "comment", &parent, "-"],
        Some("a comment from lt's live test\n"),
    );
    assert_eq!(o.code, 0, "comment: {}", o.stderr);
    p.ok(&[
        "issue",
        "edit",
        &child,
        "--title",
        &format!("lt live test {stamp}: child, renamed"),
    ]);
    p.ok(&["issue", "label", &child, "+documentation"]);
    p.ok(&["issue", "sub", &parent, &child]);
    for k in [&child, &parent] {
        p.ok(&["issue", "close", k]);
    }
    let view = p.ok(&["issue", "view", &parent, "--live"]);
    assert!(view.contains("a comment from lt's live test"), "{view}");
    let view = p.ok(&["issue", "view", &child, "--live"]);
    assert!(view.contains("renamed"), "{view}");
    assert!(view.contains("documentation"), "{view}");
}

/// A pull request read through the copy: a branch `lt-live-test-<epoch>` made by GitHub's API
/// off the default branch with one commit adding one file (no checkout, the default branch
/// untouched), a pull request opened from it with a review comment, synced, viewed and
/// refreshed through lt, then closed unmerged and the branch deleted, whatever the test found.
#[test]
#[ignore = "writes to GitHub: LT_LIVE_SCRATCH_REPO=owner/name, see the file's head"]
#[expect(
    clippy::too_many_lines,
    reason = "one test: its steps and the checks after each share its state"
)]
fn a_pull_request() {
    let repo = repo("LT_LIVE_SCRATCH_REPO");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let branch = format!("lt-live-test-{stamp}");
    let base = gh(
        &["api", &format!("repos/{repo}"), "--jq", ".default_branch"],
        None,
    );
    let head = gh(
        &[
            "api",
            &format!("repos/{repo}/git/ref/heads/{base}"),
            "--jq",
            ".object.sha",
        ],
        None,
    );
    let tree = gh(
        &[
            "api",
            &format!("repos/{repo}/git/commits/{head}"),
            "--jq",
            ".tree.sha",
        ],
        None,
    );
    let new_tree = gh(
        &[
            "api",
            "-X",
            "POST",
            &format!("repos/{repo}/git/trees"),
            "--input",
            "-",
            "--jq",
            ".sha",
        ],
        Some(&format!(
            r#"{{"base_tree": "{tree}", "tree": [{{"path": "lt-live-test.txt", "mode": "100644", "type": "blob", "content": "made by lt's live test\n"}}]}}"#
        )),
    );
    let commit = gh(
        &[
            "api",
            "-X",
            "POST",
            &format!("repos/{repo}/git/commits"),
            "--input",
            "-",
            "--jq",
            ".sha",
        ],
        Some(&format!(
            r#"{{"message": "lt live test {stamp}", "tree": "{new_tree}", "parents": ["{head}"]}}"#
        )),
    );
    gh(
        &[
            "api",
            "-X",
            "POST",
            &format!("repos/{repo}/git/refs"),
            "-f",
            &format!("ref=refs/heads/{branch}"),
            "-f",
            &format!("sha={commit}"),
        ],
        None,
    );
    let url = gh(
        &[
            "pr",
            "create",
            "-R",
            &repo,
            "--head",
            &branch,
            "--base",
            &base,
            "--title",
            &format!("lt live test {stamp}: a pull request"),
            "--body",
            "made by lt's live test; closed unmerged",
        ],
        None,
    );
    let n = url.rsplit('/').next().unwrap_or_default().to_string();
    // What is checked is kept for after the cleaning up, so a failure leaves nothing open.
    let found = std::panic::catch_unwind(|| {
        gh(
            &[
                "pr",
                "review",
                &n,
                "-R",
                &repo,
                "--comment",
                "--body",
                "a review from lt's live test",
            ],
            None,
        );
        let p = project(&repo);
        p.ok(&["issue", "sync"]);
        let view = p.ok(&["issue", "view", &n]);
        assert!(view.contains("a pull request"), "{view}");
        assert!(
            view.contains(&format!("lt live test {stamp}")),
            "the commit: {view}"
        );
        p.ok(&["issue", "refresh", &n]);
        let live = p.ok(&["issue", "view", &n, "--live"]);
        assert!(live.contains("a review from lt's live test"), "{live}");
    });
    gh(&["pr", "close", &n, "-R", &repo], None);
    gh(
        &[
            "api",
            "-X",
            "DELETE",
            &format!("repos/{repo}/git/refs/heads/{branch}"),
        ],
        None,
    );
    if let Err(e) = found {
        std::panic::resume_unwind(e);
    }
}
