// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt doctor`'s checks of each tracker: the program it needs, whether it is signed in (asked
//! of the program, never read from its files), the copy's age and lock, writes and refreshes
//! waiting, and settings the adapter clamps.

use crate::config::{Tracker, TrackerKind};
use crate::doctor::{Check, Ctx, Finding};

pub const CHECKS: &[Check] = &[
    Check {
        id: "tracker.program",
        looks_at: "for each tracker of kind \"github\": `gh` on PATH",
        faults: &[(
            "gh is not on PATH: every read past the copy and every write fails",
            "install the GitHub command-line tool, gh (https://cli.github.com), then gh auth login",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: program,
    },
    Check {
        id: "tracker.auth",
        looks_at: "for each tracker of kind \"github\": `gh auth status` (it asks GitHub)",
        faults: &[(
            "gh is not signed in: every read past the copy and every write fails",
            "gh auth login",
        )],
        slow: false,
        network: true,
        needs_config: true,
        run: auth,
    },
    Check {
        id: "tracker.copy",
        looks_at: "each tracker's copy: made yet, its age against stale_minutes, its lock held now, the adapter and the zone it was derived and rendered in",
        faults: &[(
            "the tracker is held back (its repo or dir not yet allowed): `lt issue` refuses it",
            "read the file, then: lt allow DIR",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: copy,
    },
    Check {
        id: "tracker.items",
        looks_at: "for each tracker of kind \"files\": that every item's file parses",
        faults: &[(
            "an item's file does not parse: it is passed over, and the copy keeps it as last read",
            "mend the file at the place its error names (or remove it)",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: items,
    },
    Check {
        id: "tracker.pages",
        looks_at: "for each tracker with `pages`: the files in that directory that carry a page's name and are not lt's (a person's, or changed since lt wrote them)",
        faults: &[(
            "a file there is not lt's: it is left as it is, and that page is not exported",
            "keep it (and the page goes unexported), or move it and `lt issue sync`; better, give the export a directory of its own",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: pages,
    },
    Check {
        id: "tracker.archive",
        looks_at: "each tracker's archive of old items: every zip reads, every item listed is in its zip as listed, none is both loose and archived, and the contents are this copy's",
        faults: &[(
            "the archive does not read back as its contents list it: what it lacks is not shown by any command",
            "lt issue sync --full (fetches every item again; an item the tracker returns that the archive lacks is written loose)",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: archive,
    },
    Check {
        id: "tracker.waiting",
        looks_at: "each tracker's writes waiting to be sent (the oldest's age, tries and last failure), writes the tracker refused not yet said, and refreshes waiting",
        faults: &[
            (
                "writes are waiting: nothing of them has reached the tracker yet",
                "lt issue pending (each with its last failure); lt issue pending --send when the tracker can be reached",
            ),
            (
                "the tracker refused a write when it was sent, and no command has said so yet",
                "lt issue pending (says it once, and lets it go)",
            ),
        ],
        slow: false,
        network: false,
        needs_config: true,
        run: waiting,
    },
    Check {
        id: "tracker.requests",
        looks_at: "each tracker's [requests] settings against what its adapter takes at most",
        faults: &[(
            "a setting is past what the adapter takes: it is clamped",
            "lower it in [issues.requests] or [trackers.NAME.requests] to the figure said",
        )],
        slow: false,
        network: false,
        needs_config: true,
        run: requests,
    },
];

fn trackers(ctx: &Ctx) -> Vec<&Tracker> {
    ctx.config
        .as_ref()
        .map(|c| c.trackers.values().collect())
        .unwrap_or_default()
}

fn github(t: &Tracker) -> bool {
    matches!(t.kind, TrackerKind::Github { .. })
}

fn none(id: &str, out: &mut Vec<Finding>, what: &str) {
    if out.is_empty() {
        out.push(Finding::ok(id, what.to_string()));
    }
}

fn program(ctx: &Ctx) -> Vec<Finding> {
    let mut out = vec![];
    for t in trackers(ctx).into_iter().filter(|t| github(t)) {
        let id = format!("tracker.{}.program", t.name);
        match crate::shims::first_on_path("gh") {
            Some(p) => out.push(Finding::ok(&id, format!("gh at {}", p.display()))),
            None => out.push(
                Finding::fail(&id, format!("the tracker {} needs gh, which is not on PATH", t.name), "every read past the copy and every write fails")
                    .fix("install the GitHub command-line tool, gh (https://cli.github.com), then gh auth login"),
            ),
        }
    }
    none(
        "tracker.program",
        &mut out,
        "no tracker needs an outside program",
    );
    out
}

fn auth(ctx: &Ctx) -> Vec<Finding> {
    let mut out = vec![];
    for t in trackers(ctx).into_iter().filter(|t| github(t)) {
        let id = format!("tracker.{}.auth", t.name);
        if crate::shims::first_on_path("gh").is_none() {
            continue;
        }
        match crate::fsutil::own_command("gh")
            .args(["auth", "status"])
            .output()
        {
            Ok(o) if o.status.success() => out.push(Finding::ok(&id, "gh is signed in")),
            Ok(o) => {
                let said = String::from_utf8_lossy(&o.stderr);
                let first = said
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("gh auth status failed");
                out.push(
                    Finding::fail(
                        &id,
                        format!("gh is not signed in: {first}"),
                        "every read past the copy and every write fails",
                    )
                    .fix("gh auth login"),
                );
            }
            Err(e) => out.push(Finding::fail(
                &id,
                format!("gh could not be run: {e}"),
                "every read past the copy and every write fails",
            )),
        }
    }
    none("tracker.auth", &mut out, "no tracker needs signing in");
    out
}

fn copy(ctx: &Ctx) -> Vec<Finding> {
    let Ok(c) = &ctx.config else { return vec![] };
    let mut out = vec![];
    for t in trackers(ctx) {
        let id = format!("tracker.{}.copy", t.name);
        if let Some(h) = c.levels.held.iter().find(|h| {
            h.key == format!("trackers.{}.repo", t.name)
                || h.key == format!("trackers.{}.dir", t.name)
        }) {
            out.push(
                Finding::warn(
                    &id,
                    format!(
                        "the tracker {} is held back: {} not yet allowed",
                        t.name, h.key
                    ),
                    "`lt issue` refuses it until the file is allowed",
                )
                .fix(format!(
                    "read it, then: lt allow {}",
                    h.path
                        .parent()
                        .unwrap_or(std::path::Path::new("."))
                        .display()
                )),
            );
            continue;
        }
        let dir = c.issues_dir(&t.name);
        let state = match crate::issues::copy::read_state_checked(&dir) {
            Ok(s) => s,
            Err(why) => {
                out.push(
                    Finding::warn(
                        &id,
                        format!("the tracker {}: {why}", t.name),
                        "its copy is read as none until it is made again",
                    )
                    .fix("lt issue sync --full"),
                );
                continue;
            }
        };
        let Some(state) = state else {
            out.push(Finding::info(
                &id,
                format!(
                    "the tracker {}: no copy yet (the first `lt issue` makes it)",
                    t.name
                ),
            ));
            continue;
        };
        let now = c.clock().map_or(0.0, |k| k.epoch());
        let synced = std::fs::read_to_string(dir.join(".synced"))
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok());
        let age = synced.map(|s| (now - s) / 60.0);
        let mut words = format!(
            "the tracker {}: {} item(s){}",
            t.name,
            state.items.len(),
            age.map(|a| format!(
                ", brought up to date {} ago",
                crate::clock::duration(a.max(0.0), false)
            ))
            .unwrap_or_default()
        );
        if age.is_some_and(|a| a > t.stale_minutes) {
            words.push_str(&format!(
                " (older than stale_minutes, {}: the next read syncs first)",
                t.stale_minutes
            ));
        }
        if crate::fsutil::Lock::held(&dir.join(".lock")) {
            words.push_str("; its lock is held now (another lt is updating it)");
        }
        out.push(Finding::ok(&id, words));
        if let Ok(k) = c.clock()
            && !state.zone.is_empty()
            && state.zone != k.zone_name()
        {
            out.push(Finding::info(
                &id,
                format!(
                    "its pages were rendered in {}; the next update renders them in {} (no fetch)",
                    state.zone,
                    k.zone_name()
                ),
            ));
        }
    }
    none("tracker.copy", &mut out, "no tracker is configured");
    out
}

fn pages(ctx: &Ctx) -> Vec<Finding> {
    let mut out = vec![];
    for t in trackers(ctx) {
        let Some(to) = &t.pages else { continue };
        let id = format!("tracker.{}.pages", t.name);
        let Ok(c) = ctx.config.as_ref() else { continue };
        let (claimed, kept, left) = crate::issues::pages::pages_state(&c.issues_dir(&t.name), to);
        if left.is_empty() {
            out.push(Finding::ok(
                &id,
                format!(
                    "{}: {kept} page(s), every one lt's{}",
                    to.display(),
                    if claimed {
                        ""
                    } else {
                        " (not given to lt yet)"
                    }
                ),
            ));
        } else {
            out.push(
                Finding::warn(
                    &id,
                    format!("{}: not lt's, left as they are: {}", to.display(), left.join(", ")),
                    "those pages are not exported, so the directory is not the copy",
                )
                .fix("keep them (and the pages go unexported), or move them and `lt issue sync`; better, give the export a directory of its own"),
            );
        }
    }
    none("tracker.pages", &mut out, "no tracker with `pages`");
    out
}

fn archive(ctx: &Ctx) -> Vec<Finding> {
    let mut out = vec![];
    let Ok(c) = ctx.config.as_ref() else {
        return out;
    };
    for t in trackers(ctx) {
        let id = format!("tracker.{}.archive", t.name);
        let dir = c.issues_dir(&t.name);
        let strays = crate::issues::copy::strays(&dir);
        if !strays.is_empty() {
            out.push(
                Finding::warn(
                    &format!("tracker.{}.strays", t.name),
                    format!("in the copy, no item's: {}", strays.join(", ")),
                    "read by nothing and left as they are",
                )
                .fix(format!("move them out of {}", dir.display())),
            );
        }
        let faults = crate::issues::archive::faults(&dir);
        if faults.is_empty() {
            let n = crate::issues::archive::archived(&dir).len();
            out.push(Finding::ok(
                &id,
                format!("{n} item(s) archived, each reading back as listed"),
            ));
        } else {
            out.push(
                Finding::fail(
                    &id,
                    faults.join("; "),
                    "what the archive lacks is not shown by any command",
                )
                .fix("lt issue sync --full"),
            );
        }
    }
    none("tracker.archive", &mut out, "no tracker is configured");
    out
}

fn items(ctx: &Ctx) -> Vec<Finding> {
    let mut out = vec![];
    for t in trackers(ctx) {
        let TrackerKind::Files { dir, .. } = &t.kind else {
            continue;
        };
        let id = format!("tracker.{}.items", t.name);
        let bad = crate::issues::files::unreadable(dir);
        if bad.is_empty() {
            out.push(Finding::ok(
                &id,
                format!("every item in {} parses", dir.display()),
            ));
        }
        for why in bad {
            out.push(
                Finding::warn(
                    &id,
                    why,
                    "this item is passed over by every command, and the copy keeps it as last read",
                )
                .fix("mend the file at the place its error names (or remove it)"),
            );
        }
    }
    none("tracker.items", &mut out, "no tracker of kind \"files\"");
    out
}

fn waiting(ctx: &Ctx) -> Vec<Finding> {
    let Ok(c) = &ctx.config else { return vec![] };
    let now = c.clock().map_or(0.0, |k| k.epoch());
    let mut out = vec![];
    for t in trackers(ctx) {
        let id = format!("tracker.{}.waiting", t.name);
        let dir = c.issues_dir(&t.name);
        if !dir.is_dir() {
            continue;
        }
        let store = crate::issues::outbox::Outbox::new(&dir)
            .read()
            .unwrap_or_default();
        if let Some(oldest) = store.entries.first() {
            let last = store.entries.iter().rev().find_map(|e| e.error.clone());
            out.push(
                Finding::warn(
                    &id,
                    format!(
                        "the tracker {}: {} write(s) waiting, the oldest queued {} ago ({}){}",
                        t.name,
                        store.entries.len(),
                        crate::clock::duration(((now - oldest.asked) / 60.0).max(0.0), false),
                        oldest.op.describe(),
                        last.map_or_else(
                            || format!("; not tried since it was queued ({} tries)", oldest.tries),
                            |l| format!("; last failure: {l}")
                        )
                    ),
                    "nothing of them has reached the tracker: the reads show them as not yet sent",
                )
                .fix("lt issue pending; lt issue pending --send once the tracker can be reached"),
            );
        }
        for r in &store.refused {
            out.push(
                Finding::warn(
                    &id,
                    format!(
                        "the tracker {} refused a queued write: {} ({})",
                        t.name, r.what, r.why
                    ),
                    "it was never made, and no command has said so yet",
                )
                .fix("lt issue pending (says it once, and lets it go)"),
            );
        }
        let refreshes: Vec<f64> = std::fs::read_to_string(dir.join(".pending"))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                l.split('\t')
                    .nth(1)
                    .and_then(|e| e.parse().ok())
                    .unwrap_or(now)
            })
            .collect();
        if !refreshes.is_empty() {
            let oldest = refreshes.iter().copied().fold(now, f64::min);
            out.push(Finding::info(
                &id,
                format!(
                    "the tracker {}: {} refresh(es) waiting, the oldest {} ago (the next command that reaches it sends them)",
                    t.name,
                    refreshes.len(),
                    crate::clock::duration(((now - oldest) / 60.0).max(0.0), false)
                ),
            ));
        }
    }
    none("tracker.waiting", &mut out, "nothing is waiting to be sent");
    out
}

fn requests(ctx: &Ctx) -> Vec<Finding> {
    let mut out = vec![];
    for t in trackers(ctx) {
        let id = format!("tracker.{}.requests", t.name);
        let (_, said) = t.requests.clamped(
            crate::requests::limits_of(&t.kind),
            crate::requests::adapter_of(&t.kind),
        );
        for s in said {
            out.push(
                Finding::info(&id, format!("the tracker {}: {s}", t.name))
                    .fix("lower it to that figure, or leave it: it is clamped"),
            );
        }
    }
    none("tracker.requests", &mut out, "no setting is clamped");
    out
}
