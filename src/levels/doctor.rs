// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt doctor`'s checks of the configuration's levels and of trust: each level found, each
//! read by itself (so the first fault does not hide the rest, in the words `lt config` uses),
//! the levels laid together, what the environment sets, and what trust holds back.

use std::path::Path;

use super::{
    ENV_CONFIG, ENV_ZONE, Kind, NAME, SHIMS_NAME, STORE_VERSION, allowed_before, dir_key,
    is_trusted, leaves, level, read_store, user_file, walk,
};
use crate::doctor::{Check, Ctx, Finding};

pub const CHECKS: &[Check] = &[
    Check {
        id: "config.levels",
        looks_at: "the configuration's levels found from here: the user's, the project's and each directory's, and which is the project's",
        faults: &[(
            "no project's linear-time.toml here or above: runs are not recorded, and shims run their programs untimed",
            "lt init, at the project's root",
        )],
        slow: false,
        network: false,
        needs_config: false,
        run: found,
    },
    Check {
        id: "config.parse",
        looks_at: "each level's file read by itself, as `lt config` reads it: TOML, the keys known, the values in range, the older shapes ([github], refuse as a list, [timer] shims), keys a level may not set",
        faults: &[(
            "a file does not parse or holds a key, value or shape lt does not take",
            "edit the file at the line named, as the message says",
        )],
        slow: false,
        network: false,
        needs_config: false,
        run: parse,
    },
    Check {
        id: "config.combined",
        looks_at: "the levels laid together, as every command loads them",
        faults: &[(
            "the configuration does not load: every command fails as `lt config` does",
            "mend what config.parse names, or what the message says",
        )],
        slow: false,
        network: false,
        needs_config: false,
        run: combined,
    },
    Check {
        id: "config.overridden",
        looks_at: "each key a farther level sets that a nearer one overrides, with both places (information)",
        faults: &[],
        slow: true,
        network: false,
        needs_config: false,
        run: overridden,
    },
    Check {
        id: "config.env",
        looks_at: "what the environment sets: LINEAR_TIME_CONFIG (the project's file named, no directory levels) and LINEAR_TIME_ZONE (the zone, over every level)",
        faults: &[(
            "LINEAR_TIME_CONFIG names a file that is not there",
            "unset LINEAR_TIME_CONFIG, or name the file",
        )],
        slow: false,
        network: false,
        needs_config: false,
        run: env,
    },
    Check {
        id: "trust.held",
        looks_at: "what a project's or directory's file sets that is not obeyed until the user allows it (where things are posted, a data directory outside the project, the queue's and the requests' grants, a shim's runs, real or stamp)",
        faults: &[(
            "a setting is held back: lt runs as if it were not there",
            "read the file, then: lt allow DIR",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: held,
    },
    Check {
        id: "trust.changed",
        looks_at: "each level allowed before: whether its linear-time.toml or linear-time.shims.toml has changed since (one byte asks again)",
        faults: &[
            (
                "a level allowed before has changed since: what it grants is held back again",
                "read what changed (git diff), then: lt allow DIR",
            ),
            (
                "a level was allowed under an older lt, whose record is no longer trusted",
                "read it, then: lt allow DIR",
            ),
            (
                "the trust store was written by a later lt (a newer format)",
                "use that lt, or allow again with this one",
            ),
        ],
        slow: false,
        network: false,
        needs_config: false,
        run: changed,
    },
];

fn found(ctx: &Ctx) -> Vec<Finding> {
    let id = "config.levels";
    let mut parts = vec![];
    if let Some(u) = user_file().filter(|u| u.is_file()) {
        parts.push(format!("user at {}", u.display()));
    }
    let (project, dirs) = match walk(&ctx.cwd) {
        Ok(x) => x,
        Err(e) => {
            return vec![
                Finding::fail(id, e.0, "no level can be read")
                    .fix("unset LINEAR_TIME_CONFIG, or name a file"),
            ];
        }
    };
    if let Some(p) = &project {
        parts.push(format!("project at {}", p.display()));
    }
    for d in &dirs {
        parts.push(format!("directory at {}", d.display()));
    }
    if project.is_none() {
        let above = super::above_top_said(&ctx.cwd)
            .map(|s| format!("; {s}"))
            .unwrap_or_default();
        return vec![
            Finding::warn(
                id,
                format!(
                    "no {NAME} here or above{}{above}",
                    if parts.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", parts.join(", "))
                    }
                ),
                "no project: runs are not recorded, and shims run their programs untimed",
            )
            .fix("lt init, at the project's root"),
        ];
    }
    vec![Finding::ok(
        id,
        format!("{} level(s): {}", parts.len(), parts.join(", ")),
    )]
}

/// Each level's file, checked by itself: `level`'s own checks, as a command makes them.
fn parse(ctx: &Ctx) -> Vec<Finding> {
    let id = "config.parse";
    let Ok((project, dirs)) = walk(&ctx.cwd) else {
        return vec![];
    };
    let mut files: Vec<(Kind, std::path::PathBuf)> = vec![];
    if let Some(u) = user_file().filter(|u| u.is_file()) {
        files.push((Kind::User, u));
    }
    files.extend(project.map(|p| (Kind::Project, p)));
    files.extend(dirs.into_iter().map(|d| (Kind::Directory, d)));
    let root = files
        .iter()
        .find(|(k, _)| *k == Kind::Project)
        .and_then(|(_, p)| p.parent())
        .map_or_else(|| ctx.cwd.clone(), Path::to_path_buf);
    let mut out = vec![];
    for (kind, path) in &files {
        let mut held = vec![];
        match level(*kind, path, true, &root, &toml::Table::new(), &mut held) {
            Ok(_) => {}
            Err(e) => out.push(
                Finding::fail(
                    id,
                    e.0.clone(),
                    "every command that reads the configuration fails on it",
                )
                .fix(format!("edit {} as the message says", path.display()))
                .at(path, line_of(&e.0)),
            ),
        }
        // The shims' file beside it, read as the shims read it.
        let shims = if *kind == Kind::User {
            crate::shims::user_file()
        } else {
            path.parent().map(|d| d.join(SHIMS_NAME))
        };
        if let Some(s) = shims.filter(|s| s.is_file())
            && let Err(e) = crate::shims::check_file(&s)
        {
            out.push(
                Finding::fail(
                    id,
                    e.0.clone(),
                    "the shims defined there run untimed, and `lt shims` fails",
                )
                .fix(format!("edit {} as the message says", s.display()))
                .at(&s, line_of(&e.0)),
            );
        }
    }
    if out.is_empty() {
        out.push(Finding::ok(
            id,
            format!("{} file(s) read, each well formed", files.len()),
        ));
    }
    out
}

/// The line a TOML error names ("line 3"), where it names one.
fn line_of(message: &str) -> Option<usize> {
    let at = message.find("line ")?;
    message[at + 5..]
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

fn combined(ctx: &Ctx) -> Vec<Finding> {
    let id = "config.combined";
    match &ctx.config {
        Ok(c) => vec![Finding::ok(
            id,
            format!(
                "the configuration loads; times are written in {}",
                c.clock().map_or_else(|e| e.0, |k| k.zone_name())
            ),
        )],
        Err(e) => vec![
            Finding::fail(id, e.clone(), "every command fails as `lt config` does")
                .fix("mend what config.parse names, or what the message says"),
        ],
    }
}

fn overridden(ctx: &Ctx) -> Vec<Finding> {
    let id = "config.overridden";
    let Ok(c) = &ctx.config else { return vec![] };
    let mut out = vec![];
    for f in &c.levels.files {
        let Ok(text) = std::fs::read_to_string(&f.path) else {
            continue;
        };
        let Ok(t) = toml::from_str::<toml::Table>(&text) else {
            continue;
        };
        let mut set = vec![];
        leaves(&t, "", &mut set);
        for (key, _) in set {
            if let crate::levels::Origin::File { path, .. } = c.levels.origin(&key)
                && path != f.path
            {
                out.push(Finding::info(
                    id,
                    format!(
                        "{key}: set in {}, overridden by {}",
                        f.path.display(),
                        path.display()
                    ),
                ));
            }
        }
    }
    if out.is_empty() {
        out.push(Finding::ok(
            id,
            "no key one level sets is overridden by another",
        ));
    }
    out
}

fn env(_: &Ctx) -> Vec<Finding> {
    let id = "config.env";
    let mut out = vec![];
    if let Some(v) = std::env::var_os(ENV_CONFIG).filter(|v| !v.is_empty()) {
        let p = std::path::PathBuf::from(&v);
        if p.is_file() {
            out.push(Finding::info(
                id,
                format!("{ENV_CONFIG} names {}: it is the project's file, and no directory's level is read", p.display()),
            ));
        } else {
            out.push(
                Finding::fail(
                    id,
                    format!("{ENV_CONFIG} names {}, which is not a file", p.display()),
                    "every command fails",
                )
                .fix(format!("unset {ENV_CONFIG}, or name the file")),
            );
        }
    }
    if let Ok(z) = std::env::var(ENV_ZONE)
        && !z.is_empty()
    {
        out.push(Finding::info(
            id,
            format!("{ENV_ZONE}={z}: every time is written in it, over every level's [time] zone (the pages on disk are not rendered again for one call)"),
        ));
    }
    if out.is_empty() {
        out.push(Finding::ok(
            id,
            format!("neither {ENV_CONFIG} nor {ENV_ZONE} is set"),
        ));
    }
    out
}

fn held(ctx: &Ctx) -> Vec<Finding> {
    let id = "trust.held";
    let Ok(c) = &ctx.config else { return vec![] };
    let mut out: Vec<Finding> = c
        .levels
        .held
        .iter()
        .map(|h| {
            let dir = h.path.parent().unwrap_or(Path::new(".")).display().to_string();
            Finding::warn(
                id,
                format!("{} = {} from {}: held back ({})", h.key, h.value, h.path.display(), h.why),
                "a file found in a directory may have come with a cloned repository, so what it grants waits until you allow it; lt runs as if it were not there",
            )
            .fix(format!("read it, then: lt allow {dir}"))
            .at(&h.path, None)
        })
        .collect();
    if let Ok(e) = crate::shims::Effective::load(c.clone()) {
        // Every key a shims file not yet allowed sets that waits, groups' too (`trust::SHIMS`).
        for h in &e.kept_back {
            let untimed = ["runs", "real", "stamp"]
                .iter()
                .any(|f| h.key.starts_with("shims.") && h.key.ends_with(&format!(".{f}")));
            out.push(
                Finding::warn(
                    id,
                    format!(
                        "{} = {} from {}: held back ({})",
                        h.key,
                        h.value,
                        h.path.display(),
                        h.why
                    ),
                    if untimed {
                        "its program runs untimed until the file is allowed"
                    } else {
                        "its runs are timed and queue as if it were not set"
                    },
                )
                .fix(format!(
                    "read it, then: lt allow {}",
                    h.path.parent().unwrap_or(Path::new(".")).display()
                ))
                .at(&h.path, None),
            );
        }
    }
    if out.is_empty() {
        out.push(Finding::ok(id, "nothing is held back"));
    }
    out
}

fn changed(ctx: &Ctx) -> Vec<Finding> {
    let id = "trust.changed";
    let store = read_store();
    let mut out = vec![];
    if store.version > STORE_VERSION {
        out.push(
            Finding::warn(
                id,
                format!(
                    "the trust store is of format {}, newer than this lt's {STORE_VERSION}",
                    store.version
                ),
                "written by a later lt: this one trusts nothing in it",
            )
            .fix("use that lt, or allow again with this one"),
        );
    }
    let Ok((project, dirs)) = walk(&ctx.cwd) else {
        return out;
    };
    let named = std::env::var_os(ENV_CONFIG).is_some_and(|v| !v.is_empty());
    for f in project.into_iter().filter(|_| !named).chain(dirs) {
        let dir = f.parent().unwrap_or(Path::new(".")).display().to_string();
        if allowed_before(&store, &f) {
            out.push(
                Finding::warn(
                    id,
                    format!(
                        "{} was allowed under an older lt, whose record is no longer trusted",
                        f.display()
                    ),
                    "what it grants is held back until it is allowed again",
                )
                .fix(format!("read it, then: lt allow {dir}"))
                .at(&f, None),
            );
        } else if store.allowed.contains_key(&dir_key(&f)) && !is_trusted(&store, &f) {
            out.push(
                Finding::warn(
                    id,
                    format!("{} (or the shims' file beside it) has changed since it was allowed", f.display()),
                    "what it grants is held back again: a change could be anyone's, so it is read before it is obeyed",
                )
                .fix(format!("read what changed (git diff), then: lt allow {dir}"))
                .at(&f, None),
            );
        }
    }
    if out.is_empty() {
        out.push(Finding::ok(id, "no level allowed before has changed since"));
    }
    out
}
