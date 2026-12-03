// SPDX-License-Identifier: MIT OR Apache-2.0
//! The prefix tree of a call's words: what a node keeps, how a run is learned, and how a node answers.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{ALPHA, Borrowed, Estimate, Model, Run, SHRINK, background_history};

/// One node of the tree of averages.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Node {
    #[serde(default)]
    pub n: u32,
    #[serde(default)]
    pub ema: f64,
    #[serde(default)]
    pub dev: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pn: u32,
    #[serde(default, skip_serializing_if = "is_zero_f")]
    pub per: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bn: u32,
    #[serde(default = "one")]
    pub bias: f64,
    /// Its newest runs' minutes (and minutes per unit, where a run had units), oldest first, at
    /// most `RECENT`: what its median is read from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_per: Vec<f32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub c: BTreeMap<String, Node>,
}

/// The newest runs a node keeps for its median.
const RECENT: usize = 20;

/// Each of a node's newest runs weighs this of the one after it in its median.
const DECAY: f64 = 0.9;

fn keep_recent(v: &mut Vec<f32>, x: f64) {
    v.push(x as f32);
    if v.len() > RECENT {
        v.remove(0);
    }
}

/// How a node answers: its moving average (with the correction for how its estimates fell), or
/// the weighted median of its newest runs (each run weighing `DECAY` of the one after it), with
/// or without that correction. All three are kept for the measure; `ANSWER` is lt's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// The moving average with its correction, and the median with it, answer only in the measure
// (`tests::median_against_the_average`): nothing a user sees applies the correction.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum Answer {
    Average,
    Median,
    MedianNoBias,
}

/// The weighted quantile `q` (0 to 1) of `v` (oldest first), the newest weighing most.
fn recent_quantile(v: &[f32], q: f64) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    let n = v.len();
    let mut w: Vec<(f64, f64)> = v
        .iter()
        .enumerate()
        .map(|(i, x)| (f64::from(*x), DECAY.powi((n - 1 - i) as i32)))
        .collect();
    w.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: f64 = w.iter().map(|x| x.1).sum();
    let mut acc = 0.0;
    for (x, wi) in &w {
        acc += wi;
        if acc >= q * total {
            return Some(*x);
        }
    }
    w.last().map(|x| x.0)
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if passes a reference
fn is_zero(n: &u32) -> bool {
    *n == 0
}
#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if passes a reference
fn is_zero_f(n: &f64) -> bool {
    *n == 0.0
}
pub(super) fn one() -> f64 {
    1.0
}

pub(crate) fn tree_estimate(
    model: &mut Model,
    here: &str,
    kind: Option<&str>,
    units: Option<f64>,
    tokens: Option<&[String]>,
) -> Option<Estimate> {
    tree_estimate_by(model, here, kind, units, tokens, ANSWER)
}

pub(crate) fn tree_estimate_by(
    model: &mut Model,
    here: &str,
    kind: Option<&str>,
    units: Option<f64>,
    tokens: Option<&[String]>,
    how: Answer,
) -> Option<Estimate> {
    let mut names = vec![here.to_string()];
    // After this history, the same machine's other one (usual or background), then the rest.
    let twin = here
        .strip_suffix(" (background)")
        .map_or_else(|| background_history(here), String::from);
    if model.m.contains_key(&twin) {
        names.push(twin.clone());
    }
    names.extend(
        model
            .m
            .keys()
            .filter(|n| *n != here && **n != twin)
            .cloned(),
    );
    for name in names {
        for path in paths_of(kind, tokens) {
            let Some(mut e) = expect_by(model.tree(&name), &path, units, how) else {
                continue;
            };
            e.borrowed = borrowed(model.tree(&name), &path, kind, &e).map(|mut b| {
                b.history.clone_from(&name);
                b
            });
            // A kind whose own runs are in another history (another machine's, or this one's
            // other): said, so it is never said to have none.
            if let (Some(k), Some(b)) = (kind, e.borrowed.as_mut()) {
                let own = vec!["kind".to_string(), k.to_string()];
                let others: Vec<String> = model.m.keys().filter(|n| **n != name).cloned().collect();
                b.own_on = others
                    .into_iter()
                    .find(|n| expect_by(model.tree(n), &own, units, how).is_some());
            }
            if let Some(b) = e.borrowed.as_ref().filter(|b| b.from == "call") {
                e.basis = e.basis.replacen(
                    "runs of the same call",
                    &format!("runs of the call `{}` under other kinds", b.words),
                    1,
                );
            }
            if name != here {
                let k = speed(model, here, &name, Some(&path));
                let f = k.unwrap_or(1.0);
                e.minutes = round3(e.minutes * f);
                e.low = round3(e.low * f);
                e.high = round3(e.high * f);
                // The same machine's other history: its usual runs for a background one, or
                // the other way about (never one history: each scaled to the other as two
                // machines are, by the calls both have run).
                let other = if here == background_history(&name) {
                    Some("the usual runs")
                } else if name == background_history(here) {
                    Some("background runs")
                } else {
                    None
                };
                match (k, other) {
                    (Some(k), Some(o)) => e.basis.push_str(&format!(
                        ", from {o}, scaled ×{k:.2} as the calls both have run are"
                    )),
                    (None, Some(o)) => e.basis.push_str(&format!(
                        ", from {o}, unscaled: too few calls have been run both ways to scale them"
                    )),
                    (Some(k), None) => e
                        .basis
                        .push_str(&format!(", on {name}, scaled ×{k:.2} to this machine")),
                    (None, None) => e.basis.push_str(&format!(
                        ", on {name}, unscaled: too few runs are shared with this machine"
                    )),
                }
            }
            return Some(e);
        }
    }
    None
}

/// Whether the tree's answer on `path` is borrowed, and from what: a kind asked about that its
/// call path answered (its very call under other kinds, or a family of it), or a call answered
/// by a family of it. `calls` is set by the timer, which has the record.
fn borrowed(tree: &Node, path: &[String], kind: Option<&str>, e: &Estimate) -> Option<Borrowed> {
    let found = walk(tree, path);
    let (len, _) = *found.last()?;
    let whole = len == path.len();
    let on_call = path.first().is_some_and(|w| w == "call");
    if !on_call || (whole && kind.is_none()) {
        return None;
    }
    Some(Borrowed {
        from: if whole { "call" } else { "family" }.to_string(),
        words: path[1..len].join(" "),
        runs: e.runs,
        calls: u32::from(whole),
        call: None,
        asked: kind.map(String::from),
        history: String::new(),
        own_on: None,
    })
}

/// How this machine's minutes stand to another's, over every call both have run (None with
/// fewer than three shared).
pub(crate) fn machine_ratio(model: &Model, here: &str, there: &str) -> Option<f64> {
    speed(model, here, there, None)
}

pub(super) fn paths_of(kind: Option<&str>, tokens: Option<&[String]>) -> Vec<Vec<String>> {
    let mut out = vec![];
    if let Some(k) = kind {
        out.push(vec!["kind".to_string(), k.to_string()]);
    }
    if let Some(t) = tokens
        && !t.is_empty()
    {
        let mut p = vec!["call".to_string()];
        p.extend(t.iter().cloned());
        out.push(p);
    }
    out
}

/// A kept run learned by the tree (failed runs teach it nothing).
pub(crate) fn taken(model: &mut Model, r: &Run) {
    if r.is_summary() {
        let (Some(minutes), Some(count)) = (r.minutes, r.count) else {
            return;
        };
        if minutes <= 0.0 || count == 0 {
            return;
        }
        let tokens: Option<Vec<String>> = r
            .sig
            .as_ref()
            .map(|s| s.split(' ').map(String::from).collect());
        let machine = r.history();
        let per = r.per.map(|p| (p, r.per_n.unwrap_or(0)));
        for path in paths_of(r.named_kind(), tokens.as_deref()) {
            learn_many(
                model.tree(&machine),
                &path,
                minutes,
                r.spread.unwrap_or(0.0),
                count,
                per,
            );
        }
        return;
    }
    let (Some(minutes), Some(0)) = (r.minutes, r.exit) else {
        return;
    };
    if minutes <= 0.0 {
        return;
    }
    let tokens: Option<Vec<String>> = r
        .sig
        .as_ref()
        .map(|s| s.split(' ').map(String::from).collect());
    let machine = r.history();
    for path in paths_of(r.named_kind(), tokens.as_deref()) {
        learn(model.tree(&machine), &path, minutes, r.units, r.estimated);
    }
}

/// One run taken into every node along its path: a moving average of its minutes, of how far
/// runs fall from that average, and of minutes per unit; at the path's end, of how its estimates
/// have fallen.
pub(super) fn learn(
    tree: &mut Node,
    path: &[String],
    minutes: f64,
    units: Option<f64>,
    estimated: Option<f64>,
) {
    let mut node = tree;
    for (depth, word) in path.iter().enumerate() {
        node = node.c.entry(word.clone()).or_insert_with(|| Node {
            bias: 1.0,
            ..Node::default()
        });
        if depth == 0 {
            continue; // the roots "kind" and "call" average nothing worth knowing
        }
        node.n += 1;
        let a = ALPHA.max(1.0 / f64::from(node.n));
        if node.n > 1 {
            node.dev += a * ((minutes - node.ema).abs() - node.dev);
        }
        node.ema += a * (minutes - node.ema);
        keep_recent(&mut node.recent, minutes);
        if let Some(u) = units.filter(|u| *u > 0.0) {
            keep_recent(&mut node.recent_per, minutes / u);
            node.pn += 1;
            let b = ALPHA.max(1.0 / f64::from(node.pn));
            node.per += b * (minutes / u - node.per);
        }
    }
    if let Some(est) = estimated.filter(|e| *e > 0.0)
        && minutes > 0.0
    {
        node.bn += 1;
        node.bias += ALPHA.max(1.0 / f64::from(node.bn)) * (minutes / est - node.bias);
    }
}

/// A summary taken into every node along its path as `count` runs of its middle, each falling
/// `spread` from the average, as the runs it stands for did; minutes per unit likewise. Past a few
/// dozen runs a moving average has forgotten where it began, so only the count grows after.
fn learn_many(
    tree: &mut Node,
    path: &[String],
    minutes: f64,
    spread: f64,
    count: u32,
    per: Option<(f64, u32)>,
) {
    const ENOUGH: u32 = 64;
    let mut node = tree;
    for (depth, word) in path.iter().enumerate() {
        node = node.c.entry(word.clone()).or_insert_with(|| Node {
            bias: 1.0,
            ..Node::default()
        });
        if depth == 0 {
            continue;
        }
        for _ in 0..count.min(ENOUGH) {
            node.n += 1;
            let a = ALPHA.max(1.0 / f64::from(node.n));
            if node.n > 1 {
                node.dev += a * (spread - node.dev);
            }
            node.ema += a * (minutes - node.ema);
        }
        // Its middle, once a run for each it stands for (up to RECENT), falling `spread` either
        // side by turns as its runs did.
        for i in 0..(count as usize).min(RECENT) {
            let x = match i % 3 {
                0 => minutes,
                1 => (minutes - spread).max(minutes / 2.0),
                _ => minutes + spread,
            };
            keep_recent(&mut node.recent, x);
        }
        node.n += count.saturating_sub(ENOUGH);
        if let Some((p, n)) = per.filter(|(p, n)| *p > 0.0 && *n > 0) {
            for _ in 0..(n as usize).min(RECENT) {
                keep_recent(&mut node.recent_per, p);
            }
            for _ in 0..n.min(ENOUGH) {
                node.pn += 1;
                let b = ALPHA.max(1.0 / f64::from(node.pn));
                node.per += b * (p - node.per);
            }
            node.pn += n.saturating_sub(ENOUGH);
        }
    }
}

/// The nodes there are along a path, shallowest first, each with the length of the prefix that reaches it.
pub(super) fn walk<'a>(tree: &'a Node, path: &[String]) -> Vec<(usize, &'a Node)> {
    let mut node = tree;
    let mut out = vec![];
    for (depth, word) in path.iter().enumerate() {
        match node.c.get(word) {
            None => break,
            Some(n) => {
                node = n;
                if depth >= 1 && n.n > 0 {
                    out.push((depth + 1, n));
                }
            }
        }
    }
    out
}

/// An estimate from the tree: the deepest node the call reaches, drawn toward the nodes above
/// it the fewer runs it holds (a node of n runs weighs n in n + SHRINK against what is above).
pub(super) fn expect(tree: &Node, path: &[String], units: Option<f64>) -> Option<Estimate> {
    expect_by(tree, path, units, ANSWER)
}

/// How the tree answers: the weighted median of a node's newest
/// runs, not corrected for how its estimates fell. On the sweep's made-up logs, each run keeping
/// the estimate it was given, the correction made every log worse, the moving average's too
/// (`tests::median_against_the_average`); it is kept for the other answers, for the measure.
pub(crate) const ANSWER: Answer = Answer::MedianNoBias;

fn expect_by(tree: &Node, path: &[String], units: Option<f64>, how: Answer) -> Option<Estimate> {
    let found = walk(tree, path);
    if found.is_empty() {
        return None;
    }
    // Each node's answer and range, the deepest drawn toward those above it the fewer runs it
    // holds. A node with three runs or more answers the weighted median of its newest runs, its
    // range their 10th and 90th percentiles (so a history of two humps says both, and a new
    // call, answered by its family's node, gets the family's spread); with fewer, its moving
    // average and its deviation either side.
    let (mut est, mut lo, mut hi): (Option<f64>, f64, f64) = (None, 0.0, 0.0);
    for (_, node) in &found {
        let (recent, scale, average) = match units {
            Some(u) if node.pn > 0 => (&node.recent_per, u, node.per * u),
            _ => (&node.recent, 1.0, node.ema),
        };
        let quantile = |at: f64| {
            (how != Answer::Average && recent.len() >= 3)
                .then(|| recent_quantile(recent, at))
                .flatten()
                .map(|x| x * scale)
        };
        let (mid, low, high) =
            if let (Some(m), Some(l), Some(h)) = (quantile(0.5), quantile(0.1), quantile(0.9)) {
                (m, l, h)
            } else {
                let spread = node.dev
                    * if node.ema == 0.0 {
                        1.0
                    } else {
                        average / node.ema
                    };
                (average, average - spread, average + spread)
            };
        let w = f64::from(node.n) / (f64::from(node.n) + SHRINK);
        (est, lo, hi) = match est {
            None => (Some(mid), low, high),
            Some(e) => (
                Some(w * mid + (1.0 - w) * e),
                w * low + (1.0 - w) * lo,
                w * high + (1.0 - w) * hi,
            ),
        };
    }
    let mut est = est.expect("found is not empty");
    let (len, node) = *found.last().expect("found is not empty");
    let whole = len == path.len();
    let name = path[1..len].join(" ");
    let mut basis = if whole {
        if path[0] == "kind" {
            format!("runs of `{name}`")
        } else {
            "runs of the same call".to_string()
        }
    } else {
        format!("similar calls (`{name}`)")
    };
    if found.len() > 1 && f64::from(node.n) < 3.0 * SHRINK {
        let (plen, parent) = found[found.len() - 2];
        basis.push_str(&format!(
            ", drawn toward {} of `{}`",
            parent.n,
            path[1..plen].join(" ")
        ));
    }
    if let Some(u) = units
        && node.pn > 0
    {
        basis.push_str(&format!(", per unit × {u}"));
    }
    if whole && how != Answer::MedianNoBias && node.bn >= 3 && (node.bias - 1.0).abs() > 0.1 {
        let bias = node.bias.clamp(0.67, 1.5);
        est *= bias;
        lo *= bias;
        hi *= bias;
        basis.push_str(&format!(
            ", corrected ×{bias:.2} for how its estimates have fallen"
        ));
    }
    Some(Estimate {
        minutes: round3(est),
        low: round3(lo.min(est).max(0.0)),
        high: round3(hi.max(est)),
        runs: node.n,
        basis,
        rung: "tree",
        explain: None,
        now: 0.0,
        ends: 0.0,
        borrowed: None,
    })
}

/// How this machine's minutes stand to another's for a call, learned from the runs both have
/// kept: the middle of the ratios of their averages over every call both have run twice or more
/// (none with fewer than three shared), and along the call's own path the deepest node both have
/// run, that family's own ratio, drawn toward the general one the fewer runs it rests on.
pub(super) fn speed(
    model: &Model,
    here: &str,
    there: &str,
    path: Option<&[String]>,
) -> Option<f64> {
    pub(super) fn both(a: &Node, b: &Node, ratios: &mut Vec<f64>) {
        for (word, na) in &a.c {
            if let Some(nb) = b.c.get(word) {
                if na.n >= 2 && nb.n >= 2 && nb.ema > 0.5 && na.ema > 0.0 {
                    ratios.push(na.ema / nb.ema);
                }
                both(na, nb, ratios);
            }
        }
    }
    let mine = model.m.get(here).cloned().unwrap_or_default();
    let theirs = model.m.get(there).cloned().unwrap_or_default();
    let mut ratios = vec![];
    both(&mine, &theirs, &mut ratios);
    let general = (ratios.len() >= 3).then(|| median(&mut ratios));
    let (mut own, mut weight) = (None, 0.0);
    if let Some(path) = path {
        for ((_, na), (_, nb)) in walk(&mine, path).into_iter().zip(walk(&theirs, path)) {
            if nb.ema > 0.0 && na.ema > 0.0 {
                let n = f64::from(na.n.min(nb.n));
                own = Some(na.ema / nb.ema);
                weight = n / (n + SHRINK);
            }
        }
    }
    match (own, general) {
        (None, g) => g,
        (Some(o), None) => Some(o),
        (Some(o), Some(g)) => Some(weight * o + (1.0 - weight) * g),
    }
}

pub(super) fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        f64::midpoint(v[n / 2 - 1], v[n / 2])
    }
}

pub(super) fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// Minutes to the thousandth (a twentieth of a second), as the record keeps a run's: an
/// estimate in tenths would make every run under three seconds take none.
pub(crate) fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

pub(super) fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}
