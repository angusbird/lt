// SPDX-License-Identifier: MIT OR Apache-2.0
//! The documentation's links: every link of README.md and of each file under docs/ leads to a
//! file of the repository and, where it names one, to a heading there. Between files under
//! docs/ a link is relative; from README.md (which crates.io shows apart from the repository)
//! every link into the repository is absolute and pinned to the release,
//! `<repository>/blob/v<version>/<path>` from `Cargo.toml`'s `repository` and `version`, and
//! read here as `<path>`. A link into another repository's or another release's files is a
//! fault, so a version raised without the README, or a README copied from elsewhere, fails.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The start of every README link into the repository: the repository's files at the release.
fn absolute() -> String {
    format!(
        "{}/blob/v{}/",
        env!("CARGO_PKG_REPOSITORY"),
        env!("CARGO_PKG_VERSION")
    )
}

/// A link into a GitHub repository's files, at any release: `https://github.com/O/R/blob/...`.
fn into_files(target: &str) -> bool {
    regex::Regex::new(r"^https://github\.com/[^/]+/[^/]+/(blob|tree)/")
        .unwrap()
        .is_match(target)
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Every Markdown file the links are checked in: README.md and docs/, at any depth.
fn files() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "md") {
                out.push(p);
            }
        }
    }
    let mut out = vec![root().join("README.md")];
    walk(&root().join("docs"), &mut out);
    out
}

/// The lines of a Markdown text outside fenced code, each with its inline code blanked.
fn prose(text: &str) -> Vec<(usize, String)> {
    let mut out = vec![];
    let mut fenced = false;
    for (i, l) in text.lines().enumerate() {
        if l.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let mut line = String::with_capacity(l.len());
        let mut code = false;
        for c in l.chars() {
            if c == '`' {
                code = !code;
                line.push(' ');
            } else {
                line.push(if code { ' ' } else { c });
            }
        }
        out.push((i + 1, line));
    }
    out
}

/// A heading's anchor as GitHub makes it: lower case, every character but a letter, a digit,
/// `-`, `_` or a space taken out, each space a `-`.
fn slug(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// Every anchor a Markdown text's headings make (a second heading of one name `-1`, and on).
fn anchors(text: &str) -> BTreeSet<String> {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut out = BTreeSet::new();
    let mut fenced = false;
    for l in text.lines() {
        if l.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let hashes = l.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && l[hashes..].starts_with(' ') {
            let s = slug(&l[hashes + 1..].replace('`', ""));
            let n = seen.entry(s.clone()).or_default();
            out.insert(if *n == 0 {
                s.clone()
            } else {
                format!("{s}-{n}")
            });
            *n += 1;
        }
    }
    out
}

/// Every link `[text](target)` of a text's prose: its line and target.
fn links(text: &str) -> Vec<(usize, String)> {
    let re = regex::Regex::new(r"\]\(([^)\s]+)\)").unwrap();
    prose(text)
        .into_iter()
        .flat_map(|(n, l)| {
            re.captures_iter(&l)
                .map(|c| (n, c[1].to_string()))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// What is wrong with each link of `file`, in the repository at `root`, in words.
fn faults(root: &Path, file: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(file).unwrap();
    let name = file.strip_prefix(root).unwrap().display().to_string();
    let readme = name == "README.md";
    let absolute = absolute();
    let mut out = vec![];
    for (line, target) in links(&text) {
        let at = format!("{name}:{line}: {target}");
        if into_files(&target) && !target.starts_with(&absolute) {
            out.push(format!(
                "{at}: a link into another repository's or another release's files than {absolute}"
            ));
            continue;
        }
        if (target.starts_with("https://") && !target.starts_with(&absolute))
            || target.starts_with("http://")
            || target.starts_with("mailto:")
        {
            continue;
        }
        let (path, anchor) = target.split_once('#').unwrap_or((&target, ""));
        let dest = if path.is_empty() {
            file.to_path_buf()
        } else if readme {
            let Some(rest) = path.strip_prefix(&absolute) else {
                out.push(format!(
                    "{at}: README.md links into the repository by {absolute}<path>, not relatively"
                ));
                continue;
            };
            root.join(rest)
        } else if path.starts_with(&absolute) {
            out.push(format!(
                "{at}: a link between files under docs/ is relative"
            ));
            continue;
        } else {
            file.parent().unwrap().join(path)
        };
        let Ok(real) = dest.canonicalize() else {
            out.push(format!("{at}: no such file"));
            continue;
        };
        if !real.starts_with(root.canonicalize().unwrap()) {
            out.push(format!("{at}: outside the repository"));
            continue;
        }
        if !anchor.is_empty() {
            let there = std::fs::read_to_string(&real).unwrap_or_default();
            if !anchors(&there).contains(anchor) {
                out.push(format!("{at}: no heading there makes #{anchor}"));
            }
        }
    }
    out
}

#[test]
fn every_link_and_anchor_of_the_documentation_resolves() {
    let files = files();
    assert!(files.len() > 10, "README.md and docs/: {files:?}");
    let all: Vec<String> = files.iter().flat_map(|f| faults(&root(), f)).collect();
    assert!(
        all.is_empty(),
        "{} link(s) that lead nowhere:\n{}",
        all.len(),
        all.join("\n")
    );
}

/// Each file under docs/ opens with its title, then a line linking back to the README.
#[test]
fn every_page_under_docs_has_a_title_and_a_way_back() {
    for f in files().iter().skip(1) {
        let text = std::fs::read_to_string(f).unwrap();
        let mut lines = text.lines();
        let name = f.strip_prefix(root()).unwrap().display().to_string();
        assert!(
            lines.next().is_some_and(|l| l.starts_with("# ")),
            "{name}: no title"
        );
        assert_eq!(lines.next(), Some(""), "{name}");
        let back = lines.next().unwrap_or_default();
        assert!(
            back.starts_with("Part of [linear-time](") && back.contains("README.md)"),
            "{name}: {back}"
        );
    }
}

/// The checks themselves: each kind of fault is found, and nothing else.
#[test]
fn the_link_check_finds_each_fault() {
    let dir = tempfile::tempdir().unwrap();
    // The repository a directory below the test's own, so a link may lead out of it.
    let root = dir.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir_all(root.join("docs/sub")).unwrap();
    std::fs::write(root.join("AGENTS.md"), "# Agents\n").unwrap();
    let absolute = absolute();
    let repository = env!("CARGO_PKG_REPOSITORY");
    std::fs::write(
        root.join("README.md"),
        format!(
            "# Top\n\n## Two words\n\n[ok](#two-words) [ok]({absolute}docs/x.md#a-title) \
             [bad](docs/x.md) [bad]({absolute}docs/x.md#nowhere) [web](https://example.org/a) \
             [bad]({repository}/blob/v0.0.1/docs/x.md) [bad](https://github.com/o/r/tree/v1/docs) \
             [ok]({repository}/actions)\n"
        ),
    )
    .unwrap();
    std::fs::write(
        root.join("docs/x.md"),
        format!(
            "# A title\n\n[ok](../AGENTS.md) [ok](sub/y.md#y) [bad](#nowhere) [bad](missing.md) \
             [bad]({absolute}AGENTS.md) [bad](../../outside.md) `[code](inline.md)`\n\n```\n[e](fenced.md)\n```\n"
        ),
    )
    .unwrap();
    std::fs::write(root.join("docs/sub/y.md"), "# Y\n").unwrap();
    std::fs::write(root.parent().unwrap().join("outside.md"), "# Outside\n").unwrap();
    let r = faults(&root, &root.join("README.md"));
    assert_eq!(r.len(), 4, "{r:#?}");
    assert!(
        r[0].contains("not relatively") && r[1].contains("#nowhere"),
        "{r:#?}"
    );
    assert!(
        r[2].contains("v0.0.1") && r[2].contains("another release's"),
        "{r:#?}"
    );
    assert!(
        r[3].contains("github.com/o/r") && r[3].contains("another repository's"),
        "{r:#?}"
    );
    let d = faults(&root, &root.join("docs/x.md"));
    assert_eq!(d.len(), 4, "{d:#?}");
    assert!(d[0].contains("no heading there makes #nowhere"), "{d:#?}");
    assert!(d[1].contains("missing.md: no such file"), "{d:#?}");
    assert!(d[2].contains("is relative"), "{d:#?}");
    assert!(d[3].contains("outside.md"), "{d:#?}");
    assert_eq!(
        slug("What would govern a command: lt config --for"),
        "what-would-govern-a-command-lt-config---for"
    );
}

/// README.md and CHANGELOG.md name one repository, `Cargo.toml`'s, wherever they name one on
/// GitHub (a link, the badge, the install line, a link reference); the README's install line
/// is that repository's; and the changelog's entry for the version links to its tag there.
#[test]
fn the_readme_and_the_changelog_name_the_crates_own_repository_and_version() {
    let repository = env!("CARGO_PKG_REPOSITORY");
    let version = env!("CARGO_PKG_VERSION");
    let named = regex::Regex::new(r"https://github\.com/[\w.-]+/[\w.-]+").unwrap();
    let mut wrong = vec![];
    for f in ["README.md", "CHANGELOG.md"] {
        let text = std::fs::read_to_string(root().join(f)).unwrap();
        for (i, line) in text.lines().enumerate() {
            for m in named.find_iter(line) {
                if m.as_str() != repository {
                    wrong.push(format!("{f}:{}: {}", i + 1, m.as_str()));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "a repository other than Cargo.toml's {repository}:\n{}",
        wrong.join("\n")
    );
    let readme = std::fs::read_to_string(root().join("README.md")).unwrap();
    assert!(
        readme.contains(&format!("cargo install --git {repository}")),
        "README.md's install line is not from {repository}"
    );
    let changelog = std::fs::read_to_string(root().join("CHANGELOG.md")).unwrap();
    let reference = format!("[{version}]: {repository}/releases/tag/v{version}");
    assert!(
        changelog.lines().any(|l| l == reference),
        "CHANGELOG.md has no line {reference}"
    );
}
