// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the integration tests share: a made-up project in a temporary directory, `lt` run in
//! it as a person runs it, with the clock stood still, and runs that never happened.
#![allow(dead_code)] // each test file uses its own part of this

#[cfg(feature = "issues")]
pub mod suite;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

pub const NOW: &str = "2031-03-04T10:00:00Z";

pub struct Project {
    pub dir: tempfile::TempDir,
    pub env: Vec<(String, String)>,
}

pub struct Out {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Project {
    /// A project whose configuration is `config` (none at all where it is None).
    pub fn new(config: Option<&str>) -> Project {
        Project::new_in(&std::env::temp_dir(), config)
    }

    /// As `new`, its directory made in `parent`.
    pub fn new_in(parent: &Path, config: Option<&str>) -> Project {
        let dir = tempfile::Builder::new()
            .prefix("lt-test-")
            .tempdir_in(parent)
            .expect("a temporary directory");
        // Every project a test makes is a root, so no file above the test's directory is
        // read as a level, whatever TMPDIR is under; a test that wants it otherwise says `root`
        // itself. (A debug lt's walk also stops at the test's root.)
        if let Some(c) = config {
            let says_root = toml::from_str::<toml::Table>(c).is_ok_and(|t| t.contains_key("root"));
            let text = if says_root {
                c.to_string()
            } else {
                format!("root = true\n{c}")
            };
            std::fs::write(dir.path().join("linear-time.toml"), text)
                .expect("the configuration written");
        }
        // The user's level and state are the test's own, never the person's running it.
        // Canonical, as lt resolves the root: so a path lt prints is the path a test expects.
        let base = dir.path().canonicalize().expect("the directory is there");
        let own = |d: &str| base.join(d).display().to_string();
        let env = vec![
            ("LINEAR_TIME_TEST_NOW".to_string(), NOW.to_string()),
            // Every write of a test's lt inside the test's own directory: a debug build
            // refuses the rest.
            (
                linear_time::fsutil::TEST_ROOT.to_string(),
                base.display().to_string(),
            ),
            (
                "LINEAR_TIME_MACHINE".to_string(),
                "test-machine".to_string(),
            ),
            ("XDG_CONFIG_HOME".to_string(), own(".user-config")),
            ("XDG_STATE_HOME".to_string(), own(".user-state")),
            ("XDG_DATA_HOME".to_string(), own(".user-data")),
            ("XDG_CACHE_HOME".to_string(), own(".user-cache")),
            // The real home out of reach of every lt a test starts.
            ("HOME".to_string(), own(".home")),
        ];
        Project { dir, env }
    }

    /// The key of this checkout's directories in the user's state and caches.
    fn key_name(&self) -> String {
        self.state_dir()
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The user's own directory for this checkout: its copies, its shims, its start lines.
    pub fn state_dir(&self) -> PathBuf {
        linear_time::state::project_dir_in(&self.path().join(".user-state"), &self.path())
    }

    /// The user's caches for this checkout: the models.
    pub fn cache_dir(&self) -> PathBuf {
        let state = self.state_dir();
        self.path()
            .join(".user-cache/linear-time/projects")
            .join(state.file_name().expect("a key"))
    }

    /// Where a tracker's copy is kept.
    pub fn copy_dir(&self, tracker: &str) -> PathBuf {
        self.state_dir().join("issues").join(tracker)
    }

    /// The project's installed shims.
    pub fn shims_dir(&self) -> PathBuf {
        self.state_dir().join("shims")
    }

    pub fn utc() -> Project {
        Project::new(Some("[time]\nzone = \"UTC\"\n"))
    }

    pub fn path(&self) -> PathBuf {
        self.dir
            .path()
            .canonicalize()
            .expect("the directory is there")
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut c = self.program(env!("CARGO_BIN_EXE_lt"));
        c.args(args);
        c
    }

    /// A program started in this project as `sandboxed` starts it, with the project's own
    /// environment.
    pub fn program(&self, program: impl AsRef<OsStr>) -> Command {
        let mut c = sandboxed(program, &self.env);
        c.current_dir(self.path());
        c
    }

    /// `lt` with these arguments and, where given, this standard input.
    pub fn run(&self, args: &[&str], input: Option<&str>) -> Out {
        self.run_at(&self.path(), args, input)
    }

    /// As `run`, in another directory (a checkout of its own inside the test's directory).
    pub fn run_at(&self, dir: &Path, args: &[&str], input: Option<&str>) -> Out {
        let mut c = self.command(args);
        c.current_dir(dir);
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
        c.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child = c.spawn().expect("lt runs");
        if let Some(text) = input {
            use std::io::Write;
            child
                .stdin
                .take()
                .expect("piped")
                .write_all(text.as_bytes())
                .expect("input written");
        }
        let o: Output = child.wait_with_output().expect("lt ends");
        Out {
            code: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    /// `lt`, which must succeed; its standard output.
    pub fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args, None);
        assert_eq!(o.code, 0, "lt {args:?} failed:\n{}\n{}", o.stdout, o.stderr);
        o.stdout
    }

    /// `lt`, which must fail; its standard error.
    pub fn fails(&self, args: &[&str]) -> String {
        let o = self.run(args, None);
        assert_ne!(o.code, 0, "lt {args:?} succeeded:\n{}", o.stdout);
        o.stderr
    }

    pub fn runs_dir(&self) -> PathBuf {
        self.path().join(".linear-time").join("runs")
    }

    /// Every line kept in the files of runs (or of starts) of the record, passing over a blank
    /// line as lt's readers do (several writers at once may leave one); any other line
    /// that is not whole JSON fails the test.
    pub fn lines(&self, prefix: &str) -> Vec<serde_json::Value> {
        let mut out = vec![];
        // The record's runs are the project's; the start lines of runs in flight the user's.
        let from = if prefix == "starts" {
            self.state_dir().join("runs")
        } else {
            self.runs_dir()
        };
        let Ok(dir) = std::fs::read_dir(from) else {
            return out;
        };
        let mut paths: Vec<PathBuf> = dir.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            if name.starts_with(&format!("{prefix}-")) {
                for l in std::fs::read_to_string(&p)
                    .unwrap()
                    .lines()
                    .filter(|l| !l.is_empty())
                {
                    out.push(
                        serde_json::from_str(l)
                            .unwrap_or_else(|e| panic!("a torn line in {name}: {e}: {l}")),
                    );
                }
            }
        }
        out
    }

    /// A run that never happened, kept as `lt run` keeps one.
    pub fn made_up(&self, r: MadeUp) {
        let sig = r.sig.map(|s| {
            let words: Vec<String> = s.split(' ').map(String::from).collect();
            linear_time::timer::signature(&words, &self.path(), None).0
        });
        let t1 = r.t1.unwrap_or(1_930_384_800.0); // 2031-03-04 10:00 UTC
        let rec = serde_json::json!({"id": format!("made-{}", linear_time::fsutil::unique()), "kind": r.kind.map(String::from).or(sig.clone()),
            "sig": sig, "minutes": r.minutes, "exit": r.exit, "estimated": r.estimated, "units": r.units,
            "t0": t1 - r.minutes * 60.0, "t1": t1, "machine": r.machine});
        let path = self
            .runs_dir()
            .join(format!("runs-{}-2031-03.jsonl", r.machine));
        linear_time::fsutil::append_line(&path, &rec.to_string()).unwrap();
    }

    pub fn write(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.path().join(rel);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(&p, text).unwrap();
        p
    }

    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path().join(rel)).unwrap()
    }
}

/// The user's directories: every one a test gives its own, so nothing a test starts reaches
/// the real ones of the person running the tests.
pub const USER_DIRS: [&str; 5] = [
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
];

/// A directory outside any project, for a test that runs lt where no project is to be found:
/// a temporary directory, and the value of `LINEAR_TIME_TEST_ROOT` that makes it one more of the
/// test's roots beside those `env` names, so a debug lt's search for a project stops there.
/// A temporary directory alone is not outside every project: `TMPDIR` may be inside one (a
/// person's may be inside a project of theirs; `ci/hostile-env.sh` puts it inside a decoy
/// project on purpose), and lt would find that project and its record.
pub fn outside_any_project(env: &[(String, String)]) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let own = env
        .iter()
        .find(|(k, _)| k == linear_time::fsutil::TEST_ROOT)
        .map(|(_, v)| v.clone())
        .expect("the test's own root");
    let mut roots: Vec<PathBuf> = std::env::split_paths(&own).collect();
    roots.push(dir.path().canonicalize().expect("the directory is there"));
    let roots = std::env::join_paths(roots)
        .expect("roots joined")
        .to_string_lossy()
        .into_owned();
    (dir, roots)
}

/// The one way a test starts `lt`, a shim, or anything that may start either (a shell,
/// `script`): every `LINEAR_TIME*` the person running the tests has set (a
/// configuration of theirs, a zone, shims off, a group) is taken away, and `env` put in its
/// place, which must give every one of `USER_DIRS` (a `Project`'s does), so no test reads or
/// writes a real configuration, record, queue, copy or cache. `tests/guard.rs` fails on a
/// `Command::new` in `tests/` anywhere but here, but for the few programs on its list that
/// start neither. A test sets what it means to after this (`LINEAR_TIME_GROUP`, `PATH`).
pub fn sandboxed(program: impl AsRef<OsStr>, env: &[(String, String)]) -> Command {
    for d in USER_DIRS {
        assert!(
            env.iter().any(|(k, _)| k == d),
            "a sandboxed command is given its own {d}"
        );
    }
    let mut c = Command::new(program);
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("LINEAR_TIME") {
            c.env_remove(k);
        }
    }
    // lt's own git (the commit a run is kept with, a checkout's top) is the test's too.
    git_alone(&mut c);
    for (k, v) in env {
        c.env(k, v);
    }
    c
}

/// Git as a test runs it: in `dir`, with every `GIT_*` the person's environment holds
/// taken away (a hook exports `GIT_DIR`, `GIT_WORK_TREE` and `GIT_INDEX_FILE`, so a test run
/// from one would commit into the person's repository), no global or system configuration
/// (hooks, signing, templates), and `dir` as its home. A test sets the author and committer
/// after this where it commits.
pub fn git(dir: &Path) -> Command {
    let mut c = Command::new("git");
    git_alone(&mut c);
    c.current_dir(dir).env("HOME", dir);
    c
}

/// A command's git kept from the person's: every `GIT_*` taken away, and neither the global
/// nor the system configuration read.
fn git_alone(c: &mut Command) {
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("GIT_") {
            c.env_remove(k);
        }
    }
    c.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
}

#[derive(Clone, Copy)]
pub struct MadeUp {
    pub kind: Option<&'static str>,
    pub sig: Option<&'static str>,
    pub minutes: f64,
    pub exit: i32,
    pub estimated: Option<f64>,
    pub units: Option<f64>,
    pub machine: &'static str,
    pub t1: Option<f64>,
}

impl MadeUp {
    pub fn kind(kind: &'static str, minutes: f64) -> MadeUp {
        MadeUp {
            kind: Some(kind),
            sig: None,
            minutes,
            exit: 0,
            estimated: None,
            units: None,
            machine: "test-machine",
            t1: None,
        }
    }
    pub fn call(sig: &'static str, minutes: f64) -> MadeUp {
        MadeUp {
            kind: None,
            sig: Some(sig),
            ..MadeUp::kind("x", minutes)
        }
    }
}

thread_local! {
    /// Where the property being run on this thread keeps its failing cases.
    static KEPT_IN: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
}

/// Property tests' settings: `cases` in `cargo test`, or `PROPTEST_CASES` where set. A failing
/// case's seed is kept in `proptest-regressions/tests/<the calling file>.txt`, committed, so it
/// is run first at every later `cargo test`; `prop_failed` prints it.
#[track_caller]
pub fn prop_config(cases: u32) -> proptest::test_runner::Config {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(cases);
    let file = std::panic::Location::caller().file();
    let kept: &'static str = Box::leak(
        format!(
            "proptest-regressions/{}.txt",
            file.strip_suffix(".rs").unwrap_or(file)
        )
        .into_boxed_str(),
    );
    KEPT_IN.with(|k| k.set(kept));
    proptest::test_runner::Config {
        failure_persistence: Some(Box::new(
            proptest::test_runner::FileFailurePersistence::Direct(kept),
        )),
        ..proptest::test_runner::Config::with_cases(cases)
    }
}

/// A property's failure, said with the seed its case is kept under, so it can be run again.
#[allow(clippy::needless_pass_by_value)] // `unwrap_or_else` hands it the error by value
pub fn prop_failed<T: std::fmt::Debug>(e: proptest::test_runner::TestError<T>) {
    let kept = KEPT_IN.with(std::cell::Cell::get);
    let seed = std::fs::read_to_string(kept)
        .ok()
        .and_then(|t| {
            t.lines()
                .rev()
                .find(|l| l.starts_with("cc "))
                .map(|l| l.split(" #").next().unwrap_or(l).to_string())
        })
        .unwrap_or_else(|| "(none kept)".into());
    panic!(
        "{e}\nits seed is kept in {kept} as `{seed}`: commit that file, and every later `cargo test` runs the case first"
    );
}

/// A directory holding small programs, for PATH.
pub fn programs(dir: &Path, programs: &[(&str, &str)]) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for (name, script) in programs {
        let p = bin.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

/// A test that left anything of lt's in the real home fails: its state, its caches and its
/// trust store are looked through for this project's directory once the test is done.
impl Drop for Project {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return;
        };
        let mine = self.dir.path().canonicalize().unwrap_or_default();
        let mine = mine.to_string_lossy().into_owned();
        let named = |text: &str| !mine.is_empty() && text.contains(mine.as_str());
        let mut left = vec![];
        for base in [
            ".local/state/linear-time/projects",
            ".cache/linear-time/projects",
        ] {
            for e in std::fs::read_dir(home.join(base))
                .into_iter()
                .flatten()
                .flatten()
            {
                let rec =
                    std::fs::read_to_string(e.path().join("project.json")).unwrap_or_default();
                if named(&rec) || e.file_name().to_string_lossy().contains(&*self.key_name()) {
                    left.push(e.path().display().to_string());
                }
            }
        }
        let trust = home.join(".local/state/linear-time/trust.json");
        if named(&std::fs::read_to_string(&trust).unwrap_or_default()) {
            left.push(trust.display().to_string());
        }
        assert!(
            left.is_empty(),
            "the test wrote in the real home (run lt with the Project's env): {left:?}"
        );
    }
}
