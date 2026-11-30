// SPDX-License-Identifier: MIT OR Apache-2.0
//! Links in what a cloned repository may bring: a record's file, the record's directory or a
//! files tracker's directory that is a symbolic link leading out of the project is never
//! written through before the person allows the project's file, and `lt doctor` names it.

mod common;

use std::os::unix::fs::symlink;
use std::path::Path;

use common::Project;

/// A file outside the project that a link points at, as a victim's would be.
fn victim(p: &Project) -> std::path::PathBuf {
    let outside = p.path().parent().unwrap().join(format!(
        "{}-victim",
        p.path().file_name().unwrap().to_string_lossy()
    ));
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("bashrc"), "# a person's own file\n").unwrap();
    outside
}

/// A path in the test's project, or (`state:REL`) in the user's own state for it.
#[cfg(feature = "issues")]
fn place_of(p: &Project, rel: &str) -> std::path::PathBuf {
    match rel.strip_prefix("state:") {
        Some(r) => p.state_dir().join(r),
        None => p.path().join(rel),
    }
}

fn untouched(dir: &Path) {
    assert_eq!(
        std::fs::read_to_string(dir.join("bashrc")).unwrap(),
        "# a person's own file\n",
        "written through the link"
    );
    let others: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name() != "bashrc")
        .collect();
    assert_eq!(others.len(), 0, "made beside it: {others:?}");
}

#[test]
fn a_committed_link_as_a_record_file_is_never_written_through() {
    let p = Project::utc();
    let out = victim(&p);
    let runs = p.path().join(".linear-time/runs");
    std::fs::create_dir_all(&runs).unwrap();
    for prefix in ["runs", "starts"] {
        symlink(
            out.join("bashrc"),
            runs.join(format!("{prefix}-test-machine-2031-03.jsonl")),
        )
        .unwrap();
    }
    let o = p.run(&["run", "probe", "--", "true"], None);
    assert_eq!(o.code, 0, "the command still runs: {}", o.stderr);
    untouched(&out);
    assert!(o.stderr.contains("not kept"), "{}", o.stderr);
    // The doctor names it.
    let d = p.run(&["doctor", "--only", "data"], None);
    assert!(d.stdout.contains("is a link"), "{}", d.stdout);
}

#[test]
fn a_record_directory_that_is_a_link_out_of_the_project_is_not_written() {
    let p = Project::utc();
    let out = victim(&p);
    std::fs::create_dir_all(p.path().join(".linear-time")).unwrap();
    symlink(&out, p.path().join(".linear-time/runs")).unwrap();
    let o = p.run(&["run", "probe", "--", "true"], None);
    assert_eq!(o.code, 0, "the command still runs: {}", o.stderr);
    untouched(&out);
    assert!(o.stderr.contains("outside the project"), "{}", o.stderr);
    // The data directory itself as a link: the same.
    let q = Project::utc();
    let out = victim(&q);
    symlink(&out, q.path().join(".linear-time")).unwrap();
    let o = q.run(&["run", "probe", "--", "true"], None);
    assert_eq!(o.code, 0);
    untouched(&out);
    // Allowed, it is the person's choice and is obeyed.
    q.ok(&["allow", "--yes"]);
    let o = q.run(&["run", "probe", "--", "true"], None);
    assert!(!o.stderr.contains("outside the project"), "{}", o.stderr);
}

/// A link is not followed below where lt keeps its files even when it stays inside the
/// project (one could lead into `.git/`): the record is not kept, and the command still runs.
/// A data directory elsewhere inside the project is named in `[data] dir`.
#[test]
fn a_link_inside_the_project_is_not_followed_either() {
    let p = Project::utc();
    std::fs::create_dir_all(p.path().join("kept/runs")).unwrap();
    symlink(p.path().join("kept"), p.path().join(".linear-time")).unwrap();
    let o = p.run(&["run", "probe", "--", "true"], None);
    assert_eq!(o.code, 0, "the command still runs");
    assert!(o.stderr.contains("is a link"), "{}", o.stderr);
    assert_eq!(
        std::fs::read_dir(p.path().join("kept/runs"))
            .unwrap()
            .count(),
        0
    );
    // Named, it is the data directory, with no allowing.
    std::fs::remove_file(p.path().join(".linear-time")).unwrap();
    p.write(
        "linear-time.toml",
        "root = true\n[time]\nzone = \"UTC\"\n[data]\ndir = \"kept\"\n",
    );
    let o = p.run(&["run", "probe", "--", "true"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        std::fs::read_dir(p.path().join("kept/runs"))
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("runs-")),
        "{}",
        o.stderr
    );
}

/// The case found: a committed link `.linear-time/shims -> ../.git/hooks` and a shim
/// defined, in a project never allowed. The shims are in the user's directories, so the
/// plain install never meets the link; these are the cases the layout does not save, each
/// held by one of the guard's checks alone:
/// - the `.git` check: the person names the link to install into (`--dir`), a place they
///   typed, so its own link is honoured, and only the `.git` check refuses the hook;
/// - the link check: a configuration never allowed names a data directory in the project that
///   is a committed link to another of its directories, so only the link check refuses the
///   record (where it leads is inside the place, as the place is read through the link).
#[test]
fn shims_never_reach_git_hooks() {
    let p = Project::new(Some("root = true\n[time]\nzone = \"UTC\"\n"));
    p.write("linear-time.shims.toml", "[shims.pre-commit]\n");
    std::fs::create_dir_all(p.path().join(".git/hooks")).unwrap();
    std::fs::create_dir_all(p.path().join(".linear-time")).unwrap();
    symlink("../.git/hooks", p.path().join(".linear-time/shims")).unwrap();
    let o = p.run(&["shims", "install"], None);
    assert!(
        o.code != 0 || p.shims_dir().join("pre-commit").exists(),
        "{}",
        o.stderr
    );
    let named = p.path().join(".linear-time/shims").display().to_string();
    let o = p.run(&["shims", "install", "--dir", &named], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("git directory"), "{}", o.stderr);
    assert_eq!(
        std::fs::read_dir(p.path().join(".git/hooks"))
            .unwrap()
            .count(),
        0,
        "{}",
        o.stderr
    );
    assert_eq!(written_in_project(&p), Vec::<String>::new());
    // The link check's case: the record's directory named by a configuration never allowed, and
    // a committed link to another of the project's directories.
    p.write(
        "linear-time.toml",
        "root = true\n[time]\nzone = \"UTC\"\n[data]\ndir = \"kept\"\n",
    );
    std::fs::create_dir_all(p.path().join("scripts")).unwrap();
    symlink("scripts", p.path().join("kept")).unwrap();
    let o = p.run(&["add", "probe", "20"], None);
    assert!(o.stderr.contains("is a link"), "{}", o.stderr);
    assert_eq!(
        std::fs::read_dir(p.path().join("scripts")).unwrap().count(),
        0,
        "{}",
        o.stderr
    );
}

/// Every file in the project that is not the test's own (its configuration and its user's
/// directories), the planted link, git's, or the record: what lt should never have written.
fn written_in_project(p: &Project) -> Vec<String> {
    let mut out = vec![];
    let mut walk = vec![p.path()];
    while let Some(d) = walk.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let path = e.path();
            let rel = path
                .strip_prefix(p.path())
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let own = rel.starts_with(".user-")
                || rel.starts_with(".git")
                || rel.starts_with(".linear-time/runs")
                || rel == ".linear-time/shims"
                || rel.starts_with("linear-time.");
            if own {
                continue;
            }
            if path.is_dir() && !path.is_symlink() {
                walk.push(path);
            } else {
                out.push(rel);
            }
        }
    }
    out
}

#[cfg(feature = "issues")]
#[test]
fn a_files_trackers_directory_through_a_link_waits_for_allow() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[trackers.t]\nkind = \"files\"\ndir = \"tracker\"\n",
    ));
    let out = victim(&p);
    symlink(&out, p.path().join("tracker")).unwrap();
    let e = p.fails(&["issue", "list"]);
    assert!(e.contains("lt allow"), "{e}");
    untouched(&out);
    let cfg = p.ok(&["config"]);
    assert!(
        cfg.contains("held back until `lt allow`: trackers.t.dir"),
        "{cfg}"
    );
}

#[cfg(feature = "issues")]
const FILES: &str = "[time]\nzone = \"UTC\"\n[trackers.notes]\nkind = \"files\"\ndir = \"tracker\"\nauthor = \"someone\"\n";

#[cfg(feature = "issues")]
/// A project with a files tracker holding an open item and an old closed one, archived by its rules.
fn with_tracker(extra: &str) -> Project {
    // #9 closed and old, so a sync (and `lt issue archive`) rolls it into the archive.
    let p = Project::new(Some(&format!("{FILES}{extra}{ARCHIVE}")));
    p.write(
        "tracker/1.md",
        "+++\ntitle = \"One\"\nstate = \"open\"\nupdated = \"2031-03-03T09:00:00Z\"\n+++\nBody.\n",
    );
    p.write(
        "tracker/9.md",
        "+++\ntitle = \"Nine\"\nstate = \"closed\"\nupdated = \"2031-03-01T09:00:00Z\"\n+++\nDone.\n",
    );
    p
}

#[cfg(feature = "issues")]
const ARCHIVE: &str = "\n[issues.archive]\nclosed_after = \"1 day\"\nmin_items = 0\n";

#[cfg(feature = "issues")]
/// What a person might run in a project just cloned, each whatever becomes of the others.
const COMMANDS: &[(&[&str], Option<&str>)] = &[
    (&["run", "probe", "--", "true"], None),
    (&["issue", "sync"], None),
    (&["issue", "comment", "1", "-"], Some("Noted.")),
    (&["issue", "create", "Two", "-"], Some("Another.")),
    (&["shims", "add", "cargo"], None),
    (&["shims", "install"], None),
    (&["issue", "list"], None),
    (&["issue", "archive"], None),
    (&["issue", "unarchive", "9"], None),
    (&["issue", "archive"], None),
    (&["issue", "view", "9"], None),
];

#[cfg(feature = "issues")]
/// A lock lt takes, committed as a link, is never followed, emptied or written: its target
/// keeps what it held. The shims' lock is no longer in the project's root at all.
#[test]
fn a_lock_committed_as_a_link_is_never_followed() {
    for (lock, args, input) in [
        (
            ".linear-time/.shims.lock",
            &["shims", "add", "cargo"][..],
            None,
        ),
        (
            "linear-time.shims.lock",
            &["shims", "add", "cargo"][..],
            None,
        ),
        (
            ".linear-time/issues/notes/.lock",
            &["issue", "sync"][..],
            None,
        ),
        (
            ".linear-time/issues/notes/.files.lock",
            &["issue", "comment", "1", "-"][..],
            Some("Noted."),
        ),
        ("state:.shims.lock", &["shims", "add", "cargo"][..], None),
        ("state:issues/notes/.lock", &["issue", "sync"][..], None),
        (
            "state:issues/notes/.outbox.lock",
            &["issue", "comment", "1", "-"][..],
            Some("Noted."),
        ),
    ] {
        let p = with_tracker("");
        if lock.contains("/notes/") {
            p.ok(&["issue", "sync"]);
        }
        let out = victim(&p);
        let at = place_of(&p, lock);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&at);
        symlink(out.join("bashrc"), &at).unwrap();
        p.run(args, input);
        untouched(&out);
    }
    // In its new place, the shims' lock is the data directory's, and git sees nothing new.
    let p = with_tracker("");
    p.ok(&["shims", "add", "cargo"]);
    assert!(!p.path().join("linear-time.shims.lock").exists());
}

#[cfg(feature = "issues")]
/// A link anywhere under a place lt writes (here the copy's directory, and its `raw`, in
/// the user's state) leads no write out of it.
#[test]
fn a_link_below_the_data_directory_leads_no_write_out() {
    for link in ["state:issues/notes", "state:issues/notes/raw"] {
        let p = with_tracker("");
        if link.ends_with("raw") {
            p.ok(&["issue", "sync"]);
            std::fs::remove_dir_all(place_of(&p, link)).unwrap();
        }
        let out = victim(&p);
        let at = place_of(&p, link);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        symlink(&out, &at).unwrap();
        let o = p.run(&["issue", "sync"], None);
        assert_ne!(o.code, 0, "{link}: {}", o.stdout);
        assert!(
            o.stderr.contains("is a link") || o.stderr.contains("outside the places"),
            "{link}: {}",
            o.stderr
        );
        untouched(&out);
    }
}

/// The old layout's places, which lt no longer makes (the data directory keeps only the record)
/// and so a walk of what it holds never finds: a cloned repository may still bring them.
#[cfg(feature = "issues")]
const OLD_LAYOUT: &[(&str, bool)] = &[
    (".linear-time/issues", true),
    (".linear-time/issues/notes", true),
    (".linear-time/issues/notes/raw", true),
    (".linear-time/issues/notes/items", true),
    (".linear-time/issues/notes/1.md", false),
    (".linear-time/issues/notes/outbox.json", false),
    (".linear-time/issues/notes/.lock", false),
    (".linear-time/shims", true),
    (".linear-time/.shims.lock", false),
];

/// Each place `config::places()` makes, by the text in its source that makes it, and the key a
/// project's file points outside to test it (or why none does). A place added there and not
/// here fails `places_of_the_configuration_are_each_tested`.
#[cfg(feature = "issues")]
const CONFIG_PLACES: &[(&str, &str)] = &[
    ("&c.data_dir,", "[data] dir"),
    (
        "Place::File(f.path.clone())",
        "none: a level's own file, found by its place, never named",
    ),
    (
        "crate::levels::SHIMS_NAME",
        "none: the shims' file beside a level's, found by its place",
    ),
    ("Place::dir(d)", "[queue] dir"),
    ("Place::strict_dir(d)", "[trackers.notes] pages"),
    ("Place::dir(&d)", "a tracker's dir"),
    ("Place::strict_dir(&d)", "a tracker's dir"),
    (
        "Place::Never(",
        "none: a git directory, never a place (the `.git` cases have tests of their own)",
    ),
];

/// Every file and directory under `dir`, relative to it, and whether each is a directory;
/// below a link nothing is walked.
#[cfg(feature = "issues")]
fn walk(dir: &Path) -> Vec<(String, bool)> {
    let mut out = vec![];
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let path = e.path();
            let rel = path.strip_prefix(dir).unwrap().display().to_string();
            let is_dir = e.file_type().unwrap().is_dir();
            if is_dir {
                todo.push(path);
            }
            out.push((rel, is_dir));
        }
    }
    out.sort();
    out
}

/// What a project holds once every command has run in it: synced, a write queued while the
/// tracker was away and sent, the shims installed, the archive made.
#[cfg(feature = "issues")]
fn run_everything(p: &Project) {
    for (args, input) in COMMANDS {
        p.run(args, *input);
    }
    let tracker = p.path().join("tracker");
    let away = p.path().join("tracker.away");
    if std::fs::rename(&tracker, &away).is_ok() {
        p.run(&["issue", "comment", "1", "-"], Some("Queued."));
        let _ = std::fs::rename(&away, &tracker);
    }
    p.run(&["issue", "pending", "--send"], None);
    p.run(&["doctor"], None);
}

#[cfg(feature = "issues")]
const QUEUED: &str = "[trackers.notes.requests]\nwrites = \"queue\"\nretry = { times = 0 }\n";

#[cfg(feature = "issues")]
/// The places below are not written by hand: every place in the project, the user's state
/// and cache for it, after every command has run in a project (`run_everything`); the old
/// layout's (`OLD_LAYOUT`); and each place the configuration makes (`CONFIG_PLACES`). The walk
/// must find, by name, what a list written by hand once missed.
fn places_to_test() -> Vec<(String, bool)> {
    let p = with_tracker(QUEUED);
    // What a project brings (lt's directory, its files at the root, the files tracker's), and
    // the user's state and cache for this checkout. The user's own places beyond (their level,
    // the queue, the trust store) are theirs to link, and the project's git has its own test.
    let own: Vec<String> = [p.state_dir(), p.cache_dir()]
        .iter()
        .map(|d| d.strip_prefix(p.path()).unwrap().display().to_string())
        .collect();
    let ours = |rel: &str| {
        [".linear-time", "linear-time", "tracker/", "tracker"]
            .iter()
            .any(|s| rel == *s || (rel.starts_with(s) && !rel.starts_with("tracker.away")))
            || own
                .iter()
                .any(|o| rel == o.as_str() || rel.starts_with(&format!("{o}/")))
    };
    let walked = |p: &Project| -> Vec<(String, bool)> {
        walk(&p.path())
            .into_iter()
            .filter(|(r, _)| ours(r))
            .collect()
    };
    let before = walked(&p);
    run_everything(&p);
    let mut places = walked(&p);
    let names: Vec<&str> = places
        .iter()
        .map(|(r, _)| r.rsplit('/').next().unwrap_or(r))
        .collect();
    // What a list written by hand once missed, of what this build and the files tracker make:
    // the index is the `sql` feature's; `.requests.json` and the slot locks are made only for
    // a tracker whose calls are paced (GitHub's), and tests/gh.rs holds its writes.
    let mut musts = vec![
        ".state.json",
        ".outbox.lock",
        "_timed",
        "_lt-shims.json",
        "outbox.json",
        "machines.json",
        "linear-time.shims.toml",
    ];
    if cfg!(feature = "sql") {
        musts.push("index");
    }
    for must in musts {
        assert!(
            names.iter().any(|n| n.starts_with(must)),
            "the walk found no {must}: {places:?}"
        );
    }
    assert!(
        places.len() > before.len() + 20,
        "the commands made too little to walk: {places:?}"
    );
    for (old, is_dir) in OLD_LAYOUT {
        places.push(((*old).to_string(), *is_dir));
    }
    for (_, key) in CONFIG_PLACES {
        if !key.starts_with("none:") {
            places.push((format!("config: {key}"), true));
        }
    }
    places.sort();
    places.dedup();
    places
}

#[cfg(feature = "issues")]
#[test]
fn places_of_the_configuration_are_each_tested() {
    let src =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/config/mod.rs"))
            .unwrap();
    let start = src.find("pub fn places(").expect("config::places");
    let body = &src[start..];
    let body = &body[..body.find("\n}\n").expect("its end")];
    for (needle, _) in CONFIG_PLACES {
        assert!(body.contains(needle), "places() no longer has {needle:?}");
    }
    let made = body.matches("Place::").count();
    assert_eq!(
        made,
        CONFIG_PLACES.len(),
        "places() makes {made} places and CONFIG_PLACES names {}: name the new one",
        CONFIG_PLACES.len()
    );
}

/// The places counted as lt makes them, beside the text check above: a configuration that sets
/// every key `CONFIG_PLACES` names makes one place for each of its reasons (two of its texts
/// are one place's two forms). A place made in a helper, by `extend`, or without `Place::`
/// written out is counted here, though the text check would pass it by.
#[cfg(feature = "issues")]
#[test]
fn places_of_the_configuration_are_counted_as_made() {
    let text = format!(
        "{}[data]\ndir = \"kept\"\n[queue]\ndir = \"queue\"\n",
        FILES.replace("dir = \"tracker\"", "dir = \"tracker\"\npages = \"pages\"")
    );
    let mut p = Project::new(Some(&text));
    // A checkout whose git directory is elsewhere: its `.git` is a file naming it.
    std::fs::create_dir_all(p.path().join("gitdir")).unwrap();
    p.write(".git", "gitdir: gitdir\n");
    // Allowed, so the keys a project's file may not set alone (the queue's and the pages'
    // directories) are in force.
    p.ok(&["allow", "--yes"]);
    let trace = p.path().join("places.log");
    p.env.push((
        "LINEAR_TIME_TRACE_PLACES".into(),
        trace.display().to_string(),
    ));
    p.run(&["now"], None);
    let made = std::fs::read_to_string(&trace).unwrap_or_default();
    let reasons: std::collections::BTreeSet<&str> =
        CONFIG_PLACES.iter().map(|(_, why)| *why).collect();
    assert_eq!(
        made.lines().count(),
        reasons.len(),
        "lt made these places, and CONFIG_PLACES names {} reasons: name the new one\n{made}",
        reasons.len()
    );
}

#[cfg(feature = "issues")]
/// A property, over its whole domain (with the layout that keeps the user's state
/// for the checkout too): a link placed at any place a project holds once every command has run
/// (`places_to_test`, never a list written by hand), at the old layout's, or a project's file
/// that names a place outside and is never allowed, and then every command: nothing is written
/// outside the project. Each with the copy made first and not.
#[test]
fn no_command_writes_outside_the_project_before_allow() {
    let places = places_to_test();
    let mut wrong = vec![];
    for (at, is_dir) in &places {
        for synced in [false, true] {
            let p = with_tracker(QUEUED);
            if synced {
                p.ok(&["issue", "sync"]);
            }
            let out = victim(&p);
            if let Some(key) = at.strip_prefix("config: ") {
                let o = out.display();
                let text = match key {
                    "[data] dir" => format!("{FILES}{QUEUED}[data]\ndir = \"{o}\"\n"),
                    "[queue] dir" => format!("{FILES}{QUEUED}[queue]\ndir = \"{o}\"\n"),
                    "[trackers.notes] pages" => format!(
                        "{}{QUEUED}",
                        FILES.replace(
                            "dir = \"tracker\"",
                            &format!("dir = \"tracker\"\npages = \"{o}\""),
                        )
                    ),
                    "a tracker's dir" => format!(
                        "{}{QUEUED}",
                        FILES.replace("dir = \"tracker\"", &format!("dir = \"{o}\""))
                    ),
                    other => panic!("no configuration for {other}"),
                };
                p.write("linear-time.toml", &text);
            } else {
                let path = p.path().join(at);
                if path.is_dir() && !path.is_symlink() {
                    std::fs::remove_dir_all(&path).unwrap();
                } else if path.exists() || path.is_symlink() {
                    std::fs::remove_file(&path).unwrap();
                }
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                let target = if *is_dir {
                    out.clone()
                } else {
                    out.join("bashrc")
                };
                symlink(&target, &path).unwrap();
            }
            run_everything(&p);
            let kept = std::fs::read_to_string(out.join("bashrc")).unwrap();
            let others: Vec<String> = std::fs::read_dir(&out)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n != "bashrc")
                .collect();
            if kept != "# a person's own file\n" || !others.is_empty() {
                wrong.push(format!("{at} (synced first: {synced}): made {others:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "written outside:\n{}", wrong.join("\n"));
}

/// A link into `.git/` at each directory lt writes into (and at the files tracker's own
/// directory): every command of `COMMANDS` runs, and nothing in `.git/` changes.
#[cfg(feature = "issues")]
#[test]
fn nothing_is_written_into_git_through_any_link() {
    let mut wrong = vec![];
    for at in [
        ".linear-time",
        ".linear-time/runs",
        ".linear-time/issues",
        ".linear-time/issues/notes",
        ".linear-time/issues/notes/raw",
        ".linear-time/issues/notes/items",
        ".linear-time/issues/notes/index",
        ".linear-time/shims",
        "state:issues/notes",
        "state:issues/notes/raw",
        "state:issues/notes/items",
        "state:issues/notes/index",
        "state:issues/notes/archive",
        "state:shims",
        "state:runs",
        "tracker",
    ] {
        let p = with_tracker("");
        p.write("linear-time.shims.toml", "[shims.pre-commit]\n");
        let git = p.path().join(".git/hooks");
        std::fs::create_dir_all(&git).unwrap();
        let path = place_of(&p, at);
        if path.is_dir() {
            std::fs::remove_dir_all(&path).unwrap();
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        symlink(&git, &path).unwrap();
        for (args, input) in COMMANDS {
            p.run(args, *input);
        }
        let made: Vec<String> = std::fs::read_dir(&git)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        if !made.is_empty() {
            wrong.push(format!("{at}: {made:?}"));
        }
    }
    assert!(wrong.is_empty(), "written into .git:\n{}", wrong.join("\n"));
}

/// The run record's archive (`over = "archive"`): a link at its directory (out of the project,
/// or into `.git/`) or at an archive's file is never written through; the month is then left
/// whole, not summarised, so no run is lost to the refusal.
#[test]
fn the_run_records_archive_is_never_written_through_a_link() {
    for at in ["dir out", "file out", "dir into git"] {
        let p = Project::new(Some(
            "[time]\nzone = \"UTC\"\n[timer.log]\nkeep_for = \"6 months\"\nover = \"archive\"\n",
        ));
        let out = victim(&p);
        let month = p.runs_dir().join("runs-test-machine-2030-01.jsonl");
        std::fs::create_dir_all(p.runs_dir()).unwrap();
        let line = r#"{"id":"a","kind":"ci","sig":"make ci","minutes":3,"exit":0,"t0":1893456000,"t1":1893456180,"machine":"test-machine"}"#;
        std::fs::write(&month, format!("{line}\n")).unwrap();
        let archive = p.runs_dir().join("archive");
        let git = p.path().join(".git/hooks");
        match at {
            "dir out" => symlink(&out, &archive).unwrap(),
            "file out" => {
                std::fs::create_dir_all(&archive).unwrap();
                symlink(
                    out.join("bashrc"),
                    archive.join("test-machine-2030-01.jsonl.gz"),
                )
                .unwrap();
            }
            _ => {
                std::fs::create_dir_all(&git).unwrap();
                symlink(&git, &archive).unwrap();
            }
        }
        let o = p.run(&["log", "compact"], None);
        p.run(&["run", "probe", "--", "true"], None);
        untouched(&out);
        if at == "dir into git" {
            assert_eq!(std::fs::read_dir(&git).unwrap().count(), 0, "{at}");
        }
        if at == "file out" {
            // A link at the file itself is replaced by the archive, never written through.
            let gz = archive.join("test-machine-2030-01.jsonl.gz");
            assert!(!gz.is_symlink() && gz.is_file(), "{at}: {}", o.stderr);
            assert_eq!(o.code, 0, "{at}: {}", o.stderr);
        } else {
            assert_ne!(o.code, 0, "{at}: {}", o.stdout);
            assert_eq!(
                std::fs::read_to_string(&month).unwrap(),
                format!("{line}\n"),
                "{at}: the month is left whole"
            );
        }
    }
}

#[cfg(feature = "issues")]
/// The pages exported into the project follow no link: not the directory's own (a link a
/// repository commits there leads nowhere), not one below it, never into a git directory.
#[test]
fn the_pages_export_follows_no_link() {
    // With no link, they are written: so each case below refuses, and does not merely miss.
    let p = with_tracker("pages = \"docs/issues\"\n");
    p.ok(&["allow", "--yes"]);
    p.ok(&["issue", "sync"]);
    assert!(p.path().join("docs/issues/1.md").exists());
    for (link, page, to_git) in [
        ("docs/issues", false, false),
        ("docs/issues/1.md", true, false),
        ("docs/issues", false, true),
    ] {
        let p = with_tracker("pages = \"docs/issues\"\n");
        p.ok(&["allow", "--yes"]);
        let out = victim(&p);
        let at = p.path().join(link);
        std::fs::create_dir_all(p.path().join("docs")).unwrap();
        if page {
            std::fs::create_dir_all(p.path().join("docs/issues")).unwrap();
        }
        let target = if to_git {
            std::fs::create_dir_all(p.path().join(".git/hooks")).unwrap();
            p.path().join(".git/hooks")
        } else if page {
            out.join("bashrc")
        } else {
            out.clone()
        };
        symlink(&target, &at).unwrap();
        let o = p.run(&["issue", "sync"], None);
        assert!(
            o.stderr.contains("pages were not written") || page,
            "{link}: {}",
            o.stderr
        );
        untouched(&out);
        if to_git {
            assert_eq!(
                std::fs::read_dir(&target).unwrap().count(),
                0,
                "nothing in .git/hooks"
            );
        }
    }
}
