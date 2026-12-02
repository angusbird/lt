// SPDX-License-Identifier: MIT OR Apache-2.0
//! What `lt await` reads of runs, read alone: the start lines of this checkout and of the
//! user's other checkouts, the queues' tickets, and this checkout's record.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::clock::{Clock, duration};
use crate::config::Config;
use crate::fsutil;
use crate::queue::{QueueConf, Ticket};
use crate::timer::{Run, Timer};

/// The start lines' months read: as the timer reads them.
const MONTHS: usize = 4;
/// The newest runs of a kind that say what is left of a late run: as many as the estimate
/// keeps for its median.
const NEWEST: usize = 20;
/// The shortest beginning of an id that names a run.
const SHORTEST: usize = 4;

/// What is kept of runs, as read once.
pub(super) struct Kept {
    /// Every run seen, by id.
    runs: BTreeMap<String, Known>,
    /// This checkout's record: the runs ended, for what is left of a late run.
    record: Vec<Run>,
    /// The tickets of each queue, with the queue's configuration, for when a waiting run is
    /// expected to start.
    queues: Vec<(QueueConf, Vec<Ticket>)>,
}

/// One run, as what is kept of it says.
#[derive(Clone, Debug, Default)]
pub(super) struct Known {
    pub(super) id: String,
    /// Its kind, or its call where it has none.
    pub(super) kind: String,
    /// Begun from this checkout.
    pub(super) here: bool,
    pub(super) start: Option<Value>,
    group: Option<(i64, Option<u64>)>,
    end: Option<Value>,
    left: Option<Value>,
    pub(super) ticket: Option<Ticket>,
    /// Which queue its ticket is in (an index into `Kept::queues`).
    queue: usize,
    kept: Option<Run>,
    /// A held run's (`#N`): the id of the run its attempt is, where one has started.
    pub(super) run_id: Option<String>,
    /// A held run's: when its latest attempt began (its `running` line), and its estimate.
    pub(super) running: Option<(f64, Option<f64>)>,
    /// A held run, or a run its class deferred: where it stands as the held runs' files say.
    pub(super) held: Option<HeldNow>,
    /// A deferred run's: when it was held, for which is the last run begun here.
    pub(super) added: Option<f64>,
    /// A held run named by the id its class deferred it as: that id, said beside `#N`.
    pub(super) deferred_as: Option<String>,
    /// The order its latest start or leaving line was read in: of two begun in the same
    /// instant, the later kept.
    seq: usize,
}

/// Where a held run stands, as its files say (`held::State`), read with the rest.
#[derive(Clone, Debug)]
#[cfg_attr(not(feature = "held"), allow(dead_code))]
pub(super) enum HeldNow {
    /// Waiting for its window; when its window's plan has it end, and its estimate.
    Held {
        window: String,
        end: Option<(f64, Option<f64>)>,
    },
    /// Started: its attempt's start line says the rest.
    Running,
    Ended {
        exit: Option<i32>,
        t0: Option<f64>,
        t1: Option<f64>,
        minutes: Option<f64>,
    },
    /// Stopped while it ran, and by whom.
    Stopped { by: Option<String> },
    /// Being stopped: going until its attempt is over; since then, its starter's process.
    Stopping {
        t0: f64,
        pid: Option<(i64, Option<u64>)>,
    },
    /// Over without running (cancelled, left for good, set aside), or a later lt's: why.
    Over { why: String },
    /// A run its class deferred, named by its own id: held as `#n` for `window`.
    Deferred { n: u64, window: String },
}

/// Where a run stands.
#[derive(Clone, Debug)]
pub(super) enum Now {
    /// Held for later, for its window: when the window's plan has it end, and its estimate.
    #[cfg_attr(not(feature = "held"), allow(dead_code))]
    Held {
        window: String,
        end: Option<(f64, Option<f64>)>,
    },
    /// A held run stopped while it ran, and by whom.
    #[cfg_attr(not(feature = "held"), allow(dead_code))]
    Stopped { by: Option<String> },
    /// Waiting its turn in a queue, since then.
    Waiting {
        since: f64,
        pid: i64,
        start: Option<u64>,
    },
    /// Going: started then, with the estimate it started with; its lt's process.
    Going {
        t0: f64,
        estimate: Option<f64>,
        pid: Option<(i64, Option<u64>)>,
    },
    /// Ended, with its exit (where kept).
    Ended {
        exit: Option<i32>,
        t0: Option<f64>,
        t1: Option<f64>,
        minutes: Option<f64>,
    },
    /// Its lt gone and nothing of its end kept (nor anything of its command still running).
    Lost { t0: f64 },
    /// It will not run now (it left the queue, was cancelled or deferred), and why, in words.
    Left { why: String },
}

impl Now {
    /// The process waited on, where there is one here: its pid and start.
    pub(super) fn pid(&self) -> Option<(i64, Option<u64>)> {
        match self {
            Now::Waiting { pid, start, .. } => Some((*pid, *start)),
            Now::Going { pid, .. } => *pid,
            Now::Held { .. }
            | Now::Stopped { .. }
            | Now::Ended { .. }
            | Now::Lost { .. }
            | Now::Left { .. } => None,
        }
    }

    pub(super) fn word(&self) -> &'static str {
        match self {
            Now::Waiting { .. } => "waiting",
            Now::Going { .. } => "going",
            Now::Ended { .. } => "ended",
            Now::Lost { .. } => "lost",
            Now::Left { .. } => "left",
            Now::Held { .. } => "held",
            Now::Stopped { .. } => "stopped",
        }
    }
}

impl Known {
    /// A run known so far by its id alone.
    #[cfg_attr(not(feature = "held"), allow(dead_code))]
    pub(super) fn named(id: String) -> Known {
        Known {
            id,
            ..Known::default()
        }
    }

    /// How a line names it: `KIND (ID)`, or a held run's `#N KIND`, with its attempt's run.
    pub(super) fn name(&self) -> String {
        if !self.id.starts_with('#') {
            return format!("{} ({})", self.kind, self.id);
        }
        let words: Vec<String> = [
            self.run_id.as_ref().map(|r| format!("run {r}")),
            self.deferred_as
                .as_ref()
                .map(|d| format!("deferred as {d}")),
        ]
        .into_iter()
        .flatten()
        .collect();
        if words.is_empty() {
            format!("{} {}", self.id, self.kind)
        } else {
            format!("{} {} ({})", self.id, self.kind, words.join("; "))
        }
    }

    /// Where a held run stands, where its files settle it; None where its attempt's start
    /// line says (it is going).
    fn held_now(&self) -> Option<Now> {
        Some(match self.held.as_ref()? {
            HeldNow::Held { window, end } => Now::Held {
                window: window.clone(),
                end: *end,
            },
            HeldNow::Deferred { n, window } => Now::Left {
                why: format!(
                    "deferred to the window {window} as #{n} (lt await #{n} waits through the window)"
                ),
            },
            HeldNow::Over { why } => Now::Left { why: why.clone() },
            HeldNow::Stopped { by } => Now::Stopped { by: by.clone() },
            HeldNow::Stopping { t0, pid } => Now::Going {
                t0: *t0,
                estimate: self.running.and_then(|r| r.1),
                pid: *pid,
            },
            HeldNow::Ended {
                exit,
                t0,
                t1,
                minutes,
            } => Now::Ended {
                exit: *exit,
                t0: *t0,
                t1: *t1,
                minutes: *minutes,
            },
            HeldNow::Running => {
                if self.start.is_some() || self.end.is_some() || self.kept.is_some() {
                    return None;
                }
                // Begun, its start line not yet kept: going, waited on by the files.
                let (t0, estimate) = self.running.unwrap_or((0.0, None));
                Now::Going {
                    t0,
                    estimate,
                    pid: None,
                }
            }
        })
    }

    /// Where it stands now, by what is kept and by whether its processes are there.
    pub(super) fn now(&self) -> Now {
        if let Some(n) = self.held_now() {
            return n;
        }
        let t0 = self.start.as_ref().and_then(|s| s["t0"].as_f64());
        if let Some(e) = &self.end {
            if e["closed"] == "gone" {
                return Now::Lost {
                    t0: t0.unwrap_or(0.0),
                };
            }
            let t1 = e["t1"].as_f64();
            return Now::Ended {
                exit: e["exit"].as_i64().map(|x| x as i32),
                t0,
                t1,
                minutes: self
                    .kept
                    .as_ref()
                    .and_then(|r| r.minutes)
                    .or_else(|| Some((t1? - t0?) / 60.0)),
            };
        }
        if let Some(r) = &self.kept {
            return Now::Ended {
                exit: r.exit,
                t0: r.t0,
                t1: r.t1,
                minutes: r.minutes,
            };
        }
        if let Some(l) = &self.left {
            return Now::Left {
                why: format!("left the queue ({})", l["why"].as_str().unwrap_or("left")),
            };
        }
        if let Some(s) = &self.start {
            let estimate = s["estimated"].as_f64();
            let t0 = t0.unwrap_or(0.0);
            // Begun on another machine: whether its lt lives cannot be asked from here.
            if s["host"].as_str() != Some(fsutil::hostname().as_str()) {
                return Now::Going {
                    t0,
                    estimate,
                    pid: None,
                };
            }
            let pid = s["pid"].as_i64().unwrap_or(0);
            let start = s["pid_start"].as_u64();
            if fsutil::process_is(pid, start) {
                return Now::Going {
                    t0,
                    estimate,
                    pid: Some((pid, start)),
                };
            }
            // Its lt gone while its command's processes still run: going, and waited on by
            // the files alone.
            if let Some((g, g0)) = self.group
                && fsutil::group_lives(g, g0)
            {
                return Now::Going {
                    t0,
                    estimate,
                    pid: None,
                };
            }
            return Now::Lost { t0 };
        }
        if let Some(t) = &self.ticket {
            let start = (t.pid_start != 0).then_some(t.pid_start);
            if t.host == fsutil::hostname() && fsutil::process_is(i64::from(t.pid), start) {
                return match t.started {
                    // Its turn come, its start line a moment away.
                    Some(s) => Now::Going {
                        t0: s,
                        estimate: t.expected,
                        pid: Some((i64::from(t.pid), start)),
                    },
                    None => Now::Waiting {
                        since: t.came,
                        pid: i64::from(t.pid),
                        start,
                    },
                };
            }
        }
        Now::Lost {
            t0: t0.unwrap_or(0.0),
        }
    }

    /// When it was last heard of beginning: its start, else its coming to the queue, else its
    /// leaving.
    fn latest(&self) -> (f64, usize) {
        let s = self.start.as_ref().and_then(|s| s["t0"].as_f64());
        let t = self.ticket.as_ref().map(|t| t.came);
        let l = self.left.as_ref().and_then(|l| l["t"].as_f64());
        (s.or(t).or(l).or(self.added).unwrap_or(0.0), self.seq)
    }
}

impl Kept {
    /// Everything lt keeps of runs, read now.
    pub(super) fn read(c: &Config) -> Kept {
        let mut runs: BTreeMap<String, Known> = BTreeMap::new();
        let here = c.state_dir.clone();
        let mut seq = 0;
        lines_of(&here, true, &mut runs, &mut seq);
        for other in crate::state::all_states() {
            if other.dir != here {
                lines_of(&other.dir, false, &mut runs, &mut seq);
            }
        }
        let root = crate::state::real_root(&c.root).display().to_string();
        let mut queues = vec![];
        let mut confs: Vec<&QueueConf> = vec![&c.queue.default];
        confs.extend(c.queue.named.values());
        for (i, conf) in confs.into_iter().enumerate() {
            let tickets = crate::queue::dir_of(conf)
                .map(|d| tickets_in(&d))
                .unwrap_or_default();
            for t in &tickets {
                let Some(id) = t.run.clone() else { continue };
                let k = runs.entry(id.clone()).or_insert_with(|| Known {
                    id,
                    kind: t.label.clone(),
                    ..Known::default()
                });
                k.here |= t.root.as_deref() == Some(root.as_str());
                k.ticket = Some(t.clone());
                k.queue = i;
            }
            queues.push((conf.clone(), tickets));
        }
        let record = Timer::new(c.clone())
            .map(|mut t| t.records().to_vec())
            .unwrap_or_default();
        for r in &record {
            if let Some(id) = &r.id
                && let Some(k) = runs.get_mut(id)
            {
                k.kept = Some(r.clone());
            }
        }
        #[cfg(feature = "held")]
        if let Ok(clock) = c.clock() {
            super::held::add(c, &clock, &mut runs);
        }
        Kept {
            runs,
            record,
            queues,
        }
    }

    /// The run of this id, as now read (an empty one where it is no longer read).
    pub(super) fn known(&self, id: &str) -> Known {
        self.runs.get(id).cloned().unwrap_or_else(|| {
            let mut k = self.record_run(id).unwrap_or_default();
            k.id = id.to_string();
            k
        })
    }

    /// A run of this checkout's record alone (an older lt's, or one whose start lines are gone).
    fn record_run(&self, id: &str) -> Option<Known> {
        let r = self.record.iter().find(|r| r.id.as_deref() == Some(id))?;
        Some(Known {
            id: id.to_string(),
            kind: r.kind.clone().unwrap_or_default(),
            here: true,
            kept: Some(r.clone()),
            ..Known::default()
        })
    }

    /// Whether a run of this kind is known here: going, waiting or ended.
    fn is_kind(&self, n: &str) -> bool {
        self.runs.values().any(|k| k.here && k.kind == n)
            || self.record.iter().any(|r| r.kind.as_deref() == Some(n))
    }

    /// When the queue expects this waiting run to start, as a waiter reckons it of itself.
    pub(super) fn queue_start(&self, k: &Known, clock: &Clock) -> Option<f64> {
        let me = k.ticket.as_ref()?;
        let (conf, all) = self.queues.get(k.queue)?;
        crate::queue::expected_start(
            clock,
            me,
            all,
            &[],
            conf.age_step,
            crate::queue::slots_of(me, &conf.classes),
        )
    }

    /// What is left of a late run, in minutes, from the newest runs of its kind on its machine
    /// that ended well: those that took longer than it has so far, their middle less what it
    /// has taken. With how many took longer and how many there were; None where none did.
    pub(super) fn left_minutes(&self, k: &Known, taken: f64) -> Option<(f64, usize, usize)> {
        let (runs, longer) = self.longer(k, taken);
        if longer.is_empty() {
            return None;
        }
        let mut l = longer;
        l.sort_by(f64::total_cmp);
        let mid = if l.len() % 2 == 1 {
            l[l.len() / 2]
        } else {
            f64::midpoint(l[l.len() / 2 - 1], l[l.len() / 2])
        };
        Some((mid - taken, l.len(), runs))
    }

    /// The runs a late run is read against, and the minutes of those that took longer.
    fn longer(&self, k: &Known, taken: f64) -> (usize, Vec<f64>) {
        let machine = k.start.as_ref().and_then(|s| s["machine"].as_str());
        let mut same: Vec<&Run> = self
            .record
            .iter()
            .filter(|r| {
                !r.is_summary()
                    && r.exit == Some(0)
                    && r.kind.as_deref() == Some(k.kind.as_str())
                    && (machine.is_none() || r.machine.as_deref() == machine)
            })
            .collect();
        same.sort_by(|a, b| b.t1.unwrap_or(0.0).total_cmp(&a.t1.unwrap_or(0.0)));
        same.truncate(NEWEST);
        let longer = same
            .iter()
            .filter_map(|r| r.minutes)
            .filter(|m| *m > taken)
            .collect();
        (same.len(), longer)
    }

    /// What is left of a late run, in words, with what it rests on.
    pub(super) fn left_words(&self, k: &Known, taken: f64) -> String {
        if let Some((m, longer, of)) = self.left_minutes(k, taken) {
            return format!(
                "about {} left, by {longer} of its {of} runs that took longer",
                duration(m, false)
            );
        }
        let (of, _) = self.longer(k, taken);
        if of == 0 {
            "no run of it here to say what is left".into()
        } else {
            format!("longer than any of its {of} runs before; nothing to say what is left")
        }
    }
}

/// The start lines of one checkout's state (its newest months), into `runs` by id.
fn lines_of(state: &Path, here: bool, runs: &mut BTreeMap<String, Known>, seq: &mut usize) {
    let segs = crate::timer::log::segments(&state.join("runs"), "starts");
    let from = segs.len().saturating_sub(MONTHS);
    for seg in &segs[from..] {
        let Ok(text) = std::fs::read_to_string(&seg.path) else {
            continue;
        };
        for v in text
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        {
            take_line(v, here, runs, seq);
        }
    }
}

/// One start line (a start, a group, an end, a leaving) into `runs` by its run's id.
fn take_line(v: Value, here: bool, runs: &mut BTreeMap<String, Known>, seq: &mut usize) {
    let Some(id) = v["id"].as_str().filter(|i| !i.is_empty()) else {
        return;
    };
    let k = runs.entry(id.to_string()).or_insert_with(|| Known {
        id: id.to_string(),
        ..Known::default()
    });
    k.here |= here;
    *seq += 1;
    if matches!(v["event"].as_str(), Some("start" | "left")) {
        k.seq = *seq;
    }
    match v["event"].as_str() {
        Some("start") => {
            k.kind = v["kind"].as_str().unwrap_or_default().to_string();
            k.start = Some(v);
        }
        Some("group") => {
            if let Some(g) = v["pgid"].as_i64() {
                k.group = Some((g, v["pgid_start"].as_u64()));
            }
        }
        Some("end") => k.end = Some(v),
        Some("left") => {
            if k.kind.is_empty() {
                k.kind = v["kind"].as_str().unwrap_or_default().to_string();
            }
            k.left = Some(v);
        }
        _ => {}
    }
}

#[cfg(test)]
impl Kept {
    /// What these start lines of this checkout say, with no ticket and no record.
    pub(super) fn of_lines(lines: &[Value]) -> Kept {
        let mut runs = BTreeMap::new();
        let mut seq = 0;
        for v in lines {
            take_line(v.clone(), true, &mut runs, &mut seq);
        }
        Kept {
            runs,
            record: vec![],
            queues: vec![],
        }
    }
}

/// The tickets in a queue's directory, read alone: none removed, none rewritten.
fn tickets_in(dir: &Path) -> Vec<Ticket> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return vec![];
    };
    rd.flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p: PathBuf| std::fs::read_to_string(p).ok())
        .filter_map(|s| serde_json::from_str::<Ticket>(&s).ok())
        .collect()
}

/// Which of two runs began later, for the held runs' reader.
#[cfg(feature = "held")]
pub(super) fn later_of(a: &Known, b: &Known) -> std::cmp::Ordering {
    later(a, b)
}

/// Which of two runs began later: by time, then by the order kept.
fn later(a: &Known, b: &Known) -> std::cmp::Ordering {
    let (ta, sa) = a.latest();
    let (tb, sb) = b.latest();
    ta.total_cmp(&tb).then(sa.cmp(&sb))
}

/// The ids the names given stand for, or the words that say why one names none.
pub(super) fn resolve(
    kept: &Kept,
    ask: &super::Ask,
    clock: &Clock,
) -> std::result::Result<Vec<String>, String> {
    let names = &ask.runs;
    if names.is_empty() && ask.kinds.is_empty() && ask.ids.is_empty() {
        return kept
            .runs
            .values()
            .filter(|k| k.here)
            .max_by(|a, b| later(a, b))
            .map(|k| vec![k.id.clone()])
            .ok_or_else(|| "not found: no run started here".to_string());
    }
    let mut found = vec![];
    for n in names {
        // A held run, by its number.
        if n.starts_with('#') {
            if !kept.runs.contains_key(n.as_str()) {
                return Err(format!("not found: no run held here as {n}"));
            }
            found.push(n.clone());
            continue;
        }
        // A name that is both a kind known here and an id's beginning is never guessed at.
        let id = match by_id(kept, n)? {
            Some(id) if kept.is_kind(n) => {
                return Err(format!(
                    "not found: {n:?} is a kind here and the beginning of run {id}'s id: say which, with --kind {n} or --id {n}"
                ));
            }
            Some(id) => id,
            None => by_kind(kept, n, clock)?,
        };
        found.push(id);
    }
    for i in &ask.ids {
        if i.len() < SHORTEST {
            return Err(format!(
                "not found: {i:?} is too short to name a run: give at least {SHORTEST} characters of its id"
            ));
        }
        found.push(by_id(kept, i)?.ok_or_else(|| {
            format!("not found: no run's id begins {i:?}, here or in another checkout of yours")
        })?);
    }
    for k in &ask.kinds {
        found.push(by_kind(kept, k, clock)?);
    }
    let mut ids: Vec<String> = vec![];
    for id in found {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// The run whose id begins so, where one does; two that do are an error naming both.
fn by_id(kept: &Kept, n: &str) -> std::result::Result<Option<String>, String> {
    if n.len() < SHORTEST {
        return Ok(None);
    }
    let mut found: Vec<&str> = kept
        .runs
        .keys()
        .map(String::as_str)
        .filter(|id| id.starts_with(n))
        .collect();
    for r in &kept.record {
        if let Some(id) = r.id.as_deref()
            && id.starts_with(n)
            && !found.contains(&id)
        {
            found.push(id);
        }
    }
    match found.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some((*one).to_string())),
        many => Err(format!(
            "not found: {n:?} begins more than one run ({}); give more of its id",
            many.join(", ")
        )),
    }
}

/// The run of this kind going or waiting here, the latest begun; none, the words that say so
/// and name the latest of the kind that ended here.
fn by_kind(kept: &Kept, n: &str, clock: &Clock) -> std::result::Result<String, String> {
    let of_kind = || kept.runs.values().filter(|k| k.here && k.kind == n);
    if let Some(k) = of_kind()
        .filter(|k| matches!(k.now(), Now::Going { .. } | Now::Waiting { .. }))
        .max_by(|a, b| later(a, b))
    {
        return Ok(k.id.clone());
    }
    // None going or waiting: a run of it its class deferred, which says where it went.
    if let Some(k) = of_kind()
        .filter(|k| matches!(k.held, Some(HeldNow::Deferred { .. })))
        .max_by(|a, b| later(a, b))
    {
        return Ok(k.id.clone());
    }
    let last = of_kind()
        .filter_map(|k| match k.now() {
            Now::Ended { t1: Some(t1), .. } => Some((t1, k.id.clone())),
            _ => None,
        })
        .max_by(|a, b| a.0.total_cmp(&b.0));
    Err(match last {
        Some((t1, id)) => format!(
            "not found: no run {n:?} going or waiting here; its last here, {id}, ended {} (lt await {id} to read it)",
            clock.show(t1, None)
        ),
        None => {
            format!("not found: no run {n:?} going or waiting here, and none ended here lately")
        }
    })
}
