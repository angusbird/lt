// SPDX-License-Identifier: MIT OR Apache-2.0
//! The configuration: what each key means, its default, and what is checked of it.
//!
//! The levels it is read from (the user's, the project's, a directory tree's, the
//! environment), how they combine and what trust holds back are `levels`'. Every key is
//! optional and has a default; a key or a table this does not know is an error naming its
//! file and line, so a misspelt key is never silently ignored.

use std::path::{Path, PathBuf};

use regex::Regex;

use crate::bail;
use crate::clock::Clock;
use crate::error::{Error, Result};
use crate::name::{Name, of};

mod example;
mod file;
mod issues;
mod queue;
pub mod resolve;
pub mod shape;
#[cfg(test)]
mod tests;
mod timer;
pub use example::EXAMPLE;
pub(crate) use file::FileT;
use file::{
    Amount, ArchiveT, DataT, IndexT, IssuesT, LogT, ModelT, QueueT, RequestsT, TrackerT, WindowT,
};
pub use file::{parse_bytes, parse_days};
pub use issues::{Archive, Bodies, Group, Index, Level, Tracker, TrackerKind};
use issues::{tracker_name_ok, tracker_of};
use queue::queues_of;
pub use timer::{Feature, Log, ModelConf, Over, STOP_GRACE, Use};
use timer::{log_of, model_of};

pub const NAME: &str = crate::levels::NAME;

#[derive(Clone, Debug)]
pub struct Config {
    /// The file read, if there was one.
    pub path: Option<PathBuf>,
    /// The project's root: the file's directory, or the working directory with no file.
    pub root: PathBuf,
    pub zone: Option<String>,
    /// Where the record is kept, in the project: `runs/` and nothing else.
    pub data_dir: PathBuf,
    /// The user's own directory for this checkout (`state::project_dir`): each tracker's copy,
    /// the shims, the start lines of runs in flight. Never in the project.
    pub state_dir: PathBuf,
    /// The user's caches for this checkout: the models.
    pub cache_dir: PathBuf,
    pub min_seconds: f64,
    /// Seconds a stopped run's processes have after the stop before they are killed (finding
    /// (c)): `[timer] stop_grace`.
    pub stop_grace: f64,
    pub history: usize,
    pub log: Log,
    pub model: ModelConf,
    /// `[queue]`: runs that wait their turn.
    pub queue: crate::queue::Queues,
    /// `[await]`: how long `lt await` sleeps at most, and how far past a run's estimate.
    pub await_: crate::awaiting::Conf,
    /// The trackers, by name.
    pub trackers: std::collections::BTreeMap<String, Tracker>,
    /// The one `lt issue` uses without `--tracker`.
    pub default_tracker: Option<String>,
    /// The levels read, where each key came from, and what is held back.
    pub levels: crate::levels::Merged,
}

/// How old a tracker's copy may be before a read brings it up to date, in minutes, where no
/// level says (`stale_minutes`).
pub const STALE_MINUTES: f64 = 30.0;

impl Config {
    pub fn runs_dir(&self) -> PathBuf {
        self.data_dir.join("runs")
    }

    /// Where a tracker's copy is kept: in the user's state, never the project's.
    pub fn issues_dir(&self, tracker: &Name<of::Config>) -> PathBuf {
        tracker.path_in(&self.state_dir.join("issues"))
    }

    /// The project's installed shims (the directory put on `PATH`): in the user's state.
    pub fn shims_dir(&self) -> PathBuf {
        self.state_dir.join("shims")
    }

    /// The start lines of runs in flight: in the user's state, beside nothing a repository
    /// can ship.
    pub fn starts_dir(&self) -> PathBuf {
        self.state_dir.join("runs")
    }

    pub fn clock(&self) -> Result<Clock> {
        Clock::new(self.zone.as_deref())
    }

    /// The tracker named, or the default: the one `[issues] default` names, or the only one.
    pub fn tracker(&self, name: Option<&str>) -> Result<&Tracker> {
        let name = match name.or(self.default_tracker.as_deref()) {
            Some(n) => n.to_string(),
            None if self.trackers.len() == 1 => {
                self.trackers.keys().next().cloned().unwrap_or_default()
            }
            None if self.trackers.is_empty() => {
                if let Some(h) = self
                    .levels
                    .held
                    .iter()
                    .find(|h| h.key.starts_with("trackers."))
                {
                    bail!(
                        "{} sets {} = {}, but is not allowed yet: `lt allow` (it says what it allows first)",
                        h.path.display(),
                        h.key,
                        h.value
                    );
                }
                bail!(
                    "{} names no tracker: add [trackers.NAME] with kind = \"github\" and repo = \"owner/name\", or kind = \"files\" and dir = \"DIR\"",
                    self.where_()
                )
            }
            None => bail!(
                "several trackers ({}): name one with --tracker, or set [issues] default",
                self.trackers.keys().cloned().collect::<Vec<_>>().join(", ")
            ),
        };
        if let Some(t) = self.trackers.get(&name) {
            return Ok(t);
        }
        if let Some(h) = self
            .levels
            .held
            .iter()
            .find(|h| h.key.starts_with(&format!("trackers.{name}.")))
        {
            bail!(
                "{} sets {} = {}, but is not allowed yet: `lt allow` (it says what it allows first)",
                h.path.display(),
                h.key,
                h.value
            );
        }
        bail!(
            "no tracker {name:?}{}",
            if self.trackers.is_empty() {
                String::new()
            } else {
                format!(
                    " (there are {})",
                    self.trackers.keys().cloned().collect::<Vec<_>>().join(", ")
                )
            }
        )
    }

    fn where_(&self) -> String {
        self.path
            .as_ref()
            .map_or_else(|| "the configuration".into(), |p| p.display().to_string())
    }

    /// Parse a configuration file's text, for the file at `path`.
    pub fn parse(path: &Path, text: &str) -> Result<Config> {
        let at = path.display();
        let f: FileT = toml::from_str(text)
            .map_err(|e| Error(format!("{at}: {}", e.to_string().trim_end())))?;
        let root = path
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        Config::build(Some(path.to_path_buf()), root, f)
    }

    fn build(path: Option<PathBuf>, root: PathBuf, f: FileT) -> Result<Config> {
        let at = path
            .as_ref()
            .map_or_else(|| "the configuration".into(), |p| p.display().to_string());
        time_keys(&f, &at)?;
        let log = log_of(&f.timer.log, &at, &root)?;
        let model = model_of(&f.timer.model, &at)?;
        let queue = queues_of(&f.queue, &f.queues, &at, &root, true)?;
        let await_ = crate::awaiting::Conf::of(f.await_.max.as_deref(), f.await_.past.as_deref())
            .map_err(|e| Error(format!("{at}: [await] {e}")))?;
        let mut trackers = std::collections::BTreeMap::new();
        for (name, t) in &f.trackers {
            trackers.insert(name.clone(), tracker_of(name, t, &f.issues, &at, &root)?);
        }
        if let Some(d) = &f.issues.default
            && !trackers.contains_key(d)
        {
            bail!("{at}: [issues] default names {d:?}, which is no [trackers.NAME]");
        }
        let dir = expand_home(&f.data.dir);
        let data_dir = if dir.is_absolute() {
            dir
        } else {
            root.join(dir)
        };
        // No home and no XDG_STATE_HOME: a path no write can reach, so each write that needs it
        // fails naming it, and nothing falls back into the project.
        let state_dir = crate::state::project_dir(&root)
            .unwrap_or_else(|| PathBuf::from("/nonexistent/linear-time-state"));
        let cache_dir = crate::state::cache_dir(&root)
            .unwrap_or_else(|| PathBuf::from("/nonexistent/linear-time-cache"));
        Ok(Config {
            path,
            root,
            zone: f.time.zone,
            data_dir,
            state_dir,
            cache_dir,
            min_seconds: f.timer.min_seconds,
            stop_grace: f.timer.stop_grace,
            history: f.timer.history,
            log,
            model,
            queue,
            await_,
            trackers,
            default_tracker: f.issues.default,
            levels: crate::levels::Merged::default(),
        })
    }

    /// Every key and its value in force, for `lt config`.
    pub fn describe(&self, origin: bool) -> String {
        let text = self.describe_plain();
        if !origin {
            return text;
        }
        let key = Regex::new(r"^([a-z_][a-z0-9_.]*) = ").expect("a fixed pattern");
        let mut section = String::new();
        let mut out = vec![];
        for line in text.lines() {
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name.to_string();
                out.push(line.to_string());
            } else if let Some(k) = key.captures(line) {
                let path = format!("{section}.{}", &k[1]);
                out.push(format!("{line}    # {}", self.levels.origin(&path)));
            } else {
                out.push(line.to_string());
            }
        }
        out.join("\n")
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one line per key of the configuration, in the order `lt config` prints them"
    )]
    fn describe_plain(&self) -> String {
        let shown = |v: Option<&str>| v.map_or_else(|| "(not set)".into(), |s| format!("{s:?}"));
        let mut out = vec![format!(
            "# {}",
            self.path.as_ref().map_or_else(
                || "no configuration file: the defaults".into(),
                |p| p.display().to_string()
            )
        )];
        out.push("[time]".into());
        out.push(format!(
            "zone = {}    # where not set, the system's",
            shown(self.zone.as_deref())
        ));
        out.push("[data]".into());
        out.push(format!("dir = {:?}", self.data_dir.display().to_string()));
        out.push("[await]".into());
        out.extend(self.await_.lines());
        out.push("[timer]".into());
        out.push(format!("min_seconds = {}", self.min_seconds));
        out.push(format!("stop_grace = {}", self.stop_grace));
        out.push(format!("history = {}", self.history));
        let l = &self.log;
        out.push("[timer.log]".into());
        out.push(format!(
            "features = {:?}",
            l.features.iter().map(|f| f.word()).collect::<Vec<_>>()
        ));
        out.push(format!("tree_budget_ms = {}", l.tree_budget_ms));
        out.push(format!("argv = {}", l.argv));
        out.push(format!(
            "build_dirs = {:?}",
            l.build_dirs
                .iter()
                .map(|d| d.display().to_string())
                .collect::<Vec<_>>()
        ));
        out.push(format!("keep_runs = {}", l.keep_runs));
        out.push(format!("keep_bytes = {}", l.keep_bytes));
        out.push(format!("keep_for = \"{:.0} days\"", l.keep_for_days));
        out.push(format!("over = {:?}", l.over.word()));
        for (name, rx) in &l.redact {
            out.push(format!("redact.{name} = {:?}", rx.as_str()));
        }
        let m = &self.model;
        out.push("[timer.model]".into());
        out.push(format!(
            "use = {:?}    # auto | neighbours | tree",
            m.use_.word()
        ));
        out.push(format!("switch_margin = {}", m.switch_margin));
        out.push(format!("switch_min_runs = {}", m.switch_min_runs));
        out.push(format!("switch_back_margin = {}", m.switch_back_margin));
        out.push(format!("switch_confidence = {}", m.switch_confidence));
        out.push(format!("k = {}", m.k));
        out.push(match m.clusters {
            None => "clusters = \"auto\"".into(),
            Some(n) => format!("clusters = {n}"),
        });
        out.push(format!("max_clusters = {}", m.max_clusters));
        out.push(format!("exemplars = {}", m.exemplars));
        out.push(format!("max_bytes = {}", m.max_bytes));
        out.push(format!("half_life = \"{} days\"", m.half_life_days));
        out.push(format!("min_runs = {}", m.min_runs));
        out.push(format!("rebuild_after_runs = {}", m.rebuild_after_runs));
        out.push(format!("rebuild_after = \"{} days\"", m.rebuild_after_days));
        out.push(format!("rebuild_budget_ms = {}", m.rebuild_budget_ms));
        out.push(format!("range = [{}, {}]", m.range[0], m.range[1]));
        out.push(format!("scope = {}", m.scope));
        out.push(format!(
            "share = {:?}",
            if m.share_user { "user" } else { "none" }
        ));
        let qs = std::iter::once(("queue".to_string(), &self.queue.default)).chain(
            self.queue
                .named
                .iter()
                .map(|(n, q)| (format!("queues.{n}"), q)),
        );
        for (head, q) in qs {
            out.push(format!("[{head}]"));
            out.push(format!("enabled = {}", q.enabled));
            out.push(format!("poll = \"{} s\"", q.poll));
            out.push(format!("max_wait = \"{} s\"", q.max_wait));
            out.push(format!(
                "then = {:?}",
                format!("{:?}", q.then).to_lowercase()
            ));
            out.push(format!("age_step = \"{} s\"", q.age_step));
            if let Some(g) = &q.group {
                out.push(format!("group = {g:?}"));
            }
            for c in q.classes.values() {
                out.push(format!(
                    "# class {}: at_once {}, load_under {}, policy {}",
                    c.name,
                    c.at_once.map_or("any".into(), |n| n.to_string()),
                    c.load_under.map_or("none".into(), |n| n.to_string()),
                    if c.auto {
                        format!(
                            "auto (max_slowdown {})",
                            c.max_slowdown.unwrap_or(crate::queue::DEFAULT_MAX_SLOWDOWN)
                        )
                    } else {
                        "plain".into()
                    }
                ));
            }
            for g in q.groups.values() {
                out.push(format!(
                    "# group {}: {}{} tier(s)",
                    g.name,
                    if g.exempt { "exempt; " } else { "" },
                    g.tiers.len()
                ));
            }
        }
        if self.trackers.is_empty() {
            out.push("# no [trackers.NAME]: `lt issue` is off".into());
        }
        if let Some(d) = &self.default_tracker {
            out.push("[issues]".into());
            out.push(format!("default = {d:?}"));
        }
        for (name, g) in &self.trackers {
            out.push(format!("[trackers.{name}]"));
            match &g.kind {
                TrackerKind::Github { repo } => {
                    out.push("kind = \"github\"".into());
                    out.push(format!("repo = {repo:?}"));
                }
                TrackerKind::Files {
                    dir,
                    author,
                    read_only,
                } => {
                    out.push("kind = \"files\"".into());
                    out.push(format!("dir = {:?}", dir.display().to_string()));
                    out.push(format!("author = {}", shown(author.as_deref())));
                    out.push(format!("read_only = {read_only}"));
                }
            }
            if let Some(d) = &g.pages {
                out.push(format!("pages = {:?}", d.display().to_string()));
            }
            out.push(format!("stale_minutes = {}", g.stale_minutes));
            out.push(format!(
                "mark = {}",
                shown(g.mark.as_ref().map(Regex::as_str))
            ));
            for (view, sql) in &g.views {
                out.push(format!("views.{view} = {sql:?}"));
            }
            for (rname, rx) in &g.refuse {
                out.push(format!("refuse.{rname} = {:?}", rx.as_str()));
            }
            let i = &g.index;
            out.push(format!("[trackers.{name}.index]"));
            out.push(format!(
                "level = {:?}    # none | tables | tables+text (default tables)",
                i.level.word()
            ));
            out.push(format!(
                "bodies = {:?}    # apart | inline | none (default apart)",
                i.bodies.word()
            ));
            out.push(format!(
                "chunk = {}    # numbers a chunk spans (default 2000)",
                i.chunk
            ));
            out.push(format!(
                "text = {:?}    # with tables+text: of title, body, comments (default [\"title\"])",
                i.text
            ));
            out.push(format!(
                "query_timeout = \"{} s\"    # one query's time at most (default 30 s)",
                i.query_timeout_ms as f64 / 1000.0
            ));
            out.push(format!(
                "query_memory = \"{} MB\"    # DataFusion's memory for one query (default 1024 MB)",
                i.query_memory >> 20
            ));
            let req = &g.requests;
            let (_, clamped) = req.clamped(
                crate::requests::limits_of(&g.kind),
                crate::requests::adapter_of(&g.kind),
            );
            out.push(format!(
                "[trackers.{name}.requests]    # over [issues.requests]"
            ));
            out.push(format!("batch = {}", req.batch));
            out.push(format!("at_once = {}", req.at_once));
            out.push(format!("min_interval = \"{} s\"", req.min_interval));
            out.push(format!(
                "retry = {{ times = {}, first = \"{} s\", factor = {}, at_most = \"{} s\" }}",
                req.retry.times, req.retry.first, req.retry.factor, req.retry.at_most
            ));
            out.push(format!(
                "on_limit = {:?}",
                match req.on_limit {
                    crate::requests::OnLimit::Fail => "fail",
                    crate::requests::OnLimit::Queue => "queue",
                    crate::requests::OnLimit::Wait => "wait",
                }
            ));
            out.push(format!(
                "writes = {:?}",
                if req.writes == crate::requests::Writes::Queue {
                    "queue"
                } else {
                    "send"
                }
            ));
            out.push(format!(
                "stamp_at = {:?}",
                if req.stamp_at == crate::requests::StampAt::Queue {
                    "queue"
                } else {
                    "send"
                }
            ));
            out.push(format!(
                "pending = {:?}",
                match req.pending {
                    crate::requests::Pending::Applied => "applied",
                    crate::requests::Pending::Marked => "marked",
                    crate::requests::Pending::Hidden => "hidden",
                }
            ));
            out.push(format!(
                "flush = {:?}",
                match req.flush {
                    crate::requests::Flush::Now => "now".to_string(),
                    crate::requests::Flush::After(n) => format!("after {n}"),
                    crate::requests::Flush::Every(s) => format!("every {s} s"),
                }
            ));
            out.push(format!("max_wait = \"{} s\"", req.max_wait));
            for c in clamped {
                out.push(format!("# {c}"));
            }
            let arch = &g.archive;
            let list = |v: &[String]| {
                let q: Vec<String> = v.iter().map(|x| format!("{x:?}")).collect();
                format!("[{}]", q.join(", "))
            };
            out.push(format!(
                "[trackers.{name}.archive]    # over [issues.archive]; old items rolled into the copy's archive"
            ));
            out.push(format!("enabled = {}", arch.enabled));
            out.push(format!("min_items = {}", arch.min_items));
            out.push(format!("closed_after = \"{} days\"", arch.closed_after));
            out.push(match arch.open_after {
                Some(d) => format!("open_after = \"{d} days\""),
                None => "open_after = \"off\"".into(),
            });
            out.push(format!("keep_labels = {}", list(&arch.keep_labels)));
            out.push(format!("keep_milestones = {}", list(&arch.keep_milestones)));
            out.push(format!("keep_items = {}", list(&arch.keep_items)));
            out.push(format!("every = \"{} days\"", arch.every));
            out.push(format!("group = {:?}", arch.group.word()));
            out.push(format!("level = {}", arch.level));
            out.push(format!("search = {}", arch.search));
        }
        out.join("\n")
    }
}

fn expand_home(s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/")
        && let Some(home) = crate::fsutil::home()
    {
        return home.join(rest);
    }
    PathBuf::from(s)
}

/// One level's file checked whole against what the configuration knows, so a mistake is
/// named with its file and line before the levels are combined.
/// `[time]`'s zone and `[timer]`'s own numbers, each as it says itself.
fn time_keys(f: &FileT, at: &str) -> Result<()> {
    if let Some(zone) = &f.time.zone {
        Clock::new(Some(zone)).map_err(|e| Error(format!("{at}: [time] zone: {e}")))?;
    }
    if f.timer.min_seconds < 0.0 {
        bail!("{at}: [timer] min_seconds must not be negative");
    }
    if !(0.0..=600.0).contains(&f.timer.stop_grace) {
        bail!("{at}: [timer] stop_grace is seconds, from 0 to 600");
    }
    Ok(())
}

pub fn check_level(text: &str, at: &str) -> Result<()> {
    let raw: toml::Table =
        toml::from_str(text).map_err(|e| Error(format!("{at}: {}", e.to_string().trim_end())))?;
    if raw.contains_key("github") {
        bail!(
            "{at}: [github] is a tracker now: write\n  [trackers.github]\n  kind = \"github\"\n  repo = \"owner/name\"\nand its other keys (stale_minutes, mark, refuse, views, index) under it"
        );
    }
    for (name, t) in raw
        .get("trackers")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flatten()
    {
        if t.get("refuse").is_some_and(toml::Value::is_array) {
            bail!(
                "{at}: [trackers.{name}] refuse is a table keyed by name, so each level can add one: write\n  [trackers.{name}.refuse]\n  secrets = '(?i)password'"
            );
        }
    }
    if raw.get("timer").and_then(|t| t.get("shims")).is_some() {
        bail!(
            "{at}: [timer] shims is gone: a list would be replaced whole by a nearer level. Define each in linear-time.shims.toml as [shims.NAME] (an empty table for the plain case), or `lt shims add NAME`"
        );
    }
    let file = toml::from_str::<FileT>(text)
        .map_err(|e| Error(format!("{at}: {}", e.to_string().trim_end())))?;
    // A name's shape is no matter of trust: checked here, in the file as it is, before trust
    // holds anything back, so `lt allow` never accepts a file every later command refuses.
    queue::held_env(file.queue.held.env.as_deref().unwrap_or_default(), at)?;
    queue::max_retries(file.queue.held.max_retries, at)?;
    queue::on_end(file.queue.held.on_end.as_ref(), at)?;
    // So is a class's: each checked as it says itself (what `beside` names is checked once the
    // levels are combined), so a class held back until `lt allow` is never allowed broken.
    for (name, c) in &file.queue.classes {
        queue::class_of(name, c, at, Path::new("/"), None)?;
    }
    for (q, n) in &file.queues {
        queue::no_defer_in(q, &n.classes, at)?;
        for (name, c) in &n.classes {
            queue::class_of(
                name,
                c,
                &format!("{at}: [queues.{q}]"),
                Path::new("/"),
                None,
            )?;
        }
    }
    // And every other key as it says itself (`shape`): what 1.0 judged only once it applied
    // is refused or said as `shape::ON_LATENT` chooses.
    shape::met(shape::check(&file, at))
}

/// The configuration for the working directory, from every level. Required: an error where
/// there is no project and the user's level names no data directory.
/// Whether the data directory was named by the person (their own level, the environment) or
/// by a level they allowed: then it may be a link and lead elsewhere. A project's own, never
/// allowed, may not.
fn data_dir_vouched(levels: &crate::levels::Merged) -> bool {
    use crate::levels::{Kind, Origin};
    // Inside a project the user's `[data] dir` is not the project's (`load_at`).
    let users = levels.project.is_some()
        && matches!(
            levels.origin("data.dir"),
            Origin::File {
                kind: Kind::User,
                ..
            }
        );
    let project_allowed = levels
        .files
        .iter()
        .any(|f| f.kind == Kind::Project && f.trusted);
    match levels.origin("data.dir") {
        Origin::File {
            kind: Kind::User, ..
        } if !users => true,
        Origin::Environment(_) => true,
        Origin::File { path, .. } if !users => {
            levels.files.iter().any(|f| f.path == path && f.trusted)
        }
        _ => project_allowed,
    }
}

/// Where the configuration found from the working directory lets lt write
/// (`fsutil::set_places`): the data directory (its own path a link only where vouched for);
/// the level files lt keeps (each `linear-time.toml` found, and the shims' file beside it),
/// one by one, never the project's root as a whole; each queue's directory (held back by
/// trust unless allowed); each files tracker's directory (one outside the project held back
/// unless allowed; one inside, a link only where the project is allowed); and, never a place,
/// the git directory a `.git` file names (a worktree's, a separate one's). None where the
/// configuration cannot be read.
pub fn places() -> Vec<crate::fsutil::Place> {
    use crate::fsutil::Place;
    use crate::levels::Kind;
    // Read without the check of the user's state for this checkout: that check may set
    // another repository's state aside, a rename refused until the places are fixed. The
    // command's own load makes it, once they are.
    let Ok(c) = std::env::current_dir()
        .map_err(|e| Error(format!("the working directory: {e}")))
        .and_then(|cwd| load_at_as(&cwd, false, false))
    else {
        return vec![];
    };
    let project_allowed = c
        .levels
        .files
        .iter()
        .any(|f| f.kind == Kind::Project && f.trusted);
    // In the data directory lt keeps only the record: its `runs/` is the place, so a
    // write elsewhere in it (an old layout's `issues/` or `shims/`) is refused, never merely
    // not made.
    let mut out = vec![Place::dir_within(
        &c.data_dir,
        &c.runs_dir(),
        !data_dir_vouched(&c.levels),
    )];
    for f in c.levels.files.iter().filter(|f| f.kind != Kind::User) {
        out.push(Place::File(f.path.clone()));
        if let Some(d) = f.path.parent() {
            out.push(Place::File(d.join(crate::levels::SHIMS_NAME)));
        }
    }
    for q in std::iter::once(&c.queue.default).chain(c.queue.named.values()) {
        if let Some(d) = &q.dir {
            out.push(Place::dir(d));
        }
    }
    for t in c.trackers.values() {
        // Never allowed but by `lt allow` (it is held until then), and its own path never a
        // link: a repository could commit one there.
        if let Some(d) = &t.pages {
            out.push(Place::strict_dir(d));
        }
        if let TrackerKind::Files { dir, .. } = &t.kind {
            let d = c.root.join(dir);
            out.push(if project_allowed {
                Place::dir(&d)
            } else {
                Place::strict_dir(&d)
            });
        }
    }
    if let Ok(t) = std::fs::read_to_string(c.root.join(".git"))
        && let Some(g) = t.trim().strip_prefix("gitdir:")
    {
        out.push(Place::Never(c.root.join(g.trim())));
    }
    out
}

pub fn load(required: bool) -> Result<Config> {
    let cwd = std::env::current_dir().map_err(|e| Error(format!("the working directory: {e}")))?;
    load_at(&cwd, required)
}

/// The configuration as it stands for a directory, as `load` gives it for the working one.
pub fn load_at(dir: &Path, required: bool) -> Result<Config> {
    load_at_as(dir, required, true)
}

/// `load_at`, with the user's state for this checkout checked (and set aside where it is
/// another's) or not: only `places` reads it unchecked.
fn load_at_as(dir: &Path, required: bool, check_state: bool) -> Result<Config> {
    let cwd = dir.to_path_buf();
    let levels = crate::levels::read(&cwd)?;
    if required && levels.project.is_none() && !levels.origins.contains_key("data.dir") {
        bail!(
            "no {NAME} here or in any directory above; `lt init` writes one at the project's root"
        );
    }
    let c = built(levels)?;
    // The user's state for this checkout is its own, or nothing is read from it.
    if check_state {
        crate::state::check(&c.root, &c.state_dir)?;
    }
    Ok(c)
}

/// The configuration the levels combined (`levels`) make, built and checked as every command
/// reads it, the user's state aside: what `lt allow` asks of the levels as they would stand.
pub(crate) fn built(levels: crate::levels::Merged) -> Result<Config> {
    let mut table = levels.table.clone();
    // A tracker whose repository or directory is held back is off until allowed:
    // `tracker()` says why, in place of a missing key.
    let held: Vec<String> = levels
        .held
        .iter()
        .filter_map(|h| {
            let rest = h.key.strip_prefix("trackers.")?;
            let (name, key) = rest.split_once('.')?;
            (key == "repo" || key == "dir").then(|| name.to_string())
        })
        .collect();
    if let Some(t) = table
        .get_mut("trackers")
        .and_then(toml::Value::as_table_mut)
    {
        for name in held {
            let obeyed = t
                .get(&name)
                .is_some_and(|x| x.get("repo").is_some() || x.get("dir").is_some());
            if !obeyed {
                t.remove(&name);
            }
        }
    }
    let f: FileT = table.try_into().map_err(|e: toml::de::Error| {
        Error(format!("the configuration: {}", e.to_string().trim_end()))
    })?;
    let mut c = Config::build(levels.project.clone(), levels.root.clone(), f)?;
    // Inside a project the record is the project's: the user's `[data] dir` is for runs
    // outside any project, and a project that names none keeps its own beside its file.
    let users = matches!(
        levels.origin("data.dir"),
        crate::levels::Origin::File {
            kind: crate::levels::Kind::User,
            ..
        }
    );
    if levels.project.is_some() && users {
        c.data_dir = c.root.join(DataT::default().dir);
    }
    // The project's root is never a place lt writes in as a whole: a data directory that
    // is the root would make it one.
    if levels.project.is_some() {
        let real =
            |d: &Path| crate::fsutil::real_path(d).unwrap_or_else(|| crate::levels::normal(d));
        if real(&c.data_dir) == real(&c.root) {
            bail!(
                "[data] dir is the project's root ({}): lt keeps its record in a directory of its own there; name one (the default is {:?}) or remove the key",
                c.root.display(),
                DataT::default().dir
            );
        }
    }
    // Where lt writes in the project leads out of it, through a link, only where the person
    // has said so: a link committed in a cloned repository is never written through.
    if levels.project.is_some() && !data_dir_vouched(&levels) {
        for d in [c.data_dir.clone(), c.runs_dir()] {
            if !crate::fsutil::leads_inside(&d, &c.root) {
                let to = crate::fsutil::resolve(&d)
                    .map_or_else(|why| why.noun().to_string(), |r| r.display().to_string());
                bail!(
                    "{} leads outside the project (to {to}), through a link: lt writes nothing there until the project's file is allowed. If that is meant, read it, then: lt allow {}",
                    d.display(),
                    c.root.display()
                );
            }
        }
    }
    // The classes held back until `lt allow`, by queue, and what is said of them.
    for ((at, name), file) in crate::levels::held_classes(&levels) {
        let q = match at.strip_prefix("queues.") {
            Some(n) => c.queue.named.get_mut(n),
            None => Some(&mut c.queue.default),
        };
        if let Some(q) = q {
            q.held_classes.insert(name, file);
        }
    }
    c.queue.classes_held = crate::levels::classes_held(&levels);
    c.levels = levels;
    Ok(c)
}
