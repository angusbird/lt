// SPDX-License-Identifier: MIT OR Apache-2.0
//! A shim at work: the files `lt shims install` writes, the real program found past them, and a call run, timed or let through.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::{ENV_OFF, Effective, MARK, Nested, OWNED, SCRIPT, Say, Shim, StampMode, program_name};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::fsutil::write_by_rename;
use crate::name::{Name, of};
use crate::timer::{Speech, Timer, kind_ok};

// ------------------------------------------------------------------------ the files

/// What lt wrote in a directory of shims: each file's name and what it links to.
#[derive(Serialize, Deserialize, Default)]
pub(super) struct Owned {
    pub(super) files: BTreeMap<String, String>,
}

pub(super) fn read_owned(dir: &Path) -> Owned {
    std::fs::read_to_string(dir.join(OWNED))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        // Its names are shims' names (or the script's) or it is none: the directory may be one a
        // repository ships, and nothing is removed by a name that leads out of it.
        .filter(|o: &Owned| match o.files.keys().find(|n| *n != SCRIPT && !program_name(n)) {
            Some(n) => {
                eprintln!(
                    "lt: {}: names {n:?}, which is not a shim's name: not read, so nothing is removed by it",
                    dir.join(OWNED).display()
                );
                false
            }
            None => true,
        })
        .unwrap_or_default()
}

pub(super) fn write_owned(dir: &Path, o: &Owned) -> Result<()> {
    let t = serde_json::to_string_pretty(o).map_err(|e| Error(e.to_string()))?;
    write_by_rename(&dir.join(OWNED), format!("{t}\n").as_bytes())
}

pub(super) fn script(lt: &Path) -> String {
    let lt = lt.display().to_string().replace('\'', r"'\''");
    format!(
        r#"#!/bin/sh
{MARK}; written again by it, never by hand.
# SPDX-License-Identifier: MIT OR Apache-2.0
# Each shim beside this file is a link to it. Called by a program's name, it runs `lt
# shim-exec`, which finds the real program past every directory of shims and runs it timed,
# as the shim's definition in linear-time.shims.toml says. With LINEAR_TIME_SHIMS=off, or
# where lt is gone, the real program runs alone.
name=$(basename "$0")
here=$(cd "$(dirname "$0")" && pwd -P)
lt='{lt}'
if [ "${{{ENV_OFF}:-on}}" != off ] && [ -x "$lt" ]; then
  exec "$lt" shim-exec "$here" "$name" "$@"
fi
[ -x "$lt" ] || echo "$name: not timed (lt is no longer at $lt)" >&2
real=
old_ifs=$IFS
IFS=:
for d in $PATH; do
  [ -n "$d" ] || continue
  dd=$(cd "$d" 2>/dev/null && pwd -P) || continue
  [ "$dd" = "$here" ] && continue
  [ -f "$d/{SCRIPT}" ] && head -2 "$d/{SCRIPT}" 2>/dev/null | grep -q 'lt shims install' && continue
  if [ -x "$d/$name" ] && [ ! -d "$d/$name" ]; then real=$d/$name; break; fi
done
IFS=$old_ifs
[ -n "$real" ] || {{ echo "$name: no real $name on PATH" >&2; exit 127; }}
exec "$real" "$@"
"#
    )
}

pub(crate) fn lt_exe() -> Result<PathBuf> {
    let lt = std::env::current_exe().map_err(|e| Error(format!("where lt is: {e}")))?;
    Ok(lt.canonicalize().unwrap_or(lt))
}

/// Whether `path` is a shim: a link to a script of lt's or to lt itself.
pub(crate) fn is_shim(path: &Path, lt: &Path) -> bool {
    let Ok(target) = path.canonicalize() else {
        return false;
    };
    if target == lt {
        return true;
    }
    if target.file_name().is_some_and(|n| n == SCRIPT) {
        return std::fs::read_to_string(&target).is_ok_and(|t| t.contains(MARK));
    }
    // An lt elsewhere (another build) is a shim too where the link is named as a program.
    target
        .file_name()
        .is_some_and(|n| n == "lt" || n == "linear-time")
        && path
            .file_name()
            .is_some_and(|n| n != "lt" && n != "linear-time")
}

/// A program of this name on PATH that is no shim: what lt runs for itself.
pub(crate) fn past_shims(name: &str) -> Option<PathBuf> {
    static LT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let lt = LT.get_or_init(|| {
        std::env::current_exe()
            .and_then(|p| p.canonicalize())
            .unwrap_or_default()
    });
    find_real(name, None, lt)
}

/// The first file of this name on PATH that may be run, shim or not: what a shell would run.
pub(crate) fn first_on_path(name: &str) -> Option<PathBuf> {
    let name = Name::<of::Command>::ok(name)?;
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|d| !d.as_os_str().is_empty())
        .map(|d| name.path_in(&d))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| !m.is_dir() && m.permissions().mode() & 0o111 != 0)
        })
}

/// The real program of this name: the first on PATH that is not a shim, past `skip`.
fn find_real(name: &str, skip: Option<&Path>, lt: &Path) -> Option<PathBuf> {
    let name = Name::<of::Command>::ok(name)?;
    let path = std::env::var_os("PATH")?;
    for d in std::env::split_paths(&path) {
        if d.as_os_str().is_empty() {
            continue;
        }
        if skip.is_some_and(|s| d.canonicalize().ok().as_deref() == Some(s)) {
            continue;
        }
        let p = name.path_in(&d);
        let Ok(meta) = std::fs::metadata(&p) else {
            continue;
        };
        if meta.is_dir() || meta.permissions().mode() & 0o111 == 0 || is_shim(&p, lt) {
            continue;
        }
        return Some(p);
    }
    None
}

/// The command a shim's call runs, and the real program it starts with.
pub(super) fn command_of(
    shim: &Shim,
    args: &[String],
    skip: Option<&Path>,
    lt: &Path,
) -> Option<Vec<String>> {
    let (program, rest): (&str, &[String]) = match shim.runs.split_first() {
        Some((first, more)) => (first, more),
        None => (&shim.name, &[]),
    };
    let real = if shim.real == "next" || !shim.runs.is_empty() {
        if program.contains('/') {
            PathBuf::from(program)
        } else {
            find_real(program, skip, lt)?
        }
    } else {
        PathBuf::from(&shim.real)
    };
    let mut cmd = vec![real.display().to_string()];
    cmd.extend(rest.iter().cloned());
    cmd.extend(args.iter().cloned());
    Some(cmd)
}

pub(super) fn fill_kind(template: &str, name: &str, args: &[String]) -> String {
    let rx = Regex::new(r"\{([0-9])\}").expect("a fixed pattern");
    let filled = rx.replace_all(template, |c: &regex::Captures| {
        let i: usize = c[1].parse().unwrap_or(0);
        if i == 0 {
            name.to_string()
        } else {
            args.get(i - 1).cloned().unwrap_or_default()
        }
    });
    filled
        .split(|c: char| c.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .trim_matches('-')
        .to_string()
}

pub(super) fn skipped(shim: &Shim, args: &[String]) -> bool {
    if !shim.only.is_empty() && !args.first().is_some_and(|a| shim.only.contains(a)) {
        return true;
    }
    shim.skip.iter().any(
        |s| match s.strip_prefix('/').and_then(|r| r.strip_suffix('/')) {
            Some(rx) => Regex::new(rx).is_ok_and(|rx| args.iter().any(|a| rx.is_match(a))),
            None => args.contains(s),
        },
    )
}

/// Run a program untimed, in place of this process.
fn exec_untimed(cmd: &[String], name: &str) -> i32 {
    let e = Command::new(&cmd[0]).arg0(name).args(&cmd[1..]).exec();
    eprintln!("{name}: cannot run {}: {e}", cmd[0]);
    if e.kind() == std::io::ErrorKind::NotFound {
        127
    } else {
        126
    }
}

/// What a shim's call meets, read from the process's surroundings.
#[derive(Clone, Copy, Debug)]
pub struct Facts {
    /// `LINEAR_TIME_SHIMS=off`.
    pub off: bool,
    /// Inside a timed run (`LINEAR_TIME_DEPTH` above 0).
    pub nested: bool,
    /// Standard output is a terminal.
    pub tty: bool,
}

impl Facts {
    pub fn now() -> Facts {
        Facts {
            off: std::env::var(ENV_OFF).is_ok_and(|v| v == "off"),
            nested: crate::own_var("LINEAR_TIME_DEPTH")
                .and_then(|d| d.parse::<u32>().ok())
                .is_some_and(|d| d > 0),
            // SAFETY: isatty only reads the state of a descriptor.
            tty: unsafe { libc::isatty(1) } == 1,
        }
    }
}

/// Why a shim's call runs its program untimed.
#[derive(Clone, Debug, PartialEq)]
pub enum LetThrough {
    /// The configuration could not be read (said on stderr).
    NotLoaded(String),
    /// No project here and no record the user's level names.
    NoRecord,
    /// No definition of this name at any level.
    NoDefinition,
    /// Its `runs`, `real` or `stamp` came from this file, not yet allowed.
    Held(PathBuf),
    /// `LINEAR_TIME_SHIMS=off`.
    Off,
    /// `enabled = false`.
    Disabled,
    /// Its group is switched off.
    GroupOff(String),
    /// `only` or `skip` let this call through.
    Skipped,
    /// `tty_only`, and standard output is no terminal.
    NotTty,
    /// Inside a timed run, with `nested = "pass"`.
    Nested,
    /// Its kind's template gave no one word (said on stderr).
    BadKind(String),
}

impl LetThrough {
    /// In words, as `lt config --for` says it.
    pub fn words(&self) -> String {
        match self {
            LetThrough::NotLoaded(why) => format!("the configuration could not be read: {why}"),
            LetThrough::NoRecord => {
                "no project here, and the user's level names no record ([data] dir)".into()
            }
            LetThrough::NoDefinition => "no shim of this name is defined at any level".into(),
            LetThrough::Held(p) => format!(
                "what it runs (runs, real or stamp) is set in {}, not yet allowed: `lt allow {}`",
                p.display(),
                p.parent().unwrap_or(Path::new(".")).display()
            ),
            LetThrough::Off => format!("{ENV_OFF}=off in this environment"),
            LetThrough::Disabled => "the shim is switched off (enabled = false)".into(),
            LetThrough::GroupOff(g) => format!("its group {g} is switched off"),
            LetThrough::Skipped => "its only or skip lets this call through".into(),
            LetThrough::NotTty => "tty_only, and standard output is not a terminal".into(),
            LetThrough::Nested => "inside a timed run, and nested = \"pass\"".into(),
            LetThrough::BadKind(k) => format!("its kind {k:?} is not one word"),
        }
    }
}

/// A shim's call, timed: what runs and how.
#[derive(Clone)]
pub struct Timed {
    pub shim: Shim,
    pub config: Config,
    /// The command, the real program first, its arguments filled where the shim says.
    pub cmd: Vec<String>,
    pub kind: Option<String>,
    pub speech: Speech,
    pub ask: crate::queue::Ask,
    /// Why its queue keys could not be read (it runs, not queued by them).
    pub ask_err: Option<String>,
    pub min_seconds: Option<f64>,
}

/// What a shim's call comes to: the one answer `exec_shim` acts on and `lt config --for` says.
#[derive(Clone)]
pub enum Reach {
    /// No real program of the name on PATH: exit 127.
    NoReal,
    /// The real program, untimed.
    Untimed { cmd: Vec<String>, why: LetThrough },
    /// Its arguments' placeholders could not be filled: nothing runs, exit 2.
    NotRun(Vec<String>),
    /// Timed, as this says.
    Timed(Box<Timed>),
}

/// The definitions as a shim's call reads them: none (and no failure) where there is no
/// project and no record the user's level names.
pub fn load_for_call() -> std::result::Result<Option<Effective>, String> {
    crate::config::load(false)
        .and_then(|c| {
            let recorded = c.levels.project.is_some() || c.levels.origins.contains_key("data.dir");
            Effective::load(c).map(|e| recorded.then_some(e))
        })
        .map_err(|e| e.0)
}

/// What a shim's call of `name` with `args`, from the shims' directory `here` (None for a
/// link), comes to. Runs nothing.
pub fn reach(
    loaded: &std::result::Result<Option<Effective>, String>,
    here: Option<&Path>,
    name: &str,
    args: &[String],
    facts: Facts,
    lt: &Path,
) -> Reach {
    let here = here.map(|h| h.canonicalize().unwrap_or_else(|_| h.to_path_buf()));
    let eff = loaded.as_ref().ok().and_then(Option::as_ref);
    let shim = eff.and_then(|e| e.defs.get(name).cloned());
    let plain = Shim::named(name);
    let def = shim.as_ref().unwrap_or(&plain);
    let Some(cmd) = command_of(def, args, here.as_deref(), lt) else {
        return Reach::NoReal;
    };
    let untimed = |cmd: Vec<String>, why: LetThrough| Reach::Untimed { cmd, why };
    let eff = match loaded {
        Err(why) => return untimed(cmd, LetThrough::NotLoaded(why.clone())),
        Ok(None) => return untimed(cmd, LetThrough::NoRecord),
        Ok(Some(e)) => e,
    };
    let Some(shim) = shim else {
        return untimed(cmd, LetThrough::NoDefinition);
    };
    if let Some(p) = eff.held.get(name) {
        return untimed(cmd, LetThrough::Held(p.clone()));
    }
    // Filled while the definition is in force, whether or not this call is timed; an
    // argument that cannot be filled runs nothing.
    let mut args = args.to_vec();
    let mut cmd = cmd;
    let on = shim.on(&eff.groups_off);
    if !facts.off && on && shim.stamp != StampMode::Off {
        let mode = if shim.stamp == StampMode::Known {
            crate::stamp::Mode::Known
        } else {
            crate::stamp::Mode::Strict
        };
        match crate::stamp::fill_args(Ok(eff.config.clone()), &args, mode) {
            Ok(filled) => {
                let fixed = cmd.len() - args.len();
                cmd.truncate(fixed);
                cmd.extend(filled.iter().cloned());
                args = filled;
            }
            Err(e) => return Reach::NotRun(e),
        }
    }
    let why = if facts.off {
        Some(LetThrough::Off)
    } else if !shim.enabled {
        Some(LetThrough::Disabled)
    } else if !on {
        Some(LetThrough::GroupOff(shim.group.clone().unwrap_or_default()))
    } else if skipped(&shim, &args) {
        Some(LetThrough::Skipped)
    } else if shim.tty_only && !facts.tty {
        Some(LetThrough::NotTty)
    } else if facts.nested && shim.nested == Nested::Pass {
        Some(LetThrough::Nested)
    } else {
        None
    };
    if let Some(why) = why {
        return untimed(cmd, why);
    }
    let kind = shim.kind.as_ref().map(|k| fill_kind(k, name, &args));
    if let Some(k) = &kind
        && (k.is_empty() || kind_ok(k).is_err())
    {
        return untimed(cmd, LetThrough::BadKind(k.clone()));
    }
    if let Err(why) = eff.config.clock() {
        return untimed(cmd, LetThrough::NotLoaded(why.0));
    }
    let speech = Speech::Stderr {
        before: matches!(shim.say, Say::Estimate | Say::Both),
        after: matches!(shim.say, Say::Took | Say::Both),
    };
    let (ask, ask_err) = match shim.queue_ask() {
        Ok(a) => (a, None),
        Err(e) => (crate::queue::Ask::default(), Some(e.0)),
    };
    Reach::Timed(Box::new(Timed {
        min_seconds: shim.min_seconds,
        config: eff.config.clone(),
        cmd,
        kind,
        speech,
        ask,
        ask_err,
        shim,
    }))
}

/// A shim's call: `name` with `args`, from the directory `here` (the script's own; None for a
/// link, which finds its own by looking past every shim). Never fails: where anything of lt's
/// is wrong, the real program runs untimed.
pub fn exec_shim(here: Option<&Path>, name: &str, args: &[String]) -> i32 {
    let lt = lt_exe().unwrap_or_default();
    match reach(&load_for_call(), here, name, args, Facts::now(), &lt) {
        Reach::NoReal => {
            eprintln!("{name}: no real {name} on PATH");
            127
        }
        Reach::NotRun(e) => {
            eprintln!(
                "{name}: not run; {} placeholder(s) could not be filled:\n{}",
                e.len(),
                e.join("\n")
            );
            2
        }
        Reach::Untimed { cmd, why } => {
            match &why {
                LetThrough::NotLoaded(w) => eprintln!("{name}: not timed ({w})"),
                LetThrough::BadKind(k) => {
                    eprintln!("{name}: not timed (its kind {k:?} is not one word)");
                }
                _ => {}
            }
            exec_untimed(&cmd, name)
        }
        Reach::Timed(t) => {
            let mut timer = match Timer::new(t.config.clone()) {
                Ok(t) => t,
                Err(why) => {
                    eprintln!("{name}: not timed ({why})");
                    return exec_untimed(&t.cmd, name);
                }
            };
            if let Some(why) = &t.ask_err {
                eprintln!("{name}: not queued ({why})");
            }
            timer.queue_ask = t.ask;
            timer.background_ask = t.shim.background;
            timer.defer = crate::queue::DeferAsk {
                off: (!t.shim.defer).then_some(crate::queue::OFF_SHIM),
                for_: None,
                shim: Some(name.to_string()),
            };
            timer.run_kept_over(
                t.kind.as_deref(),
                &t.cmd,
                None,
                None,
                t.speech,
                t.min_seconds,
            )
        }
    }
}

/// As `exec_shim`, from the process's own arguments. One that is not UTF-8 cannot be kept in
/// the record, so the program runs untimed with its arguments untouched.
pub fn exec_shim_os(
    here: Option<&Path>,
    name: &str,
    args: impl Iterator<Item = std::ffi::OsString>,
) -> i32 {
    let raw: Vec<std::ffi::OsString> = args.collect();
    let text: Option<Vec<String>> = raw.iter().map(|a| a.to_str().map(String::from)).collect();
    if let Some(args) = text {
        return exec_shim(here, name, &args);
    }
    let lt = lt_exe().unwrap_or_default();
    let here = here.map(|h| h.canonicalize().unwrap_or_else(|_| h.to_path_buf()));
    let Some(real) = find_real(name, here.as_deref(), &lt) else {
        eprintln!("{name}: no real {name} on PATH");
        return 127;
    };
    let e = Command::new(&real).arg0(name).args(&raw).exec();
    eprintln!("{name}: cannot run {}: {e}", real.display());
    126
}

/// A shim run from a project's old `.linear-time/shims` says so, once a call, and runs.
pub fn say_if_stale(here: Option<&Path>) {
    let dir = here.map(Path::to_path_buf).or_else(|| {
        std::env::args_os()
            .next()
            .and_then(|a| Path::new(&a).parent().map(Path::to_path_buf))
    });
    if let Some(d) = dir
        && d.ends_with(".linear-time/shims")
    {
        eprintln!(
            "lt: this shim runs from {}, a directory of the old layout that lt no longer keeps: evaluate what `lt shims env` prints, which puts the shims first on PATH in its place",
            d.display()
        );
    }
}

/// Whether this process was started through a link shim: called by a name other than its
/// own file's (a link named `cargo` to lt), and not lt's own names.
pub fn called_as_shim() -> Option<String> {
    let arg0 = std::env::args_os().next()?;
    let name = Path::new(&arg0).file_name()?.to_str()?.to_string();
    let exe = lt_exe().ok()?;
    let own = exe.file_name()?.to_str()?;
    (name != own && program_name(&name)).then_some(name)
}
