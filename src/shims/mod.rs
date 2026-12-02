// SPDX-License-Identifier: MIT OR Apache-2.0
//! Shims: a file named as a program, in a directory put first on PATH, that runs the real
//! program through the timer, so every call is timed and kept without anyone remembering to
//! ask.
//!
//! **Definitions are data.** Each shim is a `[shims.NAME]` table in `linear-time.shims.toml`
//! beside the configuration: a file `lt shims` owns and writes for the user (so no hand-written
//! file of theirs is ever edited), meant to be committed so a team shares it. `[timer] shims =
//! [...]` in the configuration stays the short form: a name with every default. A definition
//! says what is wrapped (`only` some first arguments; `runs`, a new name for a longer
//! command), what it is kept as (`kind`, a template over the arguments), what it says (`say`,
//! on standard error), when it steps aside (`skip`, `tty_only`, `nested`, `min_seconds`),
//! where the real program is (`real`), what the file is (`style`), its `group`, and whether it
//! is `enabled`.
//!
//! **Two styles, one record.** A `script` shim is a link to `_timed`, a small POSIX script
//! that calls `lt shim-exec`; a `link` shim is a link to `lt` itself, which knows by the name
//! it was called by that it is a shim, so no shell is started. Both reach `exec_shim` below.
//!
//! **What holds whatever the choices.** The program's arguments, input, output, exit status
//! and signals are its own; anything lt says goes to standard error, and only where `say`
//! asks. It fails open: no project, no definition, a definition switched off, `lt` gone or
//! failing, and the real program runs untimed (with one line on standard error only where lt
//! itself failed). It cannot call itself: the real program is looked for past every
//! directory of shims. lt writes by rename, and never overwrites or removes a file it did not
//! write: the shims' directory holds `_lt-shims.json`, the list of what it wrote there. Off is
//! read at each run: `LINEAR_TIME_SHIMS=off` for one shell, and a shim's or group's switch.

pub mod doctor;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use crate::bail;
use crate::config::Config;
use crate::error::{Error, Result, io};
use crate::name::{Name, Rule, of};
use crate::timer::kind_ok;

mod commands;
mod exec;
#[cfg(test)]
mod tests;
pub use commands::{add, export, groups, import, install, list, path, remove, switch, uninstall};
use commands::{load, on_path, take};
pub use exec::{
    Facts, LetThrough, Reach, Timed, called_as_shim, exec_shim, exec_shim_os, load_for_call, reach,
    say_if_stale,
};
use exec::{command_of, fill_kind, read_owned, script, write_owned};
pub(crate) use exec::{first_on_path, is_shim, lt_exe, past_shims};

/// What lt wrote in a directory of shims.
const OWNED: &str = "_lt-shims.json";
/// Held while a directory of shims is written, so two installs at once take turns.
const DIR_LOCK: &str = "_lt-shims.lock";
/// The script every `script` shim links to.
const SCRIPT: &str = "_timed";
/// The script's second line: what marks it as lt's.
const MARK: &str = "# Written by `lt shims install`";
/// One shell's switch: `LINEAR_TIME_SHIMS=off` runs every program untimed.
pub const ENV_OFF: &str = "LINEAR_TIME_SHIMS";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Say {
    #[default]
    None,
    Estimate,
    Took,
    Both,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    #[default]
    Script,
    Link,
}

/// Whether a shim fills placeholders in its arguments.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum StampMode {
    /// Nothing is filled.
    #[default]
    Off,
    /// Ours are filled; another tool's `{{ }}` passes through untouched.
    Known,
    /// Every `{{word}}` must be ours.
    Strict,
}

/// Inside a timed run already: kept (with its depth, so it is known as a child) or passed
/// through untimed.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Nested {
    #[default]
    Keep,
    Pass,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if passes a reference
fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if passes a reference
fn is_true(v: &bool) -> bool {
    *v
}

fn yes() -> bool {
    true
}

fn next() -> String {
    "next".into()
}

fn is_next(v: &str) -> bool {
    v == "next"
}

/// One shim's definition, as a level's file holds it under `[shims.NAME]`. Every field has
/// a default, so a nearer level may say only what it changes.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Shim {
    /// Its key in the file, not a field of it.
    #[serde(skip)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// A new name for a longer command: these words, then the call's arguments.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<String>,
    /// Timed only when the first argument is one of these (absent: every call).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<String>,
    /// Untimed when any argument is one of these, or matches one written `/regex/`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skip: Vec<String>,
    /// Kept as this kind: `{0}` the name, `{1}` to `{9}` the arguments (absent: by its words).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub say: Say,
    #[serde(default, skip_serializing_if = "is_default")]
    pub style: Style,
    /// `next` (the next of its name on PATH past the shims) or an absolute path.
    #[serde(default = "next", skip_serializing_if = "is_next")]
    pub real: String,
    /// A call shorter than this is not kept (where it names no kind); absent: `[timer]`'s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_seconds: Option<f64>,
    /// Untimed when standard output is not a terminal.
    #[serde(default, skip_serializing_if = "is_default")]
    pub tty_only: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub nested: Nested,
    /// Fill placeholders in the call's arguments before it runs: a key that grants, so a
    /// file not yet allowed cannot set it.
    #[serde(default, skip_serializing_if = "is_default")]
    pub stamp: StampMode,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub enabled: bool,
    /// Whether its runs wait their turn: a class's name, `true` (whatever class matches),
    /// or `false` (never, whatever the classes say). Absent: as the configuration has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<QueueKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclusive: Option<bool>,
    /// The longest its runs wait (`30 min`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_wait: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub then: Option<crate::queue::Then>,
    /// Its runs' priority among waiters (its group's tiers give one otherwise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,
    /// Its runs at the background's priority (true) or the usual one (false), over what
    /// their queue's class says. Absent: as the class has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<bool>,
    /// `false`: its runs go now, whatever their class's `defer` says.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub defer: bool,
}

/// A shim's `queue`: `true`, `false`, or a class's name.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(untagged)]
pub enum QueueKey {
    On(bool),
    Class(String),
}

impl Shim {
    /// What its runs ask of the queue, its group's keys left to the queue to lay under.
    pub fn queue_ask(&self) -> Result<crate::queue::Ask> {
        use crate::queue::{Ask, Sel};
        let max_wait = self.max_wait_seconds()?;
        Ok(Ask {
            sel: self.queue.as_ref().map(|q| match q {
                QueueKey::On(true) => Sel::Match,
                QueueKey::On(false) => Sel::Off,
                QueueKey::Class(c) if c == "auto" => Sel::Auto,
                QueueKey::Class(c) => Sel::Class(c.clone()),
            }),
            exclusive: self.exclusive,
            max_wait,
            then: self.then,
            priority: self.priority,
            group: self.group.clone(),
        })
    }
}

impl Shim {
    /// Its `max_wait`, in seconds, where it sets one.
    fn max_wait_seconds(&self) -> Result<Option<f64>> {
        self.max_wait
            .as_ref()
            .map(|t| {
                crate::queue::seconds(t).ok_or_else(|| {
                    Error(format!(
                        "the shim {}: max_wait = {t:?}: a number and a unit (\"30 min\")",
                        self.name
                    ))
                })
            })
            .transpose()
    }

    pub fn named(name: &str) -> Shim {
        Shim {
            name: name.into(),
            group: None,
            runs: vec![],
            only: vec![],
            skip: vec![],
            kind: None,
            say: Say::None,
            style: Style::Script,
            real: next(),
            min_seconds: None,
            tty_only: false,
            nested: Nested::Keep,
            stamp: StampMode::Off,
            enabled: true,
            queue: None,
            exclusive: None,
            max_wait: None,
            then: None,
            priority: None,
            background: None,
            defer: true,
        }
    }

    fn check(&self) -> Result<()> {
        let n = &self.name;
        if !program_name(n) {
            bail!("{n:?} is not a program's name");
        }
        if let Some(g) = &self.group
            && !word(g)
        {
            bail!("{n}: group {g:?} is not one word");
        }
        if let Some(k) = &self.kind {
            let probe = fill_kind(k, n, &[]);
            kind_ok(if probe.is_empty() { "x" } else { &probe })
                .map_err(|e| Error(format!("{n}: kind {k:?}: {e}")))?;
        }
        if self.real != "next" && !Path::new(&self.real).is_absolute() {
            bail!(
                "{n}: real is \"next\" or an absolute path, not {:?}",
                self.real
            );
        }
        if self.runs.first().is_some_and(String::is_empty) {
            bail!("{n}: runs starts with an empty word");
        }
        if self.min_seconds.is_some_and(|m| m < 0.0) {
            bail!("{n}: min_seconds must not be negative");
        }
        for s in &self.skip {
            if let Some(rx) = s.strip_prefix('/').and_then(|r| r.strip_suffix('/')) {
                Regex::new(rx)
                    .map_err(|e| Error(format!("{n}: skip {s:?} is not a pattern ({e})")))?;
            }
        }
        Ok(())
    }

    fn on(&self, groups_off: &BTreeSet<String>) -> bool {
        self.enabled && self.group.as_ref().is_none_or(|g| !groups_off.contains(g))
    }

    /// The definition as a table, its defaults left out (what `add` and `export` write).
    fn table(&self) -> Result<Table> {
        Table::try_from(self).map_err(|e| Error(e.to_string()))
    }
}

/// A shim's name: the `Name`'s check (`Rule::Program`, without case against lt's own).
fn program_name(n: &str) -> bool {
    Rule::Program.holds(n)
}

/// A shim's file in a directory of shims, by its name as a `Name` (`Rule::Program`).
fn shim_file(dir: &Path, name: &str) -> Result<PathBuf> {
    Ok(Name::<of::Program>::checked(name)?.path_in(dir))
}

/// A file `_lt-shims.json` names, in its own directory: the script, or a shim's file
/// (`Rule::Program`); None for any other name, so nothing outside the directory is named by it.
fn owned_file(dir: &Path, n: &str) -> Option<PathBuf> {
    if n == SCRIPT {
        Some(dir.join(SCRIPT))
    } else {
        Name::<of::Program>::ok(n).map(|n| n.path_in(dir))
    }
}

fn word(g: &str) -> bool {
    !g.is_empty()
        && g.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
}

/// A group's switch, `[groups.NAME]`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Group {
    #[serde(default = "yes")]
    enabled: bool,
}

/// A level's file, as checked: `[shims.NAME]` and `[groups.NAME]` tables.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LevelFile {
    #[serde(default)]
    shims: BTreeMap<String, Shim>,
    #[serde(default)]
    #[allow(dead_code)] // checked here; read from the raw table
    groups: BTreeMap<String, Group>,
}

/// A level's file read as it stands: its raw table, so an edit keeps exactly what it said.
/// What a shims file not yet allowed sets that would wait (`levels::trust::SHIMS`), against
/// the user's own shims as what is in force without it: what `lt allow` lists before it asks.
pub(crate) fn held_in(file: &Path, root: &Path) -> Vec<crate::levels::Held> {
    let Ok(mut raw) = read_level(file) else {
        return vec![];
    };
    let so_far = user_file()
        .filter(|u| u.is_file())
        .and_then(|u| read_level(&u).ok())
        .unwrap_or_default();
    let mut held = vec![];
    crate::levels::trust::hold(
        crate::levels::trust::SHIMS,
        &mut raw,
        &so_far,
        root,
        file,
        &mut held,
    );
    held
}

/// A level's shims file read and checked, each shim as it says itself; a malformed `max_wait`,
/// which lt 1.0 judged only at that shim's call, as `config::shape::ON_LATENT` chooses, or
/// refused where `whole`.
fn read_level(path: &Path) -> Result<Table> {
    read_level_as(path, false)
}

fn read_level_as(path: &Path, whole: bool) -> Result<Table> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Table::new()),
        Err(e) => return Err(io(path, &e)),
    };
    let at = path.display();
    let raw: Table =
        toml::from_str(&text).map_err(|e| Error(format!("{at}: {}", e.to_string().trim_end())))?;
    if raw.contains_key("shim") {
        bail!(
            "{at}: [[shim]] lists are gone: each shim is a table of its own name, [shims.cargo], so each level can add to it or change one field"
        );
    }
    let file: LevelFile =
        toml::from_str(&text).map_err(|e| Error(format!("{at}: {}", e.to_string().trim_end())))?;
    for (name, d) in file.shims {
        let mut d = d;
        d.name = name;
        d.check().map_err(|e| Error(format!("{at}: {e}")))?;
        let wait = d
            .max_wait_seconds()
            .map(|_| ())
            .map_err(|e| Error(format!("{at}: {e}")));
        if whole {
            wait?;
        } else {
            crate::config::shape::met(wait)?;
        }
    }
    Ok(raw)
}

/// A shims file read and checked whole, every key refused that is malformed, as `lt allow`
/// reads it before allowing it.
pub fn check_file_whole(path: &Path) -> Result<()> {
    read_level_as(path, true).map(|_| ())
}

/// A shims' file read and checked as the shims read it (`lt doctor`'s check of it).
pub fn check_file(path: &Path) -> Result<()> {
    read_level(path).map(|_| ())
}

const HEADER: &str = "# linear-time's shims at this level: written by `lt shims` (add, remove, enable,\n\
     # disable, import). Each [shims.NAME] is laid over the same name's at the levels farther\n\
     # out (the user's, the project's), field by field. Commit it with the project.\n\n";

/// The user's shims' file, beside their configuration.
pub fn user_file() -> Option<PathBuf> {
    crate::levels::user_file().and_then(|f| f.parent().map(|d| d.join(crate::levels::SHIMS_NAME)))
}

/// Every level's definitions, combined for the working directory: the user's, the project's,
/// each directory's, a nearer one's fields over a farther one's.
pub struct Effective {
    pub config: Config,
    pub defs: BTreeMap<String, Shim>,
    /// Each name's files, the farther first.
    pub from: BTreeMap<String, Vec<PathBuf>>,
    /// Names whose `runs`, `real` or `stamp` came from a file not yet allowed: run untimed.
    pub held: BTreeMap<String, PathBuf>,
    /// Queue keys held back from a file not yet allowed, by name.
    pub queue_held: BTreeMap<String, Vec<String>>,
    /// The file that set each name's `queue`.
    pub queue_from: BTreeMap<String, PathBuf>,
    /// The file that set each field of each name's definition, the nearer over the farther.
    pub fields: BTreeMap<String, BTreeMap<String, PathBuf>>,
    pub groups_off: BTreeSet<String>,
    /// What the shims files not yet allowed set that waits (`levels::trust::SHIMS`), with why.
    pub kept_back: Vec<crate::levels::Held>,
}

impl Effective {
    /// Where a field of a definition was set: its file and line.
    pub fn field_origin(&self, name: &str, field: &str) -> Option<String> {
        let file = self.fields.get(name)?.get(field)?;
        let line = std::fs::read_to_string(file).ok().and_then(|t| {
            crate::levels::key_lines(&t)
                .get(&format!("shims.{name}.{field}"))
                .copied()
        });
        Some(match line {
            Some(l) => format!("{}:{l}", file.display()),
            None => file.display().to_string(),
        })
    }
}

impl Effective {
    #[expect(
        clippy::too_many_lines,
        reason = "one step a level's shims file, each laid over the farther the same way"
    )]
    pub fn load(config: Config) -> Result<Effective> {
        let mut levels: Vec<(PathBuf, bool)> = vec![];
        if let Some(u) = user_file() {
            levels.push((u, true));
        }
        for f in &config.levels.files {
            if f.kind != crate::levels::Kind::User
                && let Some(d) = f.path.parent()
            {
                levels.push((d.join(crate::levels::SHIMS_NAME), f.trusted));
            }
        }
        let mut shims = Table::new();
        let mut groups = Table::new();
        let mut from: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        let mut held = BTreeMap::new();
        let mut queue_held: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut queue_from: BTreeMap<String, PathBuf> = BTreeMap::new();
        let mut fields: BTreeMap<String, BTreeMap<String, PathBuf>> = BTreeMap::new();
        let mut kept_back: Vec<crate::levels::Held> = vec![];
        for (path, trusted) in levels {
            if !path.is_file() {
                continue;
            }
            let mut raw = read_level(&path)?;
            if !trusted {
                // What a file not yet allowed may not set waits (`levels/trust.rs`): what runs
                // a program, and what times fewer calls or lets them wait less than the
                // farther levels' definitions do. A shim whose `runs`, `real` or `stamp` is
                // held runs untimed.
                let so_far: Table = [
                    ("shims".to_string(), Value::Table(shims.clone())),
                    ("groups".to_string(), Value::Table(groups.clone())),
                ]
                .into_iter()
                .collect();
                let at = kept_back.len();
                let keys = crate::levels::trust::hold(
                    crate::levels::trust::SHIMS,
                    &mut raw,
                    &so_far,
                    &config.root,
                    &path,
                    &mut kept_back,
                );
                for (key, h) in keys.iter().zip(&kept_back[at..]) {
                    if let [table, name, field, ..] = key.as_slice()
                        && table == "shims"
                    {
                        if ["runs", "real", "stamp"].contains(&field.as_str()) {
                            held.insert(name.clone(), path.clone());
                        } else {
                            queue_held.entry(name.clone()).or_default().push(format!(
                                "{field} (from {}, not yet allowed: it {})",
                                path.display(),
                                h.why
                            ));
                        }
                    }
                }
            }
            if let Some(Value::Table(s)) = raw.get("shims") {
                for (name, def) in s {
                    let Value::Table(def) = def else { continue };
                    let def = def.clone();
                    if def.contains_key("queue") {
                        queue_from.insert(name.clone(), path.clone());
                    }
                    for k in def.keys() {
                        fields
                            .entry(name.clone())
                            .or_default()
                            .insert(k.clone(), path.clone());
                    }
                    let into = shims
                        .entry(name.clone())
                        .or_insert_with(|| Value::Table(Table::new()));
                    if let Value::Table(into) = into {
                        into.extend(def);
                    }
                    from.entry(name.clone()).or_default().push(path.clone());
                }
            }
            if let Some(Value::Table(g)) = raw.get("groups") {
                for (name, v) in g {
                    if let Value::Table(v) = v {
                        let into = groups
                            .entry(name.clone())
                            .or_insert_with(|| Value::Table(Table::new()));
                        if let Value::Table(into) = into {
                            into.extend(v.clone());
                        }
                    }
                }
            }
        }
        // Two names that differ only in case are one file on a volume blind to it.
        let mut lower: BTreeMap<String, &String> = BTreeMap::new();
        for name in shims.keys() {
            if let Some(other) = lower.insert(name.to_ascii_lowercase(), name) {
                bail!(
                    "the shims {other:?} and {name:?} differ only in case, and are one file where the volume is blind to it: keep one"
                );
            }
        }
        let mut defs = BTreeMap::new();
        for (name, def) in shims {
            let mut d: Shim = def.try_into().map_err(|e: toml::de::Error| {
                Error(format!("the shim {name}: {}", e.to_string().trim_end()))
            })?;
            d.name.clone_from(&name);
            d.check()?;
            defs.insert(name, d);
        }
        let groups_off = groups
            .into_iter()
            .filter(|(_, v)| v.get("enabled").and_then(Value::as_bool) == Some(false))
            .map(|(k, _)| k)
            .collect();
        Ok(Effective {
            config,
            defs,
            from,
            held,
            queue_held,
            queue_from,
            fields,
            groups_off,
            kept_back,
        })
    }
}

/// Which level's file a command writes.
#[derive(Clone, Debug, Default)]
pub enum At {
    User,
    /// The project's (the default inside one).
    #[default]
    Project,
    Dir(PathBuf),
}

/// The lock under which a level's shims' file is changed: in the user's state, never beside
/// the file in the project, where a repository could bring it as a link.
fn level_lock(config: &Config, at: &At) -> PathBuf {
    match at {
        At::User => crate::fsutil::xdg("XDG_STATE_HOME", ".local/state")
            .unwrap_or_else(|| config.state_dir.clone())
            .join("linear-time/shims.lock"),
        At::Project => config.state_dir.join(".shims.lock"),
        At::Dir(d) => crate::config::load_at(d, false)
            .map_or_else(|_| config.state_dir.clone(), |c| c.state_dir)
            .join(".shims.lock"),
    }
}

fn level_file(config: &Config, at: &At) -> Result<PathBuf> {
    match at {
        At::User => {
            user_file().ok_or_else(|| Error("no home directory for the user's level".into()))
        }
        At::Project => match &config.levels.project {
            Some(p) => Ok(p
                .parent()
                .unwrap_or(Path::new("/"))
                .join(crate::levels::SHIMS_NAME)),
            None => bail!(
                "not in a project (no {} here or above): give --user, or `lt init` at the project's root",
                crate::config::NAME
            ),
        },
        At::Dir(d) => {
            if !d.join(crate::config::NAME).is_file() {
                bail!(
                    "{} has no {}: a directory's level begins with one",
                    d.display(),
                    crate::config::NAME
                );
            }
            Ok(d.join(crate::levels::SHIMS_NAME))
        }
    }
}

/// Change one level's file under its lock: `f` edits the raw table and says what it did.
/// Where the level was allowed before, lt's own edit keeps it allowed.
fn edit(config: &Config, at: &At, f: impl FnOnce(&mut Table) -> Result<String>) -> Result<()> {
    let path = level_file(config, at)?;
    if let At::Dir(d) = at {
        // The person named it on the command line.
        crate::fsutil::named(d, true);
    }
    let _lock = take(&level_lock(config, at))?;
    let mut raw = read_level(&path)?;
    let said = f(&mut raw)?;
    let body = toml::to_string(&raw).map_err(|e| Error(e.to_string()))?;
    let text = format!("{HEADER}{body}");
    // Checked whole before it is written: a mistake changes nothing.
    toml::from_str::<LevelFile>(&text)
        .map_err(|e| Error(format!("{}: {}", path.display(), e.to_string().trim_end())))?;
    crate::levels::keep_allowed(&path, text.as_bytes())?;
    println!("{said} ({})", path.display());
    Ok(())
}

/// The level's table under `key` (`shims`, `groups`), made where it is not one yet.
fn table_of<'a>(raw: &'a mut Table, key: &str) -> &'a mut Table {
    let v = raw
        .entry(key.to_string())
        .or_insert_with(|| Value::Table(Table::new()));
    if !v.is_table() {
        *v = Value::Table(Table::new());
    }
    v.as_table_mut().expect("a table")
}

/// The user's own directory of shims, for every project.
pub fn user_dir() -> Result<PathBuf> {
    crate::fsutil::xdg("XDG_DATA_HOME", ".local/share")
        .map(|d| d.join("linear-time/shims"))
        .ok_or_else(|| Error("no home directory: name one with --dir".into()))
}
