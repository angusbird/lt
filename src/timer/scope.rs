// SPDX-License-Identifier: MIT OR Apache-2.0
//! Scopes: whose runs a model is built from, and which is asked first.
//!
//! A run is written once, to the record of its project (or, outside any, the user's where the
//! user's level names one). A model is built for a scope: a directory tree (the runs of the
//! project's record made under it), where that directory's own `linear-time.toml` says
//! `[timer.model] scope = true`; the project (all of its record); or the user (the records of
//! every project the user has allowed to share, read where they lie, and the user's own), where
//! the user's level says `scope = true`. An estimate asks the nearest scope first, and the next
//! where that one's gate keeps the tree for the call's family or too few of its runs are near:
//! so a subtree with little data borrows from the project, and the project from the user,
//! without being drowned by them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{Estimate, Run, Timer, machine_ratio, round3};
use crate::bail;
use crate::config::{Config, ModelConf, Use};
use crate::error::{Error, Result};
use crate::fsutil;
use crate::timer::model::{Counted, Exemplar, Knn, Point};

/// Whose runs a model is built from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// A directory tree within the project: the directory, and its path from the project's root.
    Dir {
        dir: PathBuf,
        rel: String,
    },
    Project,
    User,
}

impl Scope {
    /// A key for caching and for its files.
    fn key(&self) -> String {
        match self {
            Scope::Dir { rel, .. } => format!("dir {rel}"),
            Scope::Project => "project".into(),
            Scope::User => "user".into(),
        }
    }

    /// The scope in words: `sub/x`'s, the project's, yours.
    pub fn name(&self) -> String {
        match self {
            Scope::Dir { rel, .. } => format!("{rel}'s"),
            Scope::Project => "the project's".into(),
            Scope::User => "the user's".into(),
        }
    }

    /// Where its model is kept: a cache in the user's directory for the checkout (`cache`),
    /// never the project.
    fn file(&self, cache: &Path) -> Option<PathBuf> {
        match self {
            Scope::Project => Some(cache.join(crate::timer::model::FILE)),
            Scope::Dir { rel, .. } => {
                let slug: String = rel
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .take(40)
                    .collect();
                // The whole SHA-256 of its path, so no two directories share a file. (A file
                // named by the 32 bits of FNV before is left alone: it is built again.)
                let hash = fsutil::sha256_hex(rel.as_bytes());
                Some(cache.join(format!("neighbours-{slug}-{hash}.bin")))
            }
            Scope::User => user_models().map(|d| d.join(crate::timer::model::FILE)),
        }
    }

    /// Whether a run of the project's record (its directory relative to the root) is this
    /// scope's.
    fn holds(&self, r: &Run) -> bool {
        match self {
            Scope::Dir { rel, .. } => r
                .cwd
                .as_deref()
                .is_some_and(|c| c == rel || c.starts_with(&format!("{rel}/"))),
            Scope::Project | Scope::User => true,
        }
    }
}

/// Where the user's model is kept: `$XDG_DATA_HOME/linear-time/models`, else
/// `~/.local/share/linear-time/models`.
fn user_models() -> Option<PathBuf> {
    fsutil::xdg("XDG_DATA_HOME", ".local/share").map(|d| d.join("linear-time/models"))
}

/// Whether the user's level asks for a model of its own.
fn user_wants_one() -> bool {
    crate::levels::user_file()
        .and_then(|f| crate::levels::says(&f, "timer.model.scope"))
        .as_deref()
        == Some("true")
}

/// The scopes for the working directory, the nearest first: each directory level on the way
/// down that asks for a model of its own, the project, and the user's where asked for.
pub fn chain(config: &Config) -> Vec<Scope> {
    let mut out: Vec<Scope> = config
        .levels
        .files
        .iter()
        .rev()
        .filter(|f| f.kind == crate::levels::Kind::Directory)
        .filter(|f| crate::levels::says(&f.path, "timer.model.scope").as_deref() == Some("true"))
        .filter_map(|f| {
            let dir = f.path.parent()?.to_path_buf();
            let rel = fsutil::relative(&dir, &config.root);
            Some(Scope::Dir { dir, rel })
        })
        .collect();
    out.push(Scope::Project);
    if user_wants_one() {
        out.push(Scope::User);
    }
    out
}

/// Every run of a record kept in `runs`, in the log's order.
fn read_log(runs: &Path) -> Vec<Run> {
    let segs: Vec<PathBuf> = crate::timer::log::segments(runs, "runs")
        .into_iter()
        .map(|g| g.path)
        .collect();
    Timer::read_from(&segs, None)
}

/// Which scope a command names: `--user`, `--project`, `--at DIR`, or none (the default).
#[derive(Clone, Debug)]
pub enum Pick {
    Default,
    User,
    Project,
    At(PathBuf),
}

impl Timer {
    fn eligible_here(r: &Run) -> bool {
        !r.is_summary() && r.exit == Some(0) && r.minutes.is_some_and(|m| m > 0.0) && r.t1.is_some()
    }

    /// The model of a scope, if one is built.
    pub fn knn_of(&mut self, scope: &Scope) -> Option<&Knn> {
        let key = scope.key();
        if !self.knns.contains_key(&key) {
            let k = scope
                .file(&self.config.cache_dir)
                .and_then(|f| Knn::load_path(&f));
            self.knns.insert(key.clone(), k);
        }
        self.knns.get(&key).and_then(Option::as_ref)
    }

    /// The runs a scope's model is built from.
    fn scope_log(&self, scope: &Scope) -> Vec<Run> {
        match scope {
            Scope::Project => self.history(),
            Scope::Dir { .. } => self
                .history()
                .into_iter()
                .filter(|r| scope.holds(r))
                .collect(),
            Scope::User => {
                let mut all: Vec<Run> = vec![];
                if let Some(d) = crate::levels::user_data_dir() {
                    all.extend(read_log(&d.join("runs")));
                }
                for root in crate::levels::shared_projects() {
                    if let Ok(c) = crate::config::load_at(&root, true)
                        && c.model.share_user
                    {
                        all.extend(read_log(&c.runs_dir()));
                    }
                }
                all.sort_by(|a, b| a.t1.unwrap_or(0.0).total_cmp(&b.t1.unwrap_or(0.0)));
                all
            }
        }
    }

    /// The settings a scope is built with: those in force at its directory (the user's and the
    /// project's: those in force here).
    fn scope_conf(&self, scope: &Scope) -> ModelConf {
        match scope {
            Scope::Dir { dir, .. } => crate::config::load_at(dir, true)
                .map_or_else(|_| self.config.model.clone(), |c| c.model),
            _ => self.config.model.clone(),
        }
    }

    /// A run that is about to start, as the model sees it: what is known now.
    fn query(&mut self, kind: Option<&str>, units: Option<f64>, command: Option<&[String]>) -> Run {
        let shown = command.map(|c| self.redacted(c)).unwrap_or_default();
        let sig = command.map(|c| self.signature(c).0).unwrap_or_default();
        let mut f = self.features(&shown, &sig, kind);
        let machine = self.history_here();
        let cwd = std::env::current_dir().unwrap_or_default();
        f.insert("machine".into(), json!(machine));
        f.insert("units".into(), json!(units));
        f.insert(
            "cwd".into(),
            json!(fsutil::relative(&cwd, &self.config.root)),
        );
        f.insert(
            "kind".into(),
            json!(kind.map_or_else(|| sig.clone(), String::from)),
        );
        f.insert("sig".into(), json!((!sig.is_empty()).then_some(sig)));
        serde_json::from_value(Value::Object(f)).unwrap_or_default()
    }

    /// The runs kept since a scope's model was built, which join it as an estimate is made (the
    /// user's model: none, as other projects' records are not read for an estimate).
    fn fresh(&mut self, scope: &Scope) -> Vec<Run> {
        if *scope == Scope::User {
            return vec![];
        }
        let through = self.knn_of(scope).map_or(f64::INFINITY, |k| k.through);
        self.records()
            .iter()
            .filter(|r| {
                Self::eligible_here(r) && scope.holds(r) && r.t1.is_some_and(|t| t > through)
            })
            .cloned()
            .collect()
    }

    /// The best estimate there is: each scope's neighbours in turn, the nearest scope first,
    /// where its gate (or `use`) lets them answer the call's family; then the nearest cluster's
    /// middle; then the prefix tree (this machine's, then another's, scaled); then none.
    /// `explain` keeps why.
    #[expect(
        clippy::too_many_lines,
        reason = "one step a scope tried, narrowest first, each with why it answered or not"
    )]
    pub fn estimate_best(
        &mut self,
        kind: Option<&str>,
        units: Option<f64>,
        command: Option<&[String]>,
        explain: bool,
    ) -> Option<Estimate> {
        let tree = self.estimate(kind, units, command);
        let use_ = self.config.model.use_;
        let scopes: Vec<Scope> = chain(&self.config)
            .into_iter()
            .filter(|s| self.knn_of(s).is_some())
            .collect();
        if use_ == Use::Tree || scopes.is_empty() {
            return tree.map(|mut e| {
                if explain {
                    e.explain = Some(json!({"why": if use_ == Use::Tree {
                        "[timer.model] use = \"tree\""
                    } else {
                        "no model is built here (`lt model build`, once the record holds min_runs runs)"
                    }}));
                }
                e
            });
        }
        let q = self.query(kind, units, command);
        let family = q.family_key();
        let here = self.history_here();
        let now = self.clock.epoch();
        let conf = self.config.model.clone();
        let tree_model = self.model.take().unwrap_or_default();
        let mut tried: Vec<Value> = vec![];
        let mut answer = None;
        let mut cluster = None;
        for scope in &scopes {
            let fresh = self.fresh(scope);
            let Some(knn) = self.knn_of(scope).cloned() else {
                continue;
            };
            let mut machines = knn.machines.clone();
            let qp = Point::of(&q, &mut machines);
            let fresh: Vec<(usize, Exemplar)> = fresh
                .into_iter()
                .filter_map(|r| {
                    let p = Point::of(&r, &mut machines);
                    let c = knn.nearest_cluster(&p, &r.family_key())?;
                    Some((
                        c,
                        Exemplar {
                            p,
                            y: r.minutes?.ln() as f32,
                            t: r.t1?,
                            u: r.units.filter(|u| *u > 0.0).map(|u| u.ln() as f32),
                        },
                    ))
                })
                .collect();
            let gate = knn.gate.get(&family).cloned();
            let chosen =
                use_ == Use::Neighbours || gate.as_ref().is_some_and(|g| g.neighbours_answer);
            tried.push(
                json!({"scope": scope.name(), "gate": gate.as_ref().map(|g| json!({
                "family": family, "runs": g.runs, "scored": g.scored, "wins": g.wins,
                "tree_missed": g.tree, "neighbours_missed": g.neighbours,
                "neighbours_answer": g.neighbours_answer})), "chosen": chosen}),
            );
            if !chosen {
                continue;
            }
            let ratio = |m: u16| -> Option<f64> {
                machine_ratio(&tree_model, &here, machines.get(m as usize)?).map(f64::ln)
            };
            if let Some(a) = knn.neighbours(
                &qp,
                &family,
                units,
                now,
                &conf,
                &fresh,
                tree.as_ref().map(|e| e.minutes),
                &ratio,
                explain,
            ) {
                answer = Some((scope.clone(), a));
                break;
            }
            if cluster.is_none() {
                cluster = knn
                    .cluster_answer(&qp, &family, explain)
                    .map(|a| (scope.clone(), a));
            }
        }
        self.model = Some(tree_model);
        let Some((scope, a)) = answer.or(cluster) else {
            return tree.map(|mut e| {
                if explain {
                    let chosen = tried.iter().any(|t| t["chosen"] == true);
                    let known = tried.iter().any(|t| !t["gate"].is_null());
                    let why = if chosen {
                        "too few near neighbours, and no cluster near enough: the tree answers"
                    } else if !known {
                        "the models here have no runs of this family: the tree answers"
                    } else {
                        "the gate keeps the tree for this family: the neighbours did not miss less by switch_margin, beyond chance"
                    };
                    e.explain = Some(json!({"why": why, "scopes": tried,
                        "gate": tried.iter().find_map(|t| (!t["gate"].is_null()).then(|| t["gate"].clone()))}));
                }
                e
            });
        };
        let whose = match scope {
            Scope::Project => String::new(),
            ref s => format!(", from {} model", s.name()),
        };
        let what = family.trim_start_matches("kind ");
        let basis = match a.rung {
            "neighbours" => format!(
                "the {} nearest runs ({} near) of `{what}`, by what is known before a run{whose}",
                a.used, a.near
            ),
            _ => format!(
                "the middle of a cluster of {} runs of `{what}`{whose}",
                a.used
            ),
        };
        let gate = tried
            .iter()
            .find(|t| t["scope"] == scope.name())
            .map_or(Value::Null, |t| t["gate"].clone());
        Some(Estimate {
            minutes: round3(a.minutes),
            low: round3(a.low),
            high: round3(a.high),
            runs: a.used as u32,
            basis,
            rung: a.rung,
            explain: explain.then(|| {
                let mut v = a.explain;
                if let Some(o) = v.as_object_mut() {
                    o.insert("scope".into(), json!(scope.name()));
                    o.insert("scopes".into(), json!(tried));
                    o.insert("gate".into(), gate);
                    o.insert("tree".into(), json!(tree.as_ref().map(|e| e.minutes)));
                }
                v
            }),
            now,
            ends: now + round3(a.minutes) * 60.0,
            borrowed: None,
        })
    }

    /// Whether a scope's rebuild is due, and how long it is expected to take (ms).
    pub fn rebuild_due(&mut self, scope: &Scope) -> Option<u64> {
        let conf = self.scope_conf(scope);
        let now = self.clock.epoch();
        let fresh = self.fresh(scope).len();
        if let Some(k) = self.knn_of(scope) {
            let due = fresh >= conf.rebuild_after_runs
                || now - k.built_at >= conf.rebuild_after_days * 86400.0;
            let runs = f64::from(k.runs.max(1));
            return due.then(|| (k.build_ms as f64 * (runs + fresh as f64) / runs) as u64);
        }
        if *scope == Scope::User {
            return None;
        }
        let n = self
            .records()
            .iter()
            .filter(|r| Self::eligible_here(r) && scope.holds(r))
            .count();
        // A first build's time is not known: about 200 ms and a tenth of one a run, as
        // measured.
        (n >= conf.min_runs).then_some(200 + n as u64 / 10)
    }

    /// Build a scope's model from its runs, under a lock, and keep it by rename. None where
    /// another process is building it, or there are too few runs.
    pub fn build_model(&mut self, scope: &Scope) -> Result<Option<Knn>> {
        let Some(file) = scope.file(&self.config.cache_dir) else {
            bail!("no home directory to keep the user's model in");
        };
        let lock = file.with_extension("lock");
        let Some(_lock) = fsutil::Lock::take(&lock, std::time::Duration::ZERO)? else {
            return Ok(None);
        };
        let prev = Knn::load_path(&file);
        let log = self.scope_log(scope);
        let conf = self.scope_conf(scope);
        let built = crate::timer::model::build(&log, &conf, prev.as_ref(), self.clock.epoch());
        if let Some(k) = &built {
            k.save_path(&file)?;
        }
        self.knns.insert(scope.key(), built.clone());
        Ok(built)
    }

    /// The models due built again, where each is expected within the budget: after a run kept
    /// (not a shim's: its program's exit would wait on it; there it is only said to be due),
    /// and before an estimate, which may build the user's too.
    pub(super) fn rebuild_if_due(&mut self, with_user: bool) {
        if self.config.model.use_ == Use::Tree {
            return;
        }
        for scope in chain(&self.config) {
            if scope == Scope::User && !with_user {
                continue;
            }
            if let Some(ms) = self.rebuild_due(&scope)
                && ms <= self.scope_conf(&scope).rebuild_budget_ms
            {
                let _ = self.build_model(&scope);
            }
        }
    }
}

/// The scopes a `lt model` command acts on, and the timer for them.
fn picked(pick: &Pick, all_by_default: bool) -> Result<(Timer, Vec<Scope>)> {
    let t = Timer::new(crate::config::load(true)?)?;
    let scopes = match pick {
        Pick::Default if all_by_default => chain(&t.config),
        Pick::Default | Pick::Project => vec![Scope::Project],
        Pick::User => {
            if !user_wants_one() {
                bail!(
                    "your level asks for no model of its own: add [timer.model] scope = true to {}",
                    crate::levels::user_file()
                        .map_or_else(|| "your configuration".into(), |p| p.display().to_string())
                );
            }
            vec![Scope::User]
        }
        Pick::At(d) => {
            let dir = d
                .canonicalize()
                .map_err(|e| Error(format!("{}: {e}", d.display())))?;
            let file = dir.join(crate::config::NAME);
            if crate::levels::says(&file, "timer.model.scope").as_deref() != Some("true") {
                bail!(
                    "{} does not ask for a model of its own: add [timer.model] scope = true to it",
                    file.display()
                );
            }
            if !dir.starts_with(&t.config.root) || dir == t.config.root {
                bail!("{} is not a directory within the project", dir.display());
            }
            let rel = fsutil::relative(&dir, &t.config.root);
            vec![Scope::Dir { dir, rel }]
        }
    };
    Ok((t, scopes))
}

/// `lt model build`: exit 0 where every model asked for is built (or is being built by
/// another process), 2 where one could not be, for too few runs.
pub fn cmd_model_build(pick: &Pick) -> Result<i32> {
    let (mut t, scopes) = picked(pick, false)?;
    let mut code = 0;
    for scope in scopes {
        let began = std::time::Instant::now();
        let name = scope.name();
        match t.build_model(&scope)? {
            None if t.knn_of(&scope).is_none() => {
                code = 2;
                let counted = Counted::of(&t.scope_log(&scope));
                eprintln!(
                    "{name} model: no model built: {}; fewer than {} ([timer.model] min_runs)",
                    counted.words(),
                    t.scope_conf(&scope).min_runs
                );
            }
            None => println!("{name} model: another process is building it; the one there stays"),
            Some(k) => println!(
                "{name} model: the model built from {} runs in {:.1} s: {} clusters, {} families, {}",
                k.runs,
                began.elapsed().as_secs_f64(),
                k.clusters.len(),
                k.gate.len(),
                crate::timer::log::size(k.bytes())
            ),
        }
    }
    Ok(code)
}

pub fn cmd_model_status(pick: &Pick) -> Result<()> {
    let (mut t, scopes) = picked(pick, true)?;
    let use_ = t.config.model.use_;
    for scope in scopes {
        let conf = t.scope_conf(&scope);
        let due = t.rebuild_due(&scope);
        let name = scope.name();
        let counted = Counted::of(&t.scope_log(&scope));
        let Some(k) = t.knn_of(&scope).cloned() else {
            println!(
                "{name} model: no model built here; estimates come from the prefix tree (use = {:?}). It is built once {} of the record's runs can be learned from, or by `lt model build`: {}",
                use_.word(),
                conf.min_runs,
                counted.words()
            );
            continue;
        };
        if counted.no_end > 0 {
            println!("{name} model: the record: {}", counted.words());
        }
        println!(
            "{name} model: built {} from {} runs (through {}), in {} ms; {}, {} clusters; use = {:?}",
            t.clock.show(k.built_at, Some(crate::clock::Form::Datetime)),
            k.runs,
            t.clock.show(k.through, Some(crate::clock::Form::Datetime)),
            k.build_ms,
            crate::timer::log::size(k.bytes()),
            k.clusters.len(),
            use_.word()
        );
        let w: Vec<String> = crate::timer::model::GROUPS
            .iter()
            .zip(&k.weights)
            .map(|(g, w)| format!("{g} {w}"))
            .collect();
        println!("weights: {}", w.join(", "));
        match due {
            Some(ms) if ms <= conf.rebuild_budget_ms => {
                println!(
                    "a rebuild is due (about {ms} ms): it is done after the next run or estimate"
                );
            }
            Some(ms) => println!(
                "a rebuild is due (about {ms} ms, past the budget of {} ms): `lt model build`",
                conf.rebuild_budget_ms
            ),
            None => println!("no rebuild due"),
        }
        println!("| Family | Runs | Scored | Tree missed | Neighbours missed | Won | Answers |");
        println!("|---|---|---|---|---|---|---|");
        let pct = |v: Option<f64>| v.map_or("-".into(), |m| format!("{:.0}%", 100.0 * m));
        let mut rows: BTreeMap<&String, _> = BTreeMap::new();
        for (f, g) in &k.gate {
            rows.insert(f, g);
        }
        for (f, g) in rows {
            let answers = match use_ {
                Use::Tree => "tree (fixed)",
                Use::Neighbours => "neighbours (fixed)",
                Use::Auto if g.neighbours_answer => "neighbours",
                Use::Auto => "tree",
            };
            println!(
                "| {} | {} | {} | {} | {} | {} | {answers} |",
                f.trim_start_matches("kind "),
                g.runs,
                g.scored,
                pct(g.tree),
                pct(g.neighbours),
                g.wins
            );
        }
    }
    Ok(())
}

pub fn cmd_model_drop(pick: &Pick) -> Result<()> {
    let (t, scopes) = picked(pick, false)?;
    for scope in scopes {
        let gone = scope
            .file(&t.config.cache_dir)
            .is_some_and(|f| std::fs::symlink_metadata(&f).is_ok() && fsutil::remove(&f).is_ok());
        if gone {
            println!(
                "{} model dropped; estimates come from the tree until it is built again",
                scope.name()
            );
        } else {
            println!("no {} model here", scope.name().trim_start_matches("the "));
        }
    }
    Ok(())
}

/// The timer for `lt log`'s scope: the project's record, a directory's (its project's), or the
/// user's own.
pub fn timer_for_log(pick: &Pick) -> Result<Timer> {
    match pick {
        Pick::Default | Pick::Project => Timer::new(crate::config::load(true)?),
        Pick::At(d) => Timer::new(crate::config::load_at(d, true)?),
        Pick::User => {
            let Some(d) = crate::levels::user_data_dir() else {
                bail!(
                    "your level names no record of its own: add [data] dir to {}",
                    crate::levels::user_file()
                        .map_or_else(|| "your configuration".into(), |p| p.display().to_string())
                );
            };
            let mut c = crate::config::load(false)?;
            c.data_dir = d;
            Timer::new(c)
        }
    }
}
