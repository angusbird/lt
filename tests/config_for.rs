// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt config --for`: what it says of a command, and the property that what it says is what a
//! run of that command then does: whether it is timed, what it is kept as, its estimate, and
//! where it queues (its class, group and tier, which a run's start line keeps).

mod common;

use std::path::PathBuf;
use std::process::{Command, Stdio};

use common::Project;
use proptest::prelude::*;
use serde_json::Value;

/// A project with a made-up program `tool`, its shims installed, and runs of two kinds kept.
struct Bench {
    p: Project,
    bin: PathBuf,
}

impl Bench {
    fn new(config: &str, shims: &str) -> Bench {
        let p = Project::new(Some(&format!(
            "[time]\nzone = \"UTC\"\n[timer]\nmin_seconds = 0\n{config}"
        )));
        let bin = common::programs(&p.path(), &[("tool", "exit 0"), ("other", "exit 0")]);
        p.write("linear-time.shims.toml", shims);
        let b = Bench { p, bin };
        b.lt(&["allow", "--yes"]);
        if !shims.is_empty() {
            b.lt(&["shims", "install"]);
        }
        b.lt(&["add", "quick", "1"]);
        b.lt(&["add", "slow", "20"]);
        b
    }

    fn shims(&self) -> PathBuf {
        self.p.shims_dir()
    }

    fn path(&self) -> String {
        format!(
            "{}:{}:{}",
            self.shims().display(),
            self.bin.display(),
            std::env::var("PATH").unwrap()
        )
    }

    fn command(&self, program: &str, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut c = if program == "lt" {
            self.p.command(args)
        } else {
            let mut c = self.p.program(program);
            c.args(args);
            c
        };
        c.env("PATH", self.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env {
            c.env(k, v);
        }
        c
    }

    fn lt(&self, args: &[&str]) -> String {
        let o = self.command("lt", args, &[]).output().unwrap();
        assert!(
            o.status.success(),
            "lt {args:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    /// `lt config --for --json -- CMD`, read.
    fn foretold(&self, cmd: &[&str], env: &[(&str, &str)]) -> Value {
        let mut args = vec!["config", "--for", "--json", "--"];
        args.extend(cmd);
        let o = self.command("lt", &args, env).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        serde_json::from_slice(&o.stdout).unwrap()
    }

    /// The command run as a shell runs it; the start line and record it left, if any.
    fn ran(&self, cmd: &[&str], env: &[(&str, &str)]) -> (Option<Value>, Option<Value>) {
        let starts = self.p.lines("starts").len();
        let runs = self.p.lines("runs").len();
        let o = self.command(cmd[0], &cmd[1..], env).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        (
            self.p.lines("starts").get(starts).cloned(),
            self.p.lines("runs").get(runs).cloned(),
        )
    }
}

/// What a run did, against what `--for` said it would do.
fn agrees(said: &Value, start: Option<&Value>, rec: Option<&Value>) -> Result<(), String> {
    let timed = said["reached"]["timed"] == true && said["reached"]["exit"].is_null();
    if timed != start.is_some() || timed != rec.is_some() {
        return Err(format!("timed: said {timed}, ran {:?}", start.is_some()));
    }
    let (Some(start), Some(rec)) = (start, rec) else {
        return Ok(());
    };
    let kept = &said["kept"];
    let label = kept["kind"].as_str().or(kept["call"].as_str());
    for (what, ran, foretold) in [
        ("call", &rec["sig"], &kept["call"]),
        ("family", &rec["family"], &kept["family"]),
        (
            "kind",
            &rec["kind"],
            &label.map_or(Value::Null, Value::from),
        ),
        ("estimated", &rec["estimated"], &said["estimate"]["minutes"]),
    ] {
        if ran != foretold {
            return Err(format!("{what}: said {foretold}, ran {ran}"));
        }
    }
    let q = &said["queue"];
    let queued = q["queued"] == true;
    let (class, group, tier) = if queued {
        (q["class"].clone(), q["group"].clone(), q["tier"].clone())
    } else {
        (Value::Null, Value::Null, Value::Null)
    };
    let tier = if tier == "" { Value::Null } else { tier };
    for (what, ran, foretold) in [
        ("class", &start["class"], &class),
        ("group", &start["group"], &group),
        ("tier", &start["tier"], &tier),
    ] {
        if ran != foretold {
            return Err(format!("{what}: said {foretold}, ran {ran}"));
        }
    }
    Ok(())
}

#[test]
fn it_says_how_a_shimmed_call_is_reached_kept_estimated_and_queued() {
    let b = Bench::new(
        "[queue]\nenabled = true\n[queue.classes.heavy]\nkinds = [\"slow\"]\nat_once = 9\n\
         [queue.groups.agents]\ntiers = [{ priority = 2, when = { expected_over = \"5 min\" } }, { priority = 0 }]\n",
        "[shims.tool]\nkind = \"{1}\"\ngroup = \"agents\"\n",
    );
    let out = b.lt(&["config", "--for", "--", "tool", "slow"]);
    for says in [
        "the shim tool at",
        "kind = \"{1}\"",
        "timed       yes",
        "slow (the shim's kind = \"{1}\")",
        "estimate    20 min",
        "class       heavy: its kinds hold \"slow\"",
        "group       agents (the shim's group); tier 1 (expected (min) over 5), priority 2",
        "it would start at once",
    ] {
        assert!(out.contains(says), "{says:?} in:\n{out}");
    }
    let with_origin = b.lt(&["config", "--for", "--origin", "--", "tool", "slow"]);
    // The shim's kind from its file's line 2, the class's rule from the project's file.
    assert!(
        with_origin.contains("linear-time.shims.toml:2]")
            && with_origin
                .lines()
                .any(|l| l.starts_with("class") && l.contains("linear-time.toml:")),
        "{with_origin}"
    );
    let said = b.foretold(&["tool", "slow"], &[]);
    let (start, rec) = b.ran(&["tool", "slow"], &[]);
    agrees(&said, start.as_ref(), rec.as_ref()).unwrap();
    // A program no shim stands before runs as it is.
    let out = b.lt(&["config", "--for", "--", "other", "x"]);
    assert!(out.contains("timed       no: no shim of other"), "{out}");
    // `lt run` is said as `lt run` makes it.
    let out = b.lt(&[
        "config",
        "--for",
        "--",
        "lt",
        "run",
        "--queue=heavy",
        "--",
        "other",
    ]);
    assert!(
        out.contains("class       heavy: asked for by name"),
        "{out}"
    );
    assert!(
        out.contains("command     lt run --queue=heavy -- other"),
        "{out}"
    );
}

/// `--for` says what each class a run may go beside gives it, whether or not one runs now (the
/// `CARGO_BUILD_JOBS=2` a `light` run is given beside `heavy` was said only while a heavy run was
/// going).
#[test]
fn it_says_what_running_beside_a_class_gives() {
    let b = Bench::new(
        "[queue]\nenabled = true\n[queue.classes.heavy]\nkinds = [\"slow\"]\nat_once = 1\n\
         [queue.classes.light]\nkinds = [\"quick\"]\nat_once = 4\n\
         beside = { heavy = { env = { JOBS = \"2\", THREADS = \"2\" } }, odd = {} }\n\
         [queue.classes.odd]\nkinds = [\"odd\"]\nbeside = {}\n",
        "",
    );
    let cmd = |kind: &'static str| ["config", "--for", "--", "lt", "run", kind, "--", "other"];
    let out = b.lt(&cmd("quick"));
    assert!(
        out.contains("beside      runs beside heavy (given JOBS=2, THREADS=2); odd alone"),
        "{out}"
    );
    let with_origin = b.lt(&[
        "config", "--for", "--origin", "--", "lt", "run", "quick", "--", "other",
    ]);
    assert!(
        with_origin
            .lines()
            .any(|l| l.starts_with("beside") && l.contains("linear-time.toml:")),
        "{with_origin}"
    );
    let said = b.foretold(&["lt", "run", "quick", "--", "other"], &[]);
    assert_eq!(said["queue"]["beside"]["heavy"]["JOBS"], "2", "{said}");
    assert!(
        said["queue"]["beside"]["odd"]
            .as_object()
            .is_some_and(serde_json::Map::is_empty)
    );
    let out = b.lt(&cmd("slow"));
    assert!(
        out.contains("beside      runs beside any class, given nothing"),
        "{out}"
    );
    assert!(
        b.foretold(&["lt", "run", "slow", "--", "other"], &[])["queue"]
            .get("beside")
            .is_none()
    );
    let out = b.lt(&cmd("odd"));
    assert!(
        out.contains("beside      runs beside no other class"),
        "{out}"
    );
}

#[test]
fn what_trust_holds_back_is_said_as_held_back() {
    let b = Bench::new("", "[shims.tool]\n");
    b.p.write(
        "sub/linear-time.toml",
        "[queue]\nenabled = true\n[queue.groups.g]\nexempt = true\n",
    );
    b.p.write(
        "sub/linear-time.shims.toml",
        "[shims.tool]\nruns = [\"other\"]\n",
    );
    let mut c = b.command("lt", &["config", "--for", "--", "tool"], &[]);
    c.current_dir(b.p.path().join("sub"));
    let out = String::from_utf8_lossy(&c.output().unwrap().stdout).into_owned();
    assert!(
        out.contains("timed       no: what it runs (runs, real or stamp) is set in")
            && out.contains("lt allow"),
        "{out}"
    );
    // `--at` looks from there without going there.
    let out = b.lt(&["config", "--for", "--at", "sub", "--", "tool"]);
    assert!(out.contains("not yet allowed"), "{out}");
}

#[test]
fn a_placeholder_that_cannot_be_filled_runs_nothing_and_is_said() {
    let b = Bench::new("", "[shims.tool]\nstamp = \"strict\"\n");
    let out = b.lt(&["config", "--for", "--", "tool", "{{took nothing}}"]);
    assert!(out.contains("runs        nothing: a placeholder"), "{out}");
}

/// A configuration and a shim made up from a few choices, and a call of the shim.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)] // a made-up case: each is one choice
struct Case {
    enabled: bool,
    heavy_kinds: bool,
    heavy_calls: bool,
    light_under: Option<u32>,
    tiers: bool,
    shim_kind: bool,
    shim_group: Option<&'static str>,
    shim_queue: Option<&'static str>,
    only: bool,
    env_group: Option<&'static str>,
    args: Vec<&'static str>,
}

fn case() -> impl Strategy<Value = Case> {
    (
        (
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
            prop::option::of(1u32..30),
            any::<bool>(),
        ),
        (
            any::<bool>(),
            prop::option::of(prop::sample::select(vec!["agents", "other"])),
            prop::option::of(prop::sample::select(vec![
                "true",
                "false",
                "\"heavy\"",
                "\"light\"",
            ])),
            any::<bool>(),
            prop::option::of(prop::sample::select(vec!["agents", "solo"])),
        ),
        prop::collection::vec(
            prop::sample::select(vec!["slow", "quick", "build", "test", "--x"]),
            0..3,
        ),
    )
        .prop_map(
            |(
                (enabled, heavy_kinds, heavy_calls, light_under, tiers),
                (shim_kind, shim_group, shim_queue, only, env_group),
                args,
            )| Case {
                enabled,
                heavy_kinds,
                heavy_calls,
                light_under,
                tiers,
                shim_kind,
                shim_group,
                shim_queue,
                only,
                env_group,
                args,
            },
        )
}

impl Case {
    fn config(&self) -> String {
        let mut c = format!("[queue]\nenabled = {}\nsay = \"none\"\n", self.enabled);
        c.push_str("[queue.classes.heavy]\nat_once = 50\n");
        if self.heavy_kinds {
            c.push_str("kinds = [\"slow\"]\n");
        }
        if self.heavy_calls {
            c.push_str("calls = [\"tool build\"]\n");
        }
        c.push_str("[queue.classes.light]\nat_once = 50\n");
        if let Some(u) = self.light_under {
            c.push_str(&format!("when = {{ expected_under = \"{u} min\" }}\n"));
        }
        if self.tiers {
            c.push_str(
                "[queue.groups.agents]\ntiers = [{ priority = 3, when = { expected_over = \"10 min\" } }, \
                 { priority = 1, when = { expected_under = \"2 min\" } }]\n",
            );
        }
        c
    }

    fn shims(&self) -> String {
        let mut s = String::from("[shims.tool]\n");
        if self.shim_kind {
            s.push_str("kind = \"{1}\"\n");
        }
        if let Some(g) = self.shim_group {
            s.push_str(&format!("group = \"{g}\"\n"));
        }
        if let Some(q) = self.shim_queue {
            s.push_str(&format!("queue = {q}\n"));
        }
        if self.only {
            s.push_str("only = [\"slow\", \"build\"]\n");
        }
        s
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(
        std::env::var("PROPTEST_CASES").ok().and_then(|s| s.parse().ok()).unwrap_or(12)
    ))]

    /// For any configuration and shim made of these choices and any call, what `--for` says is
    /// what the run then does.
    #[test]
    fn what_it_says_is_what_a_run_then_does(c in case()) {
        let b = Bench::new(&c.config(), &c.shims());
        let mut cmd = vec!["tool"];
        cmd.extend(c.args.iter().copied());
        let env: Vec<(&str, &str)> = c.env_group.iter().map(|g| ("LINEAR_TIME_GROUP", *g)).collect();
        // Twice, so the second has the first's run in the record to estimate by.
        for _ in 0..2 {
            let said = b.foretold(&cmd, &env);
            let (start, rec) = b.ran(&cmd, &env);
            if let Err(e) = agrees(&said, start.as_ref(), rec.as_ref()) {
                return Err(TestCaseError::fail(format!("{e}\n{c:?}\n{said:#}")));
            }
        }
    }
}

/// Under a configuration that cannot be read, `lt run` runs the command untimed and says
/// why; `--for` says the same, and does not fail.
#[test]
fn a_broken_configuration_is_said_as_the_run_meets_it() {
    let p = Project::new(Some("[time\n"));
    let said = p.ok(&[
        "config", "--for", "--", "lt", "run", "k", "--", "echo", "hi",
    ]);
    assert!(said.contains("would run untimed, because"), "{said}");
    let o = p.run(&["run", "k", "--", "echo", "hi"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stderr.contains("not timed"), "{}", o.stderr);
    assert!(o.stdout.contains("hi"), "{}", o.stdout);
}

/// With `--origin`, a run that names a kind (always kept) shows no origin of
/// `min_seconds` on its record line: that key has no bearing on it. (Line 5: the harness writes
/// `root = true` first.)
#[test]
fn an_origin_without_bearing_is_not_shown() {
    let p = Project::new(Some("[time]\nzone = \"UTC\"\n[timer]\nmin_seconds = 30\n"));
    let said = p.ok(&[
        "config", "--for", "--origin", "--", "lt", "run", "k", "--", "true",
    ]);
    let record = said
        .lines()
        .find(|l| l.starts_with("record"))
        .unwrap_or_default();
    assert!(record.contains("always"), "{said}");
    assert!(!record.contains("linear-time.toml:5"), "{record}");
    // Without a kind, the key decides whether it is kept, and its origin is shown.
    let said = p.ok(&[
        "config", "--for", "--origin", "--", "lt", "run", "--", "true",
    ]);
    let record = said
        .lines()
        .find(|l| l.starts_with("record"))
        .unwrap_or_default();
    assert!(record.contains("linear-time.toml:5"), "{record}");
}
