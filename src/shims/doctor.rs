// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt doctor`'s checks of the shims: each definition's shim on PATH and ahead of its real
//! program, what lt wrote and did not, the real programs, the lt a shim names, and
//! `LINEAR_TIME_SHIMS`. `lt shims status` says what is wrong in the same words, from
//! `problems`.

use std::path::{Path, PathBuf};

use super::{
    DIR_LOCK, ENV_OFF, Effective, MARK, OWNED, SCRIPT, command_of, load, lt_exe, on_path,
    owned_file, read_owned, shim_file, user_dir,
};
use crate::doctor::{Check, Ctx, Finding};

pub const CHECKS: &[Check] = &[
    Check {
        id: "shims.stale",
        looks_at: "PATH: a directory of shims that is not where lt keeps them now (a project's .linear-time/shims, or another holding links to lt)",
        faults: &[(
            "an old directory of shims is on PATH: what it holds runs, and lt no longer keeps it",
            "remove it from PATH in your shell's profile, and evaluate what `lt shims env` prints, which puts the shims first on PATH",
        )],
        slow: false,
        network: false,
        needs_config: false,
        run: stale,
    },
    Check {
        id: "shims.path",
        looks_at: "each shim defined: a file of its name on PATH, ahead of the real program",
        faults: &[
            (
                "no shim of that name on PATH: calls are not timed",
                "lt shims install, and evaluate what `lt shims env` prints, which puts the shims first on PATH (then `hash -r`, or a new shell)",
            ),
            (
                "the real program comes before the shim on PATH: calls are not timed",
                "put the shims' directory before it on PATH (then `hash -r`, or a new shell)",
            ),
        ],
        slow: false,
        network: false,
        needs_config: true,
        run: path,
    },
    Check {
        id: "shims.installed",
        looks_at: "the shims' directories: a file of a shim's name that lt did not write (lt neither overwrites nor removes it), and any other program there that lt did not write, which runs ahead of every program of its name on PATH",
        faults: &[
            (
                "a file of that name is there and lt did not write it",
                "move it away if it is not wanted, then lt shims install",
            ),
            (
                "a program lt did not write is in a shims' directory: with the directory first on PATH, it runs in place of any program of its name",
                "move it out of the directory (lt never removes what it did not write)",
            ),
        ],
        slow: false,
        network: false,
        needs_config: true,
        run: installed,
    },
    Check {
        id: "shims.real",
        looks_at: "each shim's real program: found on PATH past every directory of shims",
        faults: &[(
            "no real program of that name on PATH: a call ends 127",
            "install the program, or remove the shim (lt shims remove NAME)",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: real,
    },
    Check {
        id: "shims.lt",
        looks_at: "the lt each installed shim runs: the script's named path, a link's target",
        faults: &[
            (
                "a shim names an lt that is no longer there: its program runs untimed, with a line saying so",
                "lt shims install (it writes the script again with this lt)",
            ),
            (
                "a shim names another lt than this one",
                "lt shims install, if this is the lt meant",
            ),
        ],
        slow: false,
        network: false,
        needs_config: true,
        run: which_lt,
    },
    Check {
        id: "shims.off",
        looks_at: "LINEAR_TIME_SHIMS, which switches every shim off in a shell",
        faults: &[(
            "LINEAR_TIME_SHIMS=off: every shim runs its program untimed",
            "unset LINEAR_TIME_SHIMS",
        )],
        slow: false,
        network: false,
        needs_config: false,
        run: off,
    },
];

/// One thing wrong with the shims, as `lt shims status` and `lt doctor` say it.
pub struct Problem {
    pub id: &'static str,
    pub what: String,
    pub fix: &'static str,
    /// Why it matters, where it is not what its check says of every finding.
    pub why: Option<&'static str>,
}

/// What is wrong with the shims defined here, each in the words `lt shims status` prints.
pub fn problems(eff: &Effective, lt: &Path) -> Vec<Problem> {
    let mut wrong = vec![];
    for d in eff.defs.values() {
        let shim = on_path(&d.name, lt);
        let skip = shim
            .as_ref()
            .and_then(|s| s.parent())
            .and_then(|p| p.canonicalize().ok());
        let real = command_of(d, &[], skip.as_deref(), lt).map(|c| c[0].clone());
        if real.is_none() {
            wrong.push(Problem {
                id: "shims.real",
                what: format!("{}: no real program of that name on PATH", d.name),
                fix: "install the program, or remove the shim (lt shims remove NAME)",
                why: None,
            });
        }
        for dir in [Some(eff.config.shims_dir()), user_dir().ok()]
            .into_iter()
            .flatten()
        {
            let Ok(p) = shim_file(&dir, &d.name) else {
                continue;
            };
            if std::fs::symlink_metadata(&p).is_ok()
                && !read_owned(&dir).files.contains_key(&d.name)
            {
                wrong.push(Problem {
                    id: "shims.installed",
                    what: format!(
                        "{}: {} is there and lt did not write it",
                        d.name,
                        p.display()
                    ),
                    fix: "move it away if it is not wanted, then lt shims install",
                    why: None,
                });
            }
        }
        if shim.is_none() {
            wrong.push(Problem {
                id: "shims.path",
                what: format!("{}: no shim of that name on PATH (lt shims install; lt shims env)", d.name),
                fix: "lt shims install, and evaluate what `lt shims env` prints, which puts the shims first on PATH (then `hash -r`, or a new shell)",
                why: None,
            });
        }
        if let (Some(s), Some(r)) = (&shim, &real) {
            let path: Vec<PathBuf> = std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).collect())
                .unwrap_or_default();
            let at = |x: &Path| {
                let c = x.parent().and_then(|p| p.canonicalize().ok());
                path.iter().position(|d| d.canonicalize().ok() == c)
            };
            if let (Some(si), Some(ri)) = (at(s), at(Path::new(r)))
                && ri < si
            {
                wrong.push(Problem {
                    id: "shims.path",
                    what: format!("{}: {r} comes before the shim on PATH: calls are not timed", d.name),
                    fix: "put the shims' directory before it on PATH (then `hash -r`, or a new shell)",
                    why: None,
                });
            }
        }
    }
    wrong.extend(strangers(eff));
    if std::env::var(ENV_OFF).is_ok_and(|v| v == "off") {
        wrong.insert(
            0,
            Problem {
                id: "shims.off",
                what: format!("{ENV_OFF}=off in this shell: every shim runs its program untimed"),
                fix: "unset LINEAR_TIME_SHIMS",
                why: None,
            },
        );
    }
    wrong
}

/// Every program in a shims' directory that lt did not write and no shim defined here is named
/// for (that one is said above): with the directory first on PATH, each runs in place of any
/// program of its name. What would not run is passed over: a directory, a file no one may
/// execute, a name starting with a dot.
fn strangers(eff: &Effective) -> Vec<Problem> {
    use std::os::unix::fs::PermissionsExt;
    let mut found = vec![];
    for dir in [Some(eff.config.shims_dir()), user_dir().ok()]
        .into_iter()
        .flatten()
    {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let owned = read_owned(&dir);
        // Each entry's own path, as the system gives it: no path is made from a name read.
        let mut names: Vec<(String, std::path::PathBuf)> = entries
            .flatten()
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
            .filter(|(n, _)| {
                !n.starts_with('.')
                    && n != OWNED
                    && n != DIR_LOCK
                    && !owned.files.contains_key(n)
                    && !eff.defs.contains_key(n.as_str())
            })
            .collect();
        names.sort();
        for (n, p) in names {
            let link = std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_symlink());
            let runs = std::fs::metadata(&p)
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
            if link || runs {
                found.push(Problem {
                    id: "shims.installed",
                    what: format!(
                        "{}: lt did not write it, and it runs in place of any `{}` on PATH",
                        crate::term::visible(&p.display().to_string()),
                        crate::term::visible(&n)
                    ),
                    fix: "move it out of the directory (lt never removes what it did not write)",
                    why: Some("a program lt did not write runs in place of the one meant, untimed"),
                });
            }
        }
    }
    found
}

/// The calls a shim's problem leaves untimed: why most of its checks matter.
const UNTIMED: &str = "the calls it names are not timed as the definition says";

/// The findings of one id among the problems, each with why it matters, or one `ok` line where
/// there are none.
fn of(id: &'static str, ok: &str, why: &'static str) -> Vec<Finding> {
    let (Ok(eff), Ok(lt)) = (load(), lt_exe()) else {
        return vec![];
    };
    let found: Vec<Finding> = problems(&eff, &lt)
        .into_iter()
        .filter(|p| p.id == id)
        .map(|p| Finding::warn(id, p.what, p.why.unwrap_or(why)).fix(p.fix))
        .collect();
    if found.is_empty() && eff.defs.is_empty() {
        vec![Finding::ok(id, "no shims are defined here")]
    } else if found.is_empty() {
        vec![Finding::ok(id, format!("{} shim(s): {ok}", eff.defs.len()))]
    } else {
        found
    }
}

fn path(_: &Ctx) -> Vec<Finding> {
    of(
        "shims.path",
        "each on PATH, ahead of its real program",
        UNTIMED,
    )
}

fn installed(_: &Ctx) -> Vec<Finding> {
    of("shims.installed", "nothing in their way", UNTIMED)
}

fn real(_: &Ctx) -> Vec<Finding> {
    of(
        "shims.real",
        "each finds its real program",
        "a call through the shim finds no program to run, and ends with status 127",
    )
}

fn off(_: &Ctx) -> Vec<Finding> {
    if std::env::var(ENV_OFF).is_ok_and(|v| v == "off") {
        vec![
            Finding::warn(
                "shims.off",
                format!("{ENV_OFF}=off in this shell"),
                "every shim runs its program untimed",
            )
            .fix("unset LINEAR_TIME_SHIMS"),
        ]
    } else {
        vec![Finding::ok("shims.off", format!("{ENV_OFF} is not off"))]
    }
}

fn which_lt(ctx: &Ctx) -> Vec<Finding> {
    let id = "shims.lt";
    let Ok(c) = &ctx.config else { return vec![] };
    let Ok(lt) = lt_exe() else { return vec![] };
    let mut out = vec![];
    for dir in [Some(c.shims_dir()), user_dir().ok()].into_iter().flatten() {
        let script = dir.join(SCRIPT);
        if let Ok(text) = std::fs::read_to_string(&script)
            && text.contains(MARK)
        {
            let named = text
                .lines()
                .find_map(|l| l.strip_prefix("lt='").and_then(|r| r.strip_suffix('\'')))
                .map(|s| PathBuf::from(s.replace(r"'\''", "'")));
            match named {
                Some(p) if !p.exists() => out.push(
                    Finding::fail(
                        id,
                        format!(
                            "{} names {}, which is no longer there",
                            script.display(),
                            p.display()
                        ),
                        "every shim there runs its program untimed, with a line saying lt is gone",
                    )
                    .fix("lt shims install (it writes the script again with this lt)")
                    .at(&script, None),
                ),
                Some(p) if p.canonicalize().ok().as_deref() != Some(lt.as_path()) => out.push(
                    Finding::warn(
                        id,
                        format!(
                            "{} runs {}, not this lt ({})",
                            script.display(),
                            p.display(),
                            lt.display()
                        ),
                        "the shims there time calls with that lt, its version and its features",
                    )
                    .fix("lt shims install, if this is the lt meant")
                    .at(&script, None),
                ),
                _ => {}
            }
        }
        for (name, _) in read_owned(&dir).files {
            let Some(p) = owned_file(&dir, &name) else {
                continue;
            };
            if let Ok(target) = std::fs::read_link(&p)
                && target
                    .file_name()
                    .is_some_and(|n| n == "lt" || n == "linear-time")
                && !p.exists()
            {
                out.push(
                    Finding::fail(
                        id,
                        format!(
                            "{} is a link to {}, which is no longer there",
                            p.display(),
                            target.display()
                        ),
                        "calling it fails: the shell finds nothing to run",
                    )
                    .fix("lt shims install"),
                );
            }
        }
    }
    if out.is_empty() {
        out.push(Finding::ok(id, "every installed shim runs this lt"));
    }
    out
}

fn stale(ctx: &Ctx) -> Vec<Finding> {
    let id = "shims.stale";
    let now: Vec<std::path::PathBuf> = ctx
        .config
        .as_ref()
        .ok()
        .map(crate::config::Config::shims_dir)
        .into_iter()
        .chain(crate::shims::user_dir().ok())
        .collect();
    let lt = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    let mut out = vec![];
    for d in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        if now.iter().any(|n| n == &d) {
            continue;
        }
        let old = d.ends_with(".linear-time/shims");
        let links_to_lt = lt.as_ref().is_some_and(|lt| {
            std::fs::read_dir(&d).is_ok_and(|entries| {
                entries.flatten().any(|e| {
                    e.path().is_symlink()
                        && e.path().canonicalize().ok().as_ref() == Some(lt)
                        && e.file_name() != "lt"
                        && e.file_name() != "linear-time"
                })
            })
        });
        if old || links_to_lt {
            out.push(
                Finding::fail(
                    id,
                    format!("{} is on PATH: a directory of shims lt no longer keeps", d.display()),
                    "what it holds runs before the real programs, and nothing keeps it current",
                )
                .fix(format!(
                    "remove {} from PATH in your shell's profile, and evaluate what `lt shims env` prints, which puts the shims first on PATH",
                    d.display()
                )),
            );
        }
    }
    if out.is_empty() {
        vec![Finding::ok(id, "no old directory of shims on PATH")]
    } else {
        out
    }
}
