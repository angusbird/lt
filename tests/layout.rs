// SPDX-License-Identifier: MIT OR Apache-2.0
//! The layout: the project keeps only the record; the copies, the shims and the runs in flight
//! are the user's, one directory a checkout. What the old layout left in a project is named
//! and never read; a checkout that moved finds its old state and may take it.

mod common;

use std::path::Path;
use std::process::Command;

use common::Project;

fn in_dir(p: &Project, dir: &Path, args: &[&str]) -> common::Out {
    let mut c: Command = p.command(args);
    c.current_dir(dir);
    let o = c.output().unwrap();
    common::Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn git(dir: &Path, args: &[&str]) {
    let o = common::git(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "someone")
        .env("GIT_AUTHOR_EMAIL", "someone@example.com")
        .env("GIT_COMMITTER_NAME", "someone")
        .env("GIT_COMMITTER_EMAIL", "someone@example.com")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn the_old_layout_is_said_where_it_matters_never_read_and_named_by_doctor() {
    let p = Project::utc();
    let old = p.path().join(".linear-time/issues/notes");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(
        old.join("outbox.json"),
        r#"{"entries": [{"n": 1}, {"n": 2}]}"#,
    )
    .unwrap();
    std::fs::create_dir_all(p.path().join(".linear-time/shims")).unwrap();
    let o = p.run(&["now"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stderr.contains("no longer read"), "{}", o.stderr);
    assert!(o.stderr.contains("2 write(s) waiting"), "{}", o.stderr);
    assert!(o.stderr.contains("lt shims install"), "{}", o.stderr);
    let again = p.run(&["now"], None);
    assert!(
        !again.stderr.contains("no longer read"),
        "said at most once a day: {}",
        again.stderr
    );
    // Always where it matters: a tracker's command while the old store holds writes, a shims
    // command while the old shims directory is there.
    for args in [&["issue", "list"][..], &["shims", "list"][..]] {
        let o = p.run(args, None);
        assert!(
            o.stderr.contains("no longer read"),
            "{args:?}: {}",
            o.stderr
        );
    }
    // The next day, at a run again.
    let mut next_day = p.command(&["now"]);
    next_day.env("LINEAR_TIME_TEST_NOW", "2031-03-05T10:00:00Z");
    let o = next_day.output().unwrap();
    let said = String::from_utf8_lossy(&o.stderr);
    assert!(said.contains("no longer read"), "{said}");
    // Seen: said no more, the doctor still names it.
    let o = p.run(&["state", "old-layout", "--seen"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    for args in [&["issue", "list"][..], &["shims", "list"][..], &["now"][..]] {
        let o = p.run(args, None);
        assert!(
            !o.stderr.contains("no longer read"),
            "{args:?}: {}",
            o.stderr
        );
    }
    let d = p.run(&["doctor", "--only", "data.old_layout"], None);
    assert!(d.stdout.contains("no longer read"), "{}", d.stdout);
    // Nothing of it was read or changed.
    assert_eq!(
        std::fs::read_to_string(old.join("outbox.json")).unwrap(),
        r#"{"entries": [{"n": 1}, {"n": 2}]}"#
    );
}

#[test]
fn a_moved_checkout_is_told_of_its_old_state_and_may_adopt_it() {
    let p = Project::utc();
    let before = p.path().join("work/thing");
    std::fs::create_dir_all(&before).unwrap();
    std::fs::write(before.join("linear-time.toml"), "[time]\nzone = \"UTC\"\n").unwrap();
    git(&before, &["init", "-q"]);
    git(&before, &["add", "-A"]);
    git(&before, &["commit", "-q", "-m", "first"]);
    let o = in_dir(&p, &before, &["run", "probe", "--", "true"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let old_state = in_dir(&p, &before, &["state", "path"])
        .stdout
        .trim()
        .to_string();
    assert!(Path::new(&old_state).join("project.json").exists());
    // Moved: a new root, a new key. The old state holds no write waiting, so it is not news
    // at a run; `lt state list` names it gone, and the doctor counts it.
    let after = p.path().join("work/renamed");
    std::fs::rename(&before, &after).unwrap();
    let o = in_dir(&p, &after, &["run", "probe", "--", "true"]);
    assert!(!o.stderr.contains("which is gone"), "{}", o.stderr);
    let d = in_dir(&p, &after, &["doctor", "--only", "data.orphans"]);
    assert!(
        d.stdout.contains("1 state(s) of checkouts gone"),
        "{}",
        d.stdout
    );
    let list = in_dir(&p, &after, &["state", "list"]).stdout;
    let line = list
        .lines()
        .find(|l| l.starts_with(&old_state))
        .unwrap_or_else(|| panic!("{list}"));
    assert!(
        line.contains("  gone  ") && line.contains("0 waiting"),
        "{line}"
    );
    // This checkout made a state of its own meanwhile: adopt refuses to mix them.
    let refused = in_dir(&p, &after, &["state", "adopt", &old_state]);
    assert_ne!(refused.code, 0);
    assert!(
        refused.stderr.contains("of its own already"),
        "{}",
        refused.stderr
    );
    let mine = in_dir(&p, &after, &["state", "path"])
        .stdout
        .trim()
        .to_string();
    std::fs::remove_dir_all(&mine).unwrap();
    // Shown first; taken on the person's word.
    let o = in_dir(&p, &after, &["state", "adopt", &old_state]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("--yes"), "{}", o.stdout);
    assert!(Path::new(&old_state).exists());
    let o = in_dir(&p, &after, &["state", "adopt", "--yes", &old_state]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(!Path::new(&old_state).exists());
    let rec = std::fs::read_to_string(Path::new(&mine).join("project.json")).unwrap();
    assert!(rec.contains("renamed"), "{rec}");
    // A state whose project is still there is never taken.
    let other = p.path().join("work/other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("linear-time.toml"), "[time]\nzone = \"UTC\"\n").unwrap();
    in_dir(&p, &other, &["run", "probe", "--", "true"]);
    let theirs = in_dir(&p, &other, &["state", "path"])
        .stdout
        .trim()
        .to_string();
    let third = p.path().join("work/third");
    std::fs::create_dir_all(&third).unwrap();
    std::fs::write(third.join("linear-time.toml"), "[time]\nzone = \"UTC\"\n").unwrap();
    let o = in_dir(&p, &third, &["state", "adopt", "--yes", &theirs]);
    assert!(o.stderr.contains("is still at"), "{}", o.stderr);
}

/// A project of its own with a first commit, its state made by one run; its state's path.
fn made(p: &Project, dir: &Path, root: &str) -> String {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("linear-time.toml"), "[time]\nzone = \"UTC\"\n").unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", root]);
    let o = in_dir(p, dir, &["run", "probe", "--", "true"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    in_dir(p, dir, &["state", "path"]).stdout.trim().to_string()
}

/// The record's lines in a checkout's own `runs/`.
fn record_lines(dir: &Path) -> usize {
    std::fs::read_dir(dir.join(".linear-time/runs"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("runs-"))
        .map(|e| {
            std::fs::read_to_string(e.path())
                .unwrap_or_default()
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count()
        })
        .sum()
}

/// The first `lt` after the state of another repository is set aside keeps its own run's
/// record: the set-aside is made once the places lt writes in are fixed, not while they are.
#[test]
fn the_run_that_sets_a_state_aside_keeps_its_record() {
    let p = Project::utc();
    let x = p.path().join("work/x");
    let first = made(&p, &x, "the first");
    let before = record_lines(&x);
    assert!(before > 0, "the first run kept");
    // Another repository made at the same path.
    std::fs::remove_dir_all(x.join(".git")).unwrap();
    git(&x, &["init", "-q", "-b", "main"]);
    git(&x, &["commit", "-q", "--allow-empty", "-m", "another"]);
    let o = in_dir(&p, &x, &["run", "probe", "--", "true"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(!o.stderr.contains("not kept"), "{}", o.stderr);
    assert!(record_lines(&x) > before, "{}", o.stderr);
    assert!(
        Path::new(&format!("{first}-other-1"))
            .join("project.json")
            .exists(),
        "set aside: {}",
        o.stderr
    );
}

/// `adopt` never takes the state of another repository, even one whose root is gone.
#[test]
fn adopt_refuses_another_identity() {
    let p = Project::utc();
    let x = p.path().join("work/x");
    let xs = made(&p, &x, "x's own");
    std::fs::rename(&x, p.path().join("x-moved-away")).unwrap();
    std::fs::remove_dir_all(p.path().join("x-moved-away")).unwrap();
    let y = p.path().join("work/y");
    let ys = made(&p, &y, "y's own");
    std::fs::remove_dir_all(&ys).unwrap();
    let o = in_dir(&p, &y, &["state", "adopt", "--yes", &xs]);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("another repository"), "{}", o.stderr);
    assert!(Path::new(&xs).exists());
    // Nor is it offered: a gone root of another identity is not this one's.
    let o = in_dir(&p, &y, &["run", "probe", "--", "true"]);
    assert!(!o.stderr.contains("lt state adopt"), "{}", o.stderr);
}

/// The state of a checkout lasts while its repository is the same one, however git is asked:
/// a shallow clone (whose oldest commit is where its history was cut) and a history of two
/// roots each keep theirs, run after run, and through a `.git` made again from a clone.
#[test]
fn a_shallow_clone_and_two_roots_keep_their_state() {
    let p = Project::utc();
    let src = p.path().join("work/src");
    made(&p, &src, "the oldest");
    git(&src, &["commit", "-q", "--allow-empty", "-m", "the next"]);
    // Two roots: an unrelated history merged in.
    git(&src, &["checkout", "-q", "--orphan", "other"]);
    git(
        &src,
        &["commit", "-q", "--allow-empty", "-m", "another root"],
    );
    git(&src, &["checkout", "-q", "main"]);
    git(
        &src,
        &[
            "merge",
            "-q",
            "--allow-unrelated-histories",
            "-m",
            "join",
            "other",
        ],
    );
    let shallow = p.path().join("work/shallow");
    git(
        &p.path(),
        &[
            "clone",
            "-q",
            "--depth",
            "1",
            &format!("file://{}", src.display()),
            &shallow.display().to_string(),
        ],
    );
    for dir in [&src, &shallow] {
        let state = in_dir(&p, dir, &["state", "path"])
            .stdout
            .trim()
            .to_string();
        for _ in 0..2 {
            let o = in_dir(&p, dir, &["run", "probe", "--", "true"]);
            assert_eq!(o.code, 0, "{}", o.stderr);
            assert!(!o.stderr.contains("set aside"), "{}", o.stderr);
        }
        let rec = std::fs::read_to_string(Path::new(&state).join("project.json")).unwrap();
        assert!(rec.contains("\"git:"), "{rec}");
    }
    // The repository's `.git` made again (a clone of the same history moved in): the same
    // checkout, since its recorded root is still a root.
    let again = p.path().join("work/again");
    git(
        &p.path(),
        &[
            "clone",
            "-q",
            &format!("file://{}", src.display()),
            &again.display().to_string(),
        ],
    );
    std::fs::remove_dir_all(src.join(".git")).unwrap();
    std::fs::rename(again.join(".git"), src.join(".git")).unwrap();
    let o = in_dir(&p, &src, &["run", "probe", "--", "true"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(!o.stderr.contains("set aside"), "{}", o.stderr);
    let list = in_dir(&p, &src, &["state", "list"]).stdout;
    assert!(!list.contains("replaced"), "{list}");
}

#[test]
fn a_state_that_names_another_root_is_refused_naming_both() {
    let p = Project::utc();
    p.ok(&["run", "probe", "--", "true"]);
    let rec = p.state_dir().join("project.json");
    std::fs::write(
        &rec,
        r#"{"root": "/somewhere/else", "identity": "name:else"}"#,
    )
    .unwrap();
    let o = p.run(&["estimate", "probe"], None);
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("/somewhere/else"), "{}", o.stderr);
    assert!(
        o.stderr.contains(&p.path().display().to_string()),
        "{}",
        o.stderr
    );
}

#[test]
fn an_old_shims_directory_on_path_is_named_by_doctor() {
    let p = Project::utc();
    let old = p.path().join(".linear-time/shims");
    std::fs::create_dir_all(&old).unwrap();
    let mut c = p.command(&["doctor", "--only", "shims.stale"]);
    c.env(
        "PATH",
        format!("{}:{}", old.display(), std::env::var("PATH").unwrap()),
    );
    let o = c.output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(2), "{out}");
    assert!(out.contains("no longer keeps"), "{out}");
    assert!(out.contains("lt shims env"), "{out}");
}

/// Under test (the clock stood still), a debug lt with none of its own directories given
/// finds none, rather than falling back to the home of whoever runs the tests.
#[test]
fn under_test_lt_never_falls_back_to_the_home() {
    let p = Project::utc();
    let home = tempfile::tempdir().unwrap();
    for args in [
        &["run", "probe", "--", "true"][..],
        &["allow", "--yes"][..],
        &["shims", "add", "make"][..],
    ] {
        let mut c = p.command(args);
        for v in [
            "XDG_STATE_HOME",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
        ] {
            c.env_remove(v);
        }
        c.env("HOME", home.path());
        c.output().unwrap();
    }
    let made: Vec<_> = std::fs::read_dir(home.path()).unwrap().flatten().collect();
    assert_eq!(made.len(), 0, "written in the home: {made:?}");
}

/// `lt state remove` given a link in the projects' directory removes the link, never what it
/// leads to.
#[test]
fn remove_takes_a_link_away_and_never_what_it_leads_to() {
    let p = Project::utc();
    p.ok(&["run", "probe", "--", "true"]);
    let real = p.state_dir();
    let link = real.with_file_name("a-link-0000000000000000");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let o = p.run(
        &["state", "remove", "--force", &link.display().to_string()],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        std::fs::symlink_metadata(&link).is_err(),
        "the link is gone"
    );
    assert!(real.join("project.json").exists(), "what it led to is kept");
}

/// The project's root is never a place, so a data directory that is the root (`[data] dir
/// = "."`, from any level) is refused, naming the key; nothing is written there.
#[test]
fn a_data_directory_that_is_the_root_is_refused() {
    let p = Project::new(Some("[time]\nzone = \"UTC\"\n[data]\ndir = \".\"\n"));
    let o = p.run(&["config"], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(
        o.stderr.contains("[data] dir") && o.stderr.contains("the project's root"),
        "{}",
        o.stderr
    );
    let o = p.run(&["run", "probe", "--", "true"], None);
    assert_eq!(o.code, 0, "the command still runs: {}", o.stderr);
    assert!(!p.path().join("runs").exists(), "{}", o.stderr);
}
