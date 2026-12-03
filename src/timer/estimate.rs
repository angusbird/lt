// SPDX-License-Identifier: MIT OR Apache-2.0
//! An estimate and what is said of it: the model loaded, references for the stamps, a run's plan and its features.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::{
    Estimate, MODEL_FORMAT, Model, NUMBER, Ref, Run, SHORTSTAT, Timer, loadavg, round1, taken,
    tree_estimate,
};
use crate::clock::{Clock, duration};
use crate::error::{Error, Result};
use crate::fsutil::{self, write_by_rename};

impl Timer {
    // ------------------------------------------------------------------ the tree

    pub fn load_model(&mut self) -> &Model {
        if self.model.is_none() {
            let sizes: BTreeMap<String, String> = self
                .segments("runs")
                .iter()
                .map(|p| {
                    let m = std::fs::metadata(p).ok();
                    let at = m
                        .as_ref()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_nanos());
                    (
                        p.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                        format!("{}:{at}", m.map_or(0, |m| m.len())),
                    )
                })
                .collect();
            let path = self.config.cache_dir.join("model.json");
            let kept: Option<Model> = std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok());
            // A model made with --archived (from the archive's whole runs) is that command's
            // alone: never read from the cache, never kept in it, so no estimate rests on it.
            let model = match kept {
                Some(m) if m.sizes == sizes && m.format == MODEL_FORMAT && !self.archived => m,
                _ => {
                    let mut model = Model {
                        format: MODEL_FORMAT,
                        sizes: sizes.clone(),
                        m: BTreeMap::new(),
                    };
                    for r in self.records().to_vec() {
                        taken(&mut model, &r);
                    }
                    if !sizes.is_empty()
                        && !self.archived
                        && self.keep_model
                        && let Ok(text) = serde_json::to_string(&model)
                    {
                        let _ = write_by_rename(&path, text.as_bytes());
                    }
                    model
                }
            };
            self.model = Some(model);
        }
        self.model.as_ref().expect("made above")
    }

    /// What to expect for a kind or a call; None where the record holds nothing for either.
    pub fn estimate(
        &mut self,
        kind: Option<&str>,
        units: Option<f64>,
        command: Option<&[String]>,
    ) -> Option<Estimate> {
        let tokens: Option<Vec<String>> =
            command.map(|c| self.signature(c).0.split(' ').map(String::from).collect());
        let here = self.history_here();
        let now = self.clock.epoch();
        let mut model = std::mem::take(&mut self.model);
        if model.is_none() {
            self.load_model();
            model = std::mem::take(&mut self.model);
        }
        let mut model = model.expect("loaded above");
        let found =
            tree_estimate(&mut model, &here, kind, units, tokens.as_deref()).map(|mut e| {
                e.now = now;
                e.ends = now + e.minutes * 60.0;
                e
            });
        self.model = Some(model);
        found.map(|mut e| {
            if let Some(b) = e.borrowed.as_mut() {
                let calls = self.calls_under(&b.words, &b.history);
                if b.from == "family" {
                    b.calls = u32::try_from(calls.len()).unwrap_or(u32::MAX);
                }
                b.call = match (b.from.as_str(), calls.len()) {
                    ("call", _) => Some(b.words.clone()),
                    (_, 1) => calls.into_iter().next(),
                    _ => None,
                };
            }
            e
        })
    }

    /// Whose runs a borrowed estimate rests on: the newest `shown` of the runs that ended well
    /// of the call or the family it is borrowed from (`call` less the kind's own, which it has
    /// none of), in the history that answered, and how many more; None where it is its own.
    pub fn rests_on(&mut self, e: &Estimate, shown: usize) -> Option<(Vec<super::RestsOn>, usize)> {
        let b = e.borrowed.as_ref()?;
        let want: Vec<&str> = b.words.split(' ').collect();
        let mut runs: Vec<super::RestsOn> = self
            .records()
            .iter()
            .filter(|r| !r.is_summary() && r.exit == Some(0) && r.history() == b.history)
            .filter(|r| {
                r.sig.as_deref().is_some_and(|sig| {
                    if b.from == "call" {
                        sig == b.words
                    } else {
                        sig.split(' ').take(want.len()).eq(want.iter().copied())
                    }
                })
            })
            .filter_map(|r| {
                Some(super::RestsOn {
                    call: r.sig.clone()?,
                    kind: r.named_kind().map(String::from),
                    t1: r.t1?,
                    minutes: r.minutes?,
                })
            })
            .collect();
        runs.sort_by(|a, b| b.t1.total_cmp(&a.t1));
        let more = runs.len().saturating_sub(shown);
        runs.truncate(shown);
        Some((runs, more))
    }

    /// The calls (their words) of the runs that teach one history's tree (the one that
    /// answered) under these first words: those that ended well, whose call begins with them.
    pub fn calls_under(&mut self, words: &str, history: &str) -> BTreeSet<String> {
        let want: Vec<&str> = words.split(' ').collect();
        self.records()
            .iter()
            .filter(|r| !r.is_summary() && r.exit == Some(0) && r.history() == history)
            .filter_map(|r| r.sig.as_deref())
            .filter(|sig| sig.split(' ').take(want.len()).eq(want.iter().copied()))
            .map(String::from)
            .collect()
    }

    /// How a family's runs took longer under load (the queue's `auto`), from the runs of the
    /// record that ended well with the load at their start kept; where too few, why.
    pub fn load_fit(&mut self, family: &str) -> std::result::Result<crate::queue::LoadFit, String> {
        let samples: Vec<crate::queue::Sample> = self
            .records()
            .iter()
            .filter(|r| !r.is_summary() && r.exit == Some(0) && r.family_key() == family)
            .filter_map(|r| {
                let m = r.minutes.filter(|m| *m > 0.0)?;
                let cores = r.cores.filter(|c| *c > 0.0)?;
                let load = r.load1? / cores;
                let per = r.units.filter(|u| *u > 0.0).map_or(m, |u| m / u);
                Some(crate::queue::Sample {
                    minutes: per,
                    load,
                    cpu_cores: r.cpu_minutes.map(|c| c / m / cores),
                })
            })
            .collect();
        crate::queue::fit_load(&samples)
    }

    /// The family key of a run of this kind or call, as `Run::family_key` reads it back.
    pub fn family_of(&self, kind: Option<&str>, command: &[String]) -> String {
        match kind {
            Some(k) => format!("kind {k}"),
            None => self.signature(command).1,
        }
    }

    /// The line `run` and `estimate` print.
    pub fn say(&self, label: &str, e: Option<&Estimate>) -> String {
        said(&self.clock, label, e)
    }

    // ------------------------------------------------------------------ references, for the stamps

    /// Every kind named, by a run ended or one begun.
    pub fn kinds(&mut self) -> Vec<String> {
        let starts = self.starts();
        let mut set: BTreeSet<String> = self
            .records()
            .iter()
            .filter_map(|r| r.named_kind().map(String::from))
            .collect();
        set.extend(
            starts
                .iter()
                .filter_map(|r| r.named_kind().map(String::from)),
        );
        set.into_iter().collect()
    }

    /// What a reference names: a kind ever recorded, else a call (its words made alike).
    pub fn resolve(&mut self, r: &str) -> Ref {
        let r = r.trim();
        if !r.contains(char::is_whitespace) && self.kinds().iter().any(|k| k == r) {
            return Ref::Kind(r.to_string());
        }
        let words: Vec<String> = r.split_whitespace().map(String::from).collect();
        Ref::Call(self.signature(&words).0)
    }

    pub(super) fn matches(run: &Run, what: &Ref) -> bool {
        match what {
            Ref::Kind(k) => run.named_kind() == Some(k.as_str()),
            Ref::Call(s) => run.sig.as_deref() == Some(s.as_str()),
        }
    }

    /// The latest finished run (whatever its exit) of a kind or a call.
    pub fn latest(&mut self, r: &str) -> Result<Run> {
        let what = self.resolve(r);
        let found = self
            .records()
            .iter()
            .filter(|x| !x.is_summary() && Self::matches(x, &what) && x.t1.is_some())
            .max_by(|a, b| a.t1.partial_cmp(&b.t1).unwrap_or(std::cmp::Ordering::Equal))
            .cloned();
        found.ok_or_else(|| self.unknown(r, "no finished run of"))
    }

    /// When a run of a kind or call queued now would be expected to start (`{{queue start K}}`):
    /// its class, group and tier as `lt run --queue` would give them, after every ticket there
    /// is. Writes nothing but the record's caches, as an estimate does.
    pub fn queue_start(&mut self, r: &str) -> Result<f64> {
        let e = self.estimate_ref(r)?;
        let (kind, words) = match self.resolve(r) {
            Ref::Kind(k) => (Some(k), vec![]),
            Ref::Call(_) => (None, r.split_whitespace().map(String::from).collect()),
        };
        let (sig, family) = if words.is_empty() {
            (kind.clone().unwrap_or_default(), String::new())
        } else {
            self.signature(&words)
        };
        let family = kind.as_ref().map_or(family, |k| format!("kind {k}"));
        let fit = self.load_fit(&family);
        let label = kind.clone().unwrap_or_else(|| sig.clone());
        let req = crate::queue::Request {
            ask: crate::queue::Ask {
                sel: Some(crate::queue::Sel::Match),
                ..crate::queue::Ask::default()
            },
            kind: kind.as_deref(),
            label: &label,
            call: &sig,
            expected: Some(e.minutes),
            gate_only: true,
            fit,
        };
        crate::queue::expected_start_of(&self.config.queue, &self.clock, &req)
    }

    pub fn estimate_ref(&mut self, r: &str) -> Result<Estimate> {
        let e = match self.resolve(r) {
            Ref::Kind(k) => self.estimate_best(Some(&k), None, None, false),
            Ref::Call(_) => {
                let words: Vec<String> = r.split_whitespace().map(String::from).collect();
                self.estimate_best(None, None, Some(&words), false)
            }
        };
        e.ok_or_else(|| self.unknown(r, "nothing in the record to estimate"))
    }

    /// An error naming the reference, with the nearest kind or call the record knows.
    pub fn unknown(&mut self, r: &str, what: &str) -> Error {
        let kinds = self.kinds();
        let mut known = kinds.clone();
        known.extend(self.records().iter().filter_map(|x| x.sig.clone()));
        let hint = match fsutil::nearest(r, known.iter().map(String::as_str)) {
            Some(k) => format!("; did you mean {k:?}?"),
            None if kinds.is_empty() && known.is_empty() => " (the record is empty)".into(),
            None => format!(
                " (kinds known: {})",
                kinds
                    .iter()
                    .take(12)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        Error(format!("{what} {r:?}{hint}"))
    }

    /// Runs begun and not ended. One whose process has gone from this machine is marked dead;
    /// one on another machine is believed for a day.
    pub fn in_flight(&mut self, r: Option<&str>) -> Vec<Run> {
        let starts = self.unended();
        if starts.is_empty() {
            return vec![];
        }
        let what = r.map(|r| self.resolve(r));
        let host = fsutil::hostname();
        let now = self.clock.epoch();
        let mut out = vec![];
        for mut s in starts {
            if s.host.as_deref() == Some(host.as_str()) {
                s.dead = !fsutil::process_is(s.pid.unwrap_or(0), s.pid_start);
            } else if now - s.t0.unwrap_or(0.0) > 86400.0 {
                continue;
            }
            if what.as_ref().is_none_or(|w| Self::matches(&s, w)) {
                out.push(s);
            }
        }
        out
    }

    /// The start lines with no end: no run kept by their id, and no end line (a call under
    /// `min_seconds` has one, as has a run closed by `lt log close-gone`).
    pub fn unended(&mut self) -> Vec<Run> {
        let starts = self.starts();
        if starts.is_empty() {
            return vec![];
        }
        let mut ended: BTreeSet<String> =
            self.records().iter().filter_map(|x| x.id.clone()).collect();
        ended.extend(self.ended_unkept());
        starts
            .into_iter()
            .filter(|s| s.id.as_ref().is_none_or(|id| !ended.contains(id)))
            .collect()
    }

    // ------------------------------------------------------------------ a run

    /// After a run is kept: the log brought under its caps, where it is over one.
    pub(super) fn after_kept(&self, quiet: bool) {
        crate::timer::log::clear_starts(&self.starts_dir, &self.clock.month());
        if let Some(why) = crate::timer::log::after_run(
            &self.dir,
            &self.config.log,
            self.clock.epoch(),
            &self.clock.month(),
        ) && !quiet
        {
            eprintln!("lt: {why}");
        }
    }

    /// What is known before a run starts and may bear on how long it takes, by the providers
    /// `[timer.log] features` names: the call's numbers; the machine's cores and memory; the
    /// load and the hour; runs already going; minutes since the same call last ran here and
    /// whether it failed; and the working tree (files and lines changed since then, files not
    /// committed, the build directories' age), cut short past `tree_budget_ms`. A value not
    /// read is left out, never written as a zero. `command` is already redacted.
    #[expect(
        clippy::too_many_lines,
        reason = "one stanza a feature of `[timer.log] features`, each read and kept the same way"
    )]
    pub(super) fn features(
        &mut self,
        command: &[String],
        sig: &str,
        kind: Option<&str>,
    ) -> serde_json::Map<String, Value> {
        use crate::config::Feature;
        let log = self.config.log.clone();
        let mut f = serde_json::Map::new();
        if log.has(Feature::Call) {
            let rx = &*NUMBER;
            let numbers: Vec<f64> = command
                .iter()
                .flat_map(|w| {
                    rx.captures_iter(w)
                        .filter_map(|c| c[1].parse().ok())
                        .collect::<Vec<f64>>()
                })
                .take(8)
                .collect();
            f.insert("numbers".into(), json!(numbers));
        }
        if log.has(Feature::Machine) {
            f.insert(
                "cores".into(),
                json!(std::thread::available_parallelism().map_or(1, std::num::NonZero::get)),
            );
            if let Some(m) = self.spec.as_ref().and_then(|s| s.get("memory_gb")) {
                f.insert("memory_gb".into(), m.clone());
            }
        }
        if log.has(Feature::Load) {
            f.insert("hour".into(), json!(self.clock.hour()));
            if let Some(l) = loadavg() {
                f.insert("load1".into(), json!(round1(l[0])));
                f.insert("load5".into(), json!(round1(l[1])));
            }
        }
        if log.has(Feature::InFlight) {
            let flying = self.in_flight(None).iter().filter(|s| !s.dead).count();
            f.insert("in_flight".into(), json!(flying));
        }
        if !(log.has(Feature::SinceLast) || log.has(Feature::Tree)) {
            return f;
        }
        let cwd = std::env::current_dir().unwrap_or_default();
        let here = fsutil::relative(&cwd, &self.config.root);
        // The same call run here before; with no call, the same kind anywhere.
        let same = |r: &&Run| {
            !r.is_summary()
                && if sig.is_empty() {
                    kind.is_some() && r.named_kind() == kind
                } else {
                    r.sig.as_deref() == Some(sig) && r.cwd.as_deref() == Some(here.as_str())
                }
        };
        let last = self.records().iter().rev().find(same).cloned();
        let now = self.clock.epoch();
        if log.has(Feature::SinceLast)
            && let Some(l) = &last
        {
            if let Some(t) = l.t0 {
                f.insert("since_last_min".into(), json!(((now - t) / 60.0).round()));
            }
            f.insert("last_failed".into(), json!(l.exit != Some(0)));
        }
        // A budget of nothing asks git nothing: the tree's values are left out.
        let asks_git = log.tree_budget_ms > 0;
        if log.has(Feature::Tree) {
            let deadline =
                std::time::Instant::now() + std::time::Duration::from_millis(log.tree_budget_ms);
            let committed = self
                .records()
                .iter()
                .rev()
                .find(|r| same(r) && r.commit.is_some())
                .and_then(|r| r.commit.clone());
            if asks_git
                && let Some(c) = committed
                && let Some(stat) = fsutil::git_within(&cwd, &["diff", "--shortstat", &c], deadline)
            {
                let rx = &*SHORTSTAT;
                let (mut files, mut lines) = (0u64, 0u64);
                for c in rx.captures_iter(&stat) {
                    let n: u64 = c[1].parse().unwrap_or(0);
                    if &c[2] == "file" {
                        files += n;
                    } else {
                        lines += n;
                    }
                }
                f.insert("changed_files".into(), json!(files));
                f.insert("changed_lines".into(), json!(lines));
            }
            if asks_git
                && let Some(st) = fsutil::git_within(&cwd, &["status", "--porcelain"], deadline)
            {
                let dirty = st.lines().filter(|l| !l.trim().is_empty()).count();
                f.insert("dirty".into(), json!(dirty));
            }
            if !log.build_dirs.is_empty() {
                let ages: Vec<f64> = log
                    .build_dirs
                    .iter()
                    .filter_map(|d| std::fs::metadata(d).ok()?.modified().ok())
                    .filter_map(|m| m.elapsed().ok())
                    .map(|e| e.as_secs_f64() / 60.0)
                    .collect();
                f.insert("build_dir".into(), json!(!ages.is_empty()));
                if let Some(a) = ages.iter().copied().reduce(f64::min) {
                    f.insert("build_age_min".into(), json!(a.round()));
                }
            }
        }
        f
    }

    /// What a run of this command would be, as `run` makes it and `lt config --for` says it:
    /// what it is kept as, its estimate and its place in the queue. Writes nothing but the
    /// record's caches, as an estimate does (the machine's description, a model due); `depth` is
    /// how deep in timed runs it is (a nested run never queues).
    pub fn plan(
        &mut self,
        kind: Option<&str>,
        command: &[String],
        units: Option<f64>,
        note: Option<&str>,
        ask: crate::queue::Ask,
        depth: u32,
    ) -> Plan {
        let shown = self.redacted(command);
        let (sig, family) = self.signature(command);
        let kind = kind.map(|k| crate::timer::log::redact_kind(k, &self.config.log.redact));
        let label = kind.clone().unwrap_or_else(|| sig.clone());
        let note = note.map(|n| crate::timer::log::redact_words(n, &self.config.log.redact));
        // At the background's priority: as `lt run`'s flag or the shim says, else as its queue's
        // class does (below, once the class is known).
        self.background = self.background_ask.unwrap_or(false);
        let mut estimate = self.estimate(kind.as_deref(), units, Some(command));
        // Its turn, where it queues: never inside a timed run, which would wait on its parent.
        let mut queue = (depth == 0).then(|| {
            let fit = self.load_fit(
                &kind
                    .as_ref()
                    .map_or_else(|| family.clone(), |k| format!("kind {k}")),
            );
            crate::queue::prepare(
                &self.config.queue,
                &self.clock,
                &crate::queue::Request {
                    ask,
                    kind: kind.as_deref(),
                    label: &label,
                    call: &sig,
                    expected: estimate.as_ref().map(|e| e.minutes),
                    gate_only: false,
                    fit,
                },
            )
        });
        if self.background_ask.is_none()
            && let Some(crate::queue::Prep::Queued(p)) = &mut queue
            && p.conf.classes.get(&p.class).is_some_and(|c| c.background)
        {
            self.background = true;
            estimate = self.estimate(kind.as_deref(), units, Some(command));
            p.me.expected = estimate.as_ref().map(|e| e.minutes);
        }
        if let Some(crate::queue::Prep::Queued(p)) = &mut queue {
            p.me.borrowed = estimate.as_ref().and_then(|e| e.borrowed.clone());
            p.me.background = self.background;
            if self.background {
                p.me.load_share = self.load_share(kind.as_deref(), &sig);
            }
        }
        Plan {
            depth,
            background: self.background,
            shown,
            sig,
            family,
            kind,
            label,
            note,
            estimate,
            queue,
        }
    }
}

/// The line `run` and `estimate` print, at the clock's now. A run's end is from now, not from
/// when its estimate was made: a run that waited its turn starts later than it asked.
pub(super) fn said(clock: &Clock, label: &str, e: Option<&Estimate>) -> String {
    let now = clock.epoch();
    let zone = clock.zone_name();
    let Some(e) = e else {
        return format!(
            "{label}: now {} {zone}; no earlier run of this or a similar call to go by",
            clock.show(now, None)
        );
    };
    let span = if e.runs >= 3 && e.high - e.low >= 2.0 {
        format!(", give or take {:.0} min", (e.high - e.low) / 2.0)
    } else {
        String::new()
    };
    let (borrowed, whose) = e
        .borrowed
        .as_ref()
        .map_or((String::new(), String::new()), |b| {
            ("borrowed: ".to_string(), format!(", {}", b.not_whose()))
        });
    format!(
        "{label}: now {}, about {}, ending about {} {zone} ({borrowed}from {} {}{whose}{span})",
        clock.show(now, None),
        duration(e.minutes, false),
        clock.show(now + e.minutes * 60.0, None),
        e.runs,
        basis_words(e)
    )
}

/// An estimate's basis as a line says it: `run of` where it rests on one.
pub fn basis_words(e: &Estimate) -> String {
    if e.runs == 1 {
        e.basis
            .replacen("runs of", "run of", 1)
            .replacen("similar calls", "similar call", 1)
    } else {
        e.basis.clone()
    }
}

/// What a run would be, before it starts: `Timer::plan`.
pub struct Plan {
    pub depth: u32,
    /// Run at the background's priority (as the flag, the shim or its class asks).
    pub background: bool,
    /// The command as it may be kept (redacted).
    pub shown: Vec<String>,
    /// The call made alike, and its family.
    pub sig: String,
    pub family: String,
    /// Its kind, redacted; None where it is known by its call.
    pub kind: Option<String>,
    /// What it is called in what it says: its kind, else its call.
    pub label: String,
    pub note: Option<String>,
    /// The tree's estimate, which the run says, keeps and queues by.
    pub estimate: Option<Estimate>,
    /// Its place in the queue; None inside a timed run, which never queues.
    pub queue: Option<crate::queue::Prep>,
}

/// What a run says of itself: `lt run` on standard output, nothing (`--quiet`), or what a
/// shim is told to say, on standard error so the program's own output is untouched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speech {
    Stdout,
    Quiet,
    Stderr { before: bool, after: bool },
}
