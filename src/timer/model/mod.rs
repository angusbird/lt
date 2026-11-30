// SPDX-License-Identifier: MIT OR Apache-2.0
//! The model of estimates: k-means gives it its shape and its bound, k nearest neighbours the
//! answer, and the prefix tree (`timer`) stays its floor.
//!
//! A run is a point: its kind; its call's words hashed into a few slots, the earlier words
//! weighing more; and the numbers known before it started (`[timer.log] features`), each on a
//! log scale and measured in its own spread over the log, so that one large value does not rule
//! the distance. The distance between two points is a weighted sum over groups of features (the
//! kind, the call, the units, the call's numbers, the machine, the load, the time since the last
//! run, the working tree); a value absent from one point costs a fixed amount, absent from both
//! nothing. The groups' weights are fitted when the model is built.
//!
//! Each family of calls (a named kind, or a call's first words) is clustered by k-means, split in
//! two while its runs' times are spread wide and the split explains them: so one call that is two
//! things (a cold build and a warm one) becomes two clusters. A cluster keeps its centre, its
//! time's middle and spread, and a bounded set of its runs as exemplars (the newest, and the most
//! unlike each other), which is what bounds the model whatever the log's size. An estimate finds
//! the nearest clusters of the call's family, then the k nearest exemplars among theirs, each
//! weighing by its nearness and its age; the estimate is their weighted middle, the range their
//! weighted tenth and ninetieth parts. A run kept since the model was built joins its nearest
//! cluster when an estimate is made, so nothing waits for a rebuild to be learned.
//!
//! The gate. Building replays the log's later part in order, each run predicted from the runs
//! before it, by the tree and by the neighbours, with the clusters and the weights fitted on the
//! earlier part only. The neighbours answer for a family only where they missed less than the
//! tree there, by `switch_margin`, over at least `switch_min_runs` runs, and won on more of
//! those runs than chance would give at `switch_confidence` (a sign test,
//! `Gate::beyond_chance`); once answering, they go back to the tree only where they come to miss
//! more than it by `switch_back_margin`. Elsewhere the tree answers as it always has. The same runs in the same order build the same
//! model, byte for byte, on one platform.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::ModelConf;

mod build;
mod knn;
mod points;
#[cfg(test)]
mod props;
#[cfg(test)]
mod tests;
pub use build::{Counted, build};
use points::{centre, distance, median32, parts, quantile, scales_of};

/// The model file: four bytes saying what it is, then the format's number, then the model, by
/// postcard. A file of another format (another version of linear-time) is refused and built
/// again, never misread.
pub const FORMAT: u32 = 2;
pub const FILE: &str = "neighbours.bin";
const MAGIC: &[u8; 4] = b"ltnb";

const SLOTS: usize = 16;
/// The numeric features, in the order a point holds them.
pub const NUMS: [&str; 15] = [
    "units",
    "number 1",
    "number 2",
    "number 3",
    "cores",
    "memory_gb",
    "load a core",
    "in_flight",
    "since_last_min",
    "last_failed",
    "changed_lines",
    "changed_files",
    "dirty",
    "build_age_min",
    "build_dir",
];
/// The groups whose weights are fitted.
pub const GROUPS: [&str; 8] = [
    "kind",
    "call",
    "units",
    "numbers",
    "machine",
    "load",
    "since_last",
    "tree",
];
const GROUP_OF: [usize; 15] = [2, 3, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 7, 7, 7];
/// What a value present in one point and absent from the other costs.
const ABSENT: f32 = 1.0;
/// The most one numeric feature can add, in its own spreads.
const CAP: f32 = 3.0;
/// How much farther a run on another machine is.
const OTHER_MACHINE: f32 = 1.0;
/// Neighbours nearer than this count as near.
const RADIUS: f32 = 2.5;
/// Near neighbours an answer needs.
const MIN_NEAR: usize = 3;
/// How many near neighbours' worth the tree's answer weighs, when fewer than k are near.
const DRAW: f64 = 3.0;
/// A cluster is split while its times' spread (median distance from their middle, on the log
/// scale) is wider than this, it has this many runs, and the split cuts the spread this much.
const SPLIT_SPREAD: f32 = 0.15;
const MIN_SPLIT: usize = 12;
const SPLIT_GAIN: f64 = 0.3;
const NEAREST_CLUSTERS: usize = 3;
/// The share of the log the clusters and weights are fitted on; the rest is the gate's.
const TRAIN: f64 = 0.7;
/// Validation runs a family needs before the gate lets the neighbours answer for it.
const MIN_SCORED: usize = 8;
/// The weights tried for each group, and the runs and candidates the fitting samples.
const GRID: [f32; 6] = [0.0, 0.25, 0.5, 1.0, 2.0, 4.0];
const FIT_SAMPLE: usize = 1500;
const FIT_CANDIDATES: usize = 200;

/// One run as the model sees it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Point {
    pub kind: Option<u32>,
    pub call: Option<Vec<f32>>,
    pub x: Vec<Option<f32>>,
    pub m: u16,
}

/// A run kept in a cluster: where it lies, the log of its minutes, when it ended, its units.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Exemplar {
    pub p: Point,
    pub y: f32,
    pub t: f64,
    pub u: Option<f32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Cluster {
    pub family: String,
    pub centre: Point,
    pub n: u32,
    /// The log of the minutes: their middle and their spread (median distance from it).
    pub mid: f32,
    pub spread: f32,
    /// How the log of the minutes grows with the log of the units, where the runs show it.
    pub slope: f32,
    pub ex: Vec<Exemplar>,
}

/// What the gate found for a family: the median miss (as a share of the time) of each
/// predictor over the runs it scored, and which answers.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Gate {
    pub runs: u32,
    pub scored: u32,
    pub tree: Option<f64>,
    pub neighbours: Option<f64>,
    /// Scored runs the neighbours came nearer on than the tree.
    pub wins: u32,
    pub neighbours_answer: bool,
}

impl Gate {
    /// Whether the neighbours came nearer than the tree on more runs than chance would give, at
    /// `confidence` (one-sided: the chance that a predictor no better than the tree would win
    /// so often). A median miss over a few runs is itself noisy, and this is what keeps a log
    /// of noise from switching on a lucky few. At 0.5 it asks only for more wins than losses.
    pub fn beyond_chance(&self, confidence: f64) -> bool {
        let n = f64::from(self.scored);
        n > 0.0 && f64::from(self.wins) >= n / 2.0 + upper_z(confidence) * n.sqrt() / 2.0
    }

    /// The gate's rule: having not switched, the neighbours answer where they miss at least
    /// `margin` less than the tree, beyond chance at `confidence`, over a family of `min_runs`
    /// runs or more; having switched, they go on answering unless they come to miss more than
    /// the tree by `back`.
    pub fn decide(&self, before: bool, s: &Switch) -> bool {
        match (self.tree, self.neighbours) {
            (Some(t), Some(k)) if self.scored as usize >= MIN_SCORED && self.runs >= s.min_runs => {
                if before {
                    k <= t * (1.0 + s.back)
                } else {
                    k <= t * (1.0 - s.margin) && self.beyond_chance(s.confidence)
                }
            }
            _ => false,
        }
    }
}

/// The gate's thresholds (`[timer.model] switch_*`).
#[derive(Clone, Copy, Debug)]
pub struct Switch {
    pub margin: f64,
    pub min_runs: u32,
    pub back: f64,
    pub confidence: f64,
}

impl Switch {
    pub fn of(conf: &ModelConf) -> Switch {
        Switch {
            margin: conf.switch_margin,
            min_runs: conf.switch_min_runs,
            back: conf.switch_back_margin,
            confidence: conf.switch_confidence,
        }
    }
}

/// The normal deviate a share `p` of the upper tail lies beyond (0 at one half), by Abramowitz
/// and Stegun's 26.2.23, good to 0.00045: 2.33 at 0.01, 1.64 at 0.05.
pub fn upper_z(p: f64) -> f64 {
    let p = p.clamp(1e-12, 0.5);
    let t = (-2.0 * p.ln()).sqrt();
    let z = t
        - (2.515_517 + 0.802_853 * t + 0.010_328 * t * t)
            / (1.0 + 1.432_788 * t + 0.189_269 * t * t + 0.001_308 * t * t * t);
    z.max(0.0)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Knn {
    pub format: u32,
    pub built_at: f64,
    /// The newest run's end among those built from, and how many runs that was.
    pub through: f64,
    pub runs: u32,
    pub build_ms: u64,
    pub machines: Vec<String>,
    pub weights: Vec<f32>,
    pub scales: Vec<f32>,
    pub clusters: Vec<Cluster>,
    pub gate: BTreeMap<String, Gate>,
}

/// An answer from the model.
#[derive(Clone, Debug)]
pub struct Answer {
    pub minutes: f64,
    pub low: f64,
    pub high: f64,
    pub used: usize,
    pub near: usize,
    pub rung: &'static str,
    pub explain: Value,
}

/// Made-up logs whose truth is known, for the tests and for measuring (`examples/sweep.rs`).
pub mod synth {
    use crate::timer::Run;

    /// A small deterministic generator (splitmix64).
    pub struct Rng(u64);

    impl Rng {
        pub fn new(seed: u64) -> Rng {
            Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1))
        }
        pub fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        /// Uniform in [0, 1).
        pub fn unit(&mut self) -> f64 {
            (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
        }
        pub fn between(&mut self, lo: f64, hi: f64) -> f64 {
            lo + (hi - lo) * self.unit()
        }
        /// A factor around one, as runs vary: the log of it normal with this spread.
        pub fn noise(&mut self, spread: f64) -> f64 {
            let (a, b) = (self.unit().max(1e-12), self.unit());
            ((-2.0 * a.ln()).sqrt() * (std::f64::consts::TAU * b).cos() * spread).exp()
        }
    }

    /// The kinds of made-up log.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Truth {
        /// A build that is two things: cold (an hour or more since the last) or warm.
        ColdWarm,
        /// A fixed setup and then a time a unit, which a time-a-unit average gets wrong.
        Units,
        /// A test run whose time grows with the lines changed since the last.
        Changed,
        /// The same call on a fast machine and on one three times slower.
        Machines,
        /// A time that drifts from ten minutes to twenty over the log.
        Drift,
        /// Nothing but noise, beside features that bear on nothing.
        Noise,
    }

    pub const ALL: [Truth; 6] = [
        Truth::ColdWarm,
        Truth::Units,
        Truth::Changed,
        Truth::Machines,
        Truth::Drift,
        Truth::Noise,
    ];

    impl Truth {
        pub fn word(self) -> &'static str {
            match self {
                Truth::ColdWarm => "cold and warm",
                Truth::Units => "setup and units",
                Truth::Changed => "lines changed",
                Truth::Machines => "two machines",
                Truth::Drift => "drift",
                Truth::Noise => "noise",
            }
        }
    }

    /// `n` runs of one call, an hour or so apart from 2030-01-01, each varying by `spread`
    /// (the log of the factor), with the features a real run records.
    pub fn log(truth: Truth, n: usize, seed: u64, spread: f64) -> Vec<Run> {
        let mut rng = Rng::new(seed ^ (truth as u64) << 32);
        let mut t = 1_893_456_000.0; // 2030-01-01
        (0..n)
            .map(|i| {
                t += rng.between(600.0, 7200.0);
                let since = if rng.unit() < 0.5 {
                    rng.between(2.0, 50.0)
                } else {
                    rng.between(120.0, 3000.0)
                };
                let changed = (rng.between(0.0, 8.0)).exp().round();
                let units = rng.between(1.0, 40.0).round();
                let slow = rng.unit() < 0.5;
                let base = match truth {
                    Truth::ColdWarm => {
                        if since > 60.0 {
                            40.0
                        } else {
                            8.0
                        }
                    }
                    Truth::Units => 10.0 + units,
                    Truth::Changed => 3.0 + 0.02 * changed,
                    Truth::Machines => {
                        if slow {
                            30.0
                        } else {
                            10.0
                        }
                    }
                    Truth::Drift => 10.0 + 10.0 * i as f64 / n as f64,
                    Truth::Noise => 10.0,
                };
                let minutes = (base * rng.noise(spread) * 1000.0).round() / 1000.0;
                let machine = if truth == Truth::Machines && slow {
                    "slow"
                } else {
                    "fast"
                };
                Run {
                    id: Some(format!("s{seed}-{i}")),
                    kind: Some("make build".into()),
                    sig: Some("make build".into()),
                    minutes: Some(minutes),
                    exit: Some(0),
                    units: (truth == Truth::Units).then_some(units),
                    t0: Some(t - minutes * 60.0),
                    t1: Some(t),
                    machine: Some(machine.into()),
                    cores: Some(if machine == "slow" { 4.0 } else { 8.0 }),
                    memory_gb: Some(16.0),
                    load1: Some(rng.between(0.0, 8.0)),
                    in_flight: Some((rng.unit() * 3.0).floor()),
                    since_last_min: Some(since.round()),
                    last_failed: Some(false),
                    changed_lines: Some(changed),
                    changed_files: Some((changed / 30.0).ceil()),
                    dirty: Some((rng.unit() * 4.0).floor()),
                    ..Run::default()
                }
            })
            .collect()
    }
}
