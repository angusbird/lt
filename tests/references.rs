// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every file of the repository's own that a comment or a document names is in the repository:
//! a note kept elsewhere, a file moved or taken away, is found here and not by eye. Read are
//! the comments of the Rust sources, of the TOML files and of the scripts and workflows, and
//! the prose of each Markdown file (its inline code too: a file is usually named there). A
//! name resolves as written from the repository's root, from the naming file's directory, or
//! from `src/`; from a file outside `src/`, from `tests/` as well. A name of what lt makes in
//! a person's project, or a made-up one in an example, is not the repository's and is listed
//! below with its reason; each entry must still be found, so one that is stale is taken off.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use regex::Regex;

/// Names that are no file of the repository's, wherever they are written, and why.
const NOT_OURS: &[(&str, &str)] = &[
    (
        "open.md",
        "the copy's list of open items, which lt writes in a person's project",
    ),
    (
        "closed.md",
        "the copy's list of closed items, which lt writes",
    ),
    ("labels.md", "the copy's list of labels, which lt writes"),
    (
        "milestones.md",
        "the copy's list of milestones, which lt writes",
    ),
    (
        "lists.md",
        "a list file's name a files tracker's item may not take",
    ),
    (
        "Open.md",
        "`open.md` in another case, as a file system may not tell them apart",
    ),
    ("KEY.md", "an item's page in the copy, by its key"),
    ("NAME.md", "an item's file in a files tracker, by its name"),
    (
        "config.toml",
        "the user's own configuration file, in their configuration directory",
    ),
    (
        "drain-wait.lock",
        "the lock of `lt queue drain --wait`, which lt makes in the user's state",
    ),
    (
        "report.md",
        "a held run's report, which lt keeps in the run's directory in the user's state",
    ),
    (
        "notes.md",
        "a held run's notes, which lt keeps in the run's directory in the user's state (and the file `lt stamp` fills in the README's example)",
    ),
];

/// Made-up names in one file's examples: the file, the name, and why.
const EXAMPLES: &[(&str, &str, &str)] = &[
    (
        "CONTRIBUTING.md",
        "mod.rs",
        "a module's own file, as a kind of file, in the layout's rule",
    ),
    (
        "CONTRIBUTING.md",
        "x.rs",
        "a made-up module's file, in the layout's rule",
    ),
    (
        "docs/placeholders.md",
        "a.md",
        "a file in an example of `lt stamp`'s output",
    ),
    (
        "docs/levels.md",
        "OUTER/linear-time.toml",
        "the outer project's file, in an example of `LINEAR_TIME_CONFIG`",
    ),
    (
        "src/issues/model.rs",
        "src/x.rs",
        "a reviewed file in an example of what a tracker says",
    ),
];

/// The start of a README link into the repository's files at the release (as tests/docs.rs has it).
fn absolute() -> String {
    format!(
        "{}/blob/v{}/",
        env!("CARGO_PKG_REPOSITORY"),
        env!("CARGO_PKG_VERSION")
    )
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Every file read: the root's own files and those below it, but for the build's output, git's
/// directory, lt's own data directory and the kept regressions (made by proptest, not written).
fn files() -> Vec<String> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        entries.sort();
        for p in entries {
            let rel = p
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            if p.is_dir() {
                if !["target", ".git", ".linear-time", "proptest-regressions"]
                    .contains(&rel.as_str())
                {
                    walk(&p, root, out);
                }
            } else if !name.ends_with("proptest-regressions") {
                out.push(rel);
            }
        }
    }
    let mut out = vec![];
    walk(&root(), &root(), &mut out);
    out
}

/// What is read of a file's text, by its kind: each line's number and the part read, if any.
fn read_parts(file: &str, text: &str) -> Vec<(usize, String)> {
    let mut out = vec![];
    let mut fenced = false;
    let ext = Path::new(file).extension().and_then(|e| e.to_str());
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        if ext == Some("md") {
            if line.trim_start().starts_with("```") {
                fenced = !fenced;
            } else if !fenced {
                out.push((n, line.to_string()));
            }
        } else if ext == Some("rs") {
            // A comment: a `//` outside a string literal (an even count of quotes before it).
            let mut from = 0;
            while let Some(at) = line[from..].find("//") {
                let at = from + at;
                if line[..at].matches('"').count() % 2 == 0 {
                    out.push((n, line[at..].to_string()));
                    break;
                }
                from = at + 2;
            }
        } else if [".toml", ".sh", ".yml", ".yaml"]
            .iter()
            .any(|x| file.ends_with(x))
            || file.ends_with("Dockerfile")
        {
            let t = line.trim_start();
            if t.starts_with('#') {
                out.push((n, t.to_string()));
            }
        }
    }
    out
}

/// A path made plain: `a/../b` is `b`, `./a` is `a`.
fn normal(p: &Path) -> String {
    let mut parts: Vec<String> = vec![];
    for c in p.components() {
        match c {
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(s) => parts.push(s.to_string_lossy().to_string()),
            _ => {}
        }
    }
    parts.join("/")
}

/// Each name of a file in `parts` that the repository does not have, as `FILE:LINE: NAME`.
fn faults(
    file: &str,
    parts: &[(usize, String)],
    have: &BTreeSet<String>,
    used: &mut BTreeSet<(String, String)>,
) -> Vec<String> {
    let name =
        Regex::new(r"(?:^|[^\w./~$-])((?:[\w.-]+/)*[\w-]+\.(?:rs|md|toml|sh|yml|yaml|lock))\b")
            .unwrap();
    let base = Path::new(file).parent().unwrap_or(Path::new(""));
    let mut out = vec![];
    // A README link into the repository's files at the release is read as the path it names.
    let absolute = absolute();
    for (n, part) in parts {
        let part = part.replace(&absolute, "");
        for m in name.captures_iter(&part) {
            let r = &m[1];
            let mut tried = vec![r.to_string(), normal(&base.join(r)), format!("src/{r}")];
            if !file.starts_with("src/") {
                tried.push(format!("tests/{r}"));
            }
            if tried.iter().any(|t| have.contains(t)) {
                continue;
            }
            if NOT_OURS.iter().any(|(x, _)| *x == r) {
                used.insert((String::new(), r.to_string()));
                continue;
            }
            if EXAMPLES.iter().any(|(f, x, _)| *f == file && *x == r) {
                used.insert((file.to_string(), r.to_string()));
                continue;
            }
            out.push(format!("{file}:{n}: {r}"));
        }
    }
    out
}

#[test]
fn every_file_a_comment_or_document_names_is_in_the_repository() {
    let all = files();
    let have: BTreeSet<String> = all.iter().cloned().collect();
    assert!(have.contains("src/lib.rs"), "the repository is found");
    let mut found = vec![];
    let mut used = BTreeSet::new();
    for f in &all {
        let Ok(text) = std::fs::read_to_string(root().join(f)) else {
            continue;
        };
        found.extend(faults(f, &read_parts(f, &text), &have, &mut used));
    }
    for (x, _) in NOT_OURS {
        if !used.contains(&(String::new(), (*x).to_string())) {
            found.push(format!("NOT_OURS's {x} is named nowhere: take it off"));
        }
    }
    for (f, x, _) in EXAMPLES {
        if !used.contains(&((*f).to_string(), (*x).to_string())) {
            found.push(format!("EXAMPLES's {x} is not named in {f}: take it off"));
        }
    }
    assert!(
        found.is_empty(),
        "files named that the repository does not have (put the reason in the text, or list a name that is no file of ours with its reason):\n{}",
        found.join("\n")
    );
}

/// The check itself: each kind of name is read where it should be and nowhere else.
#[test]
fn the_reference_check_reads_comments_and_prose_alone() {
    let have: BTreeSet<String> = [
        "src/lib.rs",
        "src/a/b.rs",
        "docs/x.md",
        "README.md",
        "tests/t.rs",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    let mut used = BTreeSet::new();
    let rs =
        "let s = \"gone.rs\"; // see a/b.rs and gone.md\n/// `lib.rs`, then plan.md\nfn f() {}\n";
    let got = faults("src/x.rs", &read_parts("src/x.rs", rs), &have, &mut used);
    assert_eq!(got, vec!["src/x.rs:1: gone.md", "src/x.rs:2: plan.md"]);
    let md = format!(
        "# T\n[up](../README.md) and `t.rs`\n```\nmissing.md\n```\n[x]({}docs/x.md), lost.md, [g]({}docs/gone.md)\n",
        absolute(),
        absolute()
    );
    let got = faults("docs/y.md", &read_parts("docs/y.md", &md), &have, &mut used);
    assert_eq!(
        got,
        vec!["docs/y.md:6: lost.md", "docs/y.md:6: docs/gone.md"]
    );
    // From a file in src/, a name is not looked for in tests/.
    let got = faults(
        "src/z.rs",
        &read_parts("src/z.rs", "// t.rs\n"),
        &have,
        &mut used,
    );
    assert_eq!(got, vec!["src/z.rs:1: t.rs"]);
    let toml = "# runs ci/check.sh\nkey = \"gone.sh\"\n";
    let got = faults("a.toml", &read_parts("a.toml", toml), &have, &mut used);
    assert_eq!(got, vec!["a.toml:1: ci/check.sh"]);
}
