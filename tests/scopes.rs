// SPDX-License-Identifier: MIT OR Apache-2.0
//! Scopes: a directory tree's model, the project's, the user's from the projects shared with
//! them; the nearest asked first; and what grants waiting for `lt allow`.

mod common;

use common::Project;
use linear_time::timer::model::synth::{Truth, log};
use serde_json::Value;

const NOW: f64 = 1_930_384_800.0; // 2031-03-04 10:00 UTC
const FEATURES: &str =
    "[time]\nzone = \"UTC\"\n[timer.log]\nfeatures = [\"call\", \"since_last\"]\n";

/// A made-up log of `truth` under `sig`, run in `cwd`, ending half an hour ago.
fn made_up(p: &Project, truth: Truth, n: usize, sig: &str, cwd: &str, seed: u64) {
    let mut runs = log(truth, n, seed, 0.1);
    let shift = NOW - 1800.0 - runs.last().and_then(|r| r.t1).unwrap();
    let path = p.runs_dir().join("runs-test-machine-2031-03.jsonl");
    for r in &mut runs {
        r.t0 = r.t0.map(|t| t + shift);
        r.t1 = r.t1.map(|t| t + shift);
        r.machine = Some("test-machine".into());
        r.sig = Some(sig.into());
        r.kind = Some(sig.into());
        r.cwd = Some(cwd.into());
        (r.cores, r.memory_gb, r.load1, r.in_flight) = (None, None, None, None);
        (r.changed_lines, r.changed_files, r.dirty) = (None, None, None);
        linear_time::fsutil::append_line(&path, &serde_json::to_string(r).unwrap()).unwrap();
    }
}

fn estimate_in(p: &Project, dir: &str, call: &[&str]) -> Value {
    let mut args = vec!["estimate", "--json", "--explain", "--"];
    args.extend(call);
    let mut c = p.command(&args);
    c.current_dir(p.path().join(dir));
    let o = c.output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    serde_json::from_slice(&o.stdout).unwrap()
}

/// A project with a subtree that asks for a model of its own.
fn with_subtree() -> Project {
    let p = Project::new(Some(FEATURES));
    p.write("sub/linear-time.toml", "[timer.model]\nscope = true\n");
    made_up(&p, Truth::ColdWarm, 200, "make build", "sub", 1);
    // Of a kind the features kept here (`since_last`) tell apart, so the project's neighbours
    // answer it (lines changed are not kept here: on `Truth::Changed` they could not).
    made_up(&p, Truth::ColdWarm, 200, "make test", ".", 2);
    p
}

#[test]
fn a_subtree_asks_its_own_model_first_and_borrows_the_projects() {
    let p = with_subtree();
    let built = p.ok(&["model", "build", "--at", "sub"]);
    assert!(
        built.contains("sub's model: the model built from 200 runs"),
        "{built}"
    );
    p.ok(&["model", "build"]);
    let mut c = p.command(&["model", "status"]);
    c.current_dir(p.path().join("sub"));
    let status = String::from_utf8_lossy(&c.output().unwrap().stdout).into_owned();
    assert!(
        status.contains("sub's model: built") && status.contains("the project's model: built"),
        "{status}"
    );
    let e = estimate_in(&p, "sub", &["make", "build"]);
    assert_eq!(e["rung"], "neighbours", "{e}");
    assert_eq!(e["explain"]["scope"], "sub's", "{e}");
    assert!(
        e["basis"].as_str().unwrap().contains("from sub's model"),
        "{e}"
    );
    // A call the subtree's model never saw: the project's answers.
    let e = estimate_in(&p, "sub", &["make", "test"]);
    assert_eq!(
        e["explain"]["scope"],
        "the project's",
        "{e}\n{}",
        p.ok(&["model", "status"])
    );
    // Above the subtree, its model is not asked.
    let e = estimate_in(&p, ".", &["make", "build"]);
    assert_ne!(e["explain"]["scope"], "sub's", "{e}");
}

#[test]
fn a_subtree_model_is_built_after_a_run_when_due() {
    let p = with_subtree();
    // A file named as an older lt named it (32 bits of FNV) is left alone and not read.
    std::fs::create_dir_all(p.cache_dir()).unwrap();
    std::fs::write(
        p.cache_dir().join("neighbours-sub-0123abcd.bin"),
        b"not a model",
    )
    .unwrap();
    let mut c = p.command(&["run", "--quiet", "x", "--", "true"]);
    c.current_dir(p.path().join("sub"));
    assert!(c.status().unwrap().success());
    let names: Vec<String> = std::fs::read_dir(p.cache_dir())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names.iter().any(|n| n.starts_with("neighbours-sub-"))
            && names.iter().any(|n| n == "neighbours.bin"),
        "{names:?}"
    );
    // Named by the whole SHA-256 of its directory's path, so no two directories share one.
    assert!(
        names.iter().any(|n| n
            .strip_prefix("neighbours-sub-")
            .and_then(|r| r.strip_suffix(".bin"))
            .is_some_and(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))),
        "{names:?}"
    );
    let status = p.ok(&["model", "status"]);
    assert!(!status.contains("0123abcd"), "{status}");
}

#[test]
fn the_mistakes_are_named() {
    let p = with_subtree();
    p.write("other/linear-time.toml", "[time]\nzone = \"UTC\"\n");
    assert!(
        p.fails(&["model", "build", "--at", "other"])
            .contains("does not ask for a model of its own")
    );
    assert!(
        p.fails(&["model", "build", "--user"])
            .contains("your level asks for no model")
    );
    p.write("deep/linear-time.toml", "[timer.model]\nshare = \"user\"\n");
    let mut c = p.command(&["config"]);
    c.current_dir(p.path().join("deep"));
    let err = String::from_utf8_lossy(&c.output().unwrap().stderr).into_owned();
    assert!(err.contains("share is the project's to say"), "{err}");
    assert!(
        p.fails(&["log", "status", "--user"])
            .contains("names no record of its own")
    );
}

#[test]
fn the_users_model_reads_the_projects_shared_once_allowed() {
    let a = Project::new(Some(&format!(
        "{FEATURES}[timer.model]\nshare = \"user\"\n"
    )));
    let mut b = Project::new(Some(FEATURES));
    // One user for both projects.
    b.env.retain(|(k, _)| !k.starts_with("XDG_"));
    b.env
        .extend(a.env.iter().filter(|(k, _)| k.starts_with("XDG_")).cloned());
    // b's lt writes in a's user directories too: both are its roots.
    let root = linear_time::fsutil::TEST_ROOT;
    b.env.retain(|(k, _)| k != root);
    b.env.push((
        root.into(),
        format!("{}:{}", b.path().display(), a.path().display()),
    ));
    a.write(
        ".user-config/linear-time/config.toml",
        "[timer.model]\nscope = true\n",
    );
    made_up(&a, Truth::ColdWarm, 200, "make build", ".", 3);
    // Not yet allowed: the share is held back, and the user's model has nothing to read.
    let held = a.ok(&["config"]);
    assert!(
        held.contains("timer.model.share") || held.contains("share = \"none\""),
        "{held}"
    );
    // Nothing to build from: said, and the exit status says it too.
    let none = b.fails(&["model", "build", "--user"]);
    assert!(none.contains("the user's model: no model built"), "{none}");
    let allowed = a.ok(&["allow", "--yes"]);
    assert!(
        allowed.contains("its runs are read by your model"),
        "{allowed}"
    );
    let built = b.ok(&["model", "build", "--user"]);
    assert!(
        built.contains("the user's model: the model built from 200 runs"),
        "{built}"
    );
    // B has no runs of its own: B's estimate comes from the user's model.
    let e = estimate_in(&b, ".", &["make", "build"]);
    assert_eq!(e["explain"]["scope"], "the user's", "{e}");
    assert_eq!(e["rung"], "neighbours", "{e}");
    // Denied, it is read no more.
    a.ok(&["deny"]);
    let gone = b.fails(&["model", "build", "--user"]);
    assert!(gone.contains("no model built"), "{gone}");
}

#[test]
fn the_users_record_and_a_directorys() {
    let p = Project::new(Some(FEATURES));
    p.write(
        ".user-config/linear-time/config.toml",
        "[data]\ndir = \"../user-data\"\n",
    );
    let user = p.ok(&["log", "status", "--user"]);
    assert!(
        user.contains("user-data") && user.contains("no runs kept yet"),
        "{user}"
    );
    p.write("sub/linear-time.toml", "[time]\nzone = \"UTC\"\n");
    let dir = p.ok(&["log", "status", "--at", "sub"]);
    assert!(dir.contains(".linear-time"), "{dir}");
}
