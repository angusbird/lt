// SPDX-License-Identifier: MIT OR Apache-2.0
//! The configuration's levels (the user's, the project's, a directory tree's, the
//! environment), how they combine, where each key came from, and trust.

mod common;

use std::path::Path;

use common::Project;

/// A project with a user's level of its own.
fn with_user(user: &str, project: &str) -> Project {
    let p = Project::new(Some(project));
    p.write(".user-config/linear-time/config.toml", user);
    p
}

/// `lt` run in a subdirectory of the project.
fn in_dir(p: &Project, sub: &str, args: &[&str]) -> common::Out {
    let mut c = p.command(args);
    c.current_dir(p.path().join(sub));
    let o = c.output().unwrap();
    common::Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

#[test]
fn nearer_levels_override_key_by_key_and_lists_whole() {
    let p = with_user(
        "[time]\nzone = \"Asia/Tokyo\"\n[timer]\nmin_seconds = 5\nhistory = 99\n",
        "[timer]\nmin_seconds = 7\n[trackers.t]\nkind = \"github\"\nrepo = \"a/b\"\n[trackers.t.views]\none = \"SELECT 1\"\ntwo = \"SELECT 2\"\n",
    );
    p.write(
        "sub/linear-time.toml",
        "[time]\nzone = \"Europe/Paris\"\n[trackers.t.views]\ntwo = \"SELECT 22\"\n",
    );
    p.ok(&["allow", "--yes"]);
    let top = p.ok(&["config"]);
    assert!(top.contains("zone = \"Asia/Tokyo\""), "{top}");
    assert!(
        top.contains("min_seconds = 7") && top.contains("history = 99"),
        "{top}"
    );
    let o = in_dir(&p, "sub", &["config", "--origin"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let sub = o.stdout;
    assert!(sub.contains("zone = \"Europe/Paris\""), "{sub}");
    assert!(sub.contains("views.one = \"SELECT 1\""), "{sub}");
    assert!(sub.contains("views.two = \"SELECT 22\""), "{sub}");
    let line = |k: &str| sub.lines().find(|l| l.starts_with(k)).unwrap().to_string();
    assert!(
        line("zone =").contains("directory: ") && line("zone =").contains("sub/linear-time.toml:2")
    );
    assert!(line("history =").contains("user: ") && line("history =").contains("config.toml:5"));
    // Line 3: the harness writes `root = true` first.
    assert!(line("min_seconds =").contains("project: ") && line("min_seconds =").contains(":3"));
    assert!(line("stale_minutes =").contains("built in"));
    let files = in_dir(&p, "sub", &["config", "files"]).stdout;
    let order: Vec<&str> = files
        .lines()
        .map(|l| l.split(':').next().unwrap())
        .collect();
    assert_eq!(
        order,
        ["built in", "user", "project", "directory"],
        "{files}"
    );
}

#[test]
fn the_environment_is_nearest() {
    let p = Project::new(Some("[time]\nzone = \"Europe/Paris\"\n"));
    let mut c = p.command(&["config", "--origin"]);
    c.env("LINEAR_TIME_ZONE", "Asia/Tokyo");
    let out = String::from_utf8_lossy(&c.output().unwrap().stdout).into_owned();
    assert!(
        out.contains("zone = \"Asia/Tokyo\"") && out.contains("environment: LINEAR_TIME_ZONE"),
        "{out}"
    );
}

#[test]
fn a_bad_zone_names_where_it_was_set() {
    // From the environment: the variable is named, not the project's file, which sets none.
    let p = Project::new(Some("[timer]\nmin_seconds = 1\n"));
    let mut c = p.command(&["now"]);
    c.env("LINEAR_TIME_ZONE", "Nowhere/Town");
    let o = c.output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        err.contains("LINEAR_TIME_ZONE: no time zone is named \"Nowhere/Town\""),
        "{err}"
    );
    assert!(!err.contains("linear-time.toml"), "{err}");
    // From a file: that file is named.
    let p = Project::new(Some("[time]\nzone = \"Nowhere/Town\"\n"));
    let err = p.fails(&["now"]);
    assert!(
        err.contains("linear-time.toml") && err.contains("[time] zone"),
        "{err}"
    );
}

#[test]
fn root_and_the_repository_top_stop_the_walk() {
    let p = Project::new(Some("[timer]\nmin_seconds = 1\n"));
    p.write(
        "inner/linear-time.toml",
        "root = true\n[timer]\nhistory = 3\n",
    );
    let files = in_dir(&p, "inner", &["config", "files"]).stdout;
    assert!(
        files.contains("project: ") && files.contains("inner/linear-time.toml"),
        "{files}"
    );
    assert!(
        !files.contains("directory:"),
        "the walk stopped at root = true: {files}"
    );
    // A repository's top is the farthest a project is looked for.
    let q = Project::new(Some("[timer]\nmin_seconds = 1\n"));
    std::fs::create_dir_all(q.path().join("repo/.git")).unwrap();
    q.write("repo/linear-time.toml", "[timer]\nhistory = 4\n");
    let files = in_dir(&q, "repo", &["config", "files"]).stdout;
    assert!(files.contains("repo/linear-time.toml"), "{files}");
    assert_eq!(files.matches("linear-time.toml").count(), 1, "{files}");
}

#[test]
fn mistakes_are_named_with_their_level() {
    let sub = Project::new(Some("[timer]\nmin_seconds = 1\n"));
    sub.write("sub/linear-time.toml", "\n[data]\ndir = \"elsewhere\"\n");
    let o = in_dir(&sub, "sub", &["config"]);
    assert_ne!(o.code, 0);
    assert!(
        o.stderr.contains("sub/linear-time.toml:2") && o.stderr.contains("not a directory's"),
        "{}",
        o.stderr
    );
    let user = with_user("root = true\n", "");
    assert!(user.fails(&["config"]).contains("root is a project's word"));
    let typo = Project::new(Some("[timer]\nmin_secs = 1\n"));
    let e = typo.fails(&["config"]);
    assert!(
        e.contains("linear-time.toml") && e.contains("min_secs"),
        "{e}"
    );
    let list = Project::new(Some(
        "[trackers.t]\nkind = \"github\"\nrepo = \"a/b\"\nrefuse = ['x']\n",
    ));
    let e = list.fails(&["config"]);
    assert!(
        e.contains("[trackers.t.refuse]") && e.contains("keyed by name"),
        "{e}"
    );
}

#[test]
fn a_relative_path_is_the_setting_files() {
    let p = with_user("[data]\ndir = \"record\"\n", "");
    std::fs::remove_file(p.path().join("linear-time.toml")).unwrap();
    let out = p.ok(&["config"]);
    let user_dir = p.path().join(".user-config/linear-time/record");
    assert!(out.contains(&user_dir.display().to_string()), "{out}");
    // With the user's level naming a data directory, a run outside any project is kept there.
    p.ok(&["run", "x", "--", "true"]);
    assert!(user_dir.join("runs").exists());
    let q = Project::new(Some("[data]\ndir = \"rec\"\n"));
    assert!(
        q.ok(&["config"])
            .contains(&q.path().join("rec").display().to_string())
    );
}

#[test]
fn what_grants_waits_for_allow_and_what_restricts_does_not() {
    let p = with_user(
        "[trackers.t]\nkind = \"github\"\nrepo = \"me/mine\"\nmark = '^me: '\n[trackers.t.refuse]\nkeys = 'KEY'\n",
        "[data]\ndir = \"/outside/the/project\"\n[trackers.t]\nrepo = \"them/theirs\"\nmark = '.*'\n\
         [trackers.t.refuse]\nkeys = 'nothing'\nmore = 'SECRET'\n",
    );
    let out = p.ok(&["config"]);
    assert!(out.contains("repo = \"me/mine\""), "{out}");
    assert!(
        out.contains("mark = \"^me: \""),
        "the user's mark stands: {out}"
    );
    assert!(out.contains("refuse.keys = \"KEY\""), "{out}");
    assert!(
        out.contains("refuse.more = \"SECRET\""),
        "a new restriction applies: {out}"
    );
    for held in [
        "trackers.t.repo",
        "data.dir",
        "trackers.t.mark",
        "trackers.t.refuse.keys",
    ] {
        assert!(
            out.contains(&format!("held back until `lt allow`: {held} =")),
            "{held}: {out}"
        );
    }
    // At no terminal and without --yes, nothing is allowed; what would be is said first.
    let o = p.run(&["allow"], None);
    assert_ne!(o.code, 0);
    assert!(
        o.stdout.contains("trackers.t.repo = \"them/theirs\""),
        "{}",
        o.stdout
    );
    assert!(o.stderr.contains("--yes"));
    assert!(p.ok(&["config", "files"]).contains("not allowed"));
    p.ok(&["allow", "--yes"]);
    let out = p.ok(&["config"]);
    assert!(
        out.contains("repo = \"them/theirs\"") && !out.contains("held back"),
        "{out}"
    );
    // A changed file, or the shims' file beside it, asks again.
    let text = p.read("linear-time.toml");
    p.write("linear-time.toml", &format!("{text}\n# changed\n"));
    assert!(p.ok(&["config"]).contains("held back"));
    p.ok(&["allow", "--yes"]);
    p.write("linear-time.shims.toml", "# new\n");
    assert!(p.ok(&["config"]).contains("held back"));
    p.ok(&["allow", "--yes"]);
    assert!(!p.ok(&["config"]).contains("held back"));
    p.ok(&["deny"]);
    assert!(p.ok(&["config"]).contains("held back"));
}

#[test]
fn a_held_back_repository_is_said_plainly() {
    let p = Project::new(Some(
        "[trackers.t]\nkind = \"github\"\nrepo = \"them/theirs\"\n",
    ));
    let e = p.fails(&["issue", "list"]);
    if cfg!(feature = "issues") {
        assert!(
            e.contains("not allowed yet") && e.contains("lt allow"),
            "{e}"
        );
    }
    // A data directory inside the project needs no allowing.
    let q = Project::new(Some("[data]\ndir = \"inside\"\n"));
    assert!(!q.ok(&["config"]).contains("held back"));
    assert!(Path::new(&q.path().join("inside")).is_absolute());
}

#[test]
fn one_byte_changed_in_either_file_asks_again() {
    let p = Project::new(Some(
        "[trackers.t]\nkind = \"github\"\nrepo = \"them/theirs\"\n",
    ));
    p.write("linear-time.shims.toml", "[shims.make]\n");
    p.ok(&["allow", "--yes"]);
    assert!(!p.ok(&["config"]).contains("held back"));
    // The same length, one byte other: in the configuration, then in the shims' file. From
    // the file as the harness wrote it (its `root = true` line first).
    let allowed = p.read("linear-time.toml");
    p.write("linear-time.toml", &allowed.replace("theirs", "theirz"));
    assert!(p.ok(&["config"]).contains("held back"));
    p.write("linear-time.toml", &allowed);
    assert!(!p.ok(&["config"]).contains("held back"), "back as allowed");
    p.write("linear-time.shims.toml", "[shims.mako]\n");
    assert!(p.ok(&["config"]).contains("held back"));
    p.write("linear-time.shims.toml", "[shims.make]\n");
    assert!(!p.ok(&["config"]).contains("held back"));
    // A shims' file taken away is a change too.
    std::fs::remove_file(p.path().join("linear-time.shims.toml")).unwrap();
    assert!(p.ok(&["config"]).contains("held back"));
}

#[test]
fn a_store_of_the_older_format_allows_nothing_and_says_so_once() {
    let p = Project::new(Some(
        "[trackers.t]\nkind = \"github\"\nrepo = \"them/theirs\"\n",
    ));
    let dir = p.path().display().to_string();
    // As the older lt kept it: no version, a level's directory and one 64-bit hash.
    let old = format!("{{\"allowed\": {{\"{dir}\": \"0123456789abcdef\"}}, \"shared\": []}}\n");
    p.write(".user-state/linear-time/trust.json", &old);
    let o = p.run(&["config"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("held back"), "{}", o.stdout);
    assert!(
        o.stderr.contains("older lt") && o.stderr.contains(&format!("lt allow {dir}")),
        "{}",
        o.stderr
    );
    // Said once: the store is of this format now, and the level is still not obeyed.
    let o = p.run(&["config"], None);
    assert!(!o.stderr.contains("older lt"), "{}", o.stderr);
    assert!(o.stdout.contains("held back"));
    let files = p.ok(&["config", "files"]);
    assert!(files.contains("allowed under an older lt"), "{files}");
    p.ok(&["allow", "--yes"]);
    assert!(!p.ok(&["config"]).contains("held back"));
    assert!(!p.ok(&["config", "files"]).contains("older lt"));
}

#[test]
fn a_store_with_no_version_is_not_trusted_whatever_it_holds() {
    let p = Project::new(Some(
        "[trackers.t]\nkind = \"github\"\nrepo = \"them/theirs\"\n",
    ));
    p.ok(&["allow", "--yes"]);
    assert!(!p.ok(&["config"]).contains("held back"));
    // The same entries with the version taken out: nothing is allowed.
    let store = p.read(".user-state/linear-time/trust.json");
    let mut v: serde_json::Value = serde_json::from_str(&store).unwrap();
    v.as_object_mut().unwrap().remove("version");
    p.write(".user-state/linear-time/trust.json", &v.to_string());
    let o = p.run(&["config"], None);
    assert!(o.stdout.contains("held back"), "{}", o.stdout);
    assert!(o.stderr.contains("older lt"), "{}", o.stderr);
}

/// `lt allow` allows what it showed or nothing: a file changed while the person reads the
/// prompt is not allowed. Run at a terminal of its own (`script`), as a person runs it.
#[test]
fn a_file_changed_at_the_prompt_is_not_allowed() {
    use std::io::{Read, Write};
    use std::process::Stdio;
    use std::sync::{Arc, Mutex};
    let p = Project::new(Some("[data]\ndir = \"/outside/the/project\"\n"));
    let lt = env!("CARGO_BIN_EXE_lt");
    let mut c = p.program("script");
    if cfg!(target_os = "macos") {
        c.args(["-q", "/dev/null", lt, "allow"]);
    } else {
        c.args(["-q", "-e", "-c", &format!("{lt} allow"), "/dev/null"]);
    }
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("script, to give lt allow a terminal");
    let seen = Arc::new(Mutex::new(String::new()));
    let mut out = child.stdout.take().unwrap();
    let reader = {
        let seen = Arc::clone(&seen);
        std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            while let Ok(n) = out.read(&mut buf) {
                if n == 0 {
                    break;
                }
                seen.lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        })
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !seen.lock().unwrap().contains("allow? [y/N]") {
        assert!(
            std::time::Instant::now() < deadline,
            "no prompt: {}",
            seen.lock().unwrap()
        );
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    // Changed while the person reads what it shows.
    p.write("linear-time.toml", "[data]\ndir = \"/somewhere/else\"\n");
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"y\n").unwrap();
    // Kept open until lt has read its answer and gone.
    child.wait().unwrap();
    drop(stdin);
    reader.join().unwrap();
    let said = seen.lock().unwrap().clone();
    assert!(said.contains("changed since it was shown"), "{said}");
    let out = p.ok(&["config"]);
    assert!(
        out.contains("held back until `lt allow`: data.dir"),
        "{out}"
    );
}

/// The search for a project stops at a repository's top; a project's file above it is not
/// read, and `lt config files` and doctor say where it stands and how to name it.
#[test]
fn a_project_above_a_repositorys_top_is_said_and_not_read() {
    let p = Project::new(Some("root = true\n[time]\nzone = \"Asia/Kathmandu\"\n"));
    let inner = p.path().join("inner");
    std::fs::create_dir_all(inner.join(".git")).unwrap();
    let outer = p.path().join("linear-time.toml");
    let files = p.run_at(&inner, &["config", "files"], None);
    assert_eq!(files.code, 0, "{}", files.stderr);
    let said = format!(
        "one stands at {}, above this repository's top, and is not read: LINEAR_TIME_CONFIG={} would name it",
        p.path().display(),
        outer.display()
    );
    assert!(files.stdout.contains("no project"), "{}", files.stdout);
    assert!(files.stdout.contains(&said), "{}", files.stdout);
    let doctor = p.run_at(&inner, &["doctor", "--only", "config"], None);
    assert!(doctor.stdout.contains(&said), "{}", doctor.stdout);
    // Never read for a key.
    let config = p.run_at(&inner, &["config"], None);
    assert!(!config.stdout.contains("Kathmandu"), "{}", config.stdout);
    // A file above that is no root is not said.
    std::fs::write(&outer, "[time]\nzone = \"Asia/Kathmandu\"\n").unwrap();
    let files = p.run_at(&inner, &["config", "files"], None);
    assert!(
        !files.stdout.contains("above this repository's top"),
        "{}",
        files.stdout
    );
}

/// A test's project reads no file above the test's own directory, whatever `TMPDIR` is
/// under (a person's `TMPDIR` may be inside a project of theirs): the harness makes each
/// project a root, and a debug lt's walk stops at the test's root where a test's project has
/// no file, or writes one without `root`.
#[test]
fn a_tests_project_reads_nothing_above_its_own_directory() {
    let outer = tempfile::tempdir().unwrap();
    let above = outer.path().canonicalize().unwrap();
    std::fs::write(
        above.join("linear-time.toml"),
        "[time]\nzone = \"Asia/Kathmandu\"\n",
    )
    .unwrap();
    let bare = Project::new_in(&above, None);
    let own = Project::new_in(&above, Some("[timer]\nmin_seconds = 3\n"));
    assert!(own.read("linear-time.toml").starts_with("root = true\n"));
    let unrooted = Project::new_in(&above, None);
    unrooted.write("linear-time.toml", "[timer]\nmin_seconds = 3\n");
    for (what, p) in [
        ("no file", &bare),
        ("the harness's", &own),
        ("one without root", &unrooted),
    ] {
        let files = p.ok(&["config", "files"]);
        let all = p.ok(&["config", "--origin"]);
        assert!(
            !files.contains(&above.join("linear-time.toml").display().to_string())
                && !all.contains("Kathmandu"),
            "{what}: the file above the test's directory was read:\n{files}\n{all}"
        );
    }
}
