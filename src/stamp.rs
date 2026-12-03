// SPDX-License-Identifier: MIT OR Apache-2.0
//! Placeholders filled from the clock, the record of runs, git and the file system, so that no
//! time, date or estimate in a text is typed from memory.
//!
//! A placeholder is `{{` WORD \[ARG\] \[`|` FORM\] `}}`, spaces inside optional:
//!
//! | Form | Gives |
//! | --- | --- |
//! | `{{date}}`, `{{time}}`, `{{now}}` | the clock: `2026-11-26`, `15:42`, `2026-11-26 15:42` |
//! | `{{start K}}`, `{{end K}}` | when the latest finished run of K started, ended |
//! | `{{took K}}` | how long that run took: `42 min` |
//! | `{{estimate K}}` | how long a run of K should take: `42 min` |
//! | `{{ends K}}` | when a run of K started now should end |
//! | `{{due K}}` | when the run of K now going should end (its start plus its estimate) |
//! | `{{queue start K}}`, `{{queue end K}}` | when a run of K queued now would be expected to start, and to end |
//! | `{{queue start #N}}`, `{{queue end #N}}` | when the run held for later as #N would start, and end, if its window opens on time |
//! | `{{commit}}`, `{{commit REV}}` | when a commit was made (HEAD where none is named) |
//! | `{{file PATH}}` | when a file was last changed (PATH from the stamped file's directory) |
//!
//! K is a kind (one word, as given to `lt run <kind>`) or, where no run of a kind by that name
//! was ever kept, a call (`{{estimate cargo test}}`, its words made alike as `lt run` makes
//! them). A moment takes `| date`, `| time`, `| datetime` or `| iso`; with none it is written
//! `HH:MM` when it falls today and `YYYY-MM-DD HH:MM` otherwise (`{{now}}` is always both). A
//! duration takes `| min` (the bare number) and an estimate also `| range` (`35 to 49 min`).
//!
//! It fails loudly. An unknown word, a missing or extra argument, an unknown form, or a
//! reference the record cannot answer is an error naming the place and the placeholder (with
//! the nearest word or kind known), and nothing is written or posted: a placeholder is never
//! left in the text and never filled with nothing. `\{{` writes a literal `{{`; `${{` (as in
//! GitHub Actions' expressions) is left as it is; `{{` followed by anything but a letter is
//! not a placeholder, its first brace is text, and the next may open one (`{{{now}}}`).

use std::path::{Path, PathBuf};

use crate::bail;
use crate::clock::{Clock, Form, duration};
use crate::config::Config;
use crate::error::{Error, Result, io};
use crate::fsutil::{self, git, write_by_rename};
use crate::timer::Timer;

const WORDS: [&str; 12] = [
    "date", "time", "now", "start", "end", "took", "estimate", "ends", "due", "commit", "file",
    "queue",
];

/// What placeholders are filled from: the clock, and, where a configuration is found, the record.
/// `lt stamp --background`: every estimate (`{{estimate}}`, `{{ends}}`, ...) is a background
/// run's, from that history. Set once, by the command line, before any stamping.
pub static BACKGROUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub struct Stamper {
    clock: Clock,
    timer: Option<Timer>,
    why_no_timer: Option<String>,
    /// Pass a `{{...}}` whose word is not one of ours through untouched (a shim's `known`):
    /// another tool's template (`gh`, `helm`, `docker --format`) is left for that tool.
    pub pass_unknown: bool,
    /// How many such were passed through, all told (`lt stamp --known` says so per file).
    passed: usize,
    /// The placeholders already said on standard error to be filled from a borrowed estimate:
    /// each said once.
    said_borrowed: std::collections::BTreeSet<String>,
}

/// How a command's arguments are filled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every `{{word ...}}` must be ours (or escaped).
    Strict,
    /// Ours are filled; any other word in braces is left as it is.
    Known,
}

/// What the `{{` at `at` in `text` is: the one place that says what opens a placeholder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opening {
    /// `\{{`: written as `{{`, the backslash taken out.
    Escaped,
    /// `${{`: a shell's or a workflow's own, left as it is.
    Shell,
    /// Not followed by a word: one brace of text, and the next may open one (`{{{now}}}`).
    None,
    Placeholder,
}

fn opening(text: &str, at: usize) -> Opening {
    let before = &text[..at];
    if before.ends_with('\\') {
        return Opening::Escaped;
    }
    if before.ends_with('$') {
        return Opening::Shell;
    }
    if text[at + 2..]
        .trim_start_matches([' ', '\t'])
        .starts_with(|c: char| c.is_ascii_alphabetic())
    {
        Opening::Placeholder
    } else {
        Opening::None
    }
}

impl Stamper {
    pub fn new(config: Result<Config>) -> Result<Stamper> {
        match config {
            Ok(c) => {
                let clock = c.clock()?;
                let mut timer = Timer::new(c)?;
                timer.background = BACKGROUND.load(std::sync::atomic::Ordering::Relaxed);
                Ok(Stamper {
                    clock,
                    timer: Some(timer),
                    why_no_timer: None,
                    pass_unknown: false,
                    passed: 0,
                    said_borrowed: std::collections::BTreeSet::new(),
                })
            }
            Err(e) => Ok(Stamper {
                clock: Clock::new(None)?,
                timer: None,
                why_no_timer: Some(e.0),
                pass_unknown: false,
                passed: 0,
                said_borrowed: std::collections::BTreeSet::new(),
            }),
        }
    }

    pub fn from_timer(timer: Timer) -> Stamper {
        Stamper {
            clock: timer.clock.clone(),
            timer: Some(timer),
            why_no_timer: None,
            pass_unknown: false,
            passed: 0,
            said_borrowed: std::collections::BTreeSet::new(),
        }
    }

    /// The text with every placeholder filled, or every error found (each with its line and column).
    /// `base` is the directory relative paths and git are read from; `label` names the text in errors.
    pub fn fill(
        &mut self,
        text: &str,
        base: &Path,
        label: &str,
    ) -> std::result::Result<(String, usize), Vec<String>> {
        let mut out = String::with_capacity(text.len());
        let mut errors = vec![];
        let mut filled = 0;
        let mut rest = text;
        let mut offset = 0;
        while let Some(i) = rest.find("{{") {
            let before = &rest[..i];
            let at = offset + i;
            match opening(text, at) {
                Opening::Escaped => {
                    out.push_str(&before[..before.len() - 1]);
                    out.push_str("{{");
                    rest = &rest[i + 2..];
                    offset = at + 2;
                    continue;
                }
                Opening::Shell => {
                    out.push_str(before);
                    out.push_str("{{");
                    rest = &rest[i + 2..];
                    offset = at + 2;
                    continue;
                }
                Opening::None => {
                    out.push_str(before);
                    out.push('{');
                    rest = &rest[i + 1..];
                    offset = at + 1;
                    continue;
                }
                Opening::Placeholder => out.push_str(before),
            }
            let after = &rest[i + 2..];
            let (line, col) = line_col(text, at);
            let line_end = after.find('\n').unwrap_or(after.len());
            if self.pass_unknown && !ours(after) {
                self.passed += 1;
                out.push_str("{{");
                rest = after;
                offset = at + 2;
                continue;
            }
            let Some(close) = after[..line_end].find("}}") else {
                let shown: String = after[..line_end].chars().take(30).collect();
                errors.push(format!(
                    "{label}:{line}:{col}: {{{{{shown}: not closed with }}}} on its line"
                ));
                out.push_str("{{");
                rest = after;
                offset = at + 2;
                continue;
            };
            let inner = &after[..close];
            match self.resolve(inner, base) {
                Ok(v) => {
                    out.push_str(&v);
                    filled += 1;
                }
                Err(e) => errors.push(format!(
                    "{label}:{line}:{col}: {{{{{}}}}}: {e}",
                    inner.trim()
                )),
            }
            rest = &after[close + 2..];
            offset = at + 2 + close + 2;
        }
        out.push_str(rest);
        if errors.is_empty() {
            Ok((out, filled))
        } else {
            Err(errors)
        }
    }

    /// The placeholders in a text not yet filled, each with its place: for `--check`. What
    /// opens one is decided by `opening`, as in `fill`.
    pub fn left(text: &str, label: &str, mode: Mode) -> Vec<String> {
        let mut out = vec![];
        let mut from = 0;
        while let Some(i) = text[from..].find("{{") {
            let at = from + i;
            let after = &text[at + 2..];
            match opening(text, at) {
                Opening::Placeholder if mode == Mode::Known && !ours(after) => {
                    from = at + 2;
                    continue;
                }
                Opening::Placeholder => from = at + 2,
                Opening::Escaped | Opening::Shell => {
                    from = at + 2;
                    continue;
                }
                Opening::None => {
                    from = at + 1;
                    continue;
                }
            }
            let (line, col) = line_col(text, at);
            let shown: String = after.chars().take_while(|c| *c != '\n').take(40).collect();
            let shown = shown.split("}}").next().unwrap_or("").trim().to_string();
            out.push(format!("{label}:{line}:{col}: {{{{{shown}}}}} not filled"));
        }
        out
    }

    fn timer(&mut self, word: &str) -> Result<&mut Timer> {
        match self.timer.as_mut() {
            Some(t) => Ok(t),
            None => bail!(
                "{word} reads the record of runs, and there is none here: {}",
                self.why_no_timer.clone().unwrap_or_default()
            ),
        }
    }

    /// A placeholder filled from a borrowed estimate, said once on standard error: the text
    /// is the writer's, and stays as filled.
    fn say_borrowed(&mut self, inner: &str, e: &crate::timer::Estimate) {
        if let Some(b) = &e.borrowed
            && self.said_borrowed.insert(inner.trim().to_string())
        {
            eprintln!(
                "lt stamp: {{{{{}}}}} is borrowed: from {} run{} of {}, {}",
                inner.trim(),
                b.runs,
                if b.runs == 1 { "" } else { "s" },
                b.from_words(),
                b.not_whose()
            );
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one arm a placeholder of the language, read as its table"
    )]
    fn resolve(&mut self, inner: &str, base: &Path) -> Result<String> {
        let (body, form) = match inner.rsplit_once('|') {
            Some((b, f)) => (b.trim(), Some(f.trim())),
            None => (inner.trim(), None),
        };
        let (word, arg) = match body.split_once(char::is_whitespace) {
            Some((w, a)) => (w, Some(a.trim()).filter(|a| !a.is_empty())),
            None => (body, None),
        };
        if !WORDS.contains(&word) {
            let hint = fsutil::nearest(word, WORDS)
                .map(|w| format!("; did you mean {w:?}?"))
                .unwrap_or_default();
            bail!(
                "no placeholder {word:?}{hint} (known: {})",
                WORDS.join(", ")
            );
        }
        if let Some(f) = form
            && (f.is_empty() || f.contains(char::is_whitespace))
        {
            bail!("a form after | is one word");
        }
        let moment_form = |f: Option<&str>| -> Result<Option<Form>> {
            match f {
                None => Ok(None),
                Some(f) => {
                    if let Some(form) = Form::parse(f) {
                        Ok(Some(form))
                    } else {
                        let hint = fsutil::nearest(f, ["date", "time", "datetime", "iso"])
                            .map(|w| format!("; did you mean {w:?}?"))
                            .unwrap_or_default();
                        bail!("{word} takes the form date, time, datetime or iso, not {f:?}{hint}")
                    }
                }
            }
        };
        let needs = |a: Option<&str>| -> Result<String> {
            match a {
                Some(a) => Ok(a.to_string()),
                None => bail!("{word} needs a kind or a call: {{{{{word} <kind>}}}}"),
            }
        };
        let none = |a: Option<&str>| -> Result<()> {
            match a {
                Some(a) => bail!("{word} takes no argument (given {a:?})"),
                None => Ok(()),
            }
        };
        match word {
            "date" | "time" => {
                none(arg)?;
                if let Some(f) = form {
                    bail!(
                        "{word} takes no form (given {f:?}); {{{{now | {f}}}}} gives the time now in a form"
                    );
                }
                let f = if word == "date" {
                    Form::Date
                } else {
                    Form::Time
                };
                Ok(self.clock.show(self.clock.epoch(), Some(f)))
            }
            "now" => {
                none(arg)?;
                let f = moment_form(form)?.unwrap_or(Form::Datetime);
                Ok(self.clock.show(self.clock.epoch(), Some(f)))
            }
            "start" | "end" => {
                let k = needs(arg)?;
                let f = moment_form(form)?;
                let run = self.timer(word)?.latest(&k)?;
                let t = if word == "start" { run.t0 } else { run.t1 };
                let Some(t) = t else {
                    bail!("the latest run of {k:?} has no {word} time kept")
                };
                Ok(self.clock.show(t, f))
            }
            "took" => {
                let k = needs(arg)?;
                let bare_min = duration_form(word, form, false)?;
                let run = self.timer(word)?.latest(&k)?;
                let Some(m) = run.minutes else {
                    bail!("the latest run of {k:?} has no length kept")
                };
                Ok(duration(m, bare_min))
            }
            "estimate" => {
                let k = needs(arg)?;
                let range = form == Some("range");
                let bare_min = if range {
                    false
                } else {
                    duration_form(word, form, true)?
                };
                let e = self.timer(word)?.estimate_ref(&k)?;
                self.say_borrowed(inner, &e);
                if range {
                    return Ok(crate::clock::span(e.low, e.high.max(e.low)));
                }
                Ok(duration(e.minutes, bare_min))
            }
            "ends" => {
                let k = needs(arg)?;
                let f = moment_form(form)?;
                let e = self.timer(word)?.estimate_ref(&k)?;
                self.say_borrowed(inner, &e);
                Ok(self.clock.show(e.ends, f))
            }
            "due" => {
                let k = needs(arg)?;
                let f = moment_form(form)?;
                let t = self.timer(word)?;
                let flying = t.in_flight(Some(&k));
                let Some(run) = flying
                    .iter()
                    .filter(|r| !r.dead)
                    .max_by(|a, b| a.t0.partial_cmp(&b.t0).unwrap_or(std::cmp::Ordering::Equal))
                else {
                    if flying.iter().any(|r| r.dead) {
                        bail!(
                            "the run of {k:?} that was going has stopped without its end being kept (its process is gone)"
                        );
                    }
                    bail!(
                        "no run of {k:?} is going now ({{{{ends {k}}}}} is when one started now would end)"
                    );
                };
                let Some(est) = run.estimated else {
                    bail!("the run of {k:?} now going had nothing to be estimated from")
                };
                Ok(self.clock.show(run.t0.unwrap_or(0.0) + est * 60.0, f))
            }
            "queue" => {
                let usage = "queue takes start or end, then a kind, a call or a held run's number: {{queue start <kind>}}, {{queue end #3}}";
                let asked = arg.ok_or_else(|| Error(usage.into()))?;
                let (which, k) = asked
                    .split_once(char::is_whitespace)
                    .map(|(w, k)| (w, k.trim()))
                    .filter(|(w, k)| matches!(*w, "start" | "end") && !k.is_empty())
                    .ok_or_else(|| Error(usage.into()))?;
                let f = moment_form(form)?;
                // `#N`: a run held for later, by its number (a kind never begins with `#`).
                if k.starts_with('#') {
                    #[cfg(feature = "held")]
                    {
                        let c = self.timer(word)?.config.clone();
                        let at = crate::held::commands::moment(&c, k, which == "end")?;
                        return Ok(self.clock.show(at, f));
                    }
                    #[cfg(not(feature = "held"))]
                    bail!("{}", crate::cli::NO_HELD);
                }
                let t = self.timer(word)?;
                let at = t.queue_start(k)?;
                if which == "start" {
                    return Ok(self.clock.show(at, f));
                }
                let e = self.timer(word)?.estimate_ref(k)?;
                self.say_borrowed(inner, &e);
                Ok(self.clock.show(at + e.minutes * 60.0, f))
            }
            "commit" => {
                let f = moment_form(form)?;
                let rev = arg.unwrap_or("HEAD");
                if rev.starts_with('-') {
                    bail!("{rev:?} is not a revision");
                }
                match git(base, &["log", "-1", "--format=%ct", rev, "--"]) {
                    Some(s) if !s.is_empty() => {
                        let secs: f64 = s
                            .parse()
                            .map_err(|_| Error(format!("git gave {s:?} for {rev:?}")))?;
                        Ok(self.clock.show(secs, f))
                    }
                    _ => match git(base, &["rev-parse", "--git-dir"]) {
                        None => bail!("{} is not in a git repository", base.display()),
                        Some(_) => bail!("no commit {rev:?} in this repository"),
                    },
                }
            }
            "file" => {
                let p = needs(arg)?;
                let f = moment_form(form)?;
                let path = base.join(&p);
                let meta = std::fs::metadata(&path)
                    .map_err(|e| Error(format!("{}: {e}", path.display())))?;
                let m = meta
                    .modified()
                    .map_err(|e| Error(format!("{}: {e}", path.display())))?;
                let secs = m
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0.0, |d| d.as_secs_f64());
                Ok(self.clock.show(secs, f))
            }
            _ => unreachable!("every word is matched above"),
        }
    }
}

fn duration_form(word: &str, form: Option<&str>, may_range: bool) -> Result<bool> {
    match form {
        None => Ok(false),
        Some("min") => Ok(true),
        Some(f) => {
            let forms = if may_range { "min or range" } else { "min" };
            bail!("{word} takes the form {forms}, not {f:?}")
        }
    }
}

/// Whether the placeholder whose text follows `{{` is one of ours, by its word alone: what
/// `Mode::Known` tells ours from another tool's by.
fn ours(after: &str) -> bool {
    let word: String = after
        .trim_start_matches([' ', '\t'])
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect();
    WORDS.contains(&word.as_str())
}

fn line_col(text: &str, at: usize) -> (usize, usize) {
    let before = &text[..at];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

/// A command's arguments, each filled by itself: a value stays inside the one argument it was
/// in, so a substitution can never add, split or reorder arguments. All or nothing: every
/// error, each naming its argument, or every argument filled. The program's name is not
/// filled.
pub fn fill_args(
    config: Result<Config>,
    args: &[String],
    mode: Mode,
) -> std::result::Result<Vec<String>, Vec<String>> {
    let mut s = match Stamper::new(config) {
        Ok(s) => s,
        Err(e) => return Err(vec![e.0]),
    };
    s.pass_unknown = mode == Mode::Known;
    let base = std::env::current_dir().unwrap_or_default();
    let mut out = Vec::with_capacity(args.len());
    let mut errors = vec![];
    for (i, a) in args.iter().enumerate() {
        match s.fill(a, &base, &format!("argument {}", i + 1)) {
            Ok((t, _)) => out.push(t),
            Err(e) => errors.extend(e),
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// An argument quoted for a POSIX shell, as `--dry-run` shows it.
pub fn quote(a: &str) -> String {
    if !a.is_empty()
        && a.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,@%+".contains(c))
    {
        return a.to_string();
    }
    format!("'{}'", a.replace('\'', r"'\''"))
}

/// `lt stamp -- CMD ARGS...`: the arguments filled (strictly), then the command run in place of
/// lt, so its exit status and signals are its own. With `stdin`, standard input is filled
/// too and given to it; with `dry_run`, the command is printed, quoted, and nothing runs.
pub fn cmd_stamp_command(
    command: &[String],
    dry_run: bool,
    stdin: bool,
    mode: Mode,
) -> Result<i32> {
    use std::os::unix::process::CommandExt;
    let Some((program, args)) = command.split_first() else {
        bail!("no command: lt stamp -- <command ...>");
    };
    let filled = match fill_args(crate::config::load(false), args, mode) {
        Ok(f) => f,
        Err(e) => bail!(
            "not run; {} placeholder(s) could not be filled:\n{}",
            e.len(),
            e.join("\n")
        ),
    };
    let input = if stdin {
        let text = read("-")?;
        let mut s = Stamper::new(crate::config::load(false))?;
        s.pass_unknown = mode == Mode::Known;
        let base = std::env::current_dir().unwrap_or_default();
        match s.fill(&text, &base, "(standard input)") {
            Ok((t, _)) => Some(t),
            Err(e) => bail!(
                "not run; {} placeholder(s) could not be filled:\n{}",
                e.len(),
                e.join("\n")
            ),
        }
    } else {
        None
    };
    if dry_run {
        let line: Vec<String> = std::iter::once(program.clone())
            .chain(filled)
            .map(|a| quote(&a))
            .collect();
        println!("{}", line.join(" "));
        if let Some(t) = input {
            print!("{t}");
        }
        return Ok(0);
    }
    let mut c = std::process::Command::new(program);
    c.args(&filled);
    if let Some(t) = input {
        // An unnamed temporary file, gone from the directory once made, so lt can step
        // aside by exec and leave the command its own process.
        // write: an unnamed file, gone from every directory as it is made.
        let mut f = tempfile::tempfile().map_err(|e| Error(format!("standard input: {e}")))?;
        std::io::Write::write_all(&mut f, t.as_bytes())
            .and_then(|()| std::io::Seek::rewind(&mut f))
            .map_err(|e| Error(format!("standard input: {e}")))?;
        c.stdin(f);
    }
    let e = c.exec();
    // As `lt run` and the shims answer: 127 where there is no such program, 126 where it
    // could not be run, so a caller cannot take lt's own failure for the program's.
    eprintln!("lt stamp: cannot run {program}: {e}");
    Ok(if e.kind() == std::io::ErrorKind::NotFound {
        127
    } else {
        126
    })
}

/// `lt stamp`: files filled in place (each whole, by rename, or not at all), `-` from standard
/// input to output, or with `check`, each placeholder left unfilled reported.
pub fn cmd_stamp(files: &[String], check: bool, mode: Mode) -> Result<()> {
    if check {
        let mut left = vec![];
        for f in files {
            let text = read(f)?;
            left.extend(Stamper::left(&text, f, mode));
        }
        if left.is_empty() {
            return Ok(());
        }
        bail!("placeholders not filled:\n{}", left.join("\n"));
    }
    let mut s = Stamper::new(crate::config::load(true))?;
    s.pass_unknown = mode == Mode::Known;
    let mut all_errors = vec![];
    let mut done = vec![];
    for f in files {
        let text = read(f)?;
        let base = if f == "-" {
            std::env::current_dir().unwrap_or_default()
        } else {
            Path::new(f)
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
        };
        let before = s.passed;
        match s.fill(&text, &base, if f == "-" { "(standard input)" } else { f }) {
            Ok((out, n)) => done.push((f, out != text, (out, n, s.passed - before))),
            Err(e) => all_errors.extend(e),
        }
    }
    if !all_errors.is_empty() {
        bail!(
            "nothing written; {} placeholder(s) could not be filled:\n{}",
            all_errors.len(),
            all_errors.join("\n")
        );
    }
    for (f, changed, (text, n, passed)) in done {
        if f == "-" {
            print!("{text}");
        } else if changed {
            // Written whenever its text changed: escapes taken out count, filled or not.
            // The person named it on the command line (it may be a commit message in `.git`).
            crate::fsutil::typed(Path::new(f));
            write_by_rename(Path::new(f), text.as_bytes())?;
            let left = if passed > 0 {
                format!(", {passed} left as another tool's")
            } else {
                String::new()
            };
            eprintln!(
                "{f}: {n} filled{left} ({} {})",
                s.clock.show(s.clock.epoch(), Some(Form::Datetime)),
                s.clock.zone_name()
            );
        }
    }
    Ok(())
}

fn read(f: &str) -> Result<String> {
    if f == "-" {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut s)
            .map_err(|e| Error(format!("standard input: {e}")))?;
        return Ok(s);
    }
    std::fs::read_to_string(f).map_err(|e| io(Path::new(f), &e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamper() -> Stamper {
        Stamper {
            clock: Clock::fixed("UTC", "2031-03-04T10:00:00Z").unwrap(),
            timer: None,
            why_no_timer: Some("none here".into()),
            pass_unknown: false,
            passed: 0,
            said_borrowed: std::collections::BTreeSet::new(),
        }
    }

    /// A `{{` that opens no placeholder is one brace of text, so `{{{now}}}` fills the
    /// placeholder inside it, and `--check` finds the same ones `fill` fills.
    #[test]
    fn a_brace_before_a_placeholder_is_text() {
        let (out, n) = stamper()
            .fill("{{{now}}} and {{ {now}}", Path::new("."), "a")
            .unwrap();
        assert_eq!(out, "{2031-03-04 10:00} and {{ {now}}");
        assert_eq!(n, 1);
        let left = Stamper::left("{{{now}}} \\{{date}} ${{ x }} {{ {y}}", "a", Mode::Strict);
        assert_eq!(left, vec!["a:1:2: {{now}} not filled".to_string()]);
    }

    #[test]
    fn known_fills_ours_and_leaves_another_tools_braces() {
        let mut s = stamper();
        s.pass_unknown = true;
        let t = "at {{now}}: {{json .State}} {{ .Name }} {{range $x}} \\{{now}}";
        let (out, n) = s.fill(t, Path::new("."), "a").unwrap();
        assert_eq!(
            out,
            "at 2031-03-04 10:00: {{json .State}} {{ .Name }} {{range $x}} {{now}}"
        );
        assert_eq!(n, 1);
        // Strict: a word not ours is an error.
        let e = stamper()
            .fill("{{json .State}}", Path::new("."), "a")
            .unwrap_err();
        assert!(e[0].contains("json"), "{e:?}");
        // Known: ours still fail loudly.
        let mut s = stamper();
        s.pass_unknown = true;
        assert!(s.fill("{{now date}}", Path::new("."), "a").is_err());
    }

    #[test]
    fn quoted_for_a_shell() {
        assert_eq!(quote("plain-word"), "plain-word");
        assert_eq!(quote("two words"), "'two words'");
        assert_eq!(quote("it's"), "'it'\\''s'");
        assert_eq!(quote(""), "''");
    }

    fn fill(text: &str) -> std::result::Result<String, Vec<String>> {
        stamper().fill(text, Path::new("."), "t").map(|r| r.0)
    }

    #[test]
    fn the_clock() {
        assert_eq!(
            fill("{{date}} {{time}} {{now}}").unwrap(),
            "2031-03-04 10:00 2031-03-04 10:00"
        );
        assert_eq!(
            fill("{{ now | iso }}").unwrap(),
            "2031-03-04T10:00:00+00:00"
        );
        assert_eq!(fill("{{now|date}}").unwrap(), "2031-03-04");
    }

    #[test]
    fn escapes_and_what_is_not_a_placeholder() {
        assert_eq!(
            fill(r"\{{date}} ${{ github.sha }} {{#each}} {{ }}").unwrap(),
            r"{{date}} ${{ github.sha }} {{#each}} {{ }}"
        );
    }

    #[test]
    fn every_mistake_named_with_its_place() {
        for (text, words) in [
            (
                "a\n  {{dte}}",
                "t:2:3: {{dte}}: no placeholder \"dte\"; did you mean \"date\"?",
            ),
            ("{{Date}}", "did you mean \"date\""),
            ("{{date x}}", "takes no argument"),
            ("{{date | iso}}", "takes no form"),
            (
                "{{now | week}}",
                "takes the form date, time, datetime or iso",
            ),
            ("{{now | dat}}", "did you mean \"date\""),
            ("{{now | a b}}", "a form after | is one word"),
            ("{{took}}", "needs a kind or a call"),
            ("{{took ci}}", "reads the record of runs"),
            ("{{date", "not closed"),
            ("{{file no/such/file}}", "no/such/file"),
        ] {
            let e = fill(text)
                .err()
                .unwrap_or_else(|| panic!("{text:?} was filled"))
                .join("\n");
            assert!(e.contains(words), "{text:?}: {e}");
        }
    }

    #[test]
    fn all_errors_are_reported_at_once() {
        let e = fill("{{dte}} {{date}} {{tme}}").unwrap_err();
        assert_eq!(e.len(), 2);
    }

    #[test]
    fn left_unfilled() {
        let left = Stamper::left("ok\n{{ date }} \\{{x}} ${{y}} {{now}}", "f", Mode::Strict);
        assert_eq!(
            left,
            ["f:2:1: {{date}} not filled", "f:2:26: {{now}} not filled"]
        );
    }
}

#[cfg(test)]
mod props {
    use super::*;
    use proptest::prelude::*;

    fn stamper() -> Stamper {
        Stamper {
            clock: Clock::fixed("UTC", "2031-03-04T10:00:00Z").unwrap(),
            timer: None,
            why_no_timer: Some("none here".into()),
            pass_unknown: false,
            passed: 0,
            said_borrowed: std::collections::BTreeSet::new(),
        }
    }

    /// Text with no brace and no backslash: what lies between placeholders.
    fn plain() -> impl Strategy<Value = String> {
        "[^{}\\\\]{0,12}"
    }

    proptest! {
        #![proptest_config(crate::prop_config(256))]

        /// A text kept escaped for its send (`outbox::escape`) is given back whole by
        /// the strict fill, whatever it holds (braces, backslashes, `$`, placeholders
        /// already filled or written as text), and nothing in it is left to fill.
        #[cfg(feature = "issues")]
        #[test]
        fn an_escaped_text_is_filled_back_whole(text in prop::collection::vec(prop_oneof![
            Just("{{".to_string()), Just("}}".to_string()), Just("\\".to_string()),
            Just("$".to_string()), Just("{{now}}".to_string()), Just("{{nosuch}}".to_string()),
            Just("{".to_string()), "\\PC{0,4}",
        ], 0..12).prop_map(|v| v.concat())) {
            let kept = crate::issues::outbox::escape(&text);
            let (out, n) = stamper().fill(&kept, Path::new("."), "t").unwrap();
            prop_assert_eq!(&out, &text);
            prop_assert_eq!(n, 0);
            prop_assert_eq!(Stamper::left(&kept, "t", Mode::Strict), Vec::<String>::new());
            prop_assert_eq!(crate::issues::outbox::unescape(&kept), text);
        }

        /// A text with no `{{` comes out as it went in, in either mode.
        #[test]
        fn no_placeholder_no_change(text in any::<String>().prop_filter("no {{", |t| !t.contains("{{")), known in any::<bool>()) {
            let mut s = stamper();
            s.pass_unknown = known;
            let (out, n) = s.fill(&text, Path::new("."), "t").unwrap();
            prop_assert_eq!(out, text);
            prop_assert_eq!(n, 0);
        }

        /// An escaped `\{{` always comes out as `{{`, and what follows it is never filled.
        #[test]
        fn the_escape_is_never_filled(pieces in prop::collection::vec((plain(), prop::sample::select(WORDS.to_vec())), 1..6), tail in plain()) {
            let mut text = String::new();
            let mut want = String::new();
            for (p, w) in &pieces {
                text.push_str(&format!("{p}\\{{{{{w}}}}}"));
                want.push_str(&format!("{p}{{{{{w}}}}}"));
            }
            text.push_str(&tail);
            want.push_str(&tail);
            let (out, n) = stamper().fill(&text, Path::new("."), "t").unwrap();
            prop_assert_eq!(out, want);
            prop_assert_eq!(n, 0);
        }

        /// One placeholder that cannot be filled, anywhere among ones that can, and the whole
        /// text fails: nothing of it is filled, and the error names the one at fault.
        #[test]
        fn all_or_nothing(before in prop::collection::vec(plain(), 0..4), after in prop::collection::vec(plain(), 0..4), bad in "[a-z]{3,8}") {
            prop_assume!(!WORDS.contains(&bad.as_str()));
            let mut text = String::new();
            for p in &before {
                text.push_str(&format!("{p}{{{{now}}}}"));
            }
            text.push_str(&format!("{{{{{bad}}}}}"));
            for p in &after {
                text.push_str(&format!("{{{{date}}}}{p}"));
            }
            let e = stamper().fill(&text, Path::new("."), "t").unwrap_err();
            prop_assert!(e.iter().any(|m| m.contains(&bad)), "{:?}", e);
        }

        /// Filling a command's arguments never changes how many there are, whatever a value
        /// or an argument holds (spaces, quotes, newlines), and an argument with no `{{` is
        /// left as it was.
        #[test]
        fn arguments_stay_as_many(args in prop::collection::vec(prop_oneof![
            any::<String>().prop_filter("no {{", |t| !t.contains("{{")),
            // (`${{` is GitHub Actions' and left alone, so no `$` stands just before.)
            "[ '\"\n\t$;|]{0,3}[ '\"\n\t;|]\\{\\{now\\}\\}[ '\"\n\t$;|]{0,4}",
        ], 0..8)) {
            let out = fill_args(Err(Error("none".into())), &args, Mode::Strict).unwrap();
            prop_assert_eq!(out.len(), args.len());
            for (a, o) in args.iter().zip(&out) {
                if a.contains("{{") {
                    prop_assert!(!o.contains("{{"));
                } else {
                    prop_assert_eq!(a, o);
                }
            }
        }
    }
}
