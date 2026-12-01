// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt doctor`: looks at everything lt depends on from where it is run, and says, one line a
//! check, what was looked at, whether it is well, and where it is not what is wrong, why it
//! matters and the command or edit that mends it. It changes nothing.
//!
//! Each check is a small function in the module of what it checks (`levels::doctor`,
//! `clock`'s, `timer::doctor`, `shims::doctor`, `queue::doctor`, `issues::doctor`), each
//! module listing its own in a `CHECKS` table; this module registers those tables in one
//! place, runs them and says what they found. A check's words are those of the command's own
//! error for the same fault, with the mend added.

use std::path::PathBuf;

use serde::Serialize;

use crate::config::Config;
use crate::error::{Error, Result};

/// How a finding stands: well, worth knowing, a warning, or what stops something working.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Info,
    Warn,
    Fail,
}

impl Status {
    fn word(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Info => "info",
            Status::Warn => "warn",
            Status::Fail => "fail",
        }
    }
}

/// What a check found about one thing.
#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    pub id: String,
    pub status: Status,
    /// What was looked at and how it stands.
    pub what: String,
    /// Why it matters, where it is not well.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The command or the edit that mends it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

impl Finding {
    fn new(id: &str, status: Status, what: impl Into<String>) -> Finding {
        Finding {
            id: id.to_string(),
            status,
            what: what.into(),
            why: None,
            fix: None,
            file: None,
            line: None,
        }
    }

    pub fn ok(id: &str, what: impl Into<String>) -> Finding {
        Finding::new(id, Status::Ok, what)
    }

    pub fn info(id: &str, what: impl Into<String>) -> Finding {
        Finding::new(id, Status::Info, what)
    }

    pub fn warn(id: &str, what: impl Into<String>, why: impl Into<String>) -> Finding {
        let mut f = Finding::new(id, Status::Warn, what);
        f.why = Some(why.into());
        f
    }

    pub fn fail(id: &str, what: impl Into<String>, why: impl Into<String>) -> Finding {
        let mut f = Finding::new(id, Status::Fail, what);
        f.why = Some(why.into());
        f
    }

    #[must_use]
    pub fn fix(mut self, fix: impl Into<String>) -> Finding {
        self.fix = Some(fix.into());
        self
    }

    #[must_use]
    pub fn at(mut self, file: &std::path::Path, line: Option<usize>) -> Finding {
        self.file = Some(file.display().to_string());
        self.line = line;
        self
    }
}

/// What every check is given.
pub struct Ctx {
    /// The directory looked from.
    pub cwd: PathBuf,
    /// The configuration as the commands load it, or the error they would give.
    pub config: std::result::Result<Config, String>,
    /// `--all`: the slower checks too.
    pub all: bool,
    /// `--offline`: nothing that talks to a tracker.
    pub offline: bool,
}

/// One check: its id, what it looks at, each way it can fail with its mend (for `--explain`),
/// and the function that looks.
pub struct Check {
    pub id: &'static str,
    pub looks_at: &'static str,
    pub faults: &'static [(&'static str, &'static str)],
    /// Run only with `--all` (it walks something large).
    pub slow: bool,
    /// Talks to a tracker: only with `--all`, never with `--offline`.
    pub network: bool,
    /// Needs the configuration to have loaded; skipped (and said once) where it did not.
    pub needs_config: bool,
    pub run: fn(&Ctx) -> Vec<Finding>,
}

/// Every check, in the order they run: registered here, defined beside what each checks.
pub fn checks() -> Vec<&'static Check> {
    let tables: Vec<&'static [Check]> = vec![
        crate::levels::doctor::CHECKS,
        crate::clock::doctor::CHECKS,
        crate::timer::doctor::CHECKS,
        crate::shims::doctor::CHECKS,
        crate::queue::doctor::CHECKS,
        #[cfg(feature = "held")]
        crate::held::doctor::CHECKS,
        #[cfg(feature = "issues")]
        crate::issues::doctor::CHECKS,
        BUILD,
    ];
    tables.into_iter().flatten().collect()
}

/// Whether an id is named by a pattern: the id itself, or an area or prefix of it
/// (`shims` names `shims.path`; `tracker.copy` names `tracker.NAME.copy`'s check).
fn names(pattern: &str, id: &str) -> bool {
    id == pattern || id.starts_with(&format!("{pattern}."))
}

/// What `lt doctor` is asked.
#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the command's own flags, each a yes or a no"
)]
pub struct Ask {
    pub all: bool,
    pub offline: bool,
    pub only: Vec<String>,
    pub skip: Vec<String>,
    pub json: bool,
    /// `--strict`: a warning ends 1, as a problem ends 2.
    pub strict: bool,
}

/// Run the checks asked for; their findings, in order.
pub fn run(ask: &Ask) -> Result<Vec<Finding>> {
    let cwd = std::env::current_dir().map_err(|e| Error(format!("the working directory: {e}")))?;
    let list = checks();
    for p in ask.only.iter().chain(&ask.skip) {
        if !list.iter().any(|c| names(p, c.id) || names(c.id, p)) {
            crate::bail!("{p}: no check of that id (`lt doctor --explain` lists them)");
        }
    }
    let ctx = Ctx {
        cwd,
        config: crate::config::load(false).map_err(|e| e.0),
        all: ask.all,
        offline: ask.offline,
    };
    let mut out = vec![];
    let mut skipped_for_config = 0;
    for c in list {
        if !ask.only.is_empty() && !ask.only.iter().any(|p| names(p, c.id)) {
            continue;
        }
        if ask.skip.iter().any(|p| names(p, c.id)) {
            continue;
        }
        let named = ask.only.iter().any(|p| names(p, c.id));
        if (c.slow || c.network) && !ask.all && !named {
            continue;
        }
        if c.network && ask.offline {
            continue;
        }
        if c.needs_config && ctx.config.is_err() {
            skipped_for_config += 1;
            continue;
        }
        // A check that panics is a fault of lt's, said as one; the others go on.
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (c.run)(&ctx))) {
            Ok(found) => out.extend(found),
            Err(_) => out.push(
                Finding::fail(
                    c.id,
                    format!("{}: the check itself failed", c.id),
                    "a fault of lt's, not of this set-up",
                )
                .fix("report it, with `lt doctor --json` and `lt --version`"),
            ),
        }
    }
    if skipped_for_config > 0 {
        out.push(Finding::info(
            "doctor.skipped",
            format!(
                "{skipped_for_config} checks need the configuration, which did not load (config.combined says why): mend it and run lt doctor again"
            ),
        ));
    }
    Ok(out)
}

/// The exit status: 2 where anything stops working; 1 for warnings alone where `strict`; else
/// 0, so a script asking whether lt works is not failed by advice.
pub fn exit_of(found: &[Finding], strict: bool) -> i32 {
    match found.iter().map(|f| f.status).max() {
        Some(Status::Fail) => 2,
        Some(Status::Warn) if strict => 1,
        _ => 0,
    }
}

/// The findings in words: one line per finding, its why and mend beneath, then the count.
pub fn text(found: &[Finding]) -> String {
    let mut out = String::new();
    for f in found {
        out.push_str(&format!("{:<5} {}: {}\n", f.status.word(), f.id, f.what));
        if let Some(file) = &f.file {
            out.push_str(&format!(
                "      at {file}{}\n",
                f.line.map(|l| format!(":{l}")).unwrap_or_default()
            ));
        }
        if let Some(why) = &f.why {
            out.push_str(&format!("      why: {why}\n"));
        }
        if let Some(fix) = &f.fix {
            out.push_str(&format!("      mend: {fix}\n"));
        }
    }
    let fails = found.iter().filter(|f| f.status == Status::Fail).count();
    let warns = found.iter().filter(|f| f.status == Status::Warn).count();
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    if fails + warns == 0 {
        out.push_str("all is well.");
    } else {
        out.push_str(&format!(
            "{}, {}.",
            plural(fails, "problem", "problems"),
            plural(warns, "warning", "warnings")
        ));
    }
    out.push_str(
        "  `lt doctor --explain ID` says more about one; `--all` adds the slower checks.\n",
    );
    out
}

/// `--explain ID`: what a check looks at, every way it can fail and the mend for each; none
/// run. With no id, the list of every check.
pub fn explain(id: Option<&str>) -> Result<String> {
    let list = checks();
    let Some(id) = id else {
        let mut out = String::new();
        for c in &list {
            let when = match (c.slow, c.network) {
                (_, true) => " (with --all; talks to the tracker)",
                (true, _) => " (with --all)",
                _ => "",
            };
            out.push_str(&format!("{:<24} {}{when}\n", c.id, c.looks_at));
        }
        return Ok(out);
    };
    let found: Vec<&&Check> = list
        .iter()
        .filter(|c| names(id, c.id) || names(c.id, id))
        .collect();
    if found.is_empty() {
        crate::bail!("{id}: no check of that id (`lt doctor --explain` lists them)");
    }
    let mut out = String::new();
    for c in found {
        out.push_str(&format!("{}: {}\n", c.id, c.looks_at));
        for (fault, mend) in c.faults {
            out.push_str(&format!("  - {fault}\n    mend: {mend}\n"));
        }
    }
    Ok(out)
}

/// `lt doctor`.
pub fn cmd(ask: &Ask, explain_id: Option<Option<&str>>) -> Result<i32> {
    if let Some(id) = explain_id {
        print!("{}", explain(id)?);
        return Ok(0);
    }
    let found = run(ask)?;
    if ask.json {
        println!(
            "{}",
            serde_json::to_string(&found).map_err(|e| Error(e.to_string()))?
        );
    } else {
        print!("{}", text(&found));
    }
    Ok(exit_of(&found, ask.strict))
}

// ------------------------------------------------------------------------ this build

const BUILD: &[Check] = &[Check {
    id: "build.version",
    looks_at: "this lt: its version, the features built in, and the commands a missing one turns off",
    faults: &[(
        "a tracker is configured but this lt was built without its adapter, or without `issues`",
        "install it again with the feature, which is on by default: cargo install --path . (or --git)",
    )],
    slow: false,
    network: false,
    needs_config: false,
    run: build_version,
}];

fn build_version(ctx: &Ctx) -> Vec<Finding> {
    let mut on = vec![];
    let mut off = vec![];
    for (name, built, turns_off) in [
        ("issues", cfg!(feature = "issues"), "`lt issue`"),
        (
            "github",
            cfg!(feature = "github"),
            "trackers of kind \"github\"",
        ),
        ("sql", cfg!(feature = "sql"), "`lt issue sql`"),
    ] {
        if built {
            on.push(name);
        } else {
            off.push(format!("{name} ({turns_off})"));
        }
    }
    let mut out = vec![Finding::ok(
        "build.version",
        format!(
            "lt {}, with {}{}",
            env!("CARGO_PKG_VERSION"),
            if on.is_empty() {
                "no features".to_string()
            } else {
                on.join(", ")
            },
            if off.is_empty() {
                String::new()
            } else {
                format!("; without {}", off.join(", "))
            }
        ),
    )];
    if let Ok(c) = &ctx.config {
        for (name, t) in &c.trackers {
            let missing = if !cfg!(feature = "issues") {
                Some("issues")
            } else if matches!(t.kind, crate::config::TrackerKind::Github { .. })
                && !cfg!(feature = "github")
            {
                Some("github")
            } else {
                None
            };
            if let Some(f) = missing {
                out.push(
                    Finding::warn(
                        "build.version",
                        format!("the tracker {name} is configured, but this lt was built without `{f}`"),
                        "`lt issue` cannot reach it",
                    )
                    .fix("install it again with that feature, which is on by default: cargo install --path . (or --git)"),
                );
            }
        }
    }
    out
}
