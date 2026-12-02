// SPDX-License-Identifier: MIT OR Apache-2.0
//! The copy's configuration: trackers, their requests, the index and the archive.

use std::path::{Path, PathBuf};

use regex::Regex;

use super::{ArchiveT, IndexT, IssuesT, RequestsT, TrackerT, expand_home, parse_bytes, parse_days};
use crate::bail;
use crate::error::{Error, Result};
use crate::name::{Name, Rule, of};

/// How a copy's old items are rolled into archives (`[issues.archive]`, laid under each
/// tracker's own): which, how often, in what groups, and whether `search` reads them.
#[derive(Clone, Debug, PartialEq)]
pub struct Archive {
    /// Whether the check runs after a sync at all (`lt issue archive` runs it either way).
    pub enabled: bool,
    /// Below this many items in the copy the check after a sync does nothing.
    pub min_items: usize,
    /// A closed item not updated by the tracker for this many days is archived.
    pub closed_after: f64,
    /// An open item likewise, where set: none by default.
    pub open_after: Option<f64>,
    pub keep_labels: Vec<String>,
    pub keep_milestones: Vec<String>,
    pub keep_items: Vec<String>,
    /// Days between checks after a sync.
    pub every: f64,
    /// One archive a year of the item's last update, or a month.
    pub group: Group,
    /// Deflate's level, 0 to 9.
    pub level: u32,
    /// Whether `lt issue search` reads archived items' text without `--archived`.
    pub search: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Year,
    Month,
}

impl Group {
    pub fn word(self) -> &'static str {
        match self {
            Group::Year => "year",
            Group::Month => "month",
        }
    }
}

impl Default for Archive {
    fn default() -> Self {
        Archive {
            enabled: true,
            min_items: 2000,
            closed_after: 180.0,
            open_after: None,
            keep_labels: vec![],
            keep_milestones: vec![],
            keep_items: vec![],
            every: 7.0,
            group: Group::Year,
            level: 6,
            search: true,
        }
    }
}

/// A tracker's archive rules: its own table over the baseline over what is built in.
pub(super) fn archive_of(base: &ArchiveT, own: &ArchiveT, at: &str) -> Result<Archive> {
    let d = Archive::default();
    let days = |own: &Option<String>, base: &Option<String>, key: &str| -> Result<Option<f64>> {
        match own.as_ref().or(base.as_ref()) {
            None => Ok(None),
            Some(t) if t.trim() == "off" => Ok(Some(f64::INFINITY)),
            Some(t) => parse_days(t).map(Some).ok_or_else(|| {
                Error(format!(
                    "{at}: [archive] {key} = {t:?}: a number and a unit (\"180 days\", \"1 year\"), or \"off\""
                ))
            }),
        }
    };
    let closed_after =
        days(&own.closed_after, &base.closed_after, "closed_after")?.unwrap_or(d.closed_after);
    let open_after =
        days(&own.open_after, &base.open_after, "open_after")?.filter(|n| n.is_finite());
    let every = days(&own.every, &base.every, "every")?.unwrap_or(d.every);
    let group = match own.group.as_deref().or(base.group.as_deref()) {
        None | Some("year") => Group::Year,
        Some("month") => Group::Month,
        Some(other) => bail!("{at}: [archive] group is \"year\" or \"month\", not {other:?}"),
    };
    let level = own.level.or(base.level).unwrap_or(d.level);
    if level > 9 {
        bail!("{at}: [archive] level = {level}: deflate's 0 to 9");
    }
    let list = |own: &Option<Vec<String>>, base: &Option<Vec<String>>| {
        own.clone().or_else(|| base.clone()).unwrap_or_default()
    };
    Ok(Archive {
        enabled: own.enabled.or(base.enabled).unwrap_or(d.enabled),
        min_items: own.min_items.or(base.min_items).unwrap_or(d.min_items),
        closed_after,
        open_after,
        keep_labels: list(&own.keep_labels, &base.keep_labels),
        keep_milestones: list(&own.keep_milestones, &base.keep_milestones),
        keep_items: list(&own.keep_items, &base.keep_items),
        every,
        group,
        level,
        search: own.search.or(base.search).unwrap_or(d.search),
    })
}

/// A tracker's requests: its own table over the baseline over what is built in.
#[expect(
    clippy::too_many_lines,
    reason = "one stanza a key of [issues.requests], each laid over the baseline the same way"
)]
fn requests_of(base: &RequestsT, own: &RequestsT, at: &str) -> Result<crate::requests::Requests> {
    use crate::requests::{Flush, OnLimit, Pending, Requests, StampAt, Writes};
    let d = Requests::default();
    let secs = |a: &Option<String>, b: &Option<String>, key: &str, default: f64| -> Result<f64> {
        match a.as_ref().or(b.as_ref()) {
            None => Ok(default),
            Some(t) => crate::queue::seconds(t).ok_or_else(|| {
                Error(format!(
                    "{at}: [requests] {key} = {t:?}: a number and a unit (\"250 ms\", \"2 s\", \"1 min\")"
                ))
            }),
        }
    };
    let batch = own.batch.or(base.batch).unwrap_or(d.batch);
    let at_once = own.at_once.or(base.at_once).unwrap_or(d.at_once);
    if batch == 0 || at_once == 0 {
        bail!("{at}: [requests] batch and at_once are 1 or more");
    }
    let factor = own
        .retry
        .factor
        .or(base.retry.factor)
        .unwrap_or(d.retry.factor);
    if !(factor.is_finite() && factor >= 1.0) {
        bail!("{at}: [requests] retry.factor = {factor}: 1 or more (each step at least the last)");
    }
    let on_limit = match own.on_limit.as_deref().or(base.on_limit.as_deref()) {
        None | Some("wait") => OnLimit::Wait,
        Some("fail") => OnLimit::Fail,
        Some("queue") => OnLimit::Queue,
        Some(other) => {
            bail!("{at}: [requests] on_limit is \"wait\", \"queue\" or \"fail\", not {other:?}")
        }
    };
    let writes = match own.writes.as_deref().or(base.writes.as_deref()) {
        None | Some("send") => Writes::Send,
        Some("queue") => Writes::Queue,
        Some(other) => bail!("{at}: [requests] writes is \"send\" or \"queue\", not {other:?}"),
    };
    let stamp_at = match own.stamp_at.as_deref().or(base.stamp_at.as_deref()) {
        None | Some("send") => StampAt::Send,
        Some("queue") => StampAt::Queue,
        Some(other) => {
            bail!("{at}: [requests] stamp_at is \"send\" or \"queue\", not {other:?}")
        }
    };
    let pending = match own.pending.as_deref().or(base.pending.as_deref()) {
        None | Some("applied") => Pending::Applied,
        Some("marked") => Pending::Marked,
        Some("hidden") => Pending::Hidden,
        Some(other) => bail!(
            "{at}: [requests] pending is \"applied\", \"marked\" or \"hidden\", not {other:?}"
        ),
    };
    let flush = match own.flush.as_deref().or(base.flush.as_deref()) {
        None | Some("now") => Flush::Now,
        Some(t) => {
            if let Some(n) = t
                .strip_prefix("after ")
                .and_then(|n| n.trim().parse::<u32>().ok())
            {
                Flush::After(n.max(1))
            } else if let Some(s) = t.strip_prefix("every ").and_then(crate::queue::seconds) {
                Flush::Every(s)
            } else {
                bail!(
                    "{at}: [requests] flush is \"now\", \"after N\" or \"every DURATION\", not {t:?}"
                )
            }
        }
    };
    Ok(Requests {
        batch,
        at_once,
        min_interval: secs(
            &own.min_interval,
            &base.min_interval,
            "min_interval",
            d.min_interval,
        )?,
        retry: crate::requests::Retry {
            times: own
                .retry
                .times
                .or(base.retry.times)
                .unwrap_or(d.retry.times),
            first: secs(
                &own.retry.first,
                &base.retry.first,
                "retry.first",
                d.retry.first,
            )?,
            factor,
            at_most: secs(
                &own.retry.at_most,
                &base.retry.at_most,
                "retry.at_most",
                d.retry.at_most,
            )?,
        },
        on_limit,
        max_wait: secs(&own.max_wait, &base.max_wait, "max_wait", d.max_wait)?,
        writes,
        stamp_at,
        flush,
        pending,
    })
}

/// How much of the copy `lt issue sql` keeps indexed (`[trackers.NAME.index]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// No index: each query reads every item's JSON.
    None,
    /// A columnar copy of each table, in chunks of numbers.
    Tables,
    /// The tables, and `terms`: each word of the chosen texts, by item.
    TablesText,
}

/// Where the index keeps bodies and comments' text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bodies {
    /// In files of their own, read only by a query that names a body.
    Apart,
    /// In the same files as the rest.
    Inline,
    /// Not kept: a query that names a body reads them from the JSON.
    None,
}

impl Level {
    pub fn word(self) -> &'static str {
        match self {
            Level::None => "none",
            Level::Tables => "tables",
            Level::TablesText => "tables+text",
        }
    }
}

impl Bodies {
    pub fn word(self) -> &'static str {
        match self {
            Bodies::Apart => "apart",
            Bodies::Inline => "inline",
            Bodies::None => "none",
        }
    }
}

/// `[trackers.NAME.index]`, with its defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Index {
    pub level: Level,
    pub bodies: Bodies,
    /// How many numbers a chunk spans: item 1 to `chunk` in the first, and so on.
    pub chunk: u64,
    /// With `tables+text`: which of title, body and comments `terms` holds.
    pub text: Vec<String>,
    /// How long one `lt issue sql` query may run, and how much memory DataFusion may hold for
    /// it, before it is stopped: a typo never ties up the machine.
    pub query_timeout_ms: u64,
    pub query_memory: u64,
}

impl Default for Index {
    fn default() -> Self {
        Index {
            level: Level::Tables,
            bodies: Bodies::Apart,
            chunk: 2000,
            text: vec!["title".into()],
            query_timeout_ms: 30_000,
            query_memory: 1 << 30,
        }
    }
}

/// What kind of tracker, and that adapter's own keys.
#[derive(Clone, Debug, PartialEq)]
pub enum TrackerKind {
    /// A GitHub repository's issues and pull requests, through `gh`.
    Github { repo: String },
    /// A directory of items as files in the project.
    Files {
        dir: PathBuf,
        author: Option<String>,
        read_only: bool,
    },
}

/// One tracker (`[trackers.NAME]`): its kind, and how the cache keeps its copy.
#[derive(Clone, Debug)]
pub struct Tracker {
    /// It names its copy's directory (`Config::issues_dir`).
    pub name: Name<of::Config>,
    pub kind: TrackerKind,
    pub stale_minutes: f64,
    pub mark: Option<Regex>,
    /// Patterns no posted text may match, by name (sorted by it).
    pub refuse: Vec<(String, Regex)>,
    /// Saved queries, by name: views `lt issue sql` can read and other queries can use.
    pub views: std::collections::BTreeMap<String, String>,
    /// What `lt issue sql` keeps indexed.
    pub index: Index,
    /// How the cache talks to it, as configured (the adapter clamps it: `Requests::clamped`).
    pub requests: crate::requests::Requests,
    /// Where the copy's pages are exported to as well (`pages = "DIR"`): written at each
    /// update, never read back. From a project's file, held until `lt allow`.
    pub pages: Option<PathBuf>,
    /// How its copy's old items are rolled into archives.
    pub archive: Archive,
}

/// A name a configuration gives (a tracker, a queue, a group, a class): the `Name`'s check
/// (`Rule::Config`), wherever the name names a file or not.
pub(super) fn tracker_name_ok(name: &str) -> bool {
    Rule::Config.holds(name)
}

/// A tracker's keys as one level's file says them, each alone: its name, its `kind`'s word,
/// its `repo`'s form, its patterns, its views' names, its index. Whether its kind has the
/// `repo` or `dir` it needs is judged once the levels are combined (`tracker_of`).
struct Own {
    name: Name<of::Config>,
    mark: Option<Regex>,
    refuse: Vec<(String, Regex)>,
    index: Index,
}

fn own_keys(name: &str, g: &TrackerT, at: &str) -> Result<Own> {
    let Some(tracker) = Name::<of::Config>::ok(name) else {
        bail!("{at}: a tracker is named in lower case letters, digits, _ and -");
    };
    match g.kind.as_deref() {
        None | Some("github" | "files") => {}
        Some(other) => bail!("{at} kind is \"github\" or \"files\", not {other:?}"),
    }
    if let Some(repo) = &g.repo {
        let shape = Regex::new(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$").expect("a fixed pattern");
        if !shape.is_match(repo) {
            bail!("{at} repo must be owner/name, not {repo:?}");
        }
        // Each part is a name, never a step of a path (`..`), so no call leaves the
        // repository's own part of GitHub's API.
        if repo.split('/').any(|part| part.starts_with('.')) {
            bail!("{at} repo must be owner/name, neither part beginning with a dot, not {repo:?}");
        }
    }
    let compile = |rx: &str, key: &str| {
        Regex::new(rx).map_err(|e| {
            Error(format!(
                "{at} {key}: {rx:?} is not a regular expression ({e})"
            ))
        })
    };
    let mark = g
        .mark
        .as_deref()
        .map(|rx| compile(rx, "mark"))
        .transpose()?;
    let refuse = g
        .refuse
        .iter()
        .map(|(n, rx)| Ok((n.clone(), compile(rx, &format!("refuse.{n}"))?)))
        .collect::<Result<Vec<_>>>()?;
    for view in g.views.keys() {
        let ok = view
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
            && view
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !ok
            || [
                "issues",
                "comments",
                "labels",
                "assignees",
                "links",
                "terms",
            ]
            .contains(&view.as_str())
        {
            bail!(
                "{at} views.{view}: a view is named in lower case letters, digits and _, and not as a table"
            );
        }
    }
    let index = index_of(&g.index, at)?;
    Ok(Own {
        name: tracker,
        mark,
        refuse,
        index,
    })
}

/// `[issues]` and each `[trackers.NAME]` as one level's file says them (`shape::check`): each
/// key alone, a tracker's requests and archive over what is built in, and the baseline's too,
/// with no tracker beside it. Whether `default` names a tracker is judged once combined.
pub(super) fn alone(
    issues: &IssuesT,
    trackers: &std::collections::BTreeMap<String, TrackerT>,
    at: &str,
) -> Result<()> {
    let (none, no) = (RequestsT::default(), ArchiveT::default());
    let base = format!("{at}: [issues]");
    requests_of(&none, &issues.requests, &base)?;
    archive_of(&no, &issues.archive, &base)?;
    for (name, g) in trackers {
        let at = format!("{at}: [trackers.{name}]");
        own_keys(name, g, &at)?;
        requests_of(&none, &g.requests, &at)?;
        archive_of(&no, &g.archive, &at)?;
    }
    Ok(())
}

pub(super) fn tracker_of(
    name: &str,
    g: &TrackerT,
    issues: &IssuesT,
    at: &str,
    root: &Path,
) -> Result<Tracker> {
    let base = &issues.requests;
    let at = format!("{at}: [trackers.{name}]");
    let own = own_keys(name, g, &at)?;
    let kind = match g.kind.as_deref() {
        Some("github") => {
            let Some(repo) = g.repo.clone() else {
                bail!("{at} needs repo = \"owner/name\"")
            };
            TrackerKind::Github { repo }
        }
        Some("files") => {
            let Some(dir) = g.dir.as_deref() else {
                bail!("{at} needs dir = \"DIR\" (where its items are kept as files)")
            };
            let p = expand_home(dir);
            TrackerKind::Files {
                dir: if p.is_absolute() { p } else { root.join(p) },
                author: g.author.clone(),
                read_only: g.read_only,
            }
        }
        Some(other) => bail!("{at} kind is \"github\" or \"files\", not {other:?}"),
        None => bail!("{at} needs kind = \"github\" or \"files\""),
    };
    Ok(Tracker {
        name: own.name,
        kind,
        stale_minutes: g.stale_minutes,
        mark: own.mark,
        refuse: own.refuse,
        views: g.views.clone(),
        index: own.index,
        requests: requests_of(base, &g.requests, &at)?,
        archive: archive_of(&issues.archive, &g.archive, &at)?,
        pages: g.pages.as_deref().map(|d| {
            let p = expand_home(d);
            if p.is_absolute() { p } else { root.join(p) }
        }),
    })
}

pub(super) fn index_of(t: &IndexT, at: &str) -> Result<Index> {
    let level = match t.level.as_str() {
        "none" => Level::None,
        "tables" => Level::Tables,
        "tables+text" => Level::TablesText,
        other => bail!("{at} index.level: {other:?} is not none, tables or tables+text"),
    };
    let bodies = match t.bodies.as_str() {
        "apart" => Bodies::Apart,
        "inline" => Bodies::Inline,
        "none" => Bodies::None,
        other => bail!("{at} index.bodies: {other:?} is not apart, inline or none"),
    };
    if t.chunk == 0 {
        bail!("{at} index.chunk must be at least 1");
    }
    for f in &t.text {
        if !["title", "body", "comments"].contains(&f.as_str()) {
            bail!("{at} index.text: {f:?} is not title, body or comments");
        }
    }
    let query_timeout_ms = crate::queue::seconds(&t.query_timeout)
        .filter(|s| *s > 0.0)
        .map(|s| (s * 1000.0).round() as u64)
        .ok_or_else(|| {
            Error(format!(
                "{at} index.query_timeout: {:?} is not a duration (\"30 s\", \"2 min\")",
                t.query_timeout
            ))
        })?;
    let query_memory = parse_bytes(&t.query_memory)
        .filter(|b| *b > 0)
        .ok_or_else(|| {
            Error(format!(
                "{at} index.query_memory: {:?} is not a size (\"1 GB\", \"512 MB\")",
                t.query_memory
            ))
        })?;
    Ok(Index {
        level,
        bodies,
        chunk: t.chunk,
        text: t.text.clone(),
        query_timeout_ms,
        query_memory,
    })
}
