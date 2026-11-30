// SPDX-License-Identifier: MIT OR Apache-2.0
//! The shims' commands: `lt shims add`, `remove`, `enable`, `disable`, `install`, `uninstall`, `list`, `groups`, `export`, `import` and `path`.

use super::doctor;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use super::{
    At, DIR_LOCK, Effective, HEADER, OWNED, QueueKey, SCRIPT, Shim, Style, command_of, edit,
    is_shim, level_file, lt_exe, owned_file, read_level, read_owned, script, shim_file, table_of,
    user_dir, write_owned,
};
use crate::bail;
use crate::config::Config;
use crate::error::{Error, Result, io};
use crate::fsutil::write_by_rename;
use crate::name::{Name, of};

// ------------------------------------------------------------------------ the commands

pub(super) fn load() -> Result<Effective> {
    Effective::load(crate::config::load(false)?)
}

pub(super) fn take(path: &Path) -> Result<crate::fsutil::Lock> {
    crate::fsutil::Lock::take(path, std::time::Duration::from_secs(60))?.ok_or_else(|| {
        Error(format!(
            "{} is held by another lt: try again",
            path.display()
        ))
    })
}

/// The names a command means: these, a group's, or every one defined (in `names`' place).
pub(super) fn chosen(
    defs: &BTreeMap<String, Shim>,
    names: &[String],
    group: Option<&str>,
    all: bool,
) -> Result<Vec<String>> {
    if all {
        return Ok(defs.keys().cloned().collect());
    }
    if let Some(g) = group {
        let v: Vec<String> = defs
            .values()
            .filter(|s| s.group.as_deref() == Some(g))
            .map(|s| s.name.clone())
            .collect();
        if v.is_empty() {
            bail!("no shim is in the group {g:?}");
        }
        return Ok(v);
    }
    if names.is_empty() {
        bail!("name the shims, or give --group or --all");
    }
    for n in names {
        if !defs.contains_key(n) {
            let near = crate::fsutil::nearest(n, defs.keys().map(String::as_str))
                .map(|k| format!(" (did you mean {k}?)"))
                .unwrap_or_default();
            bail!("no shim {n} is defined{near}");
        }
    }
    Ok(names.to_vec())
}

/// `lt shims add`: one or many definitions with the same options, or a batch from a file,
/// into one level's file.
pub fn add(at: &At, names: &[String], template: &Shim, from: Option<&Path>) -> Result<()> {
    let config = crate::config::load(false)?;
    let new: Vec<(String, Table)> = if let Some(f) = from {
        let raw = read_level(f)?;
        raw.get("shims")
            .and_then(Value::as_table)
            .map(|t| {
                t.iter()
                    .filter_map(|(k, v)| v.as_table().map(|v| (k.clone(), v.clone())))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        if names.is_empty() {
            bail!("name the programs to shim, or give --from FILE");
        }
        if names.len() > 1 && !template.runs.is_empty() {
            bail!("--runs gives one name a longer command: one name at a time");
        }
        names
            .iter()
            .map(|n| {
                let mut d = template.clone();
                d.name.clone_from(n);
                d.check()?;
                Ok((n.clone(), d.table()?))
            })
            .collect::<Result<_>>()?
    };
    edit(&config, at, |raw| {
        let shims = table_of(raw, "shims");
        for (n, _) in &new {
            if shims.contains_key(n) {
                bail!(
                    "{n} is defined at this level already: `lt shims remove {n}` first, or `lt shims import --merge`"
                );
            }
        }
        let added: Vec<String> = new.iter().map(|(n, _)| n.clone()).collect();
        for (n, t) in new {
            shims.insert(n, Value::Table(t));
        }
        Ok(format!(
            "added {}; `lt shims install` writes their files",
            added.join(", ")
        ))
    })
}

/// `lt shims remove`: definitions out of one level's file (a farther level's stays).
pub fn remove(at: &At, names: &[String], group: Option<&str>) -> Result<()> {
    let config = crate::config::load(false)?;
    edit(&config, at, |raw| {
        let shims = table_of(raw, "shims");
        let gone: Vec<String> = match group {
            Some(g) => shims
                .iter()
                .filter(|(_, v)| v.get("group").and_then(Value::as_str) == Some(g))
                .map(|(k, _)| k.clone())
                .collect(),
            None => names.to_vec(),
        };
        if gone.is_empty() {
            bail!("nothing to remove: name the shims, or give --group");
        }
        for n in &gone {
            if shims.remove(n).is_none() {
                bail!("{n} is not defined at this level");
            }
        }
        Ok(format!(
            "removed {} at this level; `lt shims install` removes files none asks for",
            gone.join(", ")
        ))
    })
}

/// `lt shims enable` and `disable`, written at one level (so a project may switch off what
/// the user's level defines, for itself alone). Read at each run: no install needed.
pub fn switch(at: &At, names: &[String], group: Option<&str>, all: bool, on: bool) -> Result<()> {
    let eff = load()?;
    let word = if on { "on" } else { "off" };
    if let Some(g) = group.filter(|_| !all) {
        chosen(&eff.defs, &[], Some(g), false)?;
        return edit(&eff.config, at, |raw| {
            let mut t = Table::new();
            t.insert("enabled".into(), Value::Boolean(on));
            table_of(raw, "groups").insert(g.to_string(), Value::Table(t));
            Ok(format!("group {g}: {word}"))
        });
    }
    let names = chosen(&eff.defs, names, None, all)?;
    edit(&eff.config, at, |raw| {
        if all && on {
            raw.remove("groups");
        }
        let shims = table_of(raw, "shims");
        for n in &names {
            let def = shims
                .entry(n.clone())
                .or_insert_with(|| Value::Table(Table::new()));
            if let Value::Table(d) = def {
                // On is the default: saying nothing here lets a farther level's switch stand.
                if on {
                    d.remove("enabled");
                } else {
                    d.insert("enabled".into(), Value::Boolean(false));
                }
            }
        }
        Ok(format!("{}: {word}", names.join(", ")))
    })
}

/// Where `install` and `uninstall` write: the user's directory, one named, or the project's.
fn install_dir(config: &Config, user: bool, dir: Option<&Path>) -> Result<(PathBuf, bool)> {
    if user {
        return Ok((user_dir()?, true));
    }
    if let Some(d) = dir {
        let d = std::path::absolute(d).map_err(|e| io(d, &e))?;
        crate::fsutil::named(&d, true);
        return Ok((d, false));
    }
    if config.levels.project.is_none() {
        bail!(
            "not in a project: `lt shims install --user` writes them for every project, or give --dir"
        );
    }
    Ok((config.shims_dir(), false))
}

/// `lt shims install`: a file for each name defined here, and (but in the user's directory,
/// which serves every project) none of lt's that no definition here asks for.
pub fn install(user: bool, dir: Option<&Path>) -> Result<()> {
    let eff = load()?;
    if eff.defs.is_empty() {
        bail!("no shims are defined here: `lt shims add <program>`");
    }
    let (dir, shared) = install_dir(&eff.config, user, dir)?;
    if dir == eff.config.shims_dir() {
        crate::state::ensure(&eff.config.root)?;
    }
    crate::fsutil::make_dir(&dir)?;
    let _dir_lock = take(&dir.join(DIR_LOCK))?;
    let lt = lt_exe()?;
    let mut owned = read_owned(&dir);
    for d in eff.defs.values() {
        let p = shim_file(&dir, &d.name)?;
        if std::fs::symlink_metadata(&p).is_ok() && !owned.files.contains_key(&d.name) {
            bail!(
                "{} is there and lt did not write it: move it away, or remove {} from the shims",
                p.display(),
                d.name
            );
        }
        if d.real != "next" {
            let r = Path::new(&d.real);
            if is_shim(r, &lt)
                || r.parent().and_then(|p| p.canonicalize().ok()) == dir.canonicalize().ok()
            {
                bail!(
                    "{}: its real program {} is a shim: it would call itself",
                    d.name,
                    d.real
                );
            }
        }
    }
    let main = dir.join(SCRIPT);
    crate::fsutil::write_by_rename_mode(&main, script(&lt).as_bytes(), 0o755)?;
    owned.files.insert(SCRIPT.into(), String::new());
    for d in eff.defs.values() {
        let target = match d.style {
            Style::Script => PathBuf::from(SCRIPT),
            Style::Link => lt.clone(),
        };
        crate::fsutil::link_by_rename(&target, &shim_file(&dir, &d.name)?)?;
        owned
            .files
            .insert(d.name.clone(), target.display().to_string());
    }
    let mut stale = vec![];
    if !shared {
        stale = owned
            .files
            .keys()
            .filter(|n| *n != SCRIPT && !eff.defs.contains_key(n.as_str()))
            .cloned()
            .collect();
        for n in &stale {
            if let Some(p) = owned_file(&dir, n) {
                let _ = crate::fsutil::remove(&p);
            }
            owned.files.remove(n);
        }
    }
    write_owned(&dir, &owned)?;
    println!(
        "shims for {} in {}",
        eff.defs.keys().cloned().collect::<Vec<_>>().join(", "),
        dir.display()
    );
    if !stale.is_empty() {
        println!("removed: {}", stale.join(", "));
    }
    if shared {
        println!(
            "(the user's directory serves every project: names other projects define are left)"
        );
    }
    println!(
        "put this first on PATH where the programs should be timed (in the agent's shell, or its profile):"
    );
    println!("  {}", path_line(&dir));
    Ok(())
}

fn path_line(dir: &Path) -> String {
    format!("export PATH=\"{}:$PATH\"", dir.display())
}

/// `lt shims uninstall`: every file lt wrote there, and nothing else.
pub fn uninstall(user: bool, dir: Option<&Path>) -> Result<()> {
    let config = crate::config::load(false)?;
    let (dir, _) = install_dir(&config, user, dir)?;
    let dir_lock = take(&dir.join(DIR_LOCK))?;
    let owned = read_owned(&dir);
    if owned.files.is_empty() {
        println!("no shims of lt's in {}", dir.display());
        return Ok(());
    }
    for p in owned.files.keys().filter_map(|n| owned_file(&dir, n)) {
        let _ = crate::fsutil::remove(&p);
    }
    let _ = crate::fsutil::remove(&dir.join(OWNED));
    drop(dir_lock);
    let _ = crate::fsutil::remove(&dir.join(DIR_LOCK));
    let _ = crate::fsutil::remove_dir(&dir);
    println!("removed {} files from {}", owned.files.len(), dir.display());
    Ok(())
}

/// The first shim of this name on PATH, if any.
pub(super) fn on_path(name: &str, lt: &Path) -> Option<PathBuf> {
    let name = Name::<of::Command>::ok(name)?;
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| name.path_in(&d))
        .find(|p| is_shim(p, lt))
}

/// `lt shims list` (a line per shim) and `status` (where each comes from, and what is wrong).
pub fn list(status: bool) -> Result<()> {
    let eff = load()?;
    let lt = lt_exe()?;
    if eff.defs.is_empty() {
        println!("no shims are defined here (lt shims add <program>)");
    }
    for d in eff.defs.values() {
        let shim = on_path(&d.name, &lt);
        let skip = shim
            .as_ref()
            .and_then(|s| s.parent())
            .and_then(|p| p.canonicalize().ok());
        let real = command_of(d, &[], skip.as_deref(), &lt).map(|c| c[0].clone());
        let held = eff.held.get(&d.name);
        let on = if held.is_some() {
            "held back (lt allow)"
        } else if !d.enabled {
            "off"
        } else if !d.on(&eff.groups_off) {
            "off (its group)"
        } else {
            "on"
        };
        let group = d
            .group
            .as_deref()
            .map(|g| format!(" [{g}]"))
            .unwrap_or_default();
        let what = if d.runs.is_empty() {
            String::new()
        } else {
            format!(" = {}", d.runs.join(" "))
        };
        let style = match d.style {
            Style::Script => "script",
            Style::Link => "link",
        };
        println!(
            "{}{group}{what}: {}, {on}, {style}; runs {}",
            d.name,
            if shim.is_some() {
                "on PATH"
            } else {
                "not on PATH"
            },
            match (real.as_deref(), held) {
                (Some(r), _) => r,
                // What it runs is held back too, so its own name is looked for and not found.
                (None, Some(_)) => "nothing until `lt allow`: what it runs is held back",
                (None, None) => "nothing: no real program on PATH",
            }
        );
        if status {
            let files: Vec<String> = eff.from[&d.name]
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            println!("  defined in {}", files.join(", then "));
            let q = match &d.queue {
                None => "as the configuration's classes say".to_string(),
                Some(QueueKey::On(true)) => "queues, in whatever class matches".into(),
                Some(QueueKey::On(false)) => "never queues".into(),
                Some(QueueKey::Class(c)) if c == "auto" => {
                    "queues in whatever class matches, decided by auto".into()
                }
                Some(QueueKey::Class(c)) => format!("queues in the class {c}"),
            };
            let from = eff
                .queue_from
                .get(&d.name)
                .map(|p| format!(" (set in {})", p.display()))
                .unwrap_or_default();
            println!("  queue: {q}{from}");
            for h in eff.queue_held.get(&d.name).into_iter().flatten() {
                println!("  queue: held back: {h}");
            }
            if let Some(p) = held {
                println!(
                    "  its runs or real, from {}, wait for `lt allow`",
                    p.display()
                );
            }
        }
    }
    if status {
        // The words `lt doctor`'s shims checks give, from one function.
        let wrong: Vec<String> = doctor::problems(&eff, &lt)
            .into_iter()
            .map(|p| p.what)
            .collect();
        if wrong.is_empty() {
            println!("nothing is wrong");
        } else {
            println!("what is wrong:");
            for w in wrong {
                println!("  {w}");
            }
        }
    }
    Ok(())
}

/// `lt shims groups`: each group, its shims, and whether it is on.
pub fn groups() -> Result<()> {
    let eff = load()?;
    let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for d in eff.defs.values() {
        by.entry(d.group.clone().unwrap_or_else(|| "(none)".into()))
            .or_default()
            .push(d.name.clone());
    }
    if by.is_empty() {
        println!("no shims are defined here");
    }
    for (g, names) in by {
        let on = if eff.groups_off.contains(&g) {
            "off"
        } else {
            "on"
        };
        println!("{g}: {on}: {}", names.join(", "));
    }
    Ok(())
}

/// `lt shims export`: one level's definitions, or (`--effective`) what applies here, as a
/// file of their own.
pub fn export(at: Option<&At>, group: Option<&str>, out: Option<&Path>) -> Result<()> {
    let eff = load()?;
    let mut shims = Table::new();
    match at {
        None => {
            for d in eff.defs.values() {
                shims.insert(d.name.clone(), Value::Table(d.table()?));
            }
        }
        Some(at) => {
            let raw = read_level(&level_file(&eff.config, at)?)?;
            if let Some(Value::Table(t)) = raw.get("shims") {
                shims = t.clone();
            }
        }
    }
    if let Some(g) = group {
        shims.retain(|_, v| v.get("group").and_then(Value::as_str) == Some(g));
    }
    let n = shims.len();
    let mut raw = Table::new();
    raw.insert("shims".into(), Value::Table(shims));
    let text = format!(
        "{HEADER}{}",
        toml::to_string(&raw).map_err(|e| Error(e.to_string()))?
    );
    match out {
        Some(p) => {
            crate::fsutil::named(p, false);
            write_by_rename(p, text.as_bytes())?;
            println!("{n} shims written to {}", p.display());
        }
        None => print!("{text}"),
    }
    Ok(())
}

/// `lt shims import`: a file of definitions into one level's, checked whole before anything
/// changes.
pub fn import(
    at: &At,
    from: &Path,
    replace: bool,
    group: Option<&str>,
    dry_run: bool,
) -> Result<()> {
    let config = crate::config::load(false)?;
    let incoming_raw = read_level(from)?;
    let mut incoming: Vec<(String, Table)> = incoming_raw
        .get("shims")
        .and_then(Value::as_table)
        .map(|t| {
            t.iter()
                .filter_map(|(k, v)| v.as_table().map(|v| (k.clone(), v.clone())))
                .collect()
        })
        .unwrap_or_default();
    if let Some(g) = group {
        for (_, d) in &mut incoming {
            d.insert("group".into(), Value::String(g.to_string()));
        }
    }
    let path = level_file(&config, at)?;
    let current = read_level(&path)?;
    let mut next = current
        .get("shims")
        .and_then(Value::as_table)
        .cloned()
        .unwrap_or_default();
    let (mut added, mut changed, mut removed): (Vec<String>, Vec<String>, Vec<String>) =
        (vec![], vec![], vec![]);
    if replace {
        let names: BTreeSet<String> = incoming.iter().map(|(n, _)| n.clone()).collect();
        next.retain(|n, v| {
            let in_scope = group.is_none_or(|g| v.get("group").and_then(Value::as_str) == Some(g));
            let keep = !in_scope || names.contains(n);
            if !keep {
                removed.push(n.to_string());
            }
            keep
        });
    }
    for (n, d) in incoming {
        match next.get(&n) {
            Some(Value::Table(old)) if *old == d => {}
            Some(_) => {
                changed.push(n.clone());
                next.insert(n, Value::Table(d));
            }
            None => {
                added.push(n.clone());
                next.insert(n, Value::Table(d));
            }
        }
    }
    let say = |what: &str, v: &[String]| {
        if !v.is_empty() {
            println!("{what}: {}", v.join(", "));
        }
    };
    say("adds", &added);
    say("changes", &changed);
    say("removes", &removed);
    if added.is_empty() && changed.is_empty() && removed.is_empty() {
        println!("nothing to change");
        return Ok(());
    }
    if dry_run {
        println!("(a dry run: nothing changed)");
        return Ok(());
    }
    edit(&config, at, |raw| {
        raw.insert("shims".into(), Value::Table(next));
        Ok("imported; `lt shims install` writes their files".to_string())
    })
}

/// `lt shims path`: the directory the shims are installed in, and nothing else; `lt shims
/// env` (`line`): the line for a shell that puts it first on `PATH`.
pub fn path(user: bool, line: bool) -> Result<()> {
    let config = crate::config::load(false)?;
    let (dir, _) = install_dir(&config, user, None)?;
    if line {
        println!("{}", path_line(&dir));
    } else {
        println!("{}", dir.display());
    }
    Ok(())
}
