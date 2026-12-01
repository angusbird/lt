// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt doctor`'s checks of the data and the record of runs: the data directory, the log's
//! lines and caps, runs that died, a record ahead of the clock, a depth left set, and
//! temporary files left behind.

use std::path::Path;

use super::Timer;
use crate::doctor::{Check, Ctx, Finding};

/// A run going this many times its estimate, and this many minutes past it, is warned of.
const OVERDUE_TIMES: f64 = 3.0;
const OVERDUE_MIN: f64 = 15.0;

pub const CHECKS: &[Check] = &[
    Check {
        id: "data.git_env",
        looks_at: "git's repository-local variables (GIT_DIR, GIT_WORK_TREE, GIT_INDEX_FILE, ...), which a hook is given: lt's own git reads ask about the directory they run in, whatever these name",
        faults: &[],
        slow: false,
        network: false,
        needs_config: false,
        run: git_env,
    },
    Check {
        id: "data.old_layout",
        looks_at: "the project's data directory: an issues/ or shims/ of the layout before the copies and shims moved to your state",
        faults: &[(
            "an old copy or shims directory is there: never read, and an old store's waiting writes are never sent",
            "look at what it holds, make again what is still wanted, then remove it",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: old_layout,
    },
    Check {
        id: "data.orphans",
        looks_at: "your state's directories of projects: one whose recorded root is gone (moved, renamed or removed)",
        faults: &[(
            "a project's state is left where its root was: its copy and any writes waiting in it go unused",
            "lt state adopt DIR, from the checkout it belongs to, or remove DIR",
        )],
        slow: false,
        network: false,
        needs_config: false,
        run: orphans,
    },
    Check {
        id: "data.dir",
        looks_at: "the data directory ([data] dir): there, or can be made, and can be written",
        faults: &[(
            "it cannot be written: no run is kept, no copy updated",
            "give it to this user (chmod or chown), or set [data] dir to one that can be written",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: data_dir,
    },
    Check {
        id: "data.log",
        looks_at: "the record's files: each line a whole JSON object (this month's and last month's; --all: every month)",
        faults: &[(
            "a line that does not parse: it is passed over, and the runs it held teach nothing",
            "look at the line named; remove it, or put the file back from the repository",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: log_lines,
    },
    Check {
        id: "data.links",
        looks_at: "links in the record: a file of runs or of starts that is a symbolic link (lt never writes through one)",
        faults: &[(
            "a record's file is a link: runs are not kept in it, and a link committed in a repository could point anywhere",
            "remove the link (git rm it, if it was committed); lt makes the file at the next run",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: links,
    },
    Check {
        id: "data.caps",
        looks_at: "the record against its caps ([timer.log] keep_runs, keep_bytes, keep_for)",
        faults: &[(
            "it is over a cap: it is brought under after the next run kept",
            "lt log compact, or raise the cap",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: caps,
    },
    Check {
        id: "data.runs",
        looks_at: "runs started and not ended: those still going, and those whose process is gone (died before their end was kept)",
        faults: &[
            (
                "the record is ahead of the clock: a run ended later than now",
                "check the system's clock (or the machine whose record was merged in)",
            ),
            (
                "a run going three times its estimate and a quarter of an hour past it",
                "look at it; if it is stuck, end it",
            ),
            (
                "a run gone whose command's processes still run (an lt killed outright)",
                "kill -TERM -GROUP, as the finding names it",
            ),
            (
                "a run that ended in the last day while processes of its command still run (said, as it may be meant: a server it started)",
                "kill -TERM -GROUP, as the finding names it, once they are not wanted",
            ),
        ],
        slow: false,
        network: false,
        needs_config: true,
        run: runs,
    },
    Check {
        id: "data.depth",
        looks_at: "LINEAR_TIME_DEPTH, which a timed run sets for what it starts",
        faults: &[(
            "it is set above 0 outside a timed run: every run counts as nested, and never waits its turn",
            "unset LINEAR_TIME_DEPTH in the shell's profile or wherever it was exported",
        )],
        slow: false,
        network: false,
        needs_config: false,
        run: depth,
    },
    Check {
        id: "data.background",
        looks_at: "whether this platform has the background class `lt run --background` (and a class's or shim's `background = true`) puts a run in",
        faults: &[(
            "it has none: a run asked for the background goes at the usual priority, and is kept so",
            "none; on macOS and Linux it has one",
        )],
        slow: false,
        network: false,
        needs_config: false,
        run: background,
    },
    Check {
        id: "data.temp",
        looks_at: "temporary files a write by rename left behind in the data directory (a process killed mid-write)",
        faults: &[(
            "some are over an hour old",
            "remove them: nothing reads them",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: temp,
    },
];

fn data_dir(ctx: &Ctx) -> Vec<Finding> {
    let id = "data.dir";
    let Ok(c) = &ctx.config else { return vec![] };
    let d = &c.data_dir;
    let there = d.ancestors().find(|a| a.exists()).unwrap_or(Path::new("/"));
    if !crate::fsutil::writable(there) {
        return vec![
            Finding::fail(
                id,
                format!("{} cannot be written by this user", there.display()),
                "no run can be kept and no copy updated",
            )
            .fix("give it to this user, or set [data] dir to a directory that can be written"),
        ];
    }
    if d.is_dir() {
        vec![Finding::ok(
            id,
            format!(
                "{} ({})",
                d.display(),
                c.levels
                    .origin("data.dir")
                    .to_string()
                    .replace("built in", "the default")
            ),
        )]
    } else {
        vec![Finding::info(
            id,
            format!(
                "{} is not there yet: it is made at the first run kept",
                d.display()
            ),
        )]
    }
}

fn log_lines(ctx: &Ctx) -> Vec<Finding> {
    let id = "data.log";
    let Ok(c) = &ctx.config else { return vec![] };
    let mut out = vec![];
    let mut read = 0usize;
    for (prefix, dir) in [("runs", c.runs_dir()), ("starts", c.starts_dir())] {
        let segs = crate::timer::log::segments(&dir, prefix);
        let from = if ctx.all {
            0
        } else {
            segs.len().saturating_sub(2)
        };
        for seg in &segs[from..] {
            let Ok(text) = std::fs::read_to_string(&seg.path) else {
                out.push(
                    Finding::warn(
                        id,
                        format!("{} cannot be read", seg.path.display()),
                        "its runs teach nothing",
                    )
                    .fix("give it to this user"),
                );
                continue;
            };
            read += 1;
            // A last line with no newline may be being written this instant: not a fault.
            let whole = text.rsplit_once('\n').map_or("", |(w, _)| w);
            if let Some((n, _)) = whole.lines().enumerate().find(|(_, l)| {
                !l.trim().is_empty() && serde_json::from_str::<serde_json::Value>(l).is_err()
            }) {
                out.push(
                    Finding::warn(
                        id,
                        format!(
                            "{}: line {} is not a whole JSON object",
                            seg.path.display(),
                            n + 1
                        ),
                        "it is passed over: the run it held teaches nothing",
                    )
                    .fix("look at the line; remove it, or put the file back from the repository")
                    .at(&seg.path, Some(n + 1)),
                );
            }
        }
    }
    if out.is_empty() {
        out.push(Finding::ok(
            id,
            if read == 0 {
                "no runs kept yet".to_string()
            } else {
                format!(
                    "{read} file(s) read, every line whole{}",
                    if ctx.all {
                        ""
                    } else {
                        " (the last two months; --all reads every one)"
                    }
                )
            },
        ));
    }
    out
}

fn links(ctx: &Ctx) -> Vec<Finding> {
    let id = "data.links";
    let Ok(c) = &ctx.config else { return vec![] };
    let dir = c.runs_dir();
    let mut out = vec![];
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let p = e.path();
        if std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
            let to = std::fs::read_link(&p)
                .map(|t| t.display().to_string())
                .unwrap_or_default();
            out.push(
                Finding::warn(
                    id,
                    format!("{} is a link (to {to})", p.display()),
                    "lt never writes through a link in its record, so runs are not kept there; a link committed in a repository could point anywhere",
                )
                .fix("remove the link (git rm it, if it was committed); lt makes the file at the next run")
                .at(&p, None),
            );
        }
    }
    if out.is_empty() {
        out.push(Finding::ok(id, "no link in the record"));
    }
    out
}

fn caps(ctx: &Ctx) -> Vec<Finding> {
    let id = "data.caps";
    let Ok(c) = &ctx.config else { return vec![] };
    let Ok(t) = Timer::new(c.clone()) else {
        return vec![];
    };
    let st = crate::timer::log::status(&t.dir, &c.log, t.clock.epoch(), false);
    if st.over.is_empty() {
        vec![Finding::ok(
            id,
            format!(
                "{} in {} file(s), under its caps",
                crate::timer::log::size(st.bytes),
                st.files
            ),
        )]
    } else {
        vec![
            Finding::warn(
                id,
                format!("the record is over its caps: {}", st.over.join("; ")),
                "it is brought under after the next run kept, by the oldest months",
            )
            .fix("lt log compact (or raise the cap in [timer.log])"),
        ]
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one stanza a check of the record's runs, in the order doctor prints them"
)]
fn runs(ctx: &Ctx) -> Vec<Finding> {
    let id = "data.runs";
    let Ok(c) = &ctx.config else { return vec![] };
    let Ok(mut t) = Timer::new(c.clone()) else {
        return vec![];
    };
    let now = t.clock.epoch();
    let mut out = vec![];
    let flying = t.in_flight(None);
    let (dead, going): (Vec<_>, Vec<_>) = flying.iter().partition(|r| r.dead);
    if !going.is_empty() {
        out.push(Finding::info(
            id,
            format!(
                "{} run(s) going now: {}",
                going.len(),
                super::gone::by_kind(going.iter().copied(), 8)
            ),
        ));
    }
    // A run going far past its estimate: stuck, or waiting on something (2026-11-29: one past
    // by three and a half hours was read past in the queue all night).
    for r in &going {
        let (Some(e), Some(t0)) = (r.estimated, r.t0) else {
            continue;
        };
        let ran = (now - t0) / 60.0;
        if e > 0.0 && ran >= OVERDUE_TIMES * e && ran - e >= OVERDUE_MIN {
            out.push(
                Finding::warn(
                    id,
                    format!(
                        "the run {} (pid {}) has run {}, {:.0} times its estimate of {} (since {})",
                        super::gone::short_kind(r.kind.as_deref().unwrap_or_default(), 40),
                        r.pid.unwrap_or(0),
                        crate::clock::duration(ran, false),
                        ran / e,
                        crate::clock::duration(e, false),
                        t.clock.show(t0, None)
                    ),
                    "it may be stuck, or waiting on something it will not get",
                )
                .fix(format!(
                    "look at it (ps -o pid,etime,command -p {0}); if it is stuck, kill -TERM {0}",
                    r.pid.unwrap_or(0)
                )),
            );
        }
    }
    if !dead.is_empty() {
        let day = dead
            .iter()
            .filter(|r| now - r.t0.unwrap_or(f64::MAX) >= 86400.0)
            .count();
        let mut f = Finding::info(
            id,
            format!(
                "{} run(s) started and gone before their end was kept (killed, the machine stopped, or an older lt's short calls): {}{}",
                dead.len(),
                super::gone::by_kind(dead.iter().copied(), 8),
                if day > 0 {
                    format!("; {day} of them begun more than a day ago")
                } else {
                    String::new()
                }
            ),
        );
        if day > 0 {
            f = f.fix("lt log close-gone closes those whose command left nothing running (--dry-run to see them first)");
        }
        out.push(f);
        // An lt killed outright (SIGKILL) forwards nothing: what its command started may still
        // run, in the group lt gave it.
        let groups = t.groups();
        for r in &dead {
            let Some(&(g, g0)) = r.id.as_ref().and_then(|i| groups.get(i)) else {
                continue;
            };
            if crate::fsutil::group_lives(g, g0) {
                out.push(
                    Finding::warn(
                        id,
                        format!(
                            "the run {} is gone, and processes of its command are still running (process group {g})",
                            super::gone::short_kind(r.kind.as_deref().unwrap_or_default(), 40)
                        ),
                        "they may hold a build's lock or the machine",
                    )
                    .fix(format!("kill -TERM -{g}")),
                );
            }
        }
    }
    // A run that ended while what its command started still runs (a daemon it left, a build's
    // server, often by design): said, never killed, for the runs ended in the last day.
    let groups = t.groups();
    let ended: Vec<(String, String, f64)> = t
        .records()
        .iter()
        .filter_map(|r| Some((r.id.clone()?, r.kind.clone().unwrap_or_default(), r.t1?)))
        .filter(|(_, _, t1)| now - t1 < 86400.0)
        .collect();
    for (rid, kind, t1) in ended {
        let Some(&(g, g0)) = groups.get(&rid) else {
            continue;
        };
        if crate::fsutil::group_lives(g, g0) {
            out.push(
                Finding::info(
                    id,
                    format!(
                        "the run {} ended at {}, and processes of its command still run (process group {g}): left as they are, as a server it started may be meant to; lt kills nothing of its own accord",
                        super::gone::short_kind(&kind, 40),
                        t.clock.show(t1, None)
                    ),
                )
                .fix(format!("kill -TERM -{g}, once they are not wanted")),
            );
        }
    }
    let newest = t
        .records()
        .iter()
        .filter_map(|r| r.t1)
        .fold(f64::MIN, f64::max);
    if newest > now + 60.0 {
        out.push(
            Finding::warn(
                id,
                format!("the record holds a run that ended at {}, later than now ({})", t.clock.show(newest, None), t.clock.show(now, None)),
                "the clock went back, or a record came from a machine whose clock is ahead: estimates and `{{end K}}` read it as the latest",
            )
            .fix("check the system's clock; a run merged in from elsewhere is read as it is"),
        );
    }
    if out.is_empty() {
        out.push(Finding::ok(
            id,
            "no run going, none died, none later than now",
        ));
    }
    // Lines that are no run: a later version's events, a line cut short, a hand edit.
    let passed = crate::timer::log::passed_over(&t.dir);
    let n: u64 = passed.values().sum();
    if n > 0 {
        out.push(Finding::info(
            id,
            format!(
                "{n} lines of the record are no run, and are passed over: {}",
                passed
                    .iter()
                    .map(|(what, k)| format!("{what} {k}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    out
}

fn background(_: &Ctx) -> Vec<Finding> {
    let id = "data.background";
    match super::background::available() {
        Ok(()) => vec![Finding::ok(
            id,
            if cfg!(target_os = "macos") {
                "a background run goes in macOS's background class (lowest priority, throttled disk and network), as taskpolicy -b puts one"
            } else {
                "a background run goes at nice 19 with idle disk I/O, as nice -n 19 ionice -c 3 puts one"
            },
        )],
        Err(why) => vec![Finding::warn(
            id,
            why,
            "a run asked for the background goes at the usual priority, and is kept so",
        )],
    }
}

fn depth(_: &Ctx) -> Vec<Finding> {
    let id = "data.depth";
    match crate::own_var("LINEAR_TIME_DEPTH").and_then(|d| d.parse::<u32>().ok()) {
        Some(d) if d > 0 => vec![
            Finding::warn(
                id,
                format!("LINEAR_TIME_DEPTH={d} is set"),
                "inside a timed run that is right; anywhere else every run counts as nested, and never waits its turn",
            )
            .fix("unset LINEAR_TIME_DEPTH, where it was exported (a shell's profile?)"),
        ],
        _ => vec![Finding::ok(id, "not inside a timed run")],
    }
}

fn temp(ctx: &Ctx) -> Vec<Finding> {
    let id = "data.temp";
    let Ok(c) = &ctx.config else { return vec![] };
    let mut old = vec![];
    let mut walk = vec![(c.data_dir.clone(), 0), (c.state_dir.clone(), 0)];
    while let Some((d, depth)) = walk.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() && depth < 3 {
                walk.push((p, depth + 1));
            } else if p
                .file_name()
                .is_some_and(|n| crate::fsutil::is_temporary(&n.to_string_lossy()))
                && m.modified()
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|a| a.as_secs() > 3600)
            {
                old.push(p);
            }
        }
    }
    if old.is_empty() {
        vec![Finding::ok(id, "no temporary file left behind")]
    } else {
        vec![
            Finding::info(
                id,
                format!(
                    "{} temporary file(s) over an hour old, left by a write cut short: {}",
                    old.len(),
                    old.iter()
                        .take(3)
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
            .fix("remove them: nothing reads them"),
        ]
    }
}

fn old_layout(ctx: &Ctx) -> Vec<Finding> {
    let id = "data.old_layout";
    let Ok(c) = &ctx.config else { return vec![] };
    let old = crate::state::old_layout(&c.data_dir);
    if old.is_empty() {
        return vec![Finding::ok(id, "nothing of the old layout in the project")];
    }
    vec![Finding::warn(
        id,
        crate::state::old_layout_words(&c.data_dir, &c.state_dir, &old),
        "an old store's waiting writes are never sent, and an old shims directory on PATH runs what it holds",
    )
    .fix("look at them, make again what is still wanted, then remove them")]
}

fn orphans(ctx: &Ctx) -> Vec<Finding> {
    use crate::state::Standing;
    let id = "data.orphans";
    let mine = ctx
        .config
        .as_ref()
        .ok()
        .map(|c| crate::state::identity(&crate::state::real_root(&c.root)));
    let here = ctx
        .config
        .as_ref()
        .ok()
        .map(|c| crate::state::real_root(&c.root))
        .unwrap_or_default();
    let left: Vec<crate::state::Orphan> = crate::state::all_states()
        .into_iter()
        .filter(|o| matches!(o.standing, Standing::Gone | Standing::Replaced))
        .collect();
    if left.is_empty() {
        return vec![Finding::ok(id, "no project's state left behind")];
    }
    let (waiting, idle): (Vec<_>, Vec<_>) = left.iter().partition(|o| o.waiting > 0);
    let mut out: Vec<Finding> = waiting
        .iter()
        .map(|o| {
            let ours = mine.as_deref() == Some(o.record.identity.as_str());
            Finding::warn(
                id,
                format!(
                    "{} ({}): {} write(s) waiting in it, never sent",
                    o.dir.display(),
                    o.standing.word(),
                    o.waiting
                ),
                if ours {
                    "it is a checkout of this repository: perhaps this one before it moved"
                } else {
                    "the writes waiting in it go nowhere"
                },
            )
            .fix(if ours {
                format!(
                    "lt state adopt {} (it shows what it holds), or lt state remove --force {}",
                    o.dir.display(),
                    o.dir.display()
                )
            } else {
                format!("lt state remove --force {}", o.dir.display())
            })
        })
        .collect();
    if !idle.is_empty() {
        let same_name = idle.iter().filter(|o| {
            mine.as_deref() == Some(o.record.identity.as_str())
                && Path::new(&o.record.root).file_name() == here.file_name()
        });
        let named: Vec<String> = same_name.map(|o| o.dir.display().to_string()).collect();
        let mut what = format!(
            "{} state(s) of checkouts gone or replaced, with nothing waiting: `lt state list` names them, `lt state remove DIR` removes one",
            idle.len()
        );
        if !named.is_empty() {
            what.push_str(&format!(
                "; perhaps this one before it moved: {}",
                named.join(", ")
            ));
        }
        out.push(Finding::info(id, what));
    }
    out
}

/// Said where one is set, as a hook sets them: lt's own reads go without them.
fn git_env(_: &Ctx) -> Vec<Finding> {
    let id = "data.git_env";
    let set = crate::fsutil::git_local_set();
    if set.is_empty() {
        return vec![Finding::ok(
            id,
            "none of git's repository-local variables is set",
        )];
    }
    vec![Finding::info(
        id,
        format!(
            "{} set (as a git hook is given): lt's own git reads (a run's commit and tree, the checkout's identity, {{{{commit}}}}) ask about the directory they run in and pass over them; a command lt runs keeps them",
            set.join(", ")
        ),
    )]
}
