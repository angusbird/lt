use super::build::size_of;
use super::synth::{ALL, Truth, log};
use super::*;
use crate::timer::Run;
use proptest::prelude::*;

fn truth() -> impl Strategy<Value = Truth> {
    prop::sample::select(ALL.to_vec())
}

/// Two families in one log: `truth` under `make a`, cold and warm under `make b`.
fn two(truth: Truth, n: usize, seed: u64) -> Vec<Run> {
    let mut runs = log(truth, n, seed, 0.15);
    let mut other = log(Truth::ColdWarm, n, seed + 1, 0.15);
    for r in &mut runs {
        r.sig = Some("make a".into());
        r.kind = r.sig.clone();
    }
    for r in &mut other {
        r.sig = Some("make b".into());
        r.kind = r.sig.clone();
    }
    runs.extend(other);
    runs.sort_by(|a, b| a.t1.partial_cmp(&b.t1).unwrap());
    runs
}

fn query(k: &Knn, r: &Run) -> Point {
    Point::of(r, &mut k.machines.clone())
}

proptest! {
    #![proptest_config(crate::prop_config(12))]

    /// The same runs in the same order build the same model.
    #[test]
    fn the_same_runs_build_the_same_model(t in truth(), n in 60..160usize, seed in 0..1000u64) {
        let runs = two(t, n, seed);
        let a = build(&runs, &ModelConf::default(), None, 2e9);
        let b = build(&runs, &ModelConf::default(), None, 2e9);
        let bytes = |k: Option<Knn>| k.map(|mut k| { k.build_ms = 0; k.to_bytes().unwrap() });
        prop_assert_eq!(bytes(a), bytes(b));
    }

    /// The neighbours' answer, not drawn toward the tree, lies within the times its
    /// neighbours were counted as; and its range holds it.
    #[test]
    fn an_answer_lies_within_its_neighbours(t in truth(), n in 80..160usize, seed in 0..1000u64, at in any::<prop::sample::Index>()) {
        let runs = two(t, n, seed);
        let conf = ModelConf::default();
        let k = build(&runs, &conf, None, 2e9).unwrap();
        let r = &runs[at.index(runs.len())];
        let q = query(&k, r);
        if let Some(a) = k.neighbours(&q, &r.family_key(), r.units, 2e9, &conf, &[], None, &|_| None, true) {
            let times: Vec<f64> = a.explain["neighbours"].as_array().unwrap().iter()
                .map(|n| n["counted_as_min"].as_f64().unwrap()).collect();
            let lo = times.iter().copied().fold(f64::INFINITY, f64::min);
            let hi = times.iter().copied().fold(0.0, f64::max);
            prop_assert!(a.minutes >= lo - 0.01 && a.minutes <= hi + 0.01, "{} not in {}..{}", a.minutes, lo, hi);
            prop_assert!(a.low <= a.minutes + 1e-9 && a.minutes <= a.high + 1e-9);
        }
    }

    /// A run of another family, or one farther than every neighbour, joining the model
    /// changes no answer.
    #[test]
    fn a_far_run_changes_no_near_answer(t in truth(), n in 80..160usize, seed in 0..1000u64, at in any::<prop::sample::Index>()) {
        let runs = two(t, n, seed);
        let conf = ModelConf::default();
        let k = build(&runs, &conf, None, 2e9).unwrap();
        let r = &runs[at.index(runs.len())];
        let q = query(&k, r);
        let family = r.family_key();
        let answer = |fresh: &[(usize, Exemplar)]| {
            k.neighbours(&q, &family, r.units, 2e9, &conf, fresh, Some(10.0), &|_| None, false)
                .map(|a| (a.minutes, a.low, a.high, a.near))
        };
        let alone = answer(&[]);
        let other = k.clusters.iter().position(|c| c.family != family).unwrap();
        let far = Exemplar { p: q.clone(), y: 9.0, t: 2e9, u: None };
        prop_assert_eq!(answer(&[(other, far)]), alone);
        // In its own cluster, but beyond the cap of every numeric feature and the call.
        let mut p = q.clone();
        p.kind = Some(1);
        p.call = Some(vec![1.0; SLOTS]);
        p.x = vec![Some(1e6); NUMS.len()];
        let own = k.nearest_cluster(&q, &family).unwrap();
        let d_far = distance(&q, &p, &k.weights, &k.scales);
        let kth = k.clusters[own].ex.len() >= conf.k;
        if kth && d_far > 30.0 {
            prop_assert_eq!(answer(&[(own, Exemplar { p, y: 9.0, t: 2e9, u: None })]), alone);
        }
    }

    /// Whatever the cap and the exemplars a cluster may keep, the model fits the cap, or
    /// is down to one exemplar a cluster.
    #[test]
    fn the_cap_holds_for_any_log(t in truth(), n in 60..200usize, seed in 0..1000u64, cap in 2_000u64..200_000, ex in 1..64usize) {
        let runs = two(t, n, seed);
        let conf = ModelConf { max_bytes: cap, exemplars: ex, ..ModelConf::default() };
        let k = build(&runs, &conf, None, 2e9).unwrap();
        let most = k.clusters.iter().map(|c| c.ex.len()).max().unwrap_or(0);
        prop_assert!(size_of(&k.clusters) <= cap || most <= 1, "{} > {} with {} exemplars", size_of(&k.clusters), cap, most);
        prop_assert!(most <= ex);
    }
}
