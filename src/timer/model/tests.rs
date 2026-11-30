use super::build::size_of;
use super::synth::{Truth, log};
use super::*;

fn conf() -> ModelConf {
    ModelConf::default()
}

#[test]
fn where_there_is_structure_the_neighbours_answer() {
    for truth in [Truth::ColdWarm, Truth::Units, Truth::Changed] {
        let runs = log(truth, 400, 1, 0.1);
        let k = build(&runs, &conf(), None, 2e9).expect("enough runs");
        let g = &k.gate["make build"];
        let (t, n) = (g.tree.unwrap(), g.neighbours.unwrap());
        assert!(
            g.neighbours_answer && n <= 0.9 * t,
            "{}: tree {t:.3}, neighbours {n:.3}, weights {:?}",
            truth.word(),
            k.weights
        );
    }
}

/// Drift is the tree's (a moving average follows it) and two machines are both's: the gate
/// never lets the neighbours answer where they miss more.
#[test]
fn where_the_tree_does_better_the_gate_keeps_it() {
    for seed in 0..4 {
        for truth in [Truth::Machines, Truth::Drift] {
            let runs = log(truth, 400, seed, 0.1);
            let k = build(&runs, &conf(), None, 2e9).expect("enough runs");
            let g = &k.gate["make build"];
            let (t, n) = (g.tree.unwrap(), g.neighbours.unwrap());
            assert!(
                !g.neighbours_answer || n < t,
                "{} seed {seed}: tree {t:.3}, neighbours {n:.3}",
                truth.word()
            );
        }
    }
}

#[test]
fn noise_never_switches() {
    for seed in 0..20 {
        let runs = log(Truth::Noise, 300, seed, 0.3);
        let k = build(&runs, &conf(), None, 2e9).expect("enough runs");
        let g = &k.gate["make build"];
        assert!(
            !g.neighbours_answer,
            "seed {seed}: tree {:?}, neighbours {:?}",
            g.tree, g.neighbours
        );
    }
}

#[test]
fn too_few_runs_build_nothing() {
    assert!(build(&log(Truth::ColdWarm, 30, 1, 0.1), &conf(), None, 2e9).is_none());
}

#[test]
fn the_same_log_builds_the_same_model() {
    let runs = log(Truth::ColdWarm, 300, 3, 0.1);
    let a = build(&runs, &conf(), None, 2e9).unwrap();
    let b = build(&runs, &conf(), None, 2e9).unwrap();
    let strip = |mut k: Knn| {
        k.build_ms = 0;
        k.to_bytes().unwrap()
    };
    assert_eq!(strip(a), strip(b));
}

#[test]
fn a_cold_build_and_a_warm_one_are_two_clusters() {
    let runs = log(Truth::ColdWarm, 400, 4, 0.1);
    let k = build(&runs, &conf(), None, 2e9).unwrap();
    let mids: Vec<f64> = k.clusters.iter().map(|c| f64::from(c.mid).exp()).collect();
    assert!(
        mids.iter().any(|m| *m < 12.0) && mids.iter().any(|m| *m > 30.0),
        "{mids:?}"
    );
    assert!(k.weights[6] > 0.0, "since_last weighs: {:?}", k.weights);
}

#[test]
fn the_cap_holds() {
    let runs = log(Truth::Changed, 2000, 5, 0.2);
    let c = ModelConf {
        max_bytes: 40_000,
        ..conf()
    };
    let k = build(&runs, &c, None, 2e9).unwrap();
    assert!(size_of(&k.clusters) <= 40_000, "{}", size_of(&k.clusters));
}

#[test]
fn a_format_not_ours_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let k = build(&log(Truth::Drift, 100, 1, 0.1), &conf(), None, 2e9).unwrap();
    k.save(dir.path()).unwrap();
    assert!(Knn::load(dir.path()).is_some());
    let mut bytes = std::fs::read(dir.path().join(FILE)).unwrap();
    assert_eq!(bytes[4], FORMAT as u8, "the format follows the magic");
    bytes[4] = 99;
    std::fs::write(dir.path().join(FILE), &bytes).unwrap();
    assert!(Knn::load(dir.path()).is_none());
    std::fs::write(dir.path().join(FILE), b"{\"format\":1}").unwrap();
    assert!(Knn::load(dir.path()).is_none(), "not ours at all");
}
