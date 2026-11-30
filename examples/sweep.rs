// SPDX-License-Identifier: MIT OR Apache-2.0
//! The sweep that sets `[timer.model]`'s `switch_*` defaults: made-up logs with structure and
//! without, built at growing sizes, and every combination of the thresholds judged on what the
//! gate would decide. `cargo run --release --example sweep [seeds]` prints the table.
//!
//! The gate's scores (each predictor's median miss per family) do not depend on the thresholds,
//! so each log is built once at each size with the thresholds open and each combination is then
//! judged on those scores: when a log with structure first switches to the neighbours, whether
//! any log of noise switches, and how often a family switches back and forth as its log grows.

use linear_time::config::ModelConf;
use linear_time::timer::model::synth::{Truth, log};
use linear_time::timer::model::{Gate, Switch, build};

const SIZES: [usize; 8] = [50, 75, 100, 150, 200, 300, 400, 600];

fn scores(truth: Truth, seed: u64, spread: f64) -> Vec<(usize, Gate)> {
    let open = ModelConf {
        switch_margin: 0.0,
        switch_min_runs: 0,
        min_runs: 40,
        ..ModelConf::default()
    };
    let runs = log(truth, *SIZES.last().expect("sizes"), seed, spread);
    SIZES
        .iter()
        .filter_map(|&n| {
            let k = build(&runs[..n], &open, None, 2e9)?;
            Some((n, k.gate.get("make build")?.clone()))
        })
        .collect()
}

/// What a combination decides along one log's sizes, each with the last decision before it.
fn decide(s: &[(usize, Gate)], sw: &Switch) -> Vec<(usize, bool)> {
    let mut before = false;
    s.iter()
        .map(|(n, g)| {
            before = g.decide(before, sw);
            (*n, before)
        })
        .collect()
}

fn main() {
    let seeds: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(8);
    let structured = [Truth::ColdWarm, Truth::Units, Truth::Changed];
    let mut logs: Vec<(Truth, Vec<(usize, Gate)>)> = vec![];
    for seed in 0..seeds {
        for t in structured {
            logs.push((t, scores(t, seed, 0.1)));
        }
        for spread in [0.1, 0.2, 0.3] {
            logs.push((Truth::Noise, scores(Truth::Noise, 100 + seed, spread)));
        }
        for t in [Truth::Drift, Truth::Machines] {
            logs.push((t, scores(t, 200 + seed, 0.1)));
        }
    }
    println!("Ratios of the neighbours' miss to the tree's, at the largest size:");
    for (t, s) in &logs {
        if let Some((_, g)) = s.last() {
            print!(
                "{}:{:.2} ",
                t.word(),
                g.neighbours.unwrap_or(f64::NAN) / g.tree.unwrap_or(f64::NAN)
            );
        }
    }
    println!("\n");
    let mut grid = vec![];
    for margin in [0.05, 0.10, 0.15, 0.20, 0.25, 0.30, 0.35] {
        for min_runs in [40u32, 80, 150] {
            for back in [0.0, 0.05, 0.10] {
                grid.push(Switch {
                    margin,
                    min_runs,
                    back,
                    confidence: 0.01,
                });
            }
        }
    }
    table(&logs, &grid);
    println!("\nThe sign test's level, at switch_min_runs 40 and switch_back_margin 0:\n");
    let mut grid = vec![];
    for margin in [0.0, 0.10, 0.20] {
        for confidence in [0.001, 0.01, 0.05, 0.10, 0.25, 0.5] {
            grid.push(Switch {
                margin,
                min_runs: 40,
                back: 0.0,
                confidence,
            });
        }
    }
    table(&logs, &grid);
}

fn table(logs: &[(Truth, Vec<(usize, Gate)>)], grid: &[Switch]) {
    println!(
        "| switch_margin | switch_min_runs | switch_back_margin | switch_confidence | structure switched | runs to switch (median, slowest) | noise switched | drift, machines switched worse | flips |"
    );
    println!("|---|---|---|---|---|---|---|---|---|");
    for g in grid {
        let (mut sw, mut st, mut noise, mut nt, mut worse, mut flips) = (0, 0, 0, 0, 0, 0);
        let mut at: Vec<usize> = vec![];
        for (t, s) in logs {
            let d = decide(s, g);
            flips += d
                .windows(2)
                .filter(|w| w[0].1 != w[1].1)
                .count()
                .saturating_sub(1);
            match t {
                Truth::Noise => {
                    nt += 1;
                    if d.iter().any(|x| x.1) {
                        noise += 1;
                    }
                }
                Truth::Drift | Truth::Machines => {
                    for ((_, on), (_, gate)) in d.iter().zip(s) {
                        if *on && gate.neighbours > gate.tree {
                            worse += 1;
                        }
                    }
                }
                _ => {
                    st += 1;
                    if let Some((n, _)) = d.iter().find(|x| x.1) {
                        sw += 1;
                        at.push(*n);
                    }
                }
            }
        }
        at.sort_unstable();
        let mid = at.get(at.len() / 2).map_or("-".into(), ToString::to_string);
        let slowest = at.last().map_or("-".into(), ToString::to_string);
        println!(
            "| {:.2} | {} | {:.2} | {} | {sw} of {st} | {mid}, {slowest} | {noise} of {nt} | {worse} | {flips} |",
            g.margin, g.min_runs, g.back, g.confidence
        );
    }
}
