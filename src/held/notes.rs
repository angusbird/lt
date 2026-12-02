// SPDX-License-Identifier: MIT OR Apache-2.0
//! A held run's notes (`lt queue hold --notes FILE`): the person's own document for whoever
//! starts or reads the run later, kept whole as `notes.md` in the held run's directory (the
//! user's alone), never changed after, never redacted, and shown only to someone who asks for
//! that run's notes. What
//! goes out of it is its SHA-256 (`notes_sha` on `run.json` and the run's lines). A project may
//! ask for notes and their shape under `[queue.held]` (`notes`, `notes_headings`,
//! `notes_template`); lt reads no meaning into the text beyond the headings it asks for.

use std::io::Read;
use std::path::Path;

use crate::bail;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::queue::NotesAsked;

/// The most notes a held run keeps (bytes).
pub const NOTES_MAX: u64 = 256 * 1024;

/// Notes given with a hold: their text, and its SHA-256 in hex.
pub struct Notes {
    pub text: String,
    pub sha: String,
}

/// A file read as notes are: at most [`NOTES_MAX`] (one byte more is never read), as UTF-8
/// text; `what` names it in the refusal.
pub(super) fn read_text(path: &Path, what: &str) -> Result<String> {
    let file = std::fs::File::open(path).map_err(|e| crate::error::io(path, &e))?;
    let mut bytes = Vec::new();
    file.take(NOTES_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| crate::error::io(path, &e))?;
    if bytes.len() as u64 > NOTES_MAX {
        bail!(
            "{}: {what} is at most 256 KiB, and this is more",
            path.display()
        );
    }
    String::from_utf8(bytes).map_err(|_| {
        Error(format!(
            "{}: {what} is UTF-8 text, and this is not",
            path.display()
        ))
    })
}

/// The notes given with a hold, read, with their SHA-256.
pub fn read_given(path: &Path) -> Result<Notes> {
    let text =
        read_text(path, "the notes").map_err(|e| Error(format!("{}: nothing was held", e.0)))?;
    let sha = crate::fsutil::sha256_hex(text.as_bytes());
    Ok(Notes { text, sha })
}

/// The notes (or none) against what the project asks: `notes`, `notes_headings`, and the
/// template's sections left unchanged. The refusal names what is missing.
pub fn check(c: &Config, notes: Option<&Notes>) -> Result<()> {
    let q = &c.queue;
    match (q.held_notes, notes) {
        (NotesAsked::None, Some(_)) => bail!(
            "[queue.held] notes = \"none\": this project takes no notes with a hold, so --notes is refused: nothing was held"
        ),
        (NotesAsked::Required, None) => bail!(
            "[queue.held] notes = \"required\": give --notes FILE, notes for whoever starts or reads the run later: nothing was held"
        ),
        _ => {}
    }
    let Some(n) = notes else { return Ok(()) };
    let mine = sections(&n.text);
    for h in &q.held_notes_headings {
        match mine.iter().find(|(t, _)| t == h) {
            None => bail!(
                "the notes have no heading {h:?} (`# {h}` or `## {h}`), which [queue.held] notes_headings asks for: nothing was held"
            ),
            Some((_, body)) if body.trim().is_empty() => bail!(
                "the notes' heading {h:?} has nothing under it ([queue.held] notes_headings asks for it, with text): nothing was held"
            ),
            Some(_) => {}
        }
    }
    if q.held_notes_template.is_some() {
        let template = template(c)?;
        for (h, body) in sections(&template) {
            if !body.trim().is_empty()
                && mine.iter().any(|(t, b)| *t == h && b.trim() == body.trim())
            {
                bail!(
                    "the notes' {h:?} is the template's own, unchanged: say what it asks: nothing was held"
                );
            }
        }
    }
    Ok(())
}

/// Each heading (`# TEXT` or `## TEXT`) with the text under it, to the next. A line inside a
/// fenced code block (between two lines that begin with three backticks or tildes) is text.
fn sections(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    let mut fenced = false;
    for line in text.lines() {
        let fence = line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~");
        if fence {
            fenced = !fenced;
        }
        if let Some(h) = (!fenced && !fence)
            .then(|| line.strip_prefix("# ").or_else(|| line.strip_prefix("## ")))
            .flatten()
        {
            out.push((h.trim().to_string(), String::new()));
        } else if let Some((_, body)) = out.last_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    out
}

/// What `show` says of them: their length in lines, and whether they are still what was held.
pub fn summary(text: &str, sha: &str) -> String {
    let n = text.lines().count();
    if crate::fsutil::sha256_hex(text.as_bytes()) == sha {
        format!("{n} lines")
    } else {
        format!("{n} lines, changed since it was held")
    }
}

/// The project's template (`[queue.held] notes_template`), read: a file inside the project,
/// relative to its root, judged where it leads with links followed.
pub fn template(c: &Config) -> Result<String> {
    let Some(t) = &c.queue.held_notes_template else {
        bail!("no template for notes is set here ([queue.held] notes_template)");
    };
    let outside = || {
        Error(format!(
            "[queue.held] notes_template = {t:?} leads outside the project: a template is a file inside it, relative to its root"
        ))
    };
    let inside = crate::name::InsideDir::checked(t).map_err(|_| outside())?;
    let root = std::fs::canonicalize(&c.root).map_err(|e| crate::error::io(&c.root, &e))?;
    let at = inside.path_in(&c.root);
    let real = std::fs::canonicalize(&at).map_err(|e| crate::error::io(&at, &e))?;
    if !real.starts_with(&root) {
        return Err(outside());
    }
    read_text(&real, "the template ([queue.held] notes_template)")
}

/// The notes kept with the held run `id`, where it has some.
pub fn kept(state_dir: &Path, id: u64) -> Result<Option<String>> {
    let at = super::run_dir(&super::dir_in(state_dir), id)?.join("notes.md");
    match std::fs::read_to_string(&at) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(crate::error::io(&at, &e)),
    }
}
