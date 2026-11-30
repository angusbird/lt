// SPDX-License-Identifier: MIT OR Apache-2.0
//! The model built from the record: the runs split by k-means into clusters, each with its exemplars, its gate and its weights fitted.

use std::collections::BTreeMap;

use super::{
    Cluster, Exemplar, FIT_CANDIDATES, FIT_SAMPLE, FORMAT, GRID, GROUPS, Gate, Knn, MIN_SPLIT,
    OTHER_MACHINE, Point, SPLIT_GAIN, SPLIT_SPREAD, Switch, TRAIN, centre, distance, median32,
    parts, quantile, scales_of,
};
use crate::config::ModelConf;
use crate::fsutil::fnv;
use crate::timer::{self, Run};

// ---------------------------------------------------------------------- building

/// A run the model learns from: one that ended well, whole (not a summary), with time taken.
fn eligible(r: &Run) -> bool {
    ended_well(r) && r.t1.is_some()
}

fn ended_well(r: &Run) -> bool {
    !r.is_summary() && r.exit == Some(0) && r.minutes.is_some_and(|m| m > 0.0)
}

/// What a record holds for the model: the runs it can learn from, and those that ended
/// well but that it passes over for having no end time (`t1`), as lines of an older shape do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counted {
    pub taken: usize,
    pub no_end: usize,
}

impl Counted {
    pub fn of<'a>(log: impl IntoIterator<Item = &'a Run>) -> Counted {
        let mut c = Counted::default();
        for r in log {
            if eligible(r) {
                c.taken += 1;
            } else if ended_well(r) {
                c.no_end += 1;
            }
        }
        c
    }

    /// In words: how many it counted, and how many it passed over and why.
    pub fn words(&self) -> String {
        let s = if self.taken == 1 { "" } else { "s" };
        let mut out = format!("{} run{s} that ended well can be learned from", self.taken);
        if self.no_end > 0 {
            out.push_str(&format!(
                "; {} more ended well and were passed over: they have no end time (`t1`), as lines of an older shape have",
                self.no_end
            ));
        }
        out
    }
}

pub(super) struct Item {
    p: Point,
    y: f32,
    t: f64,
    u: Option<f32>,
    family: String,
}

fn sse(items: &[&Item]) -> f64 {
    if items.is_empty() {
        return 0.0;
    }
    let mean = items.iter().map(|i| f64::from(i.y)).sum::<f64>() / items.len() as f64;
    items.iter().map(|i| (f64::from(i.y) - mean).powi(2)).sum()
}

pub(super) fn spread(items: &[&Item]) -> (f32, f32) {
    let mut ys: Vec<f32> = items.iter().map(|i| i.y).collect();
    let mid = median32(&mut ys);
    let mut dev: Vec<f32> = ys.iter().map(|y| (y - mid).abs()).collect();
    (mid, median32(&mut dev))
}

/// Two-means over these items, seeded from the data: the first centre the item a hash of the
/// family and size names, the second the item farthest from it. None if a side would be empty.
fn two_means<'a>(
    items: &[&'a Item],
    weights: &[f32],
    scales: &[f32],
) -> Option<(Vec<&'a Item>, Vec<&'a Item>)> {
    let n = items.len();
    let seed = fnv(format!("{}:{n}", items[0].family).as_bytes()) as usize % n;
    let first = items[seed].p.clone();
    let far = (0..n)
        .max_by(|&a, &b| {
            distance(&items[a].p, &first, weights, scales)
                .total_cmp(&distance(&items[b].p, &first, weights, scales))
                .then(b.cmp(&a))
        })
        .expect("not empty");
    let mut centres = [first, items[far].p.clone()];
    let mut side = vec![false; n];
    for _ in 0..20 {
        let next: Vec<bool> = items
            .iter()
            .map(|i| {
                distance(&i.p, &centres[1], weights, scales)
                    < distance(&i.p, &centres[0], weights, scales)
            })
            .collect();
        let moved = next != side;
        side = next;
        let a: Vec<&Point> = (0..n).filter(|&i| !side[i]).map(|i| &items[i].p).collect();
        let b: Vec<&Point> = (0..n).filter(|&i| side[i]).map(|i| &items[i].p).collect();
        if a.is_empty() || b.is_empty() {
            return None;
        }
        centres = [centre(&a), centre(&b)];
        if !moved {
            break;
        }
    }
    let a = (0..n).filter(|&i| !side[i]).map(|i| items[i]).collect();
    let b = (0..n).filter(|&i| side[i]).map(|i| items[i]).collect();
    Some((a, b))
}

/// The exemplars kept of a cluster: all, or the newest half of `cap` and then, one by one, the
/// run farthest from all kept so far.
pub(super) fn exemplars(
    items: &[&Item],
    cap: usize,
    weights: &[f32],
    scales: &[f32],
) -> Vec<Exemplar> {
    let ex = |i: &Item| Exemplar {
        p: i.p.clone(),
        y: i.y,
        t: i.t,
        u: i.u,
    };
    let mut order: Vec<&Item> = items.to_vec();
    order.sort_by(|a, b| b.t.total_cmp(&a.t));
    if order.len() <= cap {
        return order.into_iter().rev().map(ex).collect();
    }
    let newest = cap.div_ceil(2);
    let mut kept: Vec<&Item> = order[..newest].to_vec();
    let rest = &order[newest..];
    let mut nearest: Vec<f32> = rest
        .iter()
        .map(|r| {
            kept.iter()
                .map(|k| distance(&r.p, &k.p, weights, scales))
                .fold(f32::INFINITY, f32::min)
        })
        .collect();
    let mut taken = vec![false; rest.len()];
    while kept.len() < cap {
        let Some(i) = (0..rest.len())
            .filter(|&i| !taken[i])
            .max_by(|&a, &b| nearest[a].total_cmp(&nearest[b]).then(b.cmp(&a)))
        else {
            break;
        };
        taken[i] = true;
        kept.push(rest[i]);
        for (j, r) in rest.iter().enumerate() {
            nearest[j] = nearest[j].min(distance(&r.p, &rest[i].p, weights, scales));
        }
    }
    kept.sort_by(|a, b| a.t.total_cmp(&b.t));
    kept.into_iter().map(ex).collect()
}

fn slope_of(items: &[&Item]) -> f32 {
    let pts: Vec<(f64, f64)> = items
        .iter()
        .filter_map(|i| i.u.map(|u| (f64::from(u), f64::from(i.y))))
        .collect();
    if pts.len() < 5 {
        return 0.0;
    }
    let mx = pts.iter().map(|p| p.0).sum::<f64>() / pts.len() as f64;
    let my = pts.iter().map(|p| p.1).sum::<f64>() / pts.len() as f64;
    let var: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
    if var < 0.05 {
        return 0.0;
    }
    let cov: f64 = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    (cov / var).clamp(0.0, 1.5) as f32
}

/// Clusters for every family: split while the times are spread and a split explains them, up
/// to the cap; or, with `clusters` fixed, split the widest until there are that many.
pub(super) fn cluster(
    items: &[Item],
    conf: &ModelConf,
    weights: &[f32],
    scales: &[f32],
) -> Vec<Cluster> {
    let mut families: BTreeMap<&str, Vec<&Item>> = BTreeMap::new();
    for i in items {
        families.entry(i.family.as_str()).or_default().push(i);
    }
    let mut open: Vec<Vec<&Item>> = families.into_values().collect();
    let mut done: Vec<Vec<&Item>> = vec![];
    let cap = conf.clusters.unwrap_or(conf.max_clusters).max(1);
    while let Some(c) = {
        // The widest open cluster first, so the cap stops the least useful splits.
        open.sort_by(|a, b| {
            let (sa, sb) = (spread(a).1 * a.len() as f32, spread(b).1 * b.len() as f32);
            sa.total_cmp(&sb).then(b[0].family.cmp(&a[0].family))
        });
        open.pop()
    } {
        let total = open.len() + done.len() + 1;
        let wide = spread(&c).1 > SPLIT_SPREAD || conf.clusters.is_some();
        if total >= cap || c.len() < MIN_SPLIT || !wide {
            done.push(c);
            continue;
        }
        match two_means(&c, weights, scales) {
            Some((a, b))
                if conf.clusters.is_some() || sse(&a) + sse(&b) <= (1.0 - SPLIT_GAIN) * sse(&c) =>
            {
                open.push(a);
                open.push(b);
            }
            _ => done.push(c),
        }
    }
    done.sort_by(|a, b| {
        (a[0].family.as_str(), a[0].t)
            .partial_cmp(&(b[0].family.as_str(), b[0].t))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    done.into_iter()
        .map(|c| {
            let (mid, spread) = spread(&c);
            let pts: Vec<&Point> = c.iter().map(|i| &i.p).collect();
            Cluster {
                family: c[0].family.clone(),
                centre: centre(&pts),
                n: c.len() as u32,
                mid,
                spread,
                slope: slope_of(&c),
                ex: exemplars(&c, conf.exemplars, weights, scales),
            }
        })
        .collect()
}

/// A run the weights are fitted on: its time, and each candidate's parts of the distance,
/// whether it ran on another machine, and its time.
pub(super) type Case = (f32, Vec<([f32; 8], bool, f32)>);

/// The groups' weights, fitted on these runs alone: each run predicted from others of its
/// family by its k nearest, and each group's weight tried over a grid in turn, twice, keeping
/// what misses least.
fn fit_weights(items: &[Item], k: usize, scales: &[f32]) -> Vec<f32> {
    let mut families: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, it) in items.iter().enumerate() {
        families.entry(it.family.as_str()).or_default().push(i);
    }
    let stride = (items.len() / FIT_SAMPLE).max(1);
    // For each sampled run: its candidates' parts of the distance, their machine and time.
    let mut cases: Vec<Case> = vec![];
    for (n, it) in items.iter().enumerate().step_by(stride) {
        let fam = &families[it.family.as_str()];
        let step = (fam.len() / FIT_CANDIDATES).max(1);
        let cands: Vec<([f32; 8], bool, f32)> = fam
            .iter()
            .step_by(step)
            .filter(|&&j| j != n)
            .map(|&j| {
                (
                    parts(&it.p, &items[j].p, scales),
                    items[j].p.m != it.p.m,
                    items[j].y,
                )
            })
            .collect();
        if cands.len() >= 3 {
            cases.push((it.y, cands));
        }
    }
    let score = |w: &[f32]| -> f64 {
        let mut misses: Vec<f64> = cases
            .iter()
            .map(|(y, cands)| {
                let mut d: Vec<(f32, f32)> = cands
                    .iter()
                    .map(|(p, other, cy)| {
                        let base: f32 = p.iter().zip(w).map(|(a, b)| a * b).sum();
                        (base + if *other { OTHER_MACHINE } else { 0.0 }, *cy)
                    })
                    .collect();
                d.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut near: Vec<(f64, f64)> = d
                    .iter()
                    .take(k)
                    .map(|(dist, cy)| (f64::from(*cy), 1.0 / (0.25 + f64::from(*dist))))
                    .collect();
                (quantile(&mut near, 0.5) - f64::from(*y)).abs()
            })
            .collect();
        if misses.is_empty() {
            return 0.0;
        }
        misses.sort_by(f64::total_cmp);
        misses.iter().sum::<f64>() / misses.len() as f64
    };
    let mut w = vec![1.0f32; GROUPS.len()];
    if cases.is_empty() {
        return w;
    }
    let mut best = score(&w);
    for _ in 0..2 {
        for g in 0..GROUPS.len() {
            for v in GRID {
                if (w[g] - v).abs() < f32::EPSILON {
                    continue;
                }
                let mut t = w.clone();
                t[g] = v;
                let s = score(&t);
                // A smaller weight wins a tie: what does not help is left out.
                if s < best - 1e-9 || ((s - best).abs() <= 1e-9 && v < w[g]) {
                    best = s;
                    w = t;
                }
            }
        }
    }
    w
}

fn items_of(runs: &[&Run], machines: &mut Vec<String>) -> Vec<Item> {
    runs.iter()
        .map(|r| Item {
            p: Point::of(r, machines),
            y: r.minutes.unwrap_or(1.0).ln() as f32,
            t: r.t1.unwrap_or(0.0),
            u: r.units.filter(|u| *u > 0.0).map(|u| u.ln() as f32),
            family: r.family_key(),
        })
        .collect()
}

/// The model's parts fitted on these runs: weights, scales, clusters.
pub(super) fn fit(
    runs: &[&Run],
    conf: &ModelConf,
    machines: &mut Vec<String>,
) -> (Vec<f32>, Vec<f32>, Vec<Cluster>) {
    let items = items_of(runs, machines);
    let pts: Vec<&Point> = items.iter().map(|i| &i.p).collect();
    let scales = scales_of(&pts);
    let weights = fit_weights(&items, conf.k, &scales);
    let mut clusters = cluster(&items, conf, &weights, &scales);
    // The model's cap: exemplars thinned until it fits.
    let mut cap = conf.exemplars;
    while cap > 1 && size_of(&clusters) > conf.max_bytes {
        cap = cap * 3 / 4;
        let c = ModelConf {
            exemplars: cap,
            ..conf.clone()
        };
        clusters = cluster(&items, &c, &weights, &scales);
    }
    (weights, scales, clusters)
}

pub(super) fn size_of(clusters: &[Cluster]) -> u64 {
    postcard::to_stdvec(clusters).map_or(0, |v| v.len() as u64)
}

/// Build the model from every run in the log's order, `prev` the model it replaces (whose gate
/// decides which families have switched, so that none switches back and forth). None where
/// there are fewer runs than `min_runs`.
pub fn build(log: &[Run], conf: &ModelConf, prev: Option<&Knn>, now: f64) -> Option<Knn> {
    let started = std::time::Instant::now();
    let runs: Vec<&Run> = log.iter().filter(|r| eligible(r)).collect();
    if runs.len() < conf.min_runs.max(2) {
        return None;
    }
    let split = ((runs.len() as f64) * TRAIN).ceil() as usize;
    let split = split.clamp(1, runs.len() - 1);
    let mut machines: Vec<String> = vec![];
    let (weights, scales, clusters) = fit(&runs[..split], conf, &mut machines);
    let trained = Knn {
        format: FORMAT,
        built_at: now,
        through: runs[split - 1].t1.unwrap_or(0.0),
        runs: split as u32,
        build_ms: 0,
        machines: machines.clone(),
        weights: weights.clone(),
        scales: scales.clone(),
        clusters,
        gate: BTreeMap::new(),
    };
    let scored = replay(log, &trained, conf, split, &runs);
    let mut family_runs: BTreeMap<String, u32> = BTreeMap::new();
    for r in &runs {
        *family_runs.entry(r.family_key()).or_default() += 1;
    }
    let mut gate = BTreeMap::new();
    for (family, n) in family_runs {
        let s = scored.get(&family);
        let med = |v: Option<&Vec<f64>>| {
            v.filter(|v| !v.is_empty()).map(|v| {
                let mut v = v.clone();
                median64(&mut v)
            })
        };
        let (tree, knn) = match s {
            Some((t, k, _)) => (med(Some(t)), med(Some(k))),
            None => (None, None),
        };
        let count = s.map_or(0, |s| s.0.len());
        let before = prev
            .and_then(|p| p.gate.get(&family))
            .is_some_and(|g| g.neighbours_answer);
        let mut g = Gate {
            runs: n,
            scored: count as u32,
            tree,
            neighbours: knn,
            wins: s.map_or(0, |s| s.2),
            neighbours_answer: false,
        };
        g.neighbours_answer = g.decide(before, &Switch::of(conf));
        gate.insert(family, g);
    }
    // The answers come from every run, with the weights the earlier part chose.
    let items = items_of(&runs, &mut machines);
    let pts: Vec<&Point> = items.iter().map(|i| &i.p).collect();
    let scales = scales_of(&pts);
    let mut clusters = cluster(&items, conf, &weights, &scales);
    let mut cap = conf.exemplars;
    while cap > 1 && size_of(&clusters) > conf.max_bytes {
        cap = cap * 3 / 4;
        let c = ModelConf {
            exemplars: cap,
            ..conf.clone()
        };
        clusters = cluster(&items, &c, &weights, &scales);
    }
    Some(Knn {
        format: FORMAT,
        built_at: now,
        through: runs.last().and_then(|r| r.t1).unwrap_or(0.0),
        runs: runs.len() as u32,
        build_ms: started.elapsed().as_millis() as u64,
        machines,
        weights,
        scales,
        clusters,
        gate,
    })
}

pub(crate) fn median64(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n == 0 {
        0.0
    } else if n % 2 == 1 {
        v[n / 2]
    } else {
        f64::midpoint(v[n / 2 - 1], v[n / 2])
    }
}

/// Each family's misses by the tree and the neighbours, and the neighbours' wins.
type Misses = BTreeMap<String, (Vec<f64>, Vec<f64>, u32)>;

/// The gate's replay: the runs after `split` predicted in order by the tree (learning every line
/// of the log before), the neighbours (the trained model, and the scored runs before joining
/// it). The misses, as shares of the time, by family.
pub(super) fn replay(
    log: &[Run],
    trained: &Knn,
    conf: &ModelConf,
    split: usize,
    runs: &[&Run],
) -> Misses {
    let mut tree = timer::Model::default();
    let mut out: Misses = BTreeMap::new();
    let mut fresh: Vec<(usize, Exemplar)> = vec![];
    let mut machines = trained.machines.clone();
    let first_scored = runs.get(split).map(|r| std::ptr::from_ref::<Run>(r));
    let mut scoring = false;
    let now_of = |r: &Run| r.t0.unwrap_or(0.0);
    for r in log {
        if first_scored == Some(std::ptr::from_ref(r)) {
            scoring = true;
        }
        if scoring && eligible(r) {
            let minutes = r.minutes.unwrap_or(1.0);
            let here = r.history();
            let tokens: Option<Vec<String>> = r
                .sig
                .as_ref()
                .map(|s| s.split(' ').map(String::from).collect());
            let by_tree =
                timer::tree_estimate(&mut tree, &here, r.named_kind(), r.units, tokens.as_deref());
            let q = Point::of(r, &mut machines);
            let ratio = |m: u16| -> Option<f64> {
                let there = machines.get(m as usize)?;
                timer::machine_ratio(&tree, &here, there).map(f64::ln)
            };
            let by_knn = trained.neighbours(
                &q,
                &r.family_key(),
                r.units,
                now_of(r),
                conf,
                &fresh,
                by_tree.as_ref().map(|e| e.minutes),
                &ratio,
                false,
            );
            let entry = out.entry(r.family_key()).or_default();
            if let (Some(tree_says), Some(knn_says)) = (&by_tree, &by_knn) {
                let (tm, km) = (
                    (tree_says.minutes - minutes).abs() / minutes,
                    (knn_says.minutes - minutes).abs() / minutes,
                );
                entry.0.push(tm);
                entry.1.push(km);
                if km < tm {
                    entry.2 += 1;
                }
            }
            // It joins its nearest cluster, as a run kept between builds does.
            if let Some(c) = trained.nearest_cluster(&q, &r.family_key()) {
                fresh.push((
                    c,
                    Exemplar {
                        p: q,
                        y: minutes.ln() as f32,
                        t: r.t1.unwrap_or(0.0),
                        u: r.units.filter(|u| *u > 0.0).map(|u| u.ln() as f32),
                    },
                ));
                let cap = 4 * conf.exemplars;
                if fresh.iter().filter(|(x, _)| *x == c).count() > cap
                    && let Some(i) = fresh.iter().position(|(x, _)| *x == c)
                {
                    fresh.remove(i);
                }
            }
        }
        timer::taken(&mut tree, r);
    }
    out
}
