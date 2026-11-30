// SPDX-License-Identifier: MIT OR Apache-2.0
//! How long the model takes to build, to load and to answer, over made-up logs of growing size.
//! `cargo run --release --example model_speed [runs ...]` (default 1000 10000 100000);
//! `AT_CAP=1` fixes the clusters at the most, for a model at its cap.

use linear_time::config::ModelConf;
use linear_time::timer::model::synth::{Truth, log};
use linear_time::timer::model::{Knn, Point, build};
use std::time::Instant;

fn main() {
    let sizes: Vec<usize> = std::env::args()
        .skip(1)
        .filter_map(|s| s.parse().ok())
        .collect();
    let sizes = if sizes.is_empty() {
        vec![1000, 10_000, 100_000]
    } else {
        sizes
    };
    // AT_CAP=1: clusters fixed at the most (256) to measure a model at its cap.
    let conf = if std::env::var("AT_CAP").is_ok() {
        ModelConf {
            clusters: Some(256),
            ..ModelConf::default()
        }
    } else {
        ModelConf::default()
    };
    let dir = tempfile::tempdir().expect("a directory");
    println!("| Runs | Build | Model file | Clusters | Load | An answer | Load and answer |");
    println!("|---|---|---|---|---|---|---|");
    for n in sizes {
        // Several calls, so the clusters are many: each truth under a call of its own.
        let mut runs = vec![];
        for (i, t) in [Truth::ColdWarm, Truth::Units, Truth::Changed, Truth::Drift]
            .iter()
            .enumerate()
        {
            for mut r in log(*t, n / 4, i as u64, 0.15) {
                r.sig = Some(format!("make build-{i}"));
                r.kind.clone_from(&r.sig);
                runs.push(r);
            }
        }
        runs.sort_by(|a, b| a.t1.partial_cmp(&b.t1).expect("times"));
        let t = Instant::now();
        let k = build(&runs, &conf, None, 2e9).expect("enough runs");
        let built = t.elapsed();
        k.save(dir.path()).expect("saved");
        let bytes = std::fs::metadata(dir.path().join(linear_time::timer::model::FILE))
            .map_or(0, |m| m.len());
        let q = &runs[runs.len() / 2];
        let reps = 50;
        let t = Instant::now();
        for _ in 0..reps {
            std::hint::black_box(Knn::load(dir.path()).expect("loaded"));
        }
        let load = t.elapsed() / reps;
        let t = Instant::now();
        for _ in 0..reps {
            let mut machines = k.machines.clone();
            let p = Point::of(q, &mut machines);
            std::hint::black_box(k.neighbours(
                &p,
                &q.family_key(),
                q.units,
                2e9,
                &conf,
                &[],
                Some(10.0),
                &|_| None,
                false,
            ));
        }
        let answer = t.elapsed() / reps;
        println!(
            "| {n} | {:.2} s | {:.1} MB | {} | {:.2} ms | {:.3} ms | {:.2} ms |",
            built.as_secs_f64(),
            bytes as f64 / 1_048_576.0,
            k.clusters.len(),
            load.as_secs_f64() * 1000.0,
            answer.as_secs_f64() * 1000.0,
            (load + answer).as_secs_f64() * 1000.0
        );
    }
}
