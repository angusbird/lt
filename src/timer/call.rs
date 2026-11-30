// SPDX-License-Identifier: MIT OR Apache-2.0
//! A call as it is kept and matched: its signature, its paths written short, the machine it ran on.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::Value;

use super::{Timer, machine_spec};
use crate::fsutil::{self, write_by_rename};
use crate::name::Rule;

impl Timer {
    // ------------------------------------------------------------------ calls and machines

    /// A call with what varies from run to run made alike, and its family (its first three
    /// words), from the command redacted.
    pub fn signature(&self, command: &[String]) -> (String, String) {
        signature(
            &self.redacted(command),
            &self.config.root,
            fsutil::home().as_deref(),
        )
    }

    /// The command as it may be kept.
    pub fn redacted(&self, command: &[String]) -> Vec<String> {
        crate::timer::log::redact(command, &self.config.log.redact)
    }

    /// This machine, by what it is (`<model>-<cores>c-<memory>G`) or as `LINEAR_TIME_MACHINE`
    /// names it. Two machines alike in these share their runs, which is what is wanted.
    /// The load per core a run of this kind (or call) makes, from its newest twenty runs that ended
    /// well and kept their processor time: the median of processor minutes per minute, over the
    /// machine's cores. The queue takes it as what a background run adds to the load.
    pub(super) fn load_share(&mut self, kind: Option<&str>, sig: &str) -> Option<f64> {
        let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get) as f64;
        let mut v: Vec<f64> = self
            .records()
            .iter()
            .filter(|r| match kind {
                Some(k) => r.named_kind() == Some(k),
                None => r.named_kind().is_none() && r.sig.as_deref() == Some(sig),
            })
            .filter(|r| r.exit == Some(0))
            .filter_map(|r| Some(r.cpu_minutes? / r.minutes.filter(|m| *m > 0.0)?))
            .collect();
        let from = v.len().saturating_sub(20);
        let v = &mut v[from..];
        if v.is_empty() {
            return None;
        }
        v.sort_by(f64::total_cmp);
        Some(v[v.len() / 2] / cores)
    }

    /// The history an estimate is read from: this machine's, or its background runs'.
    pub fn history_here(&mut self) -> String {
        let m = self.machine();
        if self.background {
            background_history(&m)
        } else {
            m
        }
    }

    pub fn machine(&mut self) -> String {
        if let Some(m) = &self.machine {
            return m.clone();
        }
        let spec = machine_spec();
        self.spec = Some(spec.clone());
        // It becomes a file's name (`runs-<machine>-<month>.jsonl`): one with a separator, or
        // beginning with `.`, is refused, said, and the machine's own name kept.
        let name = std::env::var("LINEAR_TIME_MACHINE")
            .ok()
            .filter(|s| !s.is_empty())
            .filter(|s| {
                let ok = Rule::Machine.holds(s);
                if !ok {
                    eprintln!(
                        "lt: LINEAR_TIME_MACHINE={s:?} is no file's name (letters, digits, `.`, `,`, `_` and `-`, not beginning with `.`): the machine's own name is used"
                    );
                }
                ok
            })
            .unwrap_or_else(|| {
                let raw = format!(
                    "{}-{}c-{}G",
                    spec["model"].as_str().unwrap_or("machine"),
                    spec["cores"],
                    spec["memory_gb"]
                );
                let own: String = raw
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || ".,_-".contains(c) {
                            c
                        } else {
                            '-'
                        }
                    })
                    .collect();
                // A `Name` under `Rule::Machine` whatever the model says: never beginning with `.`.
                match own.trim_start_matches('.') {
                    "" => "machine".to_string(),
                    s => s.to_string(),
                }
            });
        let path = self.dir.join("machines.json");
        let mut known: BTreeMap<String, Value> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        if known.get(&name) != Some(&spec) {
            known.insert(name.clone(), spec);
            if let Ok(text) = serde_json::to_string_pretty(&known) {
                let _ = write_by_rename(&path, format!("{text}\n").as_bytes());
            }
        }
        self.machine = Some(name.clone());
        name
    }
}

/// See [`Timer::signature`].
/// The places a kept word's paths are written short: the project's root as `…`, the home
/// directory as `~`, each as given and as the file system resolves it (`/tmp` may be
/// `/private/tmp`), the root first since it is often under the home.
pub fn path_marks(root: &Path, home: Option<&Path>) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = vec![];
    for (base, mark) in [(Some(root), "…"), (home, "~")] {
        let Some(b) = base else { continue };
        // The root also as the person spells it: through a link, as `/tmp` is on macOS.
        let spelled = if mark == "…" { spelled_root(b) } else { None };
        for p in [Some(b.to_path_buf()), b.canonicalize().ok(), spelled]
            .into_iter()
            .flatten()
        {
            let s = p.to_string_lossy().trim_end_matches('/').to_string();
            if !s.is_empty() && !out.iter().any(|(x, _)| *x == s) {
                out.push((s, mark));
            }
        }
    }
    out
}

/// The root as the working directory's `$PWD` spells it, where that is another spelling of
/// the same place (a link on the way, as `/tmp` is to `/private/tmp`): `$PWD` with the part
/// below the root taken off. None where `$PWD` is not set, or leads elsewhere.
fn spelled_root(root: &Path) -> Option<PathBuf> {
    let pwd = PathBuf::from(std::env::var_os("PWD")?);
    let real_root = root.canonicalize().ok()?;
    let below = pwd
        .canonicalize()
        .ok()?
        .strip_prefix(&real_root)
        .ok()?
        .to_path_buf();
    let mut spelled = pwd.clone();
    for _ in below.components() {
        spelled = spelled.parent()?.to_path_buf();
    }
    (spelled.canonicalize().ok()? == real_root && spelled != real_root).then_some(spelled)
}

/// A word with each of `marks`' places written short wherever it begins a path in the word
/// (`--dir=/home/me/x` gives `--dir=~/x`) or is the word: never inside a longer name.
pub fn tidy_paths(word: &str, marks: &[(String, &str)]) -> String {
    let in_path = |c: char| c.is_ascii_alphanumeric() || "._-/".contains(c);
    let mut w = word.to_string();
    for (base, mark) in marks {
        let mut out = String::with_capacity(w.len());
        let mut rest = w.as_str();
        while let Some(i) = rest.find(base.as_str()) {
            out.push_str(&rest[..i]);
            let after = rest[i + base.len()..].chars().next();
            let starts = out.chars().next_back().is_none_or(|c| !in_path(c));
            let ends = after.is_none_or(|c| c == '/' || !in_path(c));
            out.push_str(if starts && ends { mark } else { base });
            rest = &rest[i + base.len()..];
        }
        out.push_str(rest);
        w = out;
    }
    w
}

/// The fixed patterns, compiled once a process rather than at every run.
pub(super) static NUMBER: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(r"(?:^|[^\w.])(\d+(?:\.\d+)?)(?:$|[^\w.])").expect("a fixed pattern")
});
pub(super) static SHORTSTAT: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(r"(\d+) (file|insertion|deletion)").expect("a fixed pattern")
});
static HEX: std::sync::LazyLock<Regex> =
    std::sync::LazyLock::new(|| Regex::new(r"\b[0-9a-f]{7,40}\b").expect("a fixed pattern"));
static DIGITS: std::sync::LazyLock<Regex> =
    std::sync::LazyLock::new(|| Regex::new(r"\d+").expect("a fixed pattern"));

pub fn signature(command: &[String], root: &Path, home: Option<&Path>) -> (String, String) {
    let (hex, digits) = (&*HEX, &*DIGITS);
    let marks = path_marks(root, home);
    let mut bases: Vec<(Regex, &str)> = vec![];
    for (base, mark) in [(Some(root), "…"), (home, "~")] {
        if let Some(b) = base {
            let b = b.to_string_lossy();
            if b != "/" && !b.is_empty() {
                let rx = Regex::new(&format!(r"{}/\S*?([^/\s]+)$", regex::escape(&b)))
                    .expect("an escaped path");
                bases.push((rx, mark));
            }
        }
    }
    let mut out = vec![];
    for (i, w) in command.iter().enumerate() {
        let mut w = if i == 0 {
            w.rsplit('/').next().unwrap_or(w).to_string()
        } else {
            w.clone()
        };
        for (rx, mark) in &bases {
            w = rx.replace(&w, format!("{mark}/$1").as_str()).into_owned();
        }
        // A path the patterns above leave: the root or the home itself, or one within a word.
        w = tidy_paths(&w, &marks);
        w = hex.replace_all(&w, "<sha>").into_owned();
        w = digits.replace_all(&w, "N").into_owned();
        out.push(w);
    }
    let family: Vec<&str> = out
        .iter()
        .filter(|w| !w.starts_with('-'))
        .take(3)
        .map(String::as_str)
        .collect();
    (out.join(" ").chars().take(120).collect(), family.join(" "))
}

/// The tree's estimate for a kind or a call on this machine, else another's, scaled.
/// The history of a machine's background runs.
pub fn background_history(machine: &str) -> String {
    format!("{machine} (background)")
}
