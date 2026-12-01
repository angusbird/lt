/// The condition for answering by the median: the tree's moving average against the weighted
/// median of a node's newest runs, on the sweep's made-up logs, drift among them, each run
/// predicted from those before. Prints the table; asserts nothing (a measure, not a test).
/// `cargo test --lib median_against_the_average -- --ignored --nocapture`.
#[test]
#[ignore = "a measure"]
fn median_against_the_average() {
    use crate::timer::model::synth;
    let hows = [Answer::Average, Answer::Median, Answer::MedianNoBias];
    println!(
        "| Log | Spread | Runs scored | Average (middle / worst tenth) | Median | Median, no correction |"
    );
    println!("|---|---|---|---|---|---|");
    for truth in synth::ALL {
        for spread in [0.1, 0.3] {
            let mut errs: Vec<Vec<f64>> = vec![vec![]; hows.len()];
            for seed in 0..16 {
                let runs = synth::log(truth, 200, seed, spread);
                // Each way of answering on a tree of its own, each run keeping the estimate
                // that way gave it (`estimated`), as `lt run` keeps it: so the correction for
                // how estimates fell acts as it does on a real record.
                for (k, how) in hows.iter().enumerate() {
                    let mut model = Model::default();
                    for (i, r) in runs.iter().enumerate() {
                        let mut r = r.clone();
                        let minutes = r.minutes.unwrap_or(0.0);
                        let tokens: Option<Vec<String>> = r
                            .sig
                            .as_ref()
                            .map(|s| s.split(' ').map(String::from).collect());
                        let e = tree_estimate_by(
                            &mut model,
                            &r.history(),
                            r.named_kind(),
                            r.units,
                            tokens.as_deref(),
                            *how,
                        );
                        if let Some(e) = &e
                            && i >= 5
                            && minutes > 0.0
                            && r.exit == Some(0)
                        {
                            errs[k].push((e.minutes - minutes).abs() / minutes);
                        }
                        r.estimated = e.map(|e| e.minutes);
                        taken(&mut model, &r);
                    }
                }
            }
            let cell = |v: &mut Vec<f64>| {
                v.sort_by(f64::total_cmp);
                let at = |q: f64| v[((v.len() as f64 * q) as usize).min(v.len() - 1)];
                format!("{:.1}% / {:.1}%", at(0.5) * 100.0, at(0.9) * 100.0)
            };
            let n = errs[0].len();
            let cells: Vec<String> = errs.iter_mut().map(cell).collect();
            println!("| {truth:?} | {spread} | {n} | {} |", cells.join(" | "));
        }
    }
}

use super::estimate::said;
use super::tree::{Answer, learn, tree_estimate_by};
use super::*;

/// A run that waited its turn says the end from when it starts, not from when its estimate
/// was made (a check that waited nine minutes said "now 02:13, about 15 min, ending about
/// 02:19": the end read at 02:04, as it joined the queue).
#[test]
fn a_runs_first_line_ends_from_now() {
    let clock = Clock::fixed("UTC", "2031-03-04T10:30:00Z").unwrap();
    let made = clock.epoch() - 1800.0;
    let e = Estimate {
        minutes: 15.0,
        low: 14.0,
        high: 16.0,
        runs: 2,
        basis: "runs of `ci`".into(),
        rung: "tree",
        explain: None,
        now: made,
        ends: made + 900.0,
        borrowed: None,
    };
    let line = said(&clock, "ci", Some(&e));
    assert!(
        line.starts_with("ci: now 10:30, about 15 min, ending about 10:45 UTC"),
        "{line}"
    );
}

fn s(words: &[&str]) -> Vec<String> {
    words.iter().map(std::string::ToString::to_string).collect()
}

/// The machine's description is asked of the system in this process, and says what
/// the `sysctl` program says.
#[cfg(target_os = "macos")]
#[test]
fn the_machine_is_read_as_sysctl_reads_it() {
    let said = |key: &str| {
        let o = std::process::Command::new("/usr/sbin/sysctl")
            .args(["-n", key])
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    let spec = machine_spec();
    assert_eq!(spec["model"].as_str().unwrap(), said("hw.model"));
    assert_eq!(
        spec["cpu"].as_str().unwrap(),
        said("machdep.cpu.brand_string")
    );
}

/// The handler a signal has now.
fn handler_of(sig: libc::c_int) -> libc::sighandler_t {
    // SAFETY: a zeroed sigaction is a valid place for sigaction to write the old one into;
    // a null new action changes nothing.
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(sig, std::ptr::null(), &raw mut old);
        old.sa_sigaction
    }
}

/// The handlers that pass signals to the command are put back as they were once it has
/// ended, so a ^C during the work after it (appending, a model rebuilt) stops `lt`.
#[test]
fn the_handlers_are_put_back_when_the_command_ends() {
    let before: Vec<_> = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP]
        .into_iter()
        .map(handler_of)
        .collect();
    assert_eq!(run_bare(&s(&["true"])), 0);
    assert_eq!(run_bare(&s(&["no-such-program-anywhere"])), 127);
    let after: Vec<_> = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP]
        .into_iter()
        .map(handler_of)
        .collect();
    assert_eq!(before, after);
}

#[test]
fn calls_made_alike() {
    let root = Path::new("/work/proj");
    let a = signature(
        &s(&[
            "/work/proj/bin/tool",
            "--seed",
            "41",
            "/work/proj/data/x.csv",
            "deadbeef12",
        ]),
        root,
        Some(Path::new("/home/u")),
    );
    let b = signature(
        &s(&[
            "tool",
            "--seed",
            "7",
            "/work/proj/other/x.csv",
            "cafebabe99",
        ]),
        root,
        Some(Path::new("/home/u")),
    );
    assert_eq!(a.0, b.0);
    assert_eq!(a.0, "tool --seed N …/x.csv <sha>");
    assert_eq!(
        signature(&s(&["make", "test-e2e"]), root, None).0,
        "make test-eNe"
    );
    assert_eq!(
        signature(
            &s(&["cat", "/home/u/notes/a.txt"]),
            root,
            Some(Path::new("/home/u"))
        )
        .0,
        "cat ~/a.txt"
    );
    assert_eq!(a.1, "tool N …/x.csv");
}

fn tree_of(runs: &[(&[&str], f64)]) -> Node {
    let mut t = Node::default();
    for (p, m) in runs {
        learn(&mut t, &s(p), *m, None, None);
    }
    t
}

#[test]
fn deepest_node_drawn_toward_its_parent() {
    let t = tree_of(&[
        (&["call", "make", "a"], 10.0),
        (&["call", "make", "a"], 10.0),
        (&["call", "make", "a"], 10.0),
        (&["call", "make", "b"], 40.0),
    ]);
    let e = expect(&t, &s(&["call", "make", "b"]), None).unwrap();
    assert!(e.minutes > 17.0 && e.minutes < 40.0, "{e:?}");
    assert!(e.basis.contains("drawn toward 4 of `make`"), "{}", e.basis);
    let e = expect(&t, &s(&["call", "make", "c"]), None).unwrap();
    assert_eq!(e.basis, "similar calls (`make`)");
}

#[test]
fn moving_average_weighs_the_newest_a_quarter() {
    let mut t = Node::default();
    for m in [10.0, 10.0, 10.0, 10.0, 10.0, 30.0] {
        learn(&mut t, &s(&["kind", "x"]), m, None, None);
    }
    let n = &t.c["kind"].c["x"];
    assert!((n.ema - 15.0).abs() < 1e-9, "{}", n.ema);
}

/// A group `sweep` may signal: one lt made, never 1 or less (`kill(-1, ...)` would reach every
/// process the user has) and never lt's own. Asked of a pure guard, so no test signals anything.
#[test]
fn sweep_never_signals_a_group_of_one_or_less_nor_its_own() {
    for g in [-5, 0, 1] {
        assert!(!super::run::sweepable(g), "{g}");
    }
    // SAFETY: getpgrp only reads this process's group.
    let own = unsafe { libc::getpgrp() };
    assert!(!super::run::sweepable(own));
    assert!(super::run::sweepable(own + 100_000));
}
