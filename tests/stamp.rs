// SPDX-License-Identifier: MIT OR Apache-2.0
//! The placeholders, through `lt stamp`: each word and form, and each way of failing.

mod common;

use common::{MadeUp, Project};

/// The record the placeholders are read from: `ci` ran 10:00 to 10:42 yesterday, then twice more.
fn project() -> Project {
    let p = Project::utc();
    let yesterday = 1_930_384_800.0 - 86_400.0 + 42.0 * 60.0; // 2031-03-03 10:42 UTC
    p.made_up(MadeUp {
        t1: Some(yesterday),
        ..MadeUp::kind("ci", 42.0)
    });
    p.made_up(MadeUp {
        t1: Some(1_930_384_800.0 - 3600.0),
        ..MadeUp::kind("ci", 40.0)
    }); // 08:20 to 09:00
    p.made_up(MadeUp {
        t1: Some(1_930_384_800.0 - 1800.0),
        ..MadeUp::kind("ci", 38.0)
    }); // 08:52 to 09:30
    p.made_up(MadeUp::call("cargo test -p core", 3.0));
    p
}

fn stamp(p: &Project, text: &str) -> String {
    let o = p.run(&["stamp", "-"], Some(text));
    assert_eq!(o.code, 0, "{text:?}: {}", o.stderr);
    o.stdout
}

fn fails(p: &Project, text: &str) -> String {
    let o = p.run(&["stamp", "-"], Some(text));
    assert_ne!(o.code, 0, "{text:?} was filled: {}", o.stdout);
    assert_eq!(o.stdout, "", "nothing is written when a placeholder fails");
    o.stderr
}

#[test]
fn the_clock() {
    let p = project();
    assert_eq!(
        stamp(&p, "{{date}} {{time}} {{now}}"),
        "2031-03-04 10:00 2031-03-04 10:00"
    );
    assert_eq!(
        stamp(&p, "{{ now | iso }} {{now|date}} {{now | time}}"),
        "2031-03-04T10:00:00+00:00 2031-03-04 10:00"
    );
}

#[test]
fn the_zone_is_the_configurations() {
    let p = Project::new(Some("[time]\nzone = \"Asia/Tokyo\"\n"));
    assert_eq!(stamp(&p, "{{now | iso}}"), "2031-03-04T19:00:00+09:00");
}

#[test]
fn from_the_record() {
    let p = project();
    assert_eq!(
        stamp(&p, "{{start ci}}-{{end ci}}, {{took ci}}"),
        "08:52-09:30, 38 min"
    );
    assert_eq!(stamp(&p, "{{took ci | min}}"), "38");
    assert_eq!(stamp(&p, "{{end ci | iso}}"), "2031-03-04T09:30:00+00:00");
    assert_eq!(stamp(&p, "{{start cargo test -p core}}"), "09:57");
}

#[test]
fn a_moment_off_today_carries_its_date() {
    let p = Project::utc();
    p.made_up(MadeUp {
        t1: Some(1_930_384_800.0 - 86_400.0),
        ..MadeUp::kind("nightly", 30.0)
    });
    assert_eq!(stamp(&p, "{{end nightly}}"), "2031-03-03 10:00");
    assert_eq!(stamp(&p, "{{end nightly | time}}"), "10:00");
}

#[test]
fn estimates_and_their_ends() {
    let p = project();
    let est = stamp(&p, "{{estimate ci | min}}");
    let m: f64 = est.parse().unwrap();
    assert!((38.0..=42.0).contains(&m), "{est}");
    assert_eq!(stamp(&p, "{{estimate ci}}"), format!("{est} min"));
    assert_eq!(stamp(&p, "{{ends ci}}"), format!("10:{est}"));
    assert!(stamp(&p, "{{estimate ci | range}}").contains(" to "));
    assert_eq!(stamp(&p, "{{estimate cargo test -p utils}}"), "3 min"); // the same call, made alike
}

#[test]
fn commits_and_files() {
    let p = project();
    let git = |args: &[&str]| {
        let o = common::git(&p.path())
            .args(args)
            .env("GIT_AUTHOR_DATE", "2031-03-02T07:05:00Z")
            .env("GIT_COMMITTER_DATE", "2031-03-02T07:05:00Z")
            .env("GIT_AUTHOR_NAME", "someone")
            .env("GIT_AUTHOR_EMAIL", "someone@example.invalid")
            .env("GIT_COMMITTER_NAME", "someone")
            .env("GIT_COMMITTER_EMAIL", "someone@example.invalid")
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    git(&["init", "-q"]);
    git(&["commit", "-q", "--allow-empty", "-m", "first"]);
    assert_eq!(
        stamp(&p, "{{commit}} {{commit HEAD | date}}"),
        "2031-03-02 07:05 2031-03-02"
    );
    assert!(fails(&p, "{{commit nosuchref}}").contains("no commit \"nosuchref\""));
    let f = p.write("notes/a.md", "x");
    // An epoch time, written as the seconds it is (it happens to fall on the hour).
    #[allow(clippy::duration_suboptimal_units)]
    let t = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_930_381_200); // 09:00
    std::fs::File::options()
        .write(true)
        .open(&f)
        .unwrap()
        .set_modified(t)
        .unwrap();
    p.write("notes/b.md", "{{file a.md}}");
    p.ok(&["stamp", "notes/b.md"]);
    assert_eq!(p.read("notes/b.md"), "09:00");
}

#[test]
fn each_failure_is_named_and_nothing_is_written() {
    let p = project();
    for (text, words) in [
        (
            "{{dte}}",
            "(standard input):1:1: {{dte}}: no placeholder \"dte\"; did you mean \"date\"?",
        ),
        (
            "x\n  {{took cii}}",
            "(standard input):2:3: {{took cii}}: no finished run of \"cii\"; did you mean \"ci\"?",
        ),
        ("{{took deploy}}", "no finished run of \"deploy\""),
        ("{{estimate}}", "needs a kind or a call"),
        ("{{now ci}}", "takes no argument"),
        (
            "{{now | week}}",
            "takes the form date, time, datetime or iso",
        ),
        ("{{took ci | range}}", "takes the form min"),
        ("{{estimate ci | iso}}", "takes the form min or range"),
        ("{{due ci}}", "no run of \"ci\" is going now"),
        ("{{file nope.md}}", "nope.md"),
        ("{{date", "not closed"),
    ] {
        let e = fails(&p, text);
        assert!(e.contains(words), "{text:?}: {e}");
    }
}

#[test]
fn a_file_with_any_error_is_left_untouched() {
    let p = project();
    p.write("a.md", "{{date}} {{dtae}}");
    p.write("b.md", "{{date}}");
    let e = p.fails(&["stamp", "a.md", "b.md"]);
    assert!(e.contains("a.md:1:10"), "{e}");
    assert_eq!(p.read("a.md"), "{{date}} {{dtae}}");
    assert_eq!(
        p.read("b.md"),
        "{{date}}",
        "no file is written while any has an error"
    );
    p.write("a.md", "{{date}}");
    p.ok(&["stamp", "a.md", "b.md"]);
    assert_eq!(p.read("a.md"), "2031-03-04");
}

#[test]
fn escapes_and_what_is_left_alone() {
    let p = project();
    assert_eq!(
        stamp(&p, r"\{{date}} ${{ github.sha }} {{#each x}} {{ }}"),
        r"{{date}} ${{ github.sha }} {{#each x}} {{ }}"
    );
}

#[test]
fn check_reports_what_is_left() {
    let p = project();
    p.write("a.md", "ok\n{{now}} \\{{now}}");
    let e = p.fails(&["stamp", "--check", "a.md"]);
    assert!(e.contains("a.md:2:1: {{now}} not filled"), "{e}");
    p.write("a.md", "ok \\{{now}}");
    p.ok(&["stamp", "--check", "a.md"]);
}

#[test]
fn without_a_configuration_the_clock_still_answers() {
    let p = Project::new(None);
    let o = p.run(&["stamp", "-"], Some("{{now | date}} {{took ci}}"));
    assert_ne!(o.code, 0);
    assert!(
        o.stderr.contains("reads the record of runs"),
        "{}",
        o.stderr
    );
    let o = p.run(&["stamp", "-"], Some("{{now | date}}"));
    assert_eq!(o.stdout, "2031-03-04");
}

/// A project with a program that prints each argument it gets on a line of its own, in
/// brackets, then its standard input, and exits with `$SAYS_EXIT`.
fn with_says() -> (Project, String) {
    let p = Project::utc();
    let bin = common::programs(
        &p.path(),
        &[(
            "says",
            "for a; do printf '[%s]\\n' \"$a\"; done; [ -t 0 ] || cat; touch ran; exit ${SAYS_EXIT:-0}",
        )],
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    (p, path)
}

fn lt_with(p: &Project, path: &str, args: &[&str], input: Option<&str>) -> common::Out {
    lt_env(p, path, args, input, &[])
}

fn lt_env(
    p: &Project,
    path: &str,
    args: &[&str],
    input: Option<&str>,
    env: &[(&str, &str)],
) -> common::Out {
    let mut c = p.command(args);
    c.env("PATH", path);
    for (k, v) in env {
        c.env(k, v);
    }
    c.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .stdin(if input.is_some() {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        });
    let mut child = c.spawn().unwrap();
    if let Some(t) = input {
        use std::io::Write;
        child.stdin.take().unwrap().write_all(t.as_bytes()).unwrap();
    }
    let o = child.wait_with_output().unwrap();
    common::Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

#[test]
fn a_commands_arguments_are_filled_each_by_itself() {
    let (p, path) = with_says();
    let o = lt_with(
        &p,
        &path,
        &[
            "stamp",
            "--",
            "says",
            "at {{now}}, it's \"so\"\nnext",
            "{{date}}",
            "\\{{now}}",
            "{{.Name}}",
        ],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(
        o.stdout,
        "[at 2031-03-04 10:00, it's \"so\"\nnext]\n[2031-03-04]\n[{{now}}]\n[{{.Name}}]\n"
    );
    // The program's name is not filled, and its exit is its own.
    let o = lt_with(&p, &path, &["stamp", "--", "says", "x"], None);
    assert_eq!(o.code, 0);
    let o = lt_env(
        &p,
        &path,
        &["stamp", "--", "says", "{{time}}"],
        None,
        &[("SAYS_EXIT", "7")],
    );
    assert_eq!(o.code, 7);
}

#[test]
fn nothing_runs_unless_every_argument_is_filled() {
    let (p, path) = with_says();
    for bad in ["{{took never-ran}}", "{{json .}}", "{{nwo}}"] {
        let o = lt_with(
            &p,
            &path,
            &["stamp", "--", "says", "fine {{now}}", bad],
            None,
        );
        assert_ne!(o.code, 0, "{bad}");
        assert!(
            o.stderr.contains("not run") && o.stderr.contains("argument 2"),
            "{bad}: {}",
            o.stderr
        );
        assert!(!p.path().join("ran").exists(), "{bad}: the program ran");
    }
    let o = lt_with(
        &p,
        &path,
        &["run", "--stamp", "x", "--", "says", "{{nwo}}"],
        None,
    );
    assert_ne!(o.code, 0);
    assert!(!p.path().join("ran").exists());
    assert_eq!(p.lines("runs").len(), 0);
}

#[test]
fn dry_run_and_stdin() {
    let (p, path) = with_says();
    let o = lt_with(
        &p,
        &path,
        &["stamp", "--dry-run", "--", "says", "at {{now}}", "plain"],
        None,
    );
    assert_eq!(o.stdout, "says 'at 2031-03-04 10:00' plain\n");
    assert!(!p.path().join("ran").exists());
    let o = lt_with(
        &p,
        &path,
        &["stamp", "--stdin", "--", "says"],
        Some("sent {{date}}\n"),
    );
    assert_eq!(o.stdout, "sent 2031-03-04\n");
    let o = lt_with(&p, &path, &["stamp", "--", "says"], Some("left {{date}}\n"));
    assert_eq!(
        o.stdout, "left {{date}}\n",
        "standard input is left alone without --stdin"
    );
}

/// `lt stamp --known` fills lt's own placeholders and leaves any
/// other `{{word}}` as it is, in a file, on standard input, in a command's arguments and its
/// standard input; ours still fail loudly; `--check --known` reports only ours left; and
/// without the flag the same text is refused, as before.
#[test]
fn known_fills_ours_and_leaves_any_other_word() {
    let (p, path) = with_says();
    let text = "at {{now}}: {{json .State}} {{ .Name }} {{range $x}} \\{{date}}\n";
    let filled = "at 2031-03-04 10:00: {{json .State}} {{ .Name }} {{range $x}} {{date}}\n";
    // A file, in place, the line saying what was left.
    p.write("a.md", text);
    let o = p.run(&["stamp", "--known", "a.md"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(p.read("a.md"), filled);
    assert!(
        o.stderr
            .contains("a.md: 1 filled, 2 left as another tool's"),
        "{}",
        o.stderr
    );
    // Standard input.
    let o = p.run(&["stamp", "--known", "-"], Some(text));
    assert_eq!((o.code, o.stdout.as_str()), (0, filled), "{}", o.stderr);
    // Strict without it: the same text refused, nothing written.
    p.write("b.md", text);
    let e = p.fails(&["stamp", "b.md"]);
    assert!(e.contains("json"), "{e}");
    assert_eq!(p.read("b.md"), text);
    // Ours still fail loudly, and nothing is written.
    p.write("c.md", "{{now date}} {{json .}}");
    let e = p.fails(&["stamp", "--known", "c.md"]);
    assert!(e.contains("c.md:1:1"), "{e}");
    assert_eq!(p.read("c.md"), "{{now date}} {{json .}}");
    // A command's arguments, and its standard input with --stdin.
    let o = lt_with(
        &p,
        &path,
        &[
            "stamp",
            "--known",
            "--dry-run",
            "--",
            "says",
            "{{now}} {{json .ID}}",
        ],
        None,
    );
    assert_eq!(
        o.stdout, "says '2031-03-04 10:00 {{json .ID}}'\n",
        "{}",
        o.stderr
    );
    let o = lt_with(
        &p,
        &path,
        &["stamp", "--known", "--stdin", "--", "says"],
        Some("{{date}} {{ .Name }}\n"),
    );
    assert_eq!(o.stdout, "2031-03-04 {{ .Name }}\n", "{}", o.stderr);
    let e = lt_with(
        &p,
        &path,
        &["stamp", "--dry-run", "--", "says", "{{json .ID}}"],
        None,
    );
    assert_ne!(
        e.code, 0,
        "strict refuses another tool's word in an argument"
    );
    // --check: only ours count as left.
    p.write("d.md", "{{json .State}} \\{{now}}");
    p.ok(&["stamp", "--check", "--known", "d.md"]);
    p.fails(&["stamp", "--check", "d.md"]);
    p.write("d.md", "{{json .State}} {{now}}");
    let e = p.fails(&["stamp", "--check", "--known", "d.md"]);
    assert!(
        e.contains("d.md:1:17: {{now}} not filled") && !e.contains("json"),
        "{e}"
    );
}

#[test]
fn a_timed_run_with_its_arguments_filled() {
    let (p, path) = with_says();
    let o = lt_with(
        &p,
        &path,
        &[
            "run",
            "--stamp",
            "--quiet",
            "note",
            "--",
            "says",
            "on {{date}}",
        ],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(o.stdout, "[on 2031-03-04]\n");
    let runs = p.lines("runs");
    assert_eq!(runs[0]["argv"][1], "on 2031-03-04");
}

#[test]
fn every_form_of_a_duration_rounds_alike() {
    // 12.5 minutes: half rounds away from zero in words and bare alike, so one comment never
    // says "13 min" beside "12".
    let p = Project::utc();
    p.made_up(MadeUp::kind("half", 12.5));
    assert_eq!(stamp(&p, "{{took half}} {{took half | min}}"), "13 min 13");
    let e = p.ok(&["estimate", "half"]);
    let bare = p.ok(&["estimate", "half", "--bare"]);
    let min = stamp(&p, "{{estimate half | min}}");
    let words = stamp(&p, "{{estimate half}}");
    assert_eq!(words, format!("{min} min"), "{e}");
    let tenths: f64 = bare.trim().parse().unwrap();
    assert_eq!(format!("{}", tenths.round()), min, "{bare} against {min}");
}

#[test]
fn a_command_not_found_exits_127_as_a_timed_run_does() {
    let p = project();
    let o = p.run(&["stamp", "--", "no-such-program-here", "{{now}}"], None);
    assert_eq!(o.code, 127, "{}", o.stderr);
    assert!(
        o.stderr.contains("cannot run no-such-program-here"),
        "{}",
        o.stderr
    );
    let o = p.run(&["run", "x", "--", "no-such-program-here"], None);
    assert_eq!(o.code, 127, "{}", o.stderr);
}

#[test]
fn the_help_holds_the_language() {
    let p = Project::utc();
    let help = p.ok(&["stamp", "--help"]);
    for word in [
        "{{now}}",
        "{{start K}}",
        "{{took K}}",
        "{{estimate K}}",
        "{{ends K}}",
        "{{due K}}",
        "{{commit REV}}",
        "{{file PATH}}",
    ] {
        assert!(help.contains(word), "{word} not in the help:\n{help}");
    }
    assert!(help.contains("stamp a file once"), "{help}");
    assert!(help.contains("127"), "{help}");
}

/// Stamping in place takes the escapes out even where nothing else is filled, as the
/// README says.
#[test]
fn a_file_of_escapes_alone_is_written() {
    let p = Project::utc();
    p.write("note.md", "literal \\{{now}}\n");
    p.ok(&["stamp", "note.md"]);
    assert_eq!(p.read("note.md"), "literal {{now}}\n");
}

/// A file the person names on the command line may be in a git directory, so a
/// `commit-msg` hook can stamp the message in place; never one in a `hooks` directory, and
/// never git's own `config`, whoever names it.
#[test]
fn a_commit_message_may_be_stamped_in_place_and_never_a_hook() {
    let p = Project::utc();
    let o = common::git(&p.path())
        .args(["init", "-q"])
        .output()
        .unwrap();
    assert!(o.status.success());
    p.write(".git/COMMIT_EDITMSG", "Made on {{date}}\n");
    let o = p.run(&["stamp", ".git/COMMIT_EDITMSG"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(p.read(".git/COMMIT_EDITMSG"), "Made on 2031-03-04\n");
    for (file, text) in [
        (".git/hooks/pre-commit", "#!/bin/sh\n# {{date}}\n"),
        (".git/config", "# {{date}}\n[core]\n"),
    ] {
        p.write(file, text);
        let o = p.run(&["stamp", file], None);
        assert_ne!(o.code, 0, "{file}: {}", o.stdout);
        assert_eq!(p.read(file), text, "{file} untouched");
    }
    // Git's own configuration by another name: in another case (one file on a volume that
    // does not tell case apart, and refused by its name on one that does), or a hard link.
    let text = "# {{date}}\n[core]\n";
    p.write(".git/config", text);
    std::fs::hard_link(p.path().join(".git/config"), p.path().join(".git/MSG")).unwrap();
    for name in [".git/CONFIG", ".git/Config.Worktree", ".git/MSG"] {
        let o = p.run(&["stamp", name], None);
        assert_ne!(o.code, 0, "{name}: {}", o.stdout);
        assert_eq!(p.read(".git/config"), text, "{name}: .git/config untouched");
    }
}

/// A debug build's lt writes only inside the root the tests name
/// (`LINEAR_TIME_TEST_ROOT`, the test's own directory), and nothing at all where the test clock
/// is set and no root is named. A release build reads neither variable: `cargo test --release
/// --test stamp a_tests_lt` runs this the other way, and there every write below is made.
#[test]
fn a_tests_lt_writes_only_inside_its_root() {
    let p = Project::utc();
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("note.md");
    std::fs::write(&file, "at {{date}}\n").unwrap();
    let o = p.run(&["stamp", file.to_str().unwrap()], None);
    let after = std::fs::read_to_string(&file).unwrap();
    if cfg!(debug_assertions) {
        assert_ne!(o.code, 0, "written outside the root: {after}");
        assert!(
            o.stderr.contains("outside LINEAR_TIME_TEST_ROOT"),
            "{}",
            o.stderr
        );
        assert_eq!(after, "at {{date}}\n");
    } else {
        assert_eq!(o.code, 0, "{}", o.stderr);
        assert!(!after.contains("{{"), "{after}");
    }
    // Inside the root: written.
    let inside = p.write("note.md", "at {{date}}\n");
    p.ok(&["stamp", inside.to_str().unwrap()]);
    assert!(!p.read("note.md").contains("{{"));
    // The test clock and no root: nothing is written, even inside the test's directory.
    let mut q = Project::utc();
    q.env.retain(|(k, _)| k != linear_time::fsutil::TEST_ROOT);
    let inside = q.write("note.md", "at {{date}}\n");
    let o = q.run(&["stamp", inside.to_str().unwrap()], None);
    if cfg!(debug_assertions) {
        assert_ne!(o.code, 0);
        assert!(
            o.stderr
                .contains("no LINEAR_TIME_TEST_ROOT names where a test may write"),
            "{}",
            o.stderr
        );
        assert_eq!(q.read("note.md"), "at {{date}}\n");
    } else {
        assert_eq!(o.code, 0, "{}", o.stderr);
    }
}

/// A placeholder whose estimate is borrowed is filled as any other (the text is the writer's), and
/// said once on standard error, naming it and what it rests on.
#[test]
fn a_borrowed_estimate_is_filled_and_said_on_standard_error() {
    let p = Project::utc();
    for (call, m) in [
        ("tool run alpha", 1.0),
        ("tool run beta", 2.0),
        ("tool run gamma", 3.0),
    ] {
        for _ in 0..3 {
            p.made_up(MadeUp::call(call, m));
        }
    }
    let o = p.run(
        &["stamp", "-"],
        Some("about {{estimate tool run delta}}, and {{estimate tool run alpha}}\n"),
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(!o.stdout.contains("borrowed"), "{}", o.stdout);
    assert_eq!(o.stderr.matches("is borrowed").count(), 1, "{}", o.stderr);
    assert!(
        o.stderr.contains(
            "{{estimate tool run delta}} is borrowed: from 9 runs of the family `tool run`"
        ),
        "{}",
        o.stderr
    );
}
