// SPDX-License-Identifier: MIT OR Apache-2.0
//! A run as a point: its call's words hashed into slots, its numbers scaled, and the distance between two.

use std::collections::BTreeMap;

use super::{ABSENT, CAP, GROUP_OF, NUMS, OTHER_MACHINE, Point, SLOTS};
use crate::fsutil::fnv;
use crate::timer::Run;

// ---------------------------------------------------------------------- points

fn ln1p(x: f64) -> f32 {
    x.max(0.0).ln_1p() as f32
}

fn hash32(s: &str) -> u32 {
    (fnv(s.as_bytes()) & 0xFFFF_FFFF) as u32
}

/// The call's words in slots, the earlier weighing more, summing to one.
pub(super) fn slots(sig: &str) -> Vec<f32> {
    let mut v = vec![0f32; SLOTS];
    let mut total = 0f32;
    for (i, w) in sig.split(' ').filter(|w| !w.is_empty()).enumerate() {
        let weight = 1.0 / (1.0 + i as f32);
        v[(fnv(w.as_bytes()) % SLOTS as u64) as usize] += weight;
        total += weight;
    }
    if total > 0.0 {
        for x in &mut v {
            *x /= total;
        }
    }
    v
}

impl Point {
    /// A run as a point; `machines` is the model's list, which a new machine joins.
    pub fn of(r: &Run, machines: &mut Vec<String>) -> Point {
        let machine = r.history();
        let index = machines
            .iter()
            .position(|known| *known == machine)
            .unwrap_or_else(|| {
                machines.push(machine);
                machines.len() - 1
            }) as u16;
        let numbers = r.numbers.clone().unwrap_or_default();
        let number = |i: usize| numbers.get(i).map(|v| ln1p(v.abs()));
        let flag = |b: Option<bool>| b.map(|yes| if yes { 1.0 } else { 0.0 });
        let load = match (r.load1, r.cores) {
            (Some(load1), Some(cores)) if cores > 0.0 => Some(ln1p(load1 / cores)),
            _ => None,
        };
        Point {
            kind: r.named_kind().map(hash32),
            call: r
                .sig
                .as_deref()
                .filter(|s| r.named_kind().is_none() || !s.is_empty())
                .map(slots),
            x: vec![
                r.units.map(ln1p),
                number(0),
                number(1),
                number(2),
                r.cores.map(|c| c.max(1.0).ln() as f32),
                r.memory_gb.map(ln1p),
                load,
                r.in_flight.map(ln1p),
                r.since_last_min.map(ln1p),
                flag(r.last_failed),
                r.changed_lines.map(ln1p),
                r.changed_files.map(ln1p),
                r.dirty.map(ln1p),
                r.build_age_min.map(ln1p),
                flag(r.build_dir),
            ],
            m: index,
        }
    }
}

/// Each group's part of the distance between two points, before weighting.
pub(super) fn parts(a: &Point, b: &Point, scales: &[f32]) -> [f32; 8] {
    let mut out = [0f32; 8];
    out[0] = match (a.kind, b.kind) {
        (Some(x), Some(y)) if x != y => 1.0,
        (Some(_), None) | (None, Some(_)) => ABSENT,
        _ => 0.0,
    };
    out[1] = match (&a.call, &b.call) {
        (Some(x), Some(y)) => x.iter().zip(y).map(|(p, q)| (p - q).abs()).sum(),
        (None, None) => 0.0,
        _ => ABSENT,
    };
    let mut counts = [0f32; 8];
    for (i, g) in GROUP_OF.iter().enumerate() {
        counts[*g] += 1.0;
        out[*g] += match (a.x[i], b.x[i]) {
            (Some(p), Some(q)) => ((p - q).abs() / scales[i]).min(CAP),
            (None, None) => 0.0,
            _ => ABSENT,
        };
    }
    for g in 2..8 {
        out[g] /= counts[g];
    }
    out
}

pub(super) fn distance(a: &Point, b: &Point, weights: &[f32], scales: &[f32]) -> f32 {
    let p = parts(a, b, scales);
    let mut d: f32 = p.iter().zip(weights).map(|(x, w)| x * w).sum();
    if a.m != b.m {
        d += OTHER_MACHINE;
    }
    d
}

/// The spread of each numeric feature over the log (1.48 times the median distance from the
/// middle, as a normal spread), with a floor so a feature that never varies costs nothing much.
pub(super) fn scales_of(points: &[&Point]) -> Vec<f32> {
    (0..NUMS.len())
        .map(|i| {
            let mut v: Vec<f32> = points.iter().filter_map(|p| p.x[i]).collect();
            if v.len() < 2 {
                return 1.0;
            }
            let mid = median32(&mut v);
            let mut dev: Vec<f32> = v.iter().map(|x| (x - mid).abs()).collect();
            (1.4826 * median32(&mut dev)).max(0.1)
        })
        .collect()
}

pub(super) fn median32(v: &mut [f32]) -> f32 {
    v.sort_by(f32::total_cmp);
    let n = v.len();
    if n == 0 {
        0.0
    } else if n % 2 == 1 {
        v[n / 2]
    } else {
        f32::midpoint(v[n / 2 - 1], v[n / 2])
    }
}

/// The weighted quantile `q` of values.
pub(super) fn quantile(pairs: &mut [(f64, f64)], q: f64) -> f64 {
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: f64 = pairs.iter().map(|p| p.1).sum();
    let mut acc = 0.0;
    for (v, w) in pairs.iter() {
        acc += w;
        if acc >= q * total {
            return *v;
        }
    }
    pairs.last().map_or(0.0, |p| p.0)
}

/// The middle of the points: the mean of each value present, the commonest machine.
pub(super) fn centre(points: &[&Point]) -> Point {
    let mut x = vec![None; NUMS.len()];
    for (i, slot) in x.iter_mut().enumerate() {
        let v: Vec<f32> = points.iter().filter_map(|p| p.x[i]).collect();
        if !v.is_empty() {
            *slot = Some(v.iter().sum::<f32>() / v.len() as f32);
        }
    }
    let calls: Vec<&Vec<f32>> = points.iter().filter_map(|p| p.call.as_ref()).collect();
    let call = (!calls.is_empty()).then(|| {
        (0..SLOTS)
            .map(|s| calls.iter().map(|c| c[s]).sum::<f32>() / calls.len() as f32)
            .collect()
    });
    let mut machines: BTreeMap<u16, usize> = BTreeMap::new();
    for p in points {
        *machines.entry(p.m).or_default() += 1;
    }
    let m = machines
        .iter()
        .max_by_key(|(m, n)| (**n, std::cmp::Reverse(**m)))
        .map_or(0, |(m, _)| *m);
    Point {
        kind: points.first().and_then(|p| p.kind),
        call,
        x,
        m,
    }
}
