// SPDX-License-Identifier: MIT OR Apache-2.0
//! Shims, through `lt shims` and the shims themselves, run as a shell runs them: by name, with
//! their directory first on PATH, against small made-up programs.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use common::Project;

/// A project with made-up programs: `tool` (says its arguments, echoes its input, exits with
/// `$TOOL_EXIT`), `quick`, `sleepy` (sleeps until killed) and `make`.
struct Bench {
    p: Project,
    bin: PathBuf,
}

impl Bench {
    fn new(extra: &str) -> Bench {
        let p = Project::new(Some(&format!(
            "[time]\nzone = \"UTC\"\n[timer]\nmin_seconds = 0\n{extra}"
        )));
        let bin = common::programs(
            &p.path(),
            &[
                (
                    "tool",
                    "echo \"tool says $*\"; [ -t 0 ] || cat; exit ${TOOL_EXIT:-0}",
                ),
                ("quick", "echo quick"),
                ("sleepy", "echo started; exec sleep 30"),
                ("make", "echo \"make $*\""),
            ],
        );
        let b = Bench { p, bin };
        // Allowed once; lt's own edits of the shims' file keep it allowed.
        b.lt(&["allow", "--yes"]);
        b
    }

    fn shims(&self) -> PathBuf {
        self.p.shims_dir()
    }

    fn path_with(&self, shims: &Path) -> String {
        format!(
            "{}:{}:{}",
            shims.display(),
            self.bin.display(),
            std::env::var("PATH").unwrap()
        )
    }

    /// A program called by name, as a shell calls it, with the shims first on PATH.
    fn call(
        &self,
        program: &str,
        args: &[&str],
        env: &[(&str, &str)],
        input: Option<&str>,
    ) -> Output {
        self.call_from(&self.shims(), program, args, env, input)
    }

    fn call_from(
        &self,
        shims: &Path,
        program: &str,
        args: &[&str],
        env: &[(&str, &str)],
        input: Option<&str>,
    ) -> Output {
        let mut c = self.p.program(program);
        c.args(args)
            .env("PATH", self.path_with(shims))
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env {
            c.env(k, v);
        }
        let mut child = c.spawn().unwrap();
        if let Some(t) = input {
            child.stdin.take().unwrap().write_all(t.as_bytes()).unwrap();
        }
        child.wait_with_output().unwrap()
    }

    fn lt(&self, args: &[&str]) -> String {
        let mut c = self.p.command(args);
        c.env("PATH", self.path_with(&self.shims()));
        let o = c.output().unwrap();
        assert!(
            o.status.success(),
            "lt {args:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn lt_fails(&self, args: &[&str]) -> String {
        let o = self.p.command(args).output().unwrap();
        assert!(!o.status.success(), "lt {args:?} succeeded");
        String::from_utf8_lossy(&o.stderr).into_owned()
    }

    fn kept(&self) -> Vec<serde_json::Value> {
        self.p.lines("runs")
    }

    fn definitions(&self) -> String {
        self.p.read("linear-time.shims.toml")
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn the_short_form_times_every_call_silently() {
    let b = Bench::new("");
    b.p.write("linear-time.shims.toml", "[shims.tool]\n");
    b.lt(&["allow", "--yes"]);
    let out = b.lt(&["shims", "install"]);
    assert!(out.contains(&b.shims().display().to_string()), "{out}");
    let o = b.call("tool", &["hello"], &[("TOOL_EXIT", "3")], Some("fed in\n"));
    assert_eq!(o.status.code(), Some(3));
    assert_eq!(text(&o.stdout), "tool says hello\nfed in\n");
    assert_eq!(text(&o.stderr), "");
    let runs = b.kept();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["sig"], "tool hello");
    assert_eq!(runs[0]["exit"], 3);
    let listed = b.lt(&["shims", "list"]);
    assert!(
        listed.contains("tool: on PATH, on, script; runs") && listed.contains("bin/tool"),
        "{listed}"
    );
}

#[test]
fn only_skip_kind_and_runs() {
    let b = Bench::new("");
    b.lt(&[
        "shims",
        "add",
        "tool",
        "--only",
        "build,test",
        "--skip",
        "--version",
        "--kind",
        "tool-{1}",
    ]);
    b.lt(&[
        "shims", "add", "ci", "--kind", "ci", "--", "make", "-j4", "ci",
    ]);
    b.lt(&["shims", "install"]);
    b.call("tool", &["test", "x"], &[], None);
    b.call("tool", &["fmt"], &[], None);
    b.call("tool", &["build", "--version"], &[], None);
    let o = b.call("ci", &["--keep-going"], &[], None);
    assert_eq!(text(&o.stdout), "make -j4 ci --keep-going\n");
    let kinds: Vec<String> = b
        .kept()
        .iter()
        .map(|r| r["kind"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        kinds,
        ["tool-test", "ci"],
        "only test is timed, and ci by its kind"
    );
}

#[test]
fn what_a_shim_says_is_on_stderr_and_only_where_asked() {
    let b = Bench::new("");
    b.lt(&["shims", "add", "tool", "--say", "both", "--kind", "t"]);
    b.lt(&["shims", "add", "quick", "--say", "took"]);
    b.lt(&["shims", "install"]);
    let o = b.call("tool", &["a"], &[], None);
    assert_eq!(text(&o.stdout), "tool says a\n");
    let err = text(&o.stderr);
    assert!(err.contains("t: ") && err.contains("took"), "{err}");
    assert_eq!(err.lines().count(), 2, "{err}");
    let o = b.call("quick", &[], &[], None);
    assert_eq!(text(&o.stdout), "quick\n");
    assert_eq!(text(&o.stderr).lines().count(), 1);
}

#[test]
fn stepping_aside() {
    let b = Bench::new("");
    b.lt(&["shims", "add", "tool", "--tty-only"]);
    b.lt(&["shims", "add", "quick", "--min-seconds", "60"]);
    b.lt(&["shims", "add", "make", "--nested", "pass"]);
    b.lt(&["shims", "install"]);
    b.call("tool", &[], &[], None);
    b.call("quick", &[], &[], None);
    b.call("make", &["all"], &[("LINEAR_TIME_DEPTH", "1")], None);
    assert_eq!(
        b.kept().len(),
        0,
        "not at a terminal, too short, and nested: none kept"
    );
    b.call("make", &["all"], &[], None);
    assert_eq!(b.kept().len(), 1);
}

#[test]
fn the_real_program_next_or_named() {
    let b = Bench::new("");
    let elsewhere = common::programs(
        &b.p.path().join("other"),
        &[("tool", "echo the other tool")],
    );
    b.lt(&[
        "shims",
        "add",
        "tool",
        "--real",
        &elsewhere.join("tool").display().to_string(),
    ]);
    b.lt(&["shims", "add", "quick"]);
    b.lt(&["shims", "install"]);
    assert_eq!(
        text(&b.call("tool", &[], &[], None).stdout),
        "the other tool\n"
    );
    assert_eq!(text(&b.call("quick", &[], &[], None).stdout), "quick\n");
    // A real program that is a shim is refused: it would call itself.
    b.lt(&["shims", "remove", "tool"]);
    let me = b.shims().join("quick").display().to_string();
    b.lt(&["shims", "add", "tool", "--real", &me]);
    assert!(b.lt_fails(&["shims", "install"]).contains("call itself"));
}

#[test]
fn script_and_link_keep_the_same_record() {
    let b = Bench::new("");
    b.lt(&["shims", "add", "tool", "--style", "script"]);
    b.lt(&["shims", "add", "quick", "--style", "link"]);
    b.lt(&["shims", "install"]);
    let quick = std::fs::read_link(b.shims().join("quick")).unwrap();
    assert!(quick.ends_with("lt"), "{}", quick.display());
    for (program, input) in [("tool", "in\n"), ("quick", "")] {
        let o = b.call(program, &["x"], &[("TOOL_EXIT", "5")], Some(input));
        if program == "tool" {
            assert_eq!(o.status.code(), Some(5));
            assert_eq!(text(&o.stdout), "tool says x\nin\n");
        } else {
            assert_eq!(text(&o.stdout), "quick\n");
        }
        assert_eq!(text(&o.stderr), "");
    }
    let runs = b.kept();
    assert_eq!(runs.len(), 2);
    let keys = |r: &serde_json::Value| {
        let mut k: Vec<String> = r.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    assert_eq!(keys(&runs[0]), keys(&runs[1]), "the same record either way");
    assert_eq!(runs[1]["sig"], "quick x");
}

#[test]
fn a_signal_reaches_the_program_through_either_style() {
    for style in ["script", "link"] {
        let b = Bench::new("");
        b.lt(&["shims", "add", "sleepy", "--style", style]);
        b.lt(&["shims", "install"]);
        let mut c = common::sandboxed("sleepy", &b.p.env)
            .env("PATH", b.path_with(&b.shims()))
            .env("LINEAR_TIME_MACHINE", "test-machine")
            .current_dir(b.p.path())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(c.stdout.as_mut().unwrap()),
            &mut line,
        )
        .unwrap();
        assert_eq!(line, "started\n");
        // SAFETY: a signal sent to a child of this test.
        unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
        let status = c.wait().unwrap();
        assert!(!status.success(), "{style}: {status:?}");
        let runs = b.kept();
        assert_eq!(runs.len(), 1, "{style}: the run is kept");
        assert_eq!(runs[0]["exit"], 128 + 15, "{style}");
    }
}

#[test]
fn switched_off_by_name_group_and_shell() {
    let b = Bench::new("");
    b.lt(&["shims", "add", "tool", "quick", "--group", "mine"]);
    b.lt(&["shims", "add", "make"]);
    b.lt(&["shims", "install"]);
    b.lt(&["shims", "disable", "--group", "mine"]);
    assert!(
        b.lt(&["shims", "groups"])
            .contains("mine: off: quick, tool")
    );
    b.call("tool", &[], &[], None);
    b.lt(&["shims", "disable", "make"]);
    b.call("make", &[], &[], None);
    assert_eq!(b.kept().len(), 0);
    assert!(
        b.lt(&["shims", "list"])
            .contains("tool [mine]: on PATH, off (its group)")
    );
    b.lt(&["shims", "enable", "--all"]);
    let o = b.call("tool", &[], &[("LINEAR_TIME_SHIMS", "off")], None);
    assert_eq!(text(&o.stdout), "tool says \n");
    assert_eq!(b.kept().len(), 0, "off for one call");
    b.call("tool", &[], &[], None);
    b.call("make", &[], &[], None);
    assert_eq!(b.kept().len(), 2);
}

#[test]
fn a_batch_exported_removed_and_imported_back() {
    let b = Bench::new("");
    b.lt(&[
        "shims", "add", "tool", "quick", "--group", "a", "--say", "took",
    ]);
    b.lt(&[
        "shims", "add", "ci", "--group", "b", "--kind", "ci", "--", "make", "ci",
    ]);
    let before = b.definitions();
    b.lt(&["shims", "export", "-o", "all.toml"]);
    b.lt(&["shims", "export", "--group", "a", "-o", "a.toml"]);
    assert!(b.p.read("a.toml").contains("quick") && !b.p.read("a.toml").contains("ci"));
    b.lt(&["shims", "remove", "--group", "a"]);
    b.lt(&["shims", "remove", "ci"]);
    assert!(!b.definitions().lines().any(|l| l.starts_with("[shims.")));
    let dry = b.lt(&["shims", "import", "all.toml", "--dry-run"]);
    assert!(
        dry.contains("adds: ci, quick, tool") && dry.contains("dry run"),
        "{dry}"
    );
    assert!(!b.definitions().lines().any(|l| l.starts_with("[shims.")));
    b.lt(&["shims", "import", "all.toml"]);
    assert_eq!(b.definitions(), before);
    // add --from takes a batch of different ones.
    b.p.write(
        "more.toml",
        "[shims.sleepy]\n\n[shims.tool2]\nstyle = \"link\"\n",
    );
    b.lt(&["shims", "add", "--from", "more.toml"]);
    assert!(b.definitions().contains("tool2"));
}

#[test]
fn queue_flags_reach_the_file_one_or_many_and_survive_export_and_import() {
    let b = Bench::new("[queue.classes.heavy]\nat_once = 1\n");
    // Each flag, on one shim.
    b.lt(&[
        "shims",
        "add",
        "tool",
        "--queue=heavy",
        "--exclusive",
        "--max-wait",
        "30 min",
        "--then",
        "fail",
        "--priority",
        "2",
    ]);
    // The batch form: several names, the same flags.
    b.lt(&[
        "shims", "add", "quick", "make", "--queue", "--group", "agents",
    ]);
    b.lt(&["shims", "add", "sleepy", "--no-queue"]);
    let defs: toml::Table = toml::from_str(&b.definitions()).unwrap();
    let s = &defs["shims"];
    assert_eq!(s["tool"]["queue"].as_str(), Some("heavy"));
    assert_eq!(s["tool"]["exclusive"].as_bool(), Some(true));
    assert_eq!(s["tool"]["max_wait"].as_str(), Some("30 min"));
    assert_eq!(s["tool"]["then"].as_str(), Some("fail"));
    assert_eq!(s["tool"]["priority"].as_integer(), Some(2));
    for n in ["quick", "make"] {
        assert_eq!(s[n]["queue"].as_bool(), Some(true), "{n}");
        assert_eq!(s[n]["group"].as_str(), Some("agents"), "{n}");
    }
    assert_eq!(s["sleepy"]["queue"].as_bool(), Some(false));
    assert!(
        b.lt(&["shims", "status"])
            .contains("queue: queues in the class heavy")
    );
    // A duration that is none is refused, naming the flag, and nothing is written.
    let before = b.definitions();
    let o =
        b.p.command(&["shims", "add", "other", "--max-wait", "soon"])
            .output()
            .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("--max-wait \"soon\""));
    assert_eq!(b.definitions(), before);
    // Out and back in: the same definitions.
    b.lt(&["shims", "export", "-o", "all.toml"]);
    let c = Bench::new("");
    c.p.write("all.toml", &b.p.read("all.toml"));
    c.lt(&["shims", "import", "all.toml"]);
    let back: toml::Table = toml::from_str(&c.definitions()).unwrap();
    assert_eq!(back["shims"], defs["shims"]);
}

#[test]
fn merge_against_replace() {
    let b = Bench::new("");
    b.lt(&["shims", "add", "tool", "quick", "--group", "g"]);
    b.lt(&["shims", "add", "make"]);
    b.p.write("in.toml", "[shims.tool]\ngroup = \"g\"\nsay = \"both\"\n");
    let merged = b.lt(&["shims", "import", "in.toml", "--merge", "--dry-run"]);
    assert!(
        merged.contains("changes: tool") && !merged.contains("removes"),
        "{merged}"
    );
    let replaced = b.lt(&["shims", "import", "in.toml", "--replace", "--group", "g"]);
    assert!(
        replaced.contains("removes: quick") && !replaced.contains("make"),
        "{replaced}"
    );
    let d = b.definitions();
    assert!(
        d.contains("make") && !d.contains("quick") && d.contains("both"),
        "{d}"
    );
    // A file with a mistake changes nothing.
    b.p.write("bad.toml", "[shims.x]\n[shims.y]\nsay = \"loud\"\n");
    assert!(
        b.lt_fails(&["shims", "import", "bad.toml"])
            .contains("loud")
    );
    assert_eq!(b.definitions(), d);
}

#[test]
fn it_fails_open_when_lt_is_gone() {
    let b = Bench::new("");
    // An lt of its own, so it can be taken away.
    let gone = b.p.path().join("lt-copy");
    std::fs::create_dir_all(&gone).unwrap();
    let lt = gone.join("lt");
    std::fs::copy(env!("CARGO_BIN_EXE_lt"), &lt).unwrap();
    b.lt(&["shims", "add", "tool"]);
    // With the test's own directories: the shims are the user's state now, never a real home.
    let o =
        b.p.program(&lt)
            .args(["shims", "install"])
            .output()
            .unwrap();
    assert!(o.status.success(), "{}", text(&o.stderr));
    std::fs::remove_file(&lt).unwrap();
    let o = b.call("tool", &["still"], &[("TOOL_EXIT", "4")], None);
    assert_eq!(o.status.code(), Some(4));
    assert_eq!(text(&o.stdout), "tool says still\n");
    let err = text(&o.stderr);
    assert!(
        err.contains("not timed") && err.lines().count() == 1,
        "{err}"
    );
    // A program called outside any project runs silently.
    let (outside, roots) = common::outside_any_project(&b.p.env);
    b.lt(&["shims", "install"]);
    let o = common::sandboxed("quick", &b.p.env)
        .env("PATH", b.path_with(&b.shims()))
        .env(linear_time::fsutil::TEST_ROOT, &roots)
        .current_dir(outside.path())
        .output()
        .unwrap();
    assert_eq!(text(&o.stdout), "quick\n");
    assert_eq!(text(&o.stderr), "");
}

/// `shims.installed` names every program in a shims' directory that lt did not write,
/// whatever its name, since it runs ahead of any program of its name on PATH; never what would
/// not run (a file no one may execute, a dot file), nor lt's own files; and with no shim defined
/// too.
#[test]
fn doctor_names_a_program_in_the_shims_directory_that_lt_did_not_write() {
    use std::os::unix::fs::PermissionsExt;
    let b = Bench::new("");
    b.lt(&["shims", "add", "tool"]);
    b.lt(&["shims", "install"]);
    let quiet = b.lt(&["doctor", "--only", "shims.installed"]);
    assert!(quiet.contains("nothing in their way"), "{quiet}");
    let ls = b.shims().join("ls");
    std::fs::write(&ls, "#!/bin/sh\necho not ls\n").unwrap();
    std::fs::set_permissions(&ls, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(b.shims().join("notes.txt"), "mine\n").unwrap();
    std::fs::write(b.shims().join(".hidden"), "#!/bin/sh\n").unwrap();
    std::os::unix::fs::symlink("/bin/echo", b.shims().join("grep")).unwrap();
    let o = b.lt(&["doctor", "--only", "shims.installed"]);
    assert!(
        o.contains("ls: lt did not write it, and it runs in place of any `ls` on PATH"),
        "{o}"
    );
    assert!(o.contains("grep: lt did not write it"), "{o}");
    assert!(!o.contains("notes.txt") && !o.contains(".hidden"), "{o}");
    assert!(!o.contains("_timed") && !o.contains("_lt-shims"), "{o}");
    assert!(!o.contains("tool:"), "lt's own shim is not named: {o}");
    let status = b.lt(&["shims", "status"]);
    assert!(status.contains("runs in place of any `ls`"), "{status}");
    // With no shim defined, the directory's strangers are still named.
    b.lt(&["shims", "remove", "tool"]);
    let o = b.lt(&["doctor", "--only", "shims.installed"]);
    assert!(o.contains("runs in place of any `ls`"), "{o}");
}

#[test]
fn a_strangers_file_is_never_written_over() {
    let b = Bench::new("");
    b.lt(&["shims", "add", "tool"]);
    std::fs::create_dir_all(b.shims()).unwrap();
    std::fs::write(b.shims().join("tool"), "mine\n").unwrap();
    assert!(
        b.lt_fails(&["shims", "install"])
            .contains("lt did not write it")
    );
    assert_eq!(
        std::fs::read_to_string(b.shims().join("tool")).unwrap(),
        "mine\n"
    );
    let status = b.lt(&["shims", "status"]);
    assert!(status.contains("lt did not write it"), "{status}");
    // uninstall removes lt's own files alone.
    std::fs::remove_file(b.shims().join("tool")).unwrap();
    b.lt(&["shims", "install"]);
    std::fs::write(b.shims().join("notes.txt"), "mine\n").unwrap();
    b.lt(&["shims", "uninstall"]);
    assert!(!b.shims().join("tool").exists());
    assert!(b.shims().join("notes.txt").exists());
}

#[test]
fn a_program_that_is_not_there_and_what_status_says() {
    let b = Bench::new("");
    b.lt(&["shims", "add", "nowhere"]);
    b.lt(&["shims", "install"]);
    let o = b.call("nowhere", &[], &[], None);
    assert_eq!(o.status.code(), Some(127));
    assert!(text(&o.stderr).contains("no real nowhere on PATH"));
    let status = b.lt(&["shims", "status"]);
    assert!(status.contains("nowhere: no real program"), "{status}");
    // Not on PATH in lt's own environment here.
    let o = b.p.command(&["shims", "status"]).output().unwrap();
    assert!(
        text(&o.stdout).contains("nowhere: no shim of that name on PATH"),
        "{}",
        text(&o.stdout)
    );
    assert!(
        b.lt(&["shims", "path"])
            .contains(&b.shims().display().to_string())
    );
}

/// `lt shims path` prints one existing directory and nothing else, as `lt issue path` and
/// `lt state path` do; `lt shims env` prints the one line for a shell that puts it first on
/// `PATH`.
#[test]
fn path_is_a_directory_and_env_the_line_that_puts_it_on_path() {
    let b = Bench::new("");
    b.lt(&["shims", "add", "tool", "quick"]);
    b.lt(&["shims", "install"]);
    let path = b.lt(&["shims", "path"]);
    let lines: Vec<&str> = path.lines().collect();
    assert_eq!(lines.len(), 1, "{path}");
    assert!(std::path::Path::new(lines[0]).is_dir(), "{path}");
    let env = b.lt(&["shims", "env"]);
    assert_eq!(env.lines().count(), 1, "{env}");
    assert_eq!(env.trim(), format!("export PATH=\"{}:$PATH\"", lines[0]));
}

#[test]
fn installed_where_asked_and_old_links_removed() {
    let b = Bench::new("");
    b.lt(&["shims", "add", "tool", "quick"]);
    let data = b.p.path().join("data-home");
    let mut c = b.p.command(&["shims", "install", "--user"]);
    c.env("XDG_DATA_HOME", &data);
    assert!(c.output().unwrap().status.success());
    let user = data.join("linear-time/shims");
    assert!(user.join("tool").exists());
    let o = b.call_from(&user, "tool", &["u"], &[], None);
    assert_eq!(text(&o.stdout), "tool says u\n");
    assert_eq!(b.kept().len(), 1);
    let elsewhere = b.p.path().join("my-shims");
    let at = elsewhere.display().to_string();
    b.lt(&["shims", "install", "--dir", &at]);
    b.lt(&["shims", "remove", "quick"]);
    let out = b.lt(&["shims", "install", "--dir", &at]);
    assert!(out.contains("removed: quick"), "{out}");
    assert!(elsewhere.join("tool").exists() && !elsewhere.join("quick").exists());
}

#[test]
fn two_installs_at_once() {
    let b = Bench::new("");
    b.p.write(
        "linear-time.shims.toml",
        "[shims.tool]\n[shims.quick]\n[shims.make]\n",
    );
    b.lt(&["allow", "--yes"]);
    let kids: Vec<_> = (0..4)
        .map(|_| {
            b.p.command(&["shims", "install"])
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for k in kids {
        let o = k.wait_with_output().unwrap();
        assert!(o.status.success(), "{}", text(&o.stderr));
    }
    for n in ["tool", "quick", "make", "_timed"] {
        assert!(b.shims().join(n).exists(), "{n}");
    }
    let leftovers: Vec<String> = std::fs::read_dir(b.shims())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| Path::new(n).extension().is_some_and(|x| x == "tmp"))
        .collect();
    assert_eq!(leftovers.len(), 0, "{leftovers:?}");
    assert_eq!(text(&b.call("quick", &[], &[], None).stdout), "quick\n");
}

#[test]
fn the_ready_made_sets_import() {
    let b = Bench::new("");
    let sets = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/shims");
    for set in ["rust", "node", "python", "make"] {
        let f = sets.join(format!("{set}.toml"));
        let o = b.lt(&["shims", "import", &f.display().to_string(), "--dry-run"]);
        assert!(o.contains("adds:"), "{set}: {o}");
    }
}

#[test]
fn levels_combine_field_by_field() {
    let b = Bench::new("");
    // The user's level defines tool for every project; this project changes what it says;
    // a directory switches it off for its subtree.
    b.lt(&["shims", "add", "tool", "--user", "--kind", "t-{1}"]);
    b.lt(&["shims", "add", "quick", "--user"]);
    b.p.write("linear-time.shims.toml", "[shims.tool]\nsay = \"took\"\n");
    b.p.write("quiet/linear-time.toml", "[timer]\nhistory = 10\n");
    b.p.write(
        "quiet/linear-time.shims.toml",
        "[shims.tool]\nenabled = false\n",
    );
    b.lt(&["allow", "--yes"]);
    // Switching off a shim a farther level defines times fewer calls: it waits for the
    // directory to be allowed.
    b.lt(&["allow", "--yes", "quiet"]);
    b.lt(&["shims", "install"]);
    let o = b.call("tool", &["x"], &[], None);
    assert_eq!(text(&o.stdout), "tool says x\n");
    assert!(text(&o.stderr).contains("t-x: took"), "{}", text(&o.stderr));
    let status = b.lt(&["shims", "status"]);
    assert!(
        status.contains(", then "),
        "a definition from two levels: {status}"
    );
    let o = common::sandboxed("tool", &b.p.env)
        .env("PATH", b.path_with(&b.shims()))
        .current_dir(b.p.path().join("quiet"))
        .output()
        .unwrap();
    assert_eq!(text(&o.stdout), "tool says \n");
    assert_eq!(text(&o.stderr), "", "off in the subtree");
    let kinds: Vec<String> = b
        .kept()
        .iter()
        .map(|r| r["kind"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(kinds, ["t-x"]);
    let eff = b.lt(&["shims", "export"]);
    assert!(
        eff.contains("[shims.tool]")
            && eff.contains("say = \"took\"")
            && eff.contains("[shims.quick]"),
        "{eff}"
    );
    let mine = b.lt(&["shims", "export", "--project"]);
    assert!(!mine.contains("quick"), "{mine}");
}

#[test]
fn a_shim_from_a_file_not_allowed_runs_untimed() {
    let b = Bench::new("");
    b.p.write(
        "linear-time.shims.toml",
        "[shims.ci]\nruns = [\"make\", \"ci\"]\nkind = \"ci\"\n",
    );
    b.lt(&["shims", "install"]);
    let status = b.lt(&["shims", "status"]);
    assert!(
        status.contains("held back") && status.contains("lt allow"),
        "{status}"
    );
    let o = b.call("ci", &[], &[], None);
    assert_eq!(o.status.code(), Some(127), "make ci is not run unasked");
    assert_eq!(b.kept().len(), 0);
    b.lt(&["allow", "--yes"]);
    let o = b.call("ci", &[], &[], None);
    assert_eq!(text(&o.stdout), "make ci\n");
    assert_eq!(b.kept().len(), 1);
}

#[test]
fn outside_a_project_only_the_users_record_is_kept() {
    let b = Bench::new("");
    b.lt(&["shims", "add", "quick", "--user"]);
    b.lt(&["shims", "install", "--user"]);
    let user = b.p.path().join(".user-data/linear-time/shims");
    let (outside, roots) = common::outside_any_project(&b.p.env);
    let run = || {
        common::sandboxed("quick", &b.p.env)
            .env("PATH", b.path_with(&user))
            .env(linear_time::fsutil::TEST_ROOT, &roots)
            .current_dir(outside.path())
            .output()
            .unwrap()
    };
    let o = run();
    assert_eq!(text(&o.stdout), "quick\n");
    assert_eq!(text(&o.stderr), "");
    assert!(
        !outside.path().join(".linear-time").exists(),
        "no record where none is named"
    );
    let record = b.p.path().join("user-record");
    let mut config = format!("[data]\ndir = \"{}\"\n", record.display());
    config.push_str("[timer]\nmin_seconds = 0\n");
    b.p.write(".user-config/linear-time/config.toml", &config);
    run();
    assert!(record.join("runs").exists(), "the user's record");
}

#[test]
fn the_old_forms_say_what_to_write() {
    let b = Bench::new("");
    b.p.write("linear-time.shims.toml", "[[shim]]\nname = \"tool\"\n");
    assert!(b.lt_fails(&["shims", "list"]).contains("[shims.cargo]"));
    let p = Project::new(Some("[timer]\nshims = [\"make\"]\n"));
    assert!(p.fails(&["config"]).contains("[shims.NAME]"));
}

#[test]
fn a_shim_fills_its_arguments_only_where_it_says() {
    let b = Bench::new("");
    b.lt(&["shims", "add", "tool"]);
    b.lt(&["shims", "add", "quick", "--stamp", "known"]);
    b.lt(&["shims", "add", "make", "--stamp", "strict"]);
    b.lt(&["shims", "install"]);
    let o = b.call("tool", &["{{now}}"], &[], None);
    assert_eq!(
        text(&o.stdout),
        "tool says {{now}}\n",
        "stamp unset: nothing filled"
    );
    // `quick` ignores its arguments, so `make` (which echoes them) shows both modes.
    b.lt(&["shims", "remove", "make"]);
    b.lt(&["shims", "add", "make", "--stamp", "known"]);
    let o = b.call("make", &["on {{date}} {{json .State}}"], &[], None);
    assert_eq!(text(&o.stdout), "make on 2031-03-04 {{json .State}}\n");
    b.lt(&["shims", "remove", "make"]);
    b.lt(&["shims", "add", "make", "--stamp", "strict"]);
    let o = b.call("make", &["{{json .State}}"], &[], None);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(text(&o.stdout), "", "nothing ran");
    assert!(text(&o.stderr).contains("not run"));
    // From a file not allowed, `stamp` is held back: nothing filled, nothing timed.
    b.p.write(
        "linear-time.shims.toml",
        "[shims.make]\nstamp = \"known\"\n",
    );
    let o = b.call("make", &["{{date}}"], &[], None);
    assert_eq!(text(&o.stdout), "make {{date}}\n");
}

mod props {
    use super::Bench;
    use super::common::prop_config;
    use proptest::prelude::*;
    use toml::{Table, Value};

    /// One shim's definition as a file holds it: any of its fields, each with a value it takes.
    #[expect(
        clippy::too_many_lines,
        reason = "one strategy a field of a shim's definition, as the file holds them"
    )]
    fn definition() -> impl Strategy<Value = Table> {
        let word = || "[a-z][a-z0-9-]{0,6}";
        (
            prop::option::of(word()),
            prop::collection::vec(word(), 0..3),
            prop::collection::vec(word(), 0..3),
            prop::collection::vec(
                prop_oneof![word().boxed(), Just("/^x[0-9]+$/".to_string()).boxed()],
                0..3,
            ),
            prop::option::of(prop::sample::select(vec!["{0}", "{0}-{1}", "ci", "t-{2}"])),
            prop::option::of(prop::sample::select(vec![
                "none", "estimate", "took", "both",
            ])),
            prop::option::of(prop::sample::select(vec!["script", "link"])),
            prop::option::of(0u32..120),
            (
                prop::option::of(any::<bool>()),
                prop::option::of(prop::sample::select(vec!["keep", "pass"])),
                prop::option::of(prop::sample::select(vec!["off", "known", "strict"])),
                prop::option::of(any::<bool>()),
            ),
            (
                prop::option::of(prop::sample::select(vec!["true", "false", "heavy", "auto"])),
                prop::option::of(any::<bool>()),
                prop::option::of(prop::sample::select(vec!["30 min", "2 h"])),
                prop::option::of(prop::sample::select(vec!["run", "fail"])),
                prop::option::of(-3i64..4),
            ),
        )
            .prop_map(
                |(
                    group,
                    runs,
                    only,
                    skip,
                    kind,
                    say,
                    style,
                    min,
                    (tty, nested, stamp, enabled),
                    (queue, exclusive, max_wait, then, priority),
                )| {
                    let mut t = Table::new();
                    let s = |v: &str| Value::String(v.to_string());
                    let list = |v: &[String]| Value::Array(v.iter().map(|w| s(w)).collect());
                    if let Some(g) = group {
                        t.insert("group".into(), s(&g));
                    }
                    if !runs.is_empty() {
                        t.insert("runs".into(), list(&runs));
                    }
                    if !only.is_empty() {
                        t.insert("only".into(), list(&only));
                    }
                    if !skip.is_empty() {
                        t.insert("skip".into(), list(&skip));
                    }
                    if let Some(k) = kind {
                        t.insert("kind".into(), s(k));
                    }
                    if let Some(v) = say {
                        t.insert("say".into(), s(v));
                    }
                    if let Some(v) = style {
                        t.insert("style".into(), s(v));
                    }
                    if let Some(m) = min {
                        t.insert("min_seconds".into(), Value::Float(f64::from(m) / 4.0));
                    }
                    if let Some(v) = tty {
                        t.insert("tty_only".into(), Value::Boolean(v));
                    }
                    if let Some(v) = nested {
                        t.insert("nested".into(), s(v));
                    }
                    if let Some(v) = stamp {
                        t.insert("stamp".into(), s(v));
                    }
                    if let Some(v) = enabled {
                        t.insert("enabled".into(), Value::Boolean(v));
                    }
                    match queue {
                        Some("true") => {
                            t.insert("queue".into(), Value::Boolean(true));
                        }
                        Some("false") => {
                            t.insert("queue".into(), Value::Boolean(false));
                        }
                        Some(c) => {
                            t.insert("queue".into(), s(c));
                        }
                        None => {}
                    }
                    if let Some(v) = exclusive {
                        t.insert("exclusive".into(), Value::Boolean(v));
                    }
                    if let Some(v) = max_wait {
                        t.insert("max_wait".into(), s(v));
                    }
                    if let Some(v) = then {
                        t.insert("then".into(), s(v));
                    }
                    if let Some(v) = priority {
                        t.insert("priority".into(), Value::Integer(v));
                    }
                    t
                },
            )
    }

    fn shims_of(text: &str) -> Table {
        let t: Table = toml::from_str(text).unwrap();
        t.get("shims")
            .and_then(Value::as_table)
            .cloned()
            .unwrap_or_default()
    }

    proptest! {
        #![proptest_config(prop_config(16))]

        /// Definitions imported with --replace and exported again are the same definitions,
        /// and a second project importing that export exports the same file.
        #[test]
        fn export_and_import_round_trip(defs in prop::collection::btree_map("[a-z][a-z0-9]{0,5}".prop_filter("lt's own names", |n| n != "lt"), definition(), 0..5)) {
            let mut file = Table::new();
            file.insert("shims".into(), Value::Table(defs.clone().into_iter().map(|(k, v)| (k, Value::Table(v))).collect()));
            let a = Bench::new("");
            a.p.write("in.toml", &toml::to_string(&file).unwrap());
            if !defs.is_empty() {
                a.lt(&["shims", "import", "in.toml", "--replace"]);
            }
            a.lt(&["shims", "export", "--project", "-o", "out.toml"]);
            let out = a.p.read("out.toml");
            let want: Table = defs.into_iter().map(|(k, v)| (k, Value::Table(v))).collect();
            prop_assert_eq!(shims_of(&out), want);
            let b = Bench::new("");
            b.p.write("in.toml", &out);
            if !shims_of(&out).is_empty() {
                b.lt(&["shims", "import", "in.toml", "--replace"]);
            }
            b.lt(&["shims", "export", "--project", "-o", "out.toml"]);
            prop_assert_eq!(b.p.read("out.toml"), out);
        }
    }
}

#[test]
fn a_held_alias_says_it_waits_for_allow() {
    let p = Project::utc();
    p.ok(&["shims", "add", "ci", "--kind", "ci", "--", "make", "ci"]);
    let status = p.ok(&["shims", "status"]);
    assert!(
        status.contains("held back (lt allow)")
            && status.contains("runs nothing until `lt allow`: what it runs is held back"),
        "{status}"
    );
}

/// With a `git` shim first on PATH, a run's own look at the repository goes past it: the
/// record holds the person's run alone, never one of lt's own `git` calls.
#[test]
fn lts_own_git_is_never_timed() {
    let b = Bench::new("");
    b.lt(&["shims", "add", "git"]);
    b.lt(&["shims", "install"]);
    assert!(b.shims().join("git").exists(), "the git shim is in place");
    let mut c = b.p.command(&["run", "probe", "--", "quick"]);
    c.env("PATH", b.path_with(&b.shims()));
    let o = c.output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let mut all = String::new();
    let starts = b.p.state_dir().join("runs");
    let both = std::fs::read_dir(b.p.runs_dir())
        .unwrap()
        .chain(std::fs::read_dir(&starts).into_iter().flatten());
    for e in both.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("runs-") || name.starts_with("starts-") {
            all.push_str(&std::fs::read_to_string(e.path()).unwrap());
        }
    }
    assert!(all.contains("probe"), "{all}");
    assert!(
        !all.contains("rev-parse") && !all.contains("\"kind\":\"git"),
        "{all}"
    );
}

/// A shims directory's list of what lt wrote there may be a repository's
/// (`--dir` names a directory of the project's), so its names are shims' names or the list is
/// none: `uninstall` removes nothing by `../victim`.
#[test]
fn a_list_of_shims_naming_another_file_removes_nothing() {
    let p = Project::new(Some("root = true\n[time]\nzone = \"UTC\"\n"));
    std::fs::create_dir_all(p.path().join("bin")).unwrap();
    std::fs::write(p.path().join("victim"), "precious\n").unwrap();
    std::fs::write(
        p.path().join("bin/_lt-shims.json"),
        r#"{"files": {"../victim": "x", "/etc/hosts": "x"}}"#,
    )
    .unwrap();
    let dir = p.path().join("bin").display().to_string();
    let o = p.run(&["shims", "uninstall", "--dir", &dir], None);
    assert!(p.path().join("victim").exists(), "{}", o.stderr);
    assert!(o.stderr.contains("not a shim's name"), "{}", o.stderr);
}

/// On a volume blind to case `LT` is the file `lt`, so a shim may not be named as lt in any
/// case, and two shims whose names differ only in case are refused.
#[test]
fn a_shims_name_is_checked_without_case() {
    let p = Project::new(Some("root = true\n[time]\nzone = \"UTC\"\n"));
    for (file, says) in [
        ("[shims.LT]\n", "\"LT\""),
        ("[shims.Linear-Time]\n", "\"Linear-Time\""),
        ("[shims.make]\n[shims.Make]\n", "only in case"),
    ] {
        p.write("linear-time.shims.toml", file);
        let o = p.run(&["shims", "list"], None);
        assert_ne!(o.code, 0, "{file}: {}", o.stdout);
        assert!(o.stderr.contains(says), "{file}: {}", o.stderr);
    }
}
