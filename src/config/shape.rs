// SPDX-License-Identifier: MIT OR Apache-2.0
//! A level's file checked for its shape: what each key's value says by itself, whatever any
//! other key or level says (a word of its set, a number in its range, a duration's, a size's or
//! a time of day's form, a pattern, a name's form, a path's form), by the same checks the levels
//! combined are built with. It is run wherever a file is read, before trust holds anything back,
//! so a key that waits for `lt allow` is said malformed at once and never allowed so. What only
//! the levels combined can judge (a name another key must match, a window's `from` and `until`
//! together, a tracker's `kind` with its `repo` or `dir`) is judged once they are combined, and
//! by `lt allow` as they would stand once it allows; where a path a key names leads is judged by
//! `lt allow` as it is that moment, and again by the command that reads it (the disk may change
//! after). So `lt allow` accepts no file a later command refuses for what the file says, or for
//! where the paths it names lead when it is allowed.

use std::path::{Path, PathBuf};

use super::FileT;
use crate::error::{Error, Result};

/// What is done on meeting a malformed value that lt 1.0 judged only once it applied: a key
/// held back from a file not yet allowed (or under a tracker held off until then), a baseline
/// `[issues.requests]` or `[issues.archive]` key with no tracker, a shim's `max_wait` before
/// that shim is called. `lt allow` refuses every one, whichever is chosen here.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Latent {
    /// Refused where the file is read, as any other malformed key.
    Refuse,
    /// Said on standard error where the file is read, and the command goes on.
    #[allow(dead_code)] // the other choice, kept beside the one made
    Say,
}

/// The choice made for 1.1.
pub const ON_LATENT: Latent = Latent::Refuse;

/// A latent malformed value met (`Latent`): refused, or said.
pub fn met(found: Result<()>) -> Result<()> {
    match (ON_LATENT, found) {
        (Latent::Say, Err(e)) => {
            eprintln!(
                "lt: {} (said, not yet refused: it applies once the file is allowed, or the key is used)",
                e.0
            );
            Ok(())
        }
        (_, found) => found,
    }
}

/// Every key of one level's file as it says itself (`at` names the file in what is said).
pub(super) fn check(f: &FileT, at: &str) -> Result<()> {
    // Paths are only resolved here, never judged: any root serves.
    let root = Path::new("/");
    super::time_keys(f, at)?;
    super::log_of(&f.timer.log, at, root)?;
    super::model_of(&f.timer.model, at)?;
    crate::awaiting::Conf::of(f.await_.max.as_deref(), f.await_.past.as_deref())
        .map_err(|e| Error(format!("{at}: [await] {e}")))?;
    super::issues::alone(&f.issues, &f.trackers, at)?;
    super::queues_of(&f.queue, &f.queues, at, root, false)?;
    Ok(())
}

/// Whether allowing `files` leaves a configuration every command reads: each file's every key
/// (latent or not), the shims' file beside each, and the levels as they would stand once
/// allowed (`whole`, read trusting them), built as every command builds them, with the shims
/// combined and each shim's queue keys read as its call reads them.
pub fn allowable(files: &[PathBuf], whole: crate::levels::Merged) -> Result<()> {
    for f in files {
        let text = std::fs::read_to_string(f).map_err(|e| crate::error::io(f, &e))?;
        let at = f.display().to_string();
        let file: FileT = toml::from_str(&text)
            .map_err(|e| Error(format!("{at}: {}", e.to_string().trim_end())))?;
        check(&file, &at)?;
        if let Some(s) = f
            .parent()
            .map(|d| d.join(crate::levels::SHIMS_NAME))
            .filter(|s| s.is_file())
        {
            crate::shims::check_file_whole(&s)?;
        }
    }
    let c = super::built(whole)?;
    // Where a key names a file, as the command that reads it judges it: a file not there yet
    // is said, and allowed (it may be written after).
    if let Some(t) = &c.queue.held_notes_template {
        let (named, there) = template_at(&c.root, t)?;
        if there.is_none() {
            println!(
                "{}: [queue.held] notes_template = {t:?} is not there: a hold with notes is refused until it is",
                named.display()
            );
        }
    }
    // The shims laid together, as every command that reads them lays them (two names one
    // file where case is not told apart); each one's queue keys were read with its file.
    crate::shims::Effective::load(c)?;
    Ok(())
}

/// Where `[queue.held] notes_template` (`t`) leads from the project's root: the path it names,
/// and the file, links followed, where it is there (None where it is not). Refused where it
/// leads outside the project. Asked by `lt allow` and by each command that reads the template.
pub fn template_at(root: &Path, t: &str) -> Result<(PathBuf, Option<PathBuf>)> {
    let outside = || {
        Error(format!(
            "[queue.held] notes_template = {t:?} leads outside the project: a template is a file inside it, relative to its root"
        ))
    };
    let inside = crate::name::InsideDir::checked(t).map_err(|_| outside())?;
    let real_root = std::fs::canonicalize(root).map_err(|e| crate::error::io(root, &e))?;
    let at = inside.path_in(root);
    match std::fs::canonicalize(&at) {
        Ok(real) if real.starts_with(&real_root) => Ok((at, Some(real))),
        Ok(_) => Err(outside()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((at, None)),
        Err(e) => Err(crate::error::io(&at, &e)),
    }
}
