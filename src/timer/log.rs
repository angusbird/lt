// SPDX-License-Identifier: MIT OR Apache-2.0
//! The record of runs as a log: what is kept of a command, and how large the log may grow.
//!
//! Redaction. A command is made safe to keep before anything is made from it: the call's
//! made-alike form, the words kept and the numbers read from them. Credentials are replaced by
//! `<secret>` whatever the configuration says (a value after `--password`, `--token=...` and
//! their kin, `NAME_TOKEN=...`, a URL's user and password, a bearer token, the shapes of the
//! common services' keys, and any long run of letters and digits mixed as tokens are), and a
//! word matching a pattern of `[timer.log.redact]` is kept as `<NAME>`. The command still runs
//! as it was given; only what is kept of it changes. The environment is never recorded.
//!
//! The caps. Past `keep_runs`, `keep_bytes` or `keep_for`, whichever is met first, the oldest
//! months are summarised: each call's runs in a machine's month become one line (how many,
//! their median, how far they spread, minutes per unit), the newest few of each kept whole, so
//! old knowledge thins and is not lost; the estimates' tree learns a summary as that many runs
//! of its middle. With `over = "drop"` the months go instead; with `over = "archive"` each is
//! first kept whole, gzipped, in `archive/<machine>-<month>.jsonl.gz` (written, read back and
//! compared before the month is summarised), which `--archived` reads and nothing else. This is the one case in which a
//! file of runs is rewritten, and it is done under a lock and by rename, only to months older
//! than the last (appenders write only to the present month's file, and a run that began
//! before the month turned to the month it ends in), so no appended line can be lost to it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};

use crate::config::{Log, Over};
use crate::error::Result;
use crate::fsutil::{Lock, write_by_rename};

/// Runs of a call kept whole when its month is summarised.
pub const KEEP_WHOLE: usize = 3;

// ---------------------------------------------------------------------- redaction

const SECRET: &str = "<secret>";

static FLAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(--?(?:[a-z0-9]+[-_])*(?:password|passwd|pass|pwd|token|secret|api[-_]?key|apikey|access[-_]?key|private[-_]?key|client[-_]?secret|auth|credentials?))(=.*)?$",
    )
    .expect("a fixed pattern")
});
static ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^([a-z_][a-z0-9_]*(?:password|passwd|token|secret|api_?key|private_?key|credentials?|auth)[a-z0-9_]*)=(.+)$",
    )
    .expect("a fixed pattern")
});
static IN_WORD: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        // A URL's user and password.
        r"(?i)\b([a-z][a-z0-9+.-]*://)[^/\s:@]+:[^/\s@]+@",
        // A bearer or basic credential, as in a header.
        r"(?i)\b(bearer|basic|token)\s+[A-Za-z0-9._~+/=-]{8,}",
        // The shapes of the common services' keys.
        r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat[_][A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{20,}|sk-[A-Za-z0-9_-]{20,}|xox[abprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16})",
        r"-----BEGIN [A-Z ]*PRIVATE KEY-----",
    ]
    .iter()
    .map(|r| Regex::new(r).expect("a fixed pattern"))
    .collect()
});
/// A header (`-H 'X-Api-Key: abc'`) whose name says it carries a credential, whatever its
/// value's length.
static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^([a-z0-9_-]*(?:key|token|secret|auth|authorization|password|passwd|cookie|credentials?)[a-z0-9_-]*)\s*:\s*\S.*$",
    )
    .expect("a fixed pattern")
});

/// Programs whose `-pSECRET` (joined) is a password.
const P_JOINED: &[&str] = &[
    "mysql",
    "mysqldump",
    "mysqladmin",
    "mariadb",
    "mariadb-dump",
    "mariadb-admin",
    "sshpass",
];

static LONG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9_+=-]{32,}").expect("a fixed pattern"));

/// Whether a long run of characters looks like a token: letters and digits both, and either
/// both cases or forty characters or more. Lower-case hexadecimal alone (a commit, a hash) and
/// words joined by `-` or `_` (a long name) are left.
fn tokenish(s: &str) -> bool {
    let digit = s.chars().any(|c| c.is_ascii_digit());
    let lower = s.chars().any(|c| c.is_ascii_lowercase());
    let upper = s.chars().any(|c| c.is_ascii_uppercase());
    let hex = s
        .chars()
        .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c));
    let parts = s
        .split(['-', '_'])
        .filter(|p| !p.is_empty())
        .all(|p| p.len() < 16 || p.chars().all(|c| c.is_ascii_lowercase()));
    digit && (lower || upper) && !hex && !parts && ((lower && upper) || s.len() >= 40)
}

/// The credentials inside one word or text replaced.
pub fn redact_text(text: &str, named: &[(String, Regex)]) -> String {
    let mut s = text.to_string();
    for (name, rx) in named {
        s = rx
            .replace_all(&s, format!("<{name}>").as_str())
            .into_owned();
    }
    for (i, rx) in IN_WORD.iter().enumerate() {
        s = match i {
            0 => rx.replace_all(&s, format!("${{1}}{SECRET}@").as_str()),
            1 => rx.replace_all(&s, format!("${{1}} {SECRET}").as_str()),
            _ => rx.replace_all(&s, SECRET),
        }
        .into_owned();
    }
    LONG.replace_all(&s, |c: &regex::Captures| {
        if tokenish(&c[0]) {
            SECRET.to_string()
        } else {
            c[0].to_string()
        }
    })
    .into_owned()
}

/// A command as it may be kept: every credential in it replaced, word by word, and the word
/// after a flag that takes one (`--password X`).
pub fn redact(command: &[String], named: &[(String, Regex)]) -> Vec<String> {
    let program = command
        .first()
        .map_or("", |w| w.rsplit('/').next().unwrap_or(w));
    let p_joined = P_JOINED.contains(&program);
    let mut out = Vec::with_capacity(command.len());
    let mut next_secret = false;
    // After `-u`, `--user` and the like: a `user:password` word keeps the user alone.
    let mut next_user = false;
    let user_pass = |v: &str| v.split_once(':').map(|(u, _)| format!("{u}:{SECRET}"));
    for w in command {
        if next_secret {
            next_secret = false;
            if !w.starts_with('-') {
                out.push(SECRET.to_string());
                continue;
            }
        }
        if next_user {
            next_user = false;
            if let Some(kept) = user_pass(w) {
                out.push(kept);
                continue;
            }
        }
        if matches!(w.as_str(), "-u" | "-U" | "--user" | "--proxy-user") {
            next_user = true;
            out.push(w.clone());
            continue;
        }
        if let Some((flag, v)) = w.split_once('=')
            && matches!(flag, "--user" | "--proxy-user")
            && let Some(kept) = user_pass(v)
        {
            out.push(format!("{flag}={kept}"));
            continue;
        }
        if let Some(v) = w.strip_prefix("-u")
            && !v.starts_with('-')
            && let Some(kept) = user_pass(v)
        {
            out.push(format!("-u{kept}"));
            continue;
        }
        if program == "sshpass" && w == "-p" {
            next_secret = true;
            out.push(w.clone());
            continue;
        }
        if p_joined && w.len() > 2 && w.starts_with("-p") && !w.starts_with("--") {
            out.push(format!("-p{SECRET}"));
            continue;
        }
        if let Some(c) = HEADER.captures(w) {
            out.push(format!("{}: {SECRET}", &c[1]));
            continue;
        }
        if let Some(c) = FLAG.captures(w) {
            if c.get(2).is_some() {
                out.push(format!("{}={SECRET}", &c[1]));
            } else {
                next_secret = true;
                out.push(w.clone());
            }
            continue;
        }
        if let Some(c) = ASSIGN.captures(w) {
            out.push(format!("{}={SECRET}", &c[1]));
            continue;
        }
        out.push(redact_text(w, named));
    }
    out
}

/// A text (a note) made safe to keep, word by word as a command is.
pub fn redact_words(text: &str, named: &[(String, Regex)]) -> String {
    let words: Vec<String> = text.split(' ').map(String::from).collect();
    redact(&words, named).join(" ")
}

/// A kind made safe to keep, still one word.
pub fn redact_kind(kind: &str, named: &[(String, Regex)]) -> String {
    redact_text(kind, named).replace(['<', '>'], "")
}

// ---------------------------------------------------------------------- the files

/// One file of the record: its path, machine and month (`YYYY-MM`).
#[derive(Clone, Debug)]
pub struct Segment {
    pub path: PathBuf,
    pub month: String,
    pub bytes: u64,
}

/// The files of runs (`prefix` "runs") or of starts in a directory, oldest month first.
pub fn segments(dir: &Path, prefix: &str) -> Vec<Segment> {
    let mut out: Vec<Segment> = std::fs::read_dir(dir)
        .map(|d| {
            d.filter_map(|e| e.ok().map(|e| e.path()))
                .filter_map(|p| {
                    let name = p.file_name()?.to_string_lossy().into_owned();
                    let stem = name.strip_suffix(".jsonl")?;
                    if !stem.starts_with(&format!("{prefix}-")) {
                        return None;
                    }
                    let month = stem.get(stem.len().checked_sub(7)?..)?.to_string();
                    let bytes = std::fs::metadata(&p).map_or(0, |m| m.len());
                    Some(Segment {
                        path: p,
                        month,
                        bytes,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| (&a.month, &a.path).cmp(&(&b.month, &b.path)));
    out
}

/// The month before a `YYYY-MM`.
pub fn month_before(month: &str) -> String {
    let (y, m) = split_month(month);
    if m <= 1 {
        format!("{:04}-12", y - 1)
    } else {
        format!("{y:04}-{:02}", m - 1)
    }
}

fn split_month(month: &str) -> (i32, i32) {
    let y = month.get(..4).and_then(|s| s.parse().ok()).unwrap_or(1970);
    let m = month.get(5..7).and_then(|s| s.parse().ok()).unwrap_or(1);
    (y, m)
}

/// When a month ends, as an epoch (in UTC: a day either way does not matter to a cap).
fn month_end(month: &str) -> f64 {
    let (y, m) = split_month(month);
    let (y, m) = if m >= 12 { (y + 1, 1) } else { (y, m + 1) };
    jiff::civil::date(y as i16, m as i8, 1)
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .map_or(0.0, |z| crate::clock::to_epoch(z.timestamp()))
}

/// Whether a file was summarised: its first line says so.
fn summarised(path: &Path) -> bool {
    use std::io::BufRead;
    std::fs::File::open(path)
        .ok()
        .and_then(|f| std::io::BufReader::new(f).lines().next()?.ok())
        .is_some_and(|l| l.contains(r#""event":"summarised""#))
}

/// What a line of the record (or of the start lines) is, read by its shape alone: a line
/// is a run only where it has a run's fields, of a run's kinds, so an empty object, a run cut
/// short or an event a later version writes is never counted as a failed run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    /// A finished run: no `event`, a number of `minutes` and an integer `exit`.
    Run,
    /// A summary of a month's runs of one call: `event` "summary", with its counts.
    Summary,
    /// A summarised month's first line.
    Header,
    /// A run begun: `event` "start", with its start time. Read from the start lines alone.
    Start,
    /// A run begun and over without being kept (under `min_seconds`): `event` "end", with
    /// the start's `id`. Read from the start lines alone, and closes its start there.
    End,
    /// The process group lt gave a run's command: `event` "group", the start's
    /// `id` and the group's number. Read from the start lines alone.
    Group,
    /// Anything else, by its event (`no event` where it has none): passed over and counted.
    Other(String),
}

/// The most minutes a run may have taken: a year's.
pub const MAX_MINUTES: f64 = 366.0 * 24.0 * 60.0;
/// The earliest and the latest time a line may hold, seconds since 1970: 2000-01-01 and
/// 2200-01-01, UTC.
pub const EARLIEST: f64 = 946_684_800.0;
pub const LATEST: f64 = 7_258_118_400.0;

/// A run's shape is whole: a kind that is a word, minutes a number not below zero, an
/// integer exit, and every field of the kind its reader reads (it reads as a `Run`), so every
/// reader (`stats`, `log status`, the estimates) counts the same lines.
pub fn shape(v: &Value) -> Shape {
    // Bounded as well as finite, so no line can make `stats` say a run took 10^17 hours.
    // A run's minutes are at most a year's (a longer one is a timer left running or a number
    // gone wrong); a time (`t0`, `t1`, seconds since 1970) is between 2000 and 2200: before,
    // no record lt reads or imports was kept; after, it is no clock's. The bounds are fixed, not
    // the clock's, so a line's shape is the same whenever and by whichever reader it is read.
    let number = |k: &str| {
        v[k].as_f64()
            .is_some_and(|x| (0.0..=MAX_MINUTES).contains(&x))
    };
    let time = |k: &str| match v.get(k) {
        None | Some(Value::Null) => true,
        Some(t) => t.as_f64().is_some_and(|x| (EARLIEST..LATEST).contains(&x)),
    };
    let integer = |k: &str| v[k].as_i64().is_some() || v[k].as_u64().is_some();
    // A wait for the queue, where kept, bounded as a run's minutes are.
    let waited = || match v.get("wait_minutes") {
        None | Some(Value::Null) => true,
        Some(_) => number("wait_minutes"),
    };
    let reads = || serde_json::from_value::<crate::timer::Run>(v.clone()).is_ok();
    match v.get("event") {
        None | Some(Value::Null)
            if v.is_object()
                && v["kind"].as_str().is_some_and(|k| !k.is_empty())
                && number("minutes")
                && integer("exit")
                && time("t0")
                && time("t1")
                && waited()
                && reads() =>
        {
            Shape::Run
        }
        None | Some(Value::Null) => Shape::Other("no event".into()),
        Some(Value::String(e)) => match e.as_str() {
            "summary"
                if number("minutes")
                    && integer("count")
                    && integer("failed")
                    && time("t0")
                    && time("t1")
                    && reads() =>
            {
                Shape::Summary
            }
            "summarised" => Shape::Header,
            "start" if v.get("t0").is_some_and(|_| time("t0")) && waited() && reads() => {
                Shape::Start
            }
            "end" if v["id"].as_str().is_some_and(|id| !id.is_empty()) && reads() => Shape::End,
            "group"
                if v["id"].as_str().is_some_and(|id| !id.is_empty())
                    && v["pgid"].as_i64().is_some_and(|g| g > 1)
                    && reads() =>
            {
                Shape::Group
            }
            e => Shape::Other(e.to_string()),
        },
        Some(_) => Shape::Other("an event that is no word".into()),
    }
}

/// The lines of the record that are no run, summary or header, by what they are, over every
/// month's file in `dir`.
pub fn passed_over(dir: &Path) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for g in segments(dir, "runs") {
        for l in lines_of(&g.path) {
            // A start line belongs among the start lines, not in the record.
            let what = match shape(&l) {
                Shape::Other(what) => what,
                Shape::Start => "start".into(),
                Shape::End => "end".into(),
                Shape::Group => "group".into(),
                Shape::Run | Shape::Summary | Shape::Header => continue,
            };
            *out.entry(what).or_default() += 1;
        }
    }
    out
}

fn lines_of(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .map(|t| {
            t.lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// What the log holds, and whether it is over a cap.
#[derive(Debug, Default)]
pub struct Status {
    pub files: usize,
    pub bytes: u64,
    /// Whole runs (estimated from the files' sizes where `exact` is false).
    pub runs: u64,
    /// Summary lines, and how many runs they stand for.
    pub summaries: u64,
    pub summarised_runs: u64,
    /// Lines that are no run, summary or header, passed over (`exact` alone).
    pub passed: u64,
    pub oldest: Option<String>,
    pub newest: Option<String>,
    pub exact: bool,
    /// Why the log is over its caps, if it is.
    pub over: Vec<String>,
}

const LINE_GUESS: u64 = 300; // bytes a kept run takes, about, for the check made after a run

/// The log's state. `exact` reads every file; otherwise only their sizes are looked at, which
/// is what is done after every run.
pub fn status(dir: &Path, log: &Log, now: f64, exact: bool) -> Status {
    let segs = segments(dir, "runs");
    let mut s = Status {
        files: segs.len(),
        bytes: segs.iter().map(|g| g.bytes).sum(),
        oldest: segs.first().map(|g| g.month.clone()),
        newest: segs.last().map(|g| g.month.clone()),
        exact,
        ..Status::default()
    };
    if exact {
        for g in &segs {
            for l in lines_of(&g.path) {
                match shape(&l) {
                    Shape::Summary => {
                        s.summaries += 1;
                        s.summarised_runs +=
                            l["count"].as_u64().unwrap_or(0) + l["failed"].as_u64().unwrap_or(0);
                    }
                    Shape::Run => s.runs += 1,
                    Shape::Header => {}
                    Shape::Start | Shape::End | Shape::Group | Shape::Other(_) => s.passed += 1,
                }
            }
        }
    } else {
        s.runs = s.bytes / LINE_GUESS;
    }
    if s.bytes > log.keep_bytes {
        s.over.push(format!(
            "{} over keep_bytes ({})",
            size(s.bytes),
            size(log.keep_bytes)
        ));
    }
    if s.runs > log.keep_runs {
        s.over.push(format!(
            "{}{} runs over keep_runs ({})",
            if exact { "" } else { "about " },
            s.runs,
            log.keep_runs
        ));
    }
    let cutoff = now - log.keep_for_days * 86400.0;
    if let Some(g) = segs
        .iter()
        .find(|g| month_end(&g.month) < cutoff && !summarised(&g.path))
    {
        s.over.push(format!(
            "runs of {} older than keep_for ({:.0} days)",
            g.month, log.keep_for_days
        ));
    }
    s
}

pub fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / f64::from(1u32 << 30)),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / f64::from(1u32 << 20)),
        b if b >= 1 << 10 => format!("{:.1} KB", b as f64 / f64::from(1u32 << 10)),
        b => format!("{b} B"),
    }
}

/// What a compaction did.
#[derive(Debug, Default)]
pub struct Done {
    pub summarised: Vec<String>,
    /// Months kept whole in the archive before they were summarised.
    pub archived: Vec<String>,
    pub dropped: Vec<String>,
    /// Runs folded into summaries, and summary lines written.
    pub folded: u64,
    pub lines: u64,
    pub still_over: Vec<String>,
}

/// Bring the log under its caps: the oldest months first, never the present month or the one
/// before. None where another process is compacting (`wait` is how long to wait for it).
pub fn compact(
    dir: &Path,
    log: &Log,
    now: f64,
    month_now: &str,
    wait: Duration,
) -> Result<Option<Done>> {
    let Some(_lock) = Lock::take(&dir.join(".compact.lock"), wait)? else {
        return Ok(None);
    };
    let mut done = Done::default();
    let last_open = month_before(month_now);
    let cutoff = now - log.keep_for_days * 86400.0;
    let mut st = status(dir, log, now, true);
    let mut months: Vec<String> = segments(dir, "runs")
        .into_iter()
        .map(|g| g.month)
        .filter(|m| *m < last_open)
        .collect();
    months.dedup();
    for month in months {
        let by_age = month_end(&month) < cutoff;
        let by_size = st.bytes > log.keep_bytes || st.runs > log.keep_runs;
        if !by_age && !by_size {
            break;
        }
        for g in segments(dir, "runs")
            .into_iter()
            .filter(|g| g.month == month)
        {
            match log.over {
                Over::Drop => {
                    crate::fsutil::remove(&g.path)?;
                    done.dropped.push(
                        g.path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into(),
                    );
                }
                Over::Summarise | Over::Archive if !summarised(&g.path) => {
                    if log.over == Over::Archive {
                        let kept = archive_month(dir, &g.path)?;
                        done.archived.push(
                            kept.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into(),
                        );
                        // A test's kill point (debug builds only): the month archived and not
                        // yet summarised, as a compaction killed between the two leaves it.
                        if crate::test_var("LT_TEST_ARCHIVE_STOP").is_some_and(|v| v == "month") {
                            std::process::exit(9);
                        }
                    }
                    let (text, folded, lines) = summarise(&lines_of(&g.path), &month);
                    write_by_rename(&g.path, text.as_bytes())?;
                    done.folded += folded;
                    done.lines += lines;
                    done.summarised.push(
                        g.path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into(),
                    );
                }
                Over::Summarise | Over::Archive => {}
            }
        }
        st = status(dir, log, now, true);
    }
    done.still_over = st.over;
    Ok(Some(done))
}

/// Where a month's runs are kept whole under `over = "archive"`.
pub const ARCHIVE: &str = "archive";

/// A month's file's archive: `runs-<machine>-<month>.jsonl` is kept as
/// `archive/<machine>-<month>.jsonl.gz`.
pub fn archive_of(dir: &Path, segment: &Path) -> PathBuf {
    let name = segment
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let name = name.strip_prefix("runs-").unwrap_or(&name);
    dir.join(ARCHIVE).join(format!("{name}.gz"))
}

/// A month's file kept whole, gzipped, beside the log: written by rename, and read back and
/// compared with the file before it takes its name, so the month is summarised only once its
/// runs are safe. One there already (a compaction cut short) is written again.
fn archive_month(dir: &Path, segment: &Path) -> Result<PathBuf> {
    use std::io::{Read, Seek, Write};
    let bytes = std::fs::read(segment).map_err(|e| crate::error::io(segment, &e))?;
    let target = archive_of(dir, segment);
    crate::fsutil::write_by_rename_with(&target, |f| {
        let fail = |e: std::io::Error| crate::error::io(&target, &e);
        let mut gz = flate2::write::GzEncoder::new(&mut *f, flate2::Compression::default());
        gz.write_all(&bytes).map_err(fail)?;
        gz.finish().map_err(fail)?;
        f.flush().map_err(fail)?;
        f.rewind().map_err(fail)?;
        let mut back = Vec::with_capacity(bytes.len());
        flate2::read::GzDecoder::new(&mut *f)
            .read_to_end(&mut back)
            .map_err(fail)?;
        if back != bytes {
            crate::bail!(
                "{}: the archive did not read back as written; the month is left whole",
                target.display()
            );
        }
        Ok(())
    })?;
    Ok(target)
}

/// The runs kept whole in a month's archive, as its lines; None where there is none or it
/// cannot be read.
///
/// Read at most `bound` bytes inflated (twice `keep_bytes`: a month whole is never more than
/// the record's cap): an archive is in the project, so a repository can ship one, and a small
/// file that inflates past it is refused and said, the month then read from its summary.
pub fn archived_text(dir: &Path, segment: &Path, bound: u64) -> Option<String> {
    use std::io::Read;
    // Only in place of a summary: a whole month is read as it is.
    if !summarised(segment) {
        return None;
    }
    let path = archive_of(dir, segment);
    let f = std::fs::File::open(&path).ok()?;
    let mut text = String::new();
    flate2::read::GzDecoder::new(f)
        .take(bound.saturating_add(1))
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > bound {
        eprintln!(
            "lt: {}: inflates past {} (twice keep_bytes): not read; the month is read from its summary",
            path.display(),
            size(bound)
        );
        return None;
    }
    if !holds_its_own_runs(segment, &text) {
        eprintln!(
            "lt: {}: holds a line that is no run of the machine and month its name says: not read; the month is read from its summary",
            path.display()
        );
        return None;
    }
    Some(text)
}

/// Whether every line of an archive's text is a run of the machine and month its segment's
/// name says (`runs-<machine>-<YYYY-MM>.jsonl`): its `machine`, and its end (or start) within
/// the month in UTC, give or take the 14 hours a zone can be from it (a run is filed by the
/// month of the configured zone when it ended).
fn holds_its_own_runs(segment: &Path, text: &str) -> bool {
    let Some(stem) = segment
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("runs-"))
        .and_then(|n| n.strip_suffix(".jsonl"))
    else {
        return false;
    };
    let Some((machine, month)) = stem.rsplit_once('-').and_then(|(rest, m)| {
        let (machine, y) = rest.rsplit_once('-')?;
        Some((machine, format!("{y}-{m}")))
    }) else {
        return false;
    };
    let Ok(first) = format!("{month}-01T00:00:00Z").parse::<jiff::Timestamp>() else {
        return false;
    };
    let start = first.as_second() as f64 - 14.0 * 3600.0;
    let Ok(next) = first
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .checked_add(jiff::Span::new().months(1))
    else {
        return false;
    };
    let end = next.timestamp().as_second() as f64 + 14.0 * 3600.0;
    text.lines().filter(|l| !l.trim().is_empty()).all(|l| {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(l) else {
            return false;
        };
        // A line that is no run or summary is passed over by every reader: it neither
        // makes the month nor spoils it.
        if !matches!(shape(&v), Shape::Run | Shape::Summary) {
            return true;
        }
        let at = v["t1"].as_f64().or_else(|| v["t0"].as_f64());
        v["machine"].as_str() == Some(machine) && at.is_some_and(|t| t >= start && t < end)
    })
}

/// The archives kept, and their bytes.
pub fn archives(dir: &Path) -> (usize, u64) {
    std::fs::read_dir(dir.join(ARCHIVE))
        .map(|d| {
            d.flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".jsonl.gz"))
                .fold((0, 0), |(n, b), e| {
                    (n + 1, b + e.metadata().map_or(0, |m| m.len()))
                })
        })
        .unwrap_or_default()
}

/// Start lines are only for runs in flight (kept in the user's state, `Config::starts_dir`):
/// those of months before the last go.
pub fn clear_starts(starts_dir: &Path, month_now: &str) {
    let last_open = month_before(month_now);
    for g in segments(starts_dir, "starts") {
        if g.month < last_open {
            let _ = crate::fsutil::remove(&g.path);
        }
    }
}

/// After a run is kept: a look at the files' sizes and names, and a compaction only where the
/// log is over a cap and no one else is compacting. Any failure is said and nothing more.
pub fn after_run(dir: &Path, log: &Log, now: f64, month_now: &str) -> Option<String> {
    let st = status(dir, log, now, false);
    if st.over.is_empty() {
        return None;
    }
    match compact(dir, log, now, month_now, Duration::ZERO) {
        Ok(_) => None,
        Err(e) => Some(format!("the log not compacted ({e})")),
    }
}

fn median(v: &mut [f64]) -> f64 {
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

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// A month's lines summarised: a header line, a summary a call (by kind and call), then the
/// newest `KEEP_WHOLE` runs of each call whole. The text, the runs folded and the lines written.
pub fn summarise(lines: &[Value], month: &str) -> (String, u64, u64) {
    let mut groups: BTreeMap<(String, String, String, bool), Vec<&Value>> = BTreeMap::new();
    let mut passed: Vec<&Value> = vec![];
    let mut kept: Vec<&Value> = vec![];
    for l in lines {
        match shape(l) {
            Shape::Summary => passed.push(l),
            Shape::Header => {}
            // A line that is no run is no run to fold: kept as it is (a later version's event
            // read by that version).
            Shape::Start | Shape::End | Shape::Group | Shape::Other(_) => kept.push(l),
            Shape::Run => {
                let key = |k: &str| l[k].as_str().unwrap_or_default().to_string();
                groups
                    // A background run's history is its own, summarised apart.
                    .entry((
                        key("machine"),
                        key("kind"),
                        key("sig"),
                        l["background"] == true,
                    ))
                    .or_default()
                    .push(l);
            }
        }
    }
    let t1 = |l: &Value| l["t1"].as_f64().unwrap_or(0.0);
    let mut summaries: Vec<Value> = passed.into_iter().cloned().collect();
    let mut whole: Vec<Value> = vec![];
    let mut folded = 0u64;
    for ((machine, kind, sig, background), mut runs) in groups {
        runs.sort_by(|a, b| t1(a).total_cmp(&t1(b)));
        let ok_runs: Vec<usize> = (0..runs.len())
            .filter(|&i| runs[i]["exit"].as_i64() == Some(0))
            .collect();
        let keep: Vec<usize> = ok_runs.iter().rev().take(KEEP_WHOLE).copied().collect();
        let rest: Vec<&Value> = (0..runs.len())
            .filter(|i| !keep.contains(i))
            .map(|i| runs[i])
            .collect();
        whole.extend(keep.iter().map(|&i| runs[i].clone()));
        if rest.is_empty() {
            continue;
        }
        let ok: Vec<&&Value> = rest
            .iter()
            .filter(|l| l["exit"].as_i64() == Some(0) && l["minutes"].as_f64().is_some())
            .collect();
        let mut minutes: Vec<f64> = ok.iter().filter_map(|l| l["minutes"].as_f64()).collect();
        let mid = median(&mut minutes);
        let spread = if minutes.is_empty() {
            0.0
        } else {
            minutes.iter().map(|m| (m - mid).abs()).sum::<f64>() / minutes.len() as f64
        };
        let mut per: Vec<f64> = ok
            .iter()
            .filter_map(|l| {
                let u = l["units"].as_f64().filter(|u| *u > 0.0)?;
                Some(l["minutes"].as_f64()? / u)
            })
            .collect();
        let per_n = per.len();
        folded += rest.len() as u64;
        let text = |v: &str| (!v.is_empty()).then(|| v.to_string());
        summaries.push(json!({
            "event": "summary", "month": month, "machine": text(&machine), "kind": text(&kind),
            "sig": text(&sig), "family": rest[0]["family"], "count": ok.len(), "failed": rest.len() - ok.len(),
            "minutes": round3(mid), "spread": round3(spread),
            "per": (per_n > 0).then(|| round3(median(&mut per))), "per_n": per_n,
            "t0": rest.iter().filter_map(|l| l["t0"].as_f64()).fold(f64::INFINITY, f64::min),
            "t1": rest.iter().map(|l| t1(l)).fold(0.0, f64::max),
        }));
        if background && let Some(o) = summaries.last_mut().and_then(Value::as_object_mut) {
            o.insert("background".into(), json!(true));
        }
    }
    summaries.sort_by(|a, b| t1(a).total_cmp(&t1(b)));
    whole.sort_by(|a, b| t1(a).total_cmp(&t1(b)));
    let mut out = json!({"event": "summarised", "month": month, "runs": folded}).to_string();
    out.push('\n');
    let n = summaries.len() as u64;
    for l in summaries.iter().chain(whole.iter()).chain(kept) {
        out.push_str(&l.to_string());
        out.push('\n');
    }
    (out, folded, n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_string()).collect()
    }

    #[test]
    fn credentials_never_kept() {
        let named = vec![("host".to_string(), Regex::new(r"^db\d+\.corp$").unwrap())];
        // A service's key, made here so that no file holds one's shape.
        let key = format!("gh{}_{}", "p", "a".repeat(36));
        let got = redact(
            &s(&[
                "deploy",
                "--password",
                "hunter2",
                "--access-key=abc123",
                "GITHUB_TOKEN=xyz",
                "https://me:pw@example.com/x",
                "-H",
                "Authorization: Bearer abcdefgh12345678",
                key.as_str(),
                "Zk3x9QmT7vLp2RsW8nYb4HcJ6dFg1KeA",
                "db7.corp",
                "--seed",
                "41",
            ]),
            &named,
        );
        assert_eq!(
            got,
            s(&[
                "deploy",
                "--password",
                "<secret>",
                "--access-key=<secret>",
                "GITHUB_TOKEN=<secret>",
                "https://<secret>@example.com/x",
                "-H",
                "Authorization: <secret>",
                "<secret>",
                "<secret>",
                "<host>",
                "--seed",
                "41",
            ])
        );
    }

    /// The short forms: `curl -u user:pass`, `mysql -pSECRET`, `sshpass -p x`, a header
    /// whose name says key or token however short its value.
    #[test]
    fn short_forms_are_redacted() {
        let r = |w: &[&str]| redact(&s(w), &[]);
        assert_eq!(
            r(&[
                "curl",
                "-u",
                "me:pw1",
                "-H",
                "X-Api-Key: abc123",
                "https://x.example"
            ]),
            s(&[
                "curl",
                "-u",
                "me:<secret>",
                "-H",
                "X-Api-Key: <secret>",
                "https://x.example"
            ])
        );
        assert_eq!(
            r(&["curl", "-ume:pw1", "--user=me:pw2"]),
            s(&["curl", "-ume:<secret>", "--user=me:<secret>"])
        );
        assert_eq!(
            r(&["/usr/bin/mysql", "-pSECRET", "-u", "root", "db"]),
            s(&["/usr/bin/mysql", "-p<secret>", "-u", "root", "db"])
        );
        assert_eq!(
            r(&["sshpass", "-p", "x", "ssh", "host"]),
            s(&["sshpass", "-p", "<secret>", "ssh", "host"])
        );
        assert_eq!(
            r(&["sshpass", "-px", "ssh"]),
            s(&["sshpass", "-p<secret>", "ssh"])
        );
        assert_eq!(r(&["x", "token:abc"]), s(&["x", "token: <secret>"]));
        // `-p` of other programs, `-u` with no password, and a plain header are left.
        let plain = s(&["mkdir", "-p", "a/b", "-pq"]);
        assert_eq!(redact(&plain, &[]), plain);
        let plain = s(&[
            "git",
            "push",
            "-u",
            "origin",
            "main",
            "-H",
            "Accept: text/html",
        ]);
        assert_eq!(redact(&plain, &[]), plain);
    }

    #[test]
    fn what_is_not_a_credential_is_left() {
        let words = s(&[
            "cargo",
            "test",
            "--token-limit",
            "--",
            "0123456789abcdef0123456789abcdef01234567",
            "a-very-long-but-plain-hyphenated-package-name-here",
            "target/debug/build/foo-1a2b3c4d5e6f7a8b/out",
            "--password-file",
            "pw.txt",
        ]);
        let got = redact(&words, &[]);
        // `--token-limit` takes a value of a flag's family and the next is a flag: left.
        assert_eq!(got[..7], words[..7]);
        assert_eq!(redact_kind("deploy-x", &[]), "deploy-x");
    }

    #[test]
    fn sizes_and_months() {
        assert_eq!(month_before("2031-01"), "2030-12");
        assert_eq!(month_before("2031-03"), "2031-02");
        assert!(month_end("2031-02") > month_end("2031-01"));
        assert_eq!(size(3 << 20), "3.0 MB");
    }

    #[test]
    fn a_month_summarised_keeps_the_newest_whole() {
        let mut lines = vec![];
        for i in 0..10 {
            lines.push(json!({"kind": "ci", "sig": "make ci", "machine": "m", "minutes": 10.0 + f64::from(i),
                "exit": 0, "t0": 1.93e9 + f64::from(i) * 1000.0, "t1": 1.93e9 + f64::from(i) * 1000.0 + 600.0, "units": 2.0}));
        }
        lines.push(json!({"kind": "ci", "sig": "make ci", "machine": "m", "minutes": 1.0, "exit": 1, "t1": 1.93e9 + 50.0}));
        let (text, folded, n) = summarise(&lines, "2030-01");
        assert_eq!((folded, n), (8, 1));
        let kept: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(kept.len(), 1 + 1 + KEEP_WHOLE);
        assert_eq!(kept[0]["event"], "summarised");
        let sum = &kept[1];
        assert_eq!(sum["count"], 7);
        assert_eq!(sum["failed"], 1);
        assert_eq!(sum["minutes"], 13.0);
        assert_eq!(sum["per_n"], 7);
        assert_eq!(kept[4]["minutes"], 19.0);
        // Summarised again, nothing changes but the header's count.
        let (again, folded, _) = summarise(&kept, "2030-01");
        assert_eq!(folded, 0);
        assert_eq!(again.lines().count(), text.lines().count());
    }
}

#[cfg(test)]
mod props {
    use super::*;
    use proptest::prelude::*;

    /// A month's lines: runs of a few kinds and calls on two machines, some failed.
    fn month() -> impl Strategy<Value = Vec<Value>> {
        prop::collection::vec(
            (0..3usize, 0..2usize, 0..2usize, 0.1f64..90.0, 0..4u32, prop::option::of(1.0f64..9.0), 0.0f64..2.0e6),
            0..60,
        )
        .prop_map(|runs| {
            runs.into_iter()
                .map(|(k, s, m, minutes, exit, units, t1)| {
                    json!({"kind": format!("k{k}"), "sig": format!("make k{k} s{s}"), "machine": format!("m{m}"),
                           "minutes": minutes, "exit": u32::from(exit == 3), "units": units, "t1": 1.93e9 + t1, "t0": 1.93e9 + t1 - minutes * 60.0})
                })
                .collect()
        })
    }

    fn per_group(lines: &[Value]) -> BTreeMap<(String, String, String), u64> {
        let mut out = BTreeMap::new();
        for l in lines {
            let key = |k: &str| l[k].as_str().unwrap_or_default().to_string();
            let n = match l["event"].as_str() {
                Some("summarised") => continue,
                Some("summary") => l["count"].as_u64().unwrap() + l["failed"].as_u64().unwrap(),
                _ => 1,
            };
            *out.entry((key("machine"), key("kind"), key("sig")))
                .or_default() += n;
        }
        out
    }

    proptest! {
        #![proptest_config(crate::prop_config(256))]

        /// Summarising keeps every call's count, failed runs too; summarising again changes
        /// nothing; and no call keeps more than `KEEP_WHOLE` runs whole.
        #[test]
        fn a_summary_keeps_every_count(lines in month()) {
            let (text, _, _) = summarise(&lines, "2030-01");
            let kept: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
            prop_assert_eq!(per_group(&kept), per_group(&lines));
            let (again, _, _) = summarise(&kept, "2030-01");
            let again: Vec<Value> = again.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
            prop_assert_eq!(per_group(&again), per_group(&lines));
            let whole = kept.iter().filter(|l| l["event"].is_null()).count();
            prop_assert!(whole <= KEEP_WHOLE * per_group(&lines).len());
        }

        /// A word matching a `[timer.log.redact]` pattern, wherever it stands in a command and
        /// whatever is around it, never reaches what is kept.
        #[test]
        fn a_named_pattern_never_reaches_the_log(
            words in prop::collection::vec("[a-z0-9 =:/.-]{0,10}", 0..8),
            secret in "[A-Z]{6,10}",
            at in any::<prop::sample::Index>(),
            inside in any::<bool>(),
        ) {
            let named = vec![("x".to_string(), Regex::new(&regex::escape(&secret)).unwrap())];
            let mut command: Vec<String> = words;
            let i = at.index(command.len() + 1);
            let word = if inside { format!("a={secret}/b") } else { secret.clone() };
            command.insert(i, word);
            let kept = redact(&command, &named);
            prop_assert_eq!(kept.len(), command.len());
            prop_assert!(!kept.join(" ").contains(&secret), "{:?}", kept);
        }

        /// The value after a flag that takes a credential is never kept, nor one written with
        /// `=`; the number of words is unchanged.
        #[test]
        fn a_flags_value_never_reaches_the_log(
            before in prop::collection::vec("[a-z0-9]{0,8}", 0..4),
            flag in prop::sample::select(vec!["--password", "--token", "-api-key", "--client-secret", "--db-password"]),
            secret in "[A-Z]{6,12}",
            joined in any::<bool>(),
        ) {
            let mut command = before;
            if joined {
                command.push(format!("{flag}={secret}"));
            } else {
                command.push(flag.to_string());
                command.push(secret.clone());
            }
            let kept = redact(&command, &[]);
            prop_assert_eq!(kept.len(), command.len());
            prop_assert!(!kept.join(" ").contains(&secret), "{:?}", kept);
        }
    }
}
