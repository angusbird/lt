// SPDX-License-Identifier: MIT OR Apache-2.0
//! The model's answer: the nearest exemplars of the nearest clusters, weighed, and gated against the tree.

use std::path::Path;

use serde_json::{Value, json};

use super::{
    Answer, DRAW, Exemplar, FILE, FORMAT, GROUP_OF, GROUPS, Knn, MAGIC, MIN_NEAR, NEAREST_CLUSTERS,
    NUMS, OTHER_MACHINE, Point, RADIUS, distance, parts, quantile,
};
use crate::config::ModelConf;
use crate::error::{Error, Result};

// ---------------------------------------------------------------------- answering

impl Knn {
    /// The nearest cluster of a family (of any where the family has none).
    pub fn nearest_cluster(&self, q: &Point, family: &str) -> Option<usize> {
        self.nearest_clusters(q, family, 1).first().copied()
    }

    fn nearest_clusters(&self, q: &Point, family: &str, n: usize) -> Vec<usize> {
        let own: Vec<usize> = (0..self.clusters.len())
            .filter(|&c| self.clusters[c].family == family)
            .collect();
        let pool = if own.is_empty() {
            (0..self.clusters.len()).collect()
        } else {
            own
        };
        let mut d: Vec<(f32, usize)> = pool
            .into_iter()
            .map(|c| {
                (
                    distance(q, &self.clusters[c].centre, &self.weights, &self.scales),
                    c,
                )
            })
            .collect();
        d.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        d.into_iter().take(n).map(|(_, c)| c).collect()
    }

    /// The neighbours' answer, or None where too few lie near. `tree` is the tree's answer, to
    /// draw a few neighbours' toward; `ratio` the log of how another machine's times stand to
    /// this one's.
    #[allow(clippy::too_many_arguments)] // the query and its context, each needed once
    pub fn neighbours(
        &self,
        q: &Point,
        family: &str,
        units: Option<f64>,
        now: f64,
        conf: &ModelConf,
        fresh: &[(usize, Exemplar)],
        tree: Option<f64>,
        ratio: &dyn Fn(u16) -> Option<f64>,
        explain: bool,
    ) -> Option<Answer> {
        let near_clusters = self.nearest_clusters(q, family, NEAREST_CLUSTERS);
        let qu = units.filter(|u| *u > 0.0).map(f64::ln);
        let mut cands: Vec<(f32, f64, f64, &Exemplar, usize)> = vec![];
        for &c in &near_clusters {
            let cl = &self.clusters[c];
            let theirs = cl
                .ex
                .iter()
                .chain(fresh.iter().filter(|(x, _)| *x == c).map(|(_, e)| e));
            for e in theirs {
                let mut d = distance(q, &e.p, &self.weights, &self.scales);
                let mut y = f64::from(e.y);
                if e.p.m != q.m {
                    match ratio(e.p.m) {
                        Some(r) => y += r,
                        None => d += OTHER_MACHINE,
                    }
                }
                if let (Some(qu), Some(eu)) = (qu, e.u) {
                    y += f64::from(cl.slope) * (qu - f64::from(eu));
                }
                let age_days = ((now - e.t) / 86400.0).max(0.0);
                let w = (1.0 / (0.25 + f64::from(d))) * 0.5f64.powf(age_days / conf.half_life_days);
                cands.push((d, y, w, e, c));
            }
        }
        cands.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.3.t.total_cmp(&a.3.t)));
        cands.truncate(conf.k);
        let near = cands.iter().filter(|c| c.0 <= RADIUS).count();
        if near < MIN_NEAR {
            return None;
        }
        let mut pairs: Vec<(f64, f64)> = cands.iter().map(|c| (c.1, c.2)).collect();
        let mut est = quantile(&mut pairs, 0.5);
        let mut low = quantile(&mut pairs, conf.range[0]);
        let mut high = quantile(&mut pairs, conf.range[1]);
        let mut drawn = None;
        if let Some(t) = tree.filter(|t| *t > 0.0)
            && near < conf.k
        {
            let draw = DRAW * (conf.k - near) as f64 / conf.k as f64;
            let w = near as f64 / (near as f64 + draw);
            let shift = (1.0 - w) * (t.ln() - est);
            est += shift;
            low += shift;
            high += shift;
            drawn = Some(1.0 - w);
        }
        let explain = if explain {
            self.explain(q, &cands, near_clusters.first().copied(), drawn)
        } else {
            Value::Null
        };
        Some(Answer {
            minutes: est.exp(),
            low: low.exp(),
            high: high.exp(),
            used: cands.len(),
            near,
            rung: "neighbours",
            explain,
        })
    }

    /// The nearest cluster's own middle, where it is near enough to stand for the call.
    pub fn cluster_answer(&self, q: &Point, family: &str, explain: bool) -> Option<Answer> {
        let c = self.nearest_cluster(q, family)?;
        let cl = &self.clusters[c];
        let d = distance(q, &cl.centre, &self.weights, &self.scales);
        if cl.family != family || cl.n < 5 || d > 2.0 * RADIUS {
            return None;
        }
        let mid = f64::from(cl.mid);
        let s = f64::from(cl.spread);
        Some(Answer {
            minutes: mid.exp(),
            low: (mid - s).exp(),
            high: (mid + s).exp(),
            used: cl.n as usize,
            near: 0,
            rung: "cluster",
            explain: if explain {
                json!({"cluster": self.describe(c), "distance": round2(f64::from(d))})
            } else {
                Value::Null
            },
        })
    }

    pub(super) fn describe(&self, c: usize) -> Value {
        let cl = &self.clusters[c];
        json!({"family": cl.family, "runs": cl.n, "middle_min": round2(f64::from(cl.mid).exp()),
               "spread": round2(f64::from(cl.spread)), "exemplars": cl.ex.len()})
    }

    pub(super) fn explain(
        &self,
        q: &Point,
        cands: &[(f32, f64, f64, &Exemplar, usize)],
        cluster: Option<usize>,
        drawn: Option<f64>,
    ) -> Value {
        let neighbours: Vec<Value> = cands
            .iter()
            .map(|(d, y, _, e, c)| {
                let p = parts(q, &e.p, &self.scales);
                let mut why: Vec<(f32, String)> = vec![];
                for (g, part) in p.iter().enumerate() {
                    let w = part * self.weights[g];
                    if w > 0.05 {
                        why.push((w, GROUPS[g].to_string()));
                    }
                }
                why.sort_by(|a, b| b.0.total_cmp(&a.0));
                let differs: Vec<Value> = why
                    .iter()
                    .take(3)
                    .map(|(w, g)| {
                        let detail: Vec<String> = (0..NUMS.len())
                            .filter(|&i| GROUPS[GROUP_OF[i]] == g && q.x[i] != e.p.x[i])
                            .map(|i| {
                                let show = |v: Option<f32>| {
                                    v.map_or("absent".into(), |v| {
                                        format!("{:.0}", f64::from(v).exp_m1())
                                    })
                                };
                                format!("{} {} here, {} then", NUMS[i], show(q.x[i]), show(e.p.x[i]))
                            })
                            .collect();
                        json!({"group": g, "adds": round2(f64::from(*w)), "values": detail})
                    })
                    .collect();
                json!({"ended": e.t, "took_min": round2(f64::from(e.y).exp()), "counted_as_min": round2(y.exp()),
                       "distance": round2(f64::from(*d)), "near": *d <= RADIUS, "cluster": c,
                       "other_machine": e.p.m != q.m, "differs": differs})
            })
            .collect();
        json!({"cluster": cluster.map(|c| self.describe(c)), "neighbours": neighbours,
               "drawn_toward_tree": drawn.map(round2)})
    }

    /// Read a model kept in `dir`, or None: there is none, or it is of another format, which
    /// is refused, never misread.
    pub fn load(dir: &Path) -> Option<Knn> {
        Knn::load_path(&dir.join(FILE))
    }

    /// As `load`, from a file named in full.
    pub fn load_path(file: &Path) -> Option<Knn> {
        let bytes = std::fs::read(file).ok()?;
        let rest = bytes.strip_prefix(MAGIC)?;
        let (format, _) = postcard::take_from_bytes::<u32>(rest).ok()?;
        if format != FORMAT {
            return None;
        }
        postcard::from_bytes(rest).ok()
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        self.save_path(&dir.join(FILE))
    }

    pub fn save_path(&self, file: &Path) -> Result<()> {
        crate::fsutil::write_by_rename(file, &self.to_bytes()?)
    }

    pub(super) fn to_bytes(&self) -> Result<Vec<u8>> {
        // `format` is the first field, so it follows the magic directly.
        let mut out = MAGIC.to_vec();
        out.extend(postcard::to_stdvec(self).map_err(|e| Error(e.to_string()))?);
        Ok(out)
    }

    pub fn bytes(&self) -> u64 {
        self.to_bytes().map_or(0, |v| v.len() as u64)
    }
}

pub(super) fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}
