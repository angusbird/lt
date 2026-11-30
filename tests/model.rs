// SPDX-License-Identifier: MIT OR Apache-2.0
//! The model of estimates through `lt`: built from a made-up log, the ladder's rungs, the
//! gate's table, `--explain`, and the rebuild after a run.

mod common;

use common::Project;
use linear_time::timer::model::synth::{Truth, log};
use serde_json::Value;

const NOW: f64 = 1_930_384_800.0; // the tests' clock: 2031-03-04 10:00 UTC

/// A made-up log of `truth` ending half an hour before now, kept as `lt run` keeps runs, with
/// only the call and the time since the last run recorded (the features the project keeps).
fn made_up(p: &Project, truth: Truth, n: usize, sig: &str) {
    let mut runs = log(truth, n, 7, 0.1);
    let shift = NOW - 1800.0 - runs.last().and_then(|r| r.t1).unwrap();
    let path = p.runs_dir().join("runs-test-machine-2031-03.jsonl");
    for r in &mut runs {
        r.t0 = r.t0.map(|t| t + shift);
        r.t1 = r.t1.map(|t| t + shift);
        r.machine = Some("test-machine".into());
        r.sig = Some(sig.into());
        r.kind = Some(sig.into());
        r.cwd = Some(".".into());
        (r.cores, r.memory_gb, r.load1, r.in_flight) = (None, None, None, None);
        (r.changed_lines, r.changed_files, r.dirty) = (None, None, None);
        let line = serde_json::to_string(r).unwrap();
        linear_time::fsutil::append_line(&path, &line).unwrap();
    }
}

const CONFIG: &str = "[time]\nzone = \"UTC\"\n[timer.log]\nfeatures = [\"call\", \"since_last\"]\n";

fn estimate(p: &Project, args: &[&str]) -> Value {
    let mut a = vec!["estimate", "--json", "--explain"];
    a.extend(args);
    serde_json::from_str(&p.ok(&a)).unwrap()
}

#[test]
fn built_from_the_log_the_neighbours_answer_where_the_gate_lets_them() {
    let p = Project::new(Some(CONFIG));
    made_up(&p, Truth::ColdWarm, 300, "make build");
    assert!(p.ok(&["model", "status"]).contains("no model built here"));
    let built = p.ok(&["model", "build"]);
    assert!(built.contains("the model built from 300 runs"), "{built}");
    let status = p.ok(&["model", "status"]);
    assert!(
        status.contains("| make build | 300 |") && status.contains("| neighbours |"),
        "{status}"
    );
    // The last run was half an hour ago: a warm build, about eight minutes. The tree's median
    // sits on the warm hump too (its average once took the cold runs in), so the two agree
    // here; the neighbours answer because the gate found them nearer over the replay.
    let e = estimate(&p, &["--", "make", "build"]);
    assert_eq!(e["rung"], "neighbours", "{e}");
    let m = e["minutes"].as_f64().unwrap();
    assert!((6.0..=11.0).contains(&m), "{e}");
    let tree = e["explain"]["tree"].as_f64().unwrap();
    assert!((6.0..=14.0).contains(&tree), "the tree's {tree}");
    let used = e["explain"]["neighbours"].as_array().unwrap();
    assert_eq!(used.len(), 9);
    assert!(e["low"].as_f64().unwrap() <= m && m <= e["high"].as_f64().unwrap());
    let words = p.ok(&["estimate", "--explain", "--", "make", "build"]);
    for part in [
        "answered by: neighbours",
        "the gate, over",
        "cluster:",
        "- ended",
    ] {
        assert!(words.contains(part), "{part}: {words}");
    }
    // The stamps read the same ladder.
    let stamped = p.run(&["stamp", "-"], Some("{{estimate make build | min}}"));
    assert_eq!(
        stamped.stdout.trim(),
        format!("{m:.0}"),
        "{}",
        stamped.stderr
    );
    // The backtest shows the gate's replay.
    let bt = p.ok(&["backtest"]);
    assert!(
        bt.contains("The gate's replay") && bt.contains("| make build |"),
        "{bt}"
    );
}

#[test]
fn the_tree_answers_where_it_is_fixed_or_the_family_is_unknown() {
    let p = Project::new(Some(&format!("{CONFIG}[timer.model]\nuse = \"tree\"\n")));
    made_up(&p, Truth::ColdWarm, 300, "make build");
    p.ok(&["model", "build"]);
    let e = estimate(&p, &["--", "make", "build"]);
    assert_eq!(e["rung"], "tree");
    assert!(
        e["explain"]["why"]
            .as_str()
            .unwrap()
            .contains("use = \"tree\""),
        "{e}"
    );
    assert!(p.ok(&["model", "status"]).contains("tree (fixed)"));
    let p = Project::new(Some(CONFIG));
    made_up(&p, Truth::ColdWarm, 300, "make build");
    p.ok(&["model", "build"]);
    let e = estimate(&p, &["--", "make", "other"]);
    assert_eq!(e["rung"], "tree", "{e}");
    assert!(
        e["explain"]["why"]
            .as_str()
            .unwrap()
            .contains("no runs of this family"),
        "{e}"
    );
    assert!(p.ok(&["model", "drop"]).contains("dropped"));
    assert!(p.ok(&["model", "status"]).contains("no model built here"));
    // An idle estimate builds it again, since it is due and quick.
    assert_eq!(estimate(&p, &["--", "make", "build"])["rung"], "neighbours");
}

/// The gate scores the tree and the neighbours, the two that can answer; no blended score
/// is said, since no rung answers from one.
#[test]
fn the_gate_says_only_what_can_answer() {
    let p = Project::new(Some(CONFIG));
    made_up(&p, Truth::ColdWarm, 300, "make build");
    p.ok(&["model", "build"]);
    let status = p.ok(&["model", "status"]);
    assert!(!status.contains("Blended"), "{status}");
    let e = p.ok(&["estimate", "--explain", "--", "make", "build"]);
    assert!(e.contains("the gate") && !e.contains("blended"), "{e}");
}

#[test]
fn noise_keeps_the_tree() {
    let p = Project::new(Some(CONFIG));
    made_up(&p, Truth::Noise, 300, "make build");
    p.ok(&["model", "build"]);
    assert!(p.ok(&["model", "status"]).contains("| tree |"));
    assert_eq!(estimate(&p, &["--", "make", "build"])["rung"], "tree");
}

#[test]
fn too_few_runs_and_a_run_kept_builds_it_when_due() {
    // A budget no load can pass, so what is tested is the rule (due, and enough runs), not how
    // fast this machine builds now; the budget's own refusal is tested at 0.
    let p = Project::new(Some(&format!(
        "{CONFIG}[timer.model]\nrebuild_budget_ms = 600000\n"
    )));
    made_up(&p, Truth::ColdWarm, 20, "make build");
    // Too few to build from: said, and the exit status says so (2).
    assert!(p.fails(&["model", "build"]).contains("no model built"));
    let e = estimate(&p, &["--", "make", "build"]);
    assert_eq!(e["rung"], "tree");
    assert!(
        e["explain"]["why"].as_str().unwrap().contains("no model"),
        "{e}"
    );
    made_up(&p, Truth::ColdWarm, 40, "make build");
    let ran = p.run(&["run", "--quiet", "x", "--", "true"], None);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    // What the run and the model's status said, where it was not built, to see why.
    let built = p.cache_dir().join(linear_time::timer::model::FILE).exists();
    assert!(
        built,
        "built after the run; the run said {:?}; the model's status: {}",
        ran.stderr,
        p.run(&["model", "status"], None).stdout
    );
    // The made-up sixty, read from their own family's row: the run of `x` is counted too
    // where it took 0.001 min or more (its minutes are kept to three places), which a loaded
    // machine makes of `true`, so the total is not what is asked.
    let status = p.ok(&["model", "status"]);
    assert!(status.contains("| make build | 60 |"), "{status}");
}

/// The budget refuses a rebuild expected to take longer than it: at 0, none is made after a
/// run, though one is due.
#[test]
fn a_rebuild_past_the_budget_waits() {
    let p = Project::new(Some(&format!(
        "{CONFIG}[timer.model]\nrebuild_budget_ms = 0\n"
    )));
    made_up(&p, Truth::ColdWarm, 60, "make build");
    p.ok(&["run", "--quiet", "x", "--", "true"]);
    assert!(
        !p.cache_dir().join(linear_time::timer::model::FILE).exists(),
        "not built: past the budget"
    );
    p.ok(&["model", "build"]);
    assert!(p.cache_dir().join(linear_time::timer::model::FILE).exists());
}

mod props {
    use super::common::{Project, prop_config};
    use super::{CONFIG, made_up};
    use linear_time::timer::model::synth::{ALL, Truth};
    use proptest::prelude::*;
    use serde_json::Value;

    proptest! {
        #![proptest_config(prop_config(6))]

        /// The ladder never answers nothing where the tree alone would have answered, and
        /// answers nothing only where the tree would not: for any log and any call asked of it.
        #[test]
        fn the_ladder_answers_wherever_the_tree_would(
            t in prop::sample::select(ALL.to_vec()),
            n in 50..200usize,
            asked in prop::sample::select(vec!["make build", "make other", "make", "cargo test"]),
        ) {
            let both = [
                Project::new(Some(CONFIG)),
                Project::new(Some(&format!("{CONFIG}[timer.model]\nuse = \"tree\"\n"))),
            ];
            for p in &both {
                made_up(p, t, n, "make build");
                if t == Truth::Drift {
                    made_up(p, Truth::ColdWarm, n / 2, "make other");
                }
                p.ok(&["model", "build"]);
            }
            let mut args = vec!["estimate", "--json", "--"];
            args.extend(asked.split(' '));
            let best: Value = serde_json::from_str(&both[0].ok(&args)).unwrap();
            let tree: Value = serde_json::from_str(&both[1].ok(&args)).unwrap();
            prop_assert_eq!(best.is_null(), tree.is_null(), "best {}, tree {}", best, tree);
        }
    }
}

/// The model is made again when a record's file changes, even where its size does not
/// (an edit in place, a checkout of another version): it is keyed on each file's size and
/// modification time.
#[test]
fn a_record_changed_in_place_makes_the_model_again() {
    let p = Project::utc();
    for m in ["10", "11", "12", "13"] {
        p.ok(&["add", "deploy", m]);
    }
    let before = p.ok(&["estimate", "deploy"]);
    assert!(before.contains("min"), "{before}");
    let path = p.runs_dir().join("runs-test-machine-2031-03.jsonl");
    let text = std::fs::read_to_string(&path).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    // The same bytes but the kind: another kind's runs now, of the same size.
    std::fs::write(&path, text.replace("\"deploy\"", "\"deplox\"")).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), text.len() as u64);
    let after = p.run(&["estimate", "deploy"], None);
    assert_ne!(after.stdout, before, "{}", after.stderr);
}

/// A record whose runs ended well but carry no end time (`t1`),
/// as an older timer's lines do, is not learned from, and every message that says the model is
/// not built says how many runs it counted, how many it passed over, and why.
#[test]
fn runs_with_no_end_time_are_counted_as_passed_over_and_said() {
    let p = Project::new(Some(CONFIG));
    let path = p.runs_dir().join("runs-test-machine-2031-03.jsonl");
    for i in 0..45 {
        let old = serde_json::json!({"kind": "build", "minutes": 5.0 + f64::from(i % 3), "exit": 0,
            "start": "2031-03-01T10:00", "machine": "test-machine"});
        linear_time::fsutil::append_line(&path, &old.to_string()).unwrap();
    }
    for _ in 0..3 {
        p.made_up(common::MadeUp::kind("build", 6.0));
    }
    let said = "3 runs that ended well can be learned from; 45 more ended well and were passed \
                over: they have no end time (`t1`), as lines of an older shape have";
    let o = p.run(&["model", "build"], None);
    assert_eq!(o.code, 2, "{}", o.stdout);
    assert!(
        o.stderr.contains("no model built: ")
            && o.stderr.contains(said)
            && o.stderr.contains("fewer than 40"),
        "{}",
        o.stderr
    );
    let status = p.ok(&["model", "status"]);
    assert!(status.contains(said), "{status}");
    let back = p.ok(&["backtest"]);
    assert!(
        back.contains(said) && back.contains("so none are tried"),
        "{back}"
    );
    // The tree still reads them all.
    assert!(back.contains("over 47 runs it could estimate"), "{back}");
    // Where every run has its end time, nothing is said of runs passed over.
    let q = Project::new(Some(CONFIG));
    q.made_up(common::MadeUp::kind("build", 6.0));
    let o = q.run(&["model", "build"], None);
    assert!(
        o.stderr
            .contains("1 run that ended well can be learned from")
            && !o.stderr.contains("passed over"),
        "{}",
        o.stderr
    );
}
