// SPDX-License-Identifier: MIT OR Apache-2.0
//! A key's shape is no matter of trust: every key of a level's file is checked for what its
//! value says by itself wherever the file is read, held back until `lt allow` or not, so a
//! malformed key is said at once and `lt allow` never accepts a file a later command refuses.

mod common;

use common::Project;

/// A project whose file is not allowed, with a user's level and a shims file where given.
fn project(user: Option<&str>, config: &str, shims: Option<&str>) -> Project {
    let p = Project::new(Some(config));
    if let Some(u) = user {
        p.write(".user-config/linear-time/config.toml", u);
    }
    if let Some(s) = shims {
        p.write("linear-time.shims.toml", s);
    }
    p
}

/// Where the user's allowing is kept: nothing is allowed while it is not there.
fn store(p: &Project) -> std::path::PathBuf {
    p.path().join(".user-state/linear-time/trust.json")
}

/// One malformed key, held back from a file not allowed: what is wrong with how it is said,
/// each a line (empty where all is well). `read_by` must refuse it naming `says` before the
/// file is allowed, and `lt allow` must refuse it the same way and allow nothing.
fn said_at_read(
    user: Option<&str>,
    config: &str,
    shims: Option<&str>,
    read_by: &[&str],
    says: &str,
) -> Vec<String> {
    let p = project(user, config, shims);
    let mut wrong = vec![];
    let o = p.run(read_by, None);
    if o.code == 0 || !o.stderr.contains(says) {
        wrong.push(format!(
            "`lt {}` before allowing: exit {}, not refused naming {says:?}: {}",
            read_by.join(" "),
            o.code,
            o.stderr.trim()
        ));
    }
    let o = p.run(&["allow", "--yes"], None);
    if o.code == 0 || !o.stderr.contains(says) {
        wrong.push(format!(
            "`lt allow`: exit {}, not refused naming {says:?}: {}{}",
            o.code,
            o.stdout.trim(),
            o.stderr.trim()
        ));
    }
    if store(&p).exists() {
        wrong.push("`lt allow` allowed something".into());
    }
    wrong
}

fn none_wrong(what: &str, wrong: &[String]) {
    assert!(wrong.is_empty(), "{what}:\n{}", wrong.join("\n"));
}

const TRACKER: &str = "[trackers.t]\nkind = \"github\"\nrepo = \"a/b\"\n";
const WINDOW: &str = "[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"06:00\"\n";

/// A set of words: `notes` changing what the user's level asks.
#[test]
fn a_word_not_of_its_set_is_said_where_the_file_is_read() {
    none_wrong(
        "notes",
        &said_at_read(
            Some("[queue.held]\nnotes = \"optional\"\n"),
            "[queue.held]\nnotes = \"sometimes\"\n",
            None,
            &["config"],
            "notes = \"sometimes\"",
        ),
    );
    none_wrong(
        "share",
        &said_at_read(
            None,
            "[timer.model]\nshare = \"everyone\"\n",
            None,
            &["config"],
            "share",
        ),
    );
}

/// A range: a tracker's `retry.factor` below 1, held as smaller than what is built in; a
/// window's `at_once` past the most, changing the user's window.
#[test]
fn a_number_out_of_its_range_is_said_where_the_file_is_read() {
    let mut wrong = said_at_read(
        Some(TRACKER),
        "[trackers.t.requests]\nretry.factor = 0.5\n",
        None,
        &["config"],
        "retry.factor",
    );
    wrong.extend(said_at_read(
        Some(WINDOW),
        "[queue.windows.night]\nat_once = 65\n",
        None,
        &["config"],
        "at_once = 65",
    ));
    none_wrong("ranges", &wrong);
}

/// A duration: `[await] max` longer than a year, held as larger than what is built in.
#[test]
fn a_duration_too_long_is_said_where_the_file_is_read() {
    none_wrong(
        "await.max",
        &said_at_read(
            None,
            "[await]\nmax = \"2 years\"\n",
            None,
            &["config"],
            "[await] max",
        ),
    );
}

/// A duration or a share: `[await] past`, held whatever it says.
#[test]
fn a_past_that_is_no_duration_nor_share_is_said_where_the_file_is_read() {
    none_wrong(
        "await.past",
        &said_at_read(
            None,
            "[await]\npast = \"soon\"\n",
            None,
            &["config"],
            "[await] past",
        ),
    );
}

/// A time of day and a day's word, each changing the user's window.
#[test]
fn a_window_s_time_or_day_malformed_is_said_where_the_file_is_read() {
    let mut wrong = said_at_read(
        Some(WINDOW),
        "[queue.windows.night]\nfrom = \"5am\"\n",
        None,
        &["config"],
        "from = \"5am\"",
    );
    wrong.extend(said_at_read(
        Some(WINDOW),
        "[queue.windows.night]\ndays = [\"monday\"]\n",
        None,
        &["config"],
        "\"monday\"",
    ));
    none_wrong("window", &wrong);
}

/// A pattern: a tracker's `mark` and a `redact` pattern, each changing the user's.
#[test]
fn a_pattern_that_is_none_is_said_where_the_file_is_read() {
    let mut wrong = said_at_read(
        Some(&format!("{TRACKER}mark = \"x\"\n")),
        "[trackers.t]\nmark = \"(\"\n",
        None,
        &["config"],
        "mark",
    );
    wrong.extend(said_at_read(
        Some("[timer.log.redact]\nsecret = \"pw\"\n"),
        "[timer.log.redact]\nsecret = \"(\"\n",
        None,
        &["config"],
        "secret",
    ));
    none_wrong("patterns", &wrong);
}

/// A name: a tracker's, unjudged while its `repo` is held back (the tracker is off until then).
#[test]
fn a_name_malformed_is_said_where_the_file_is_read() {
    none_wrong(
        "tracker's name",
        &said_at_read(
            None,
            "[trackers.\"Bad Name\"]\nkind = \"github\"\nrepo = \"a/b\"\n",
            None,
            &["config"],
            "a tracker is named in lower case",
        ),
    );
}

/// `owner/name`: a tracker's `repo`, held whatever it says.
#[test]
fn a_repo_not_owner_slash_name_is_said_where_the_file_is_read() {
    none_wrong(
        "repo",
        &said_at_read(
            None,
            "[trackers.t]\nkind = \"github\"\nrepo = \"not a repo\"\n",
            None,
            &["config"],
            "repo must be owner/name",
        ),
    );
}

/// A path's form: the notes' template, relative with plain parts (held where it leads out).
#[test]
fn a_template_path_out_of_the_project_is_said_where_the_file_is_read() {
    none_wrong(
        "notes_template",
        &said_at_read(
            None,
            "[queue.held]\nnotes_template = \"../t.md\"\n",
            None,
            &["config"],
            "notes_template",
        ),
    );
}

/// A shims file is a level's file too: a shim's `max_wait` is judged as it is read, not first
/// at that shim's call, and a shims file every command refuses is never allowed.
#[test]
fn a_shims_file_malformed_is_said_where_it_is_read_and_never_allowed() {
    let mut wrong = said_at_read(
        None,
        "",
        Some("[shims.true]\nmax_wait = \"soon\"\n"),
        &["shims", "list"],
        "max_wait",
    );
    wrong.extend(said_at_read(
        None,
        "",
        Some("[shims.true]\nreal = \"bin/make\"\n"),
        &["shims", "list"],
        "real",
    ));
    none_wrong("shims", &wrong);
}

/// A key under `[issues.requests]` is checked where no tracker is set, as beside one.
#[test]
fn a_baseline_key_is_checked_with_no_tracker() {
    none_wrong(
        "baseline",
        &said_at_read(
            None,
            "[issues.requests]\nbatch = 0\n",
            None,
            &["config"],
            "batch",
        ),
    );
}

/// What only the levels combined can judge (a name another key must match) is judged by
/// `lt allow` as the configuration would stand once the file is allowed: refused there, naming
/// it, though the commands before allowing read the file well (the key held back).
#[test]
fn lt_allow_refuses_what_would_be_refused_once_allowed() {
    let cases: &[(Option<&str>, &str, &str)] = &[
        (
            None,
            "[queue.classes.c]\nkinds = [\"x\"]\ndefer = \"nowhere\"\n",
            "defer = \"nowhere\"",
        ),
        (
            Some("[trackers.u]\nkind = \"github\"\nrepo = \"a/b\"\n[issues]\ndefault = \"u\"\n"),
            "[issues]\ndefault = \"nope\"\n",
            "default names \"nope\"",
        ),
        (
            None,
            "[queue.groups.g]\nuses_queue = \"nowhere\"\n",
            "uses_queue = \"nowhere\"",
        ),
    ];
    let mut wrong = vec![];
    for (user, config, says) in cases {
        let p = project(*user, config, None);
        p.ok(&["config"]);
        let o = p.run(&["allow", "--yes"], None);
        if o.code == 0 || !o.stderr.contains(says) {
            wrong.push(format!(
                "{config:?}: `lt allow` exit {}, not refused naming {says:?}: {}",
                o.code,
                o.stderr.trim()
            ));
        }
        if store(&p).exists() {
            wrong.push(format!("{config:?}: `lt allow` allowed something"));
        }
    }
    none_wrong("references", &wrong);
}

/// A sample a rule's key is given, by the rule's key as `trust` writes it.
struct Sample {
    rule: &'static str,
    user: Option<&'static str>,
    config: &'static str,
    shims: Option<&'static str>,
}

const fn c(rule: &'static str, config: &'static str) -> Sample {
    Sample {
        rule,
        user: None,
        config,
        shims: None,
    }
}

const fn cu(rule: &'static str, user: &'static str, config: &'static str) -> Sample {
    Sample {
        rule,
        user: Some(user),
        config,
        shims: None,
    }
}

const fn s(rule: &'static str, shims: &'static str) -> Sample {
    Sample {
        rule,
        user: None,
        config: "",
        shims: Some(shims),
    }
}

const U_TRACKER: &str = "[trackers.t]\nkind = \"github\"\nrepo = \"a/b\"\nmark = \"x\"\n[trackers.t.refuse]\na = \"x\"\n";
const U_WINDOW: &str = "[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"06:00\"\n";
const U_GROUP: &str = "[queue.groups.g]\nexempt = false\n";

/// Malformed values for every key a rule of `trust` holds back, each in the setting that makes
/// it held where one is needed (a farther level's value to change).
const SAMPLES: &[Sample] = &[
    c("data.dir", "[data]\ndir = 5\n"),
    c("await.max", "[await]\nmax = \"2 years\"\n"),
    c("await.past", "[await]\npast = \"soon\"\n"),
    cu(
        "timer.log.redact.*",
        "[timer.log.redact]\nsecret = \"pw\"\n",
        "[timer.log.redact]\nsecret = \"(\"\n",
    ),
    c(
        "timer.log.keep_bytes",
        "[timer.log]\nkeep_bytes = \"lots\"\n",
    ),
    c("timer.model.share", "[timer.model]\nshare = \"everyone\"\n"),
    c(
        "timer.model.rebuild_budget_ms",
        "[timer.model]\nrebuild_budget_ms = -1\n",
    ),
    c(
        "timer.model.max_bytes",
        "[timer.model]\nmax_bytes = \"lots\"\n",
    ),
    cu(
        "issues.default",
        "[trackers.u]\nkind = \"github\"\nrepo = \"a/b\"\n[issues]\ndefault = \"u\"\n",
        "[issues]\ndefault = \"nope\"\n",
    ),
    c("{requests}.batch", "[issues.requests]\nbatch = 0\n"),
    c(
        "{requests}.batch",
        "[trackers.t]\nkind = \"github\"\nrepo = \"a/b\"\n[trackers.t.requests]\nbatch = 0\n",
    ),
    c(
        "{requests}.at_once",
        "[trackers.t]\nkind = \"github\"\nrepo = \"a/b\"\n[trackers.t.requests]\nat_once = 0\n",
    ),
    c(
        "{requests}.retry.times",
        "[issues.requests]\nretry.times = -1\n",
    ),
    c(
        "{requests}.min_interval",
        "[issues.requests]\nmin_interval = \"often\"\n",
    ),
    c(
        "{requests}.retry.first",
        "[issues.requests]\nretry.first = \"soon\"\n",
    ),
    cu(
        "{requests}.retry.factor",
        U_TRACKER,
        "[trackers.t.requests]\nretry.factor = 0.5\n",
    ),
    c(
        "{requests}.retry.at_most",
        "[issues.requests]\nretry.at_most = \"later\"\n",
    ),
    c(
        "trackers.*.repo",
        "[trackers.t]\nkind = \"github\"\nrepo = \"not a repo\"\n",
    ),
    c(
        "trackers.*.repo",
        "[trackers.t]\nkind = \"github\"\nrepo = \"a/b\"\nindex.level = \"all\"\n",
    ),
    c(
        "trackers.*.pages",
        "[trackers.t]\nkind = \"github\"\nrepo = \"a/b\"\npages = 5\n",
    ),
    c(
        "trackers.*.dir",
        "[trackers.t]\nkind = \"files\"\ndir = 5\n",
    ),
    cu(
        "trackers.*.kind",
        U_TRACKER,
        "[trackers.t]\nkind = \"jira\"\n",
    ),
    c(
        "trackers.*.read_only",
        "[trackers.t]\nkind = \"files\"\ndir = \"t\"\nread_only = \"no\"\n",
    ),
    cu(
        "trackers.*.stale_minutes",
        U_TRACKER,
        "[trackers.t]\nstale_minutes = \"x\"\n",
    ),
    cu("trackers.*.mark", U_TRACKER, "[trackers.t]\nmark = \"(\"\n"),
    cu(
        "trackers.*.refuse.*",
        U_TRACKER,
        "[trackers.t.refuse]\na = \"(\"\n",
    ),
    c("queue.enabled", "[queue]\nenabled = \"yes\"\n"),
    c("queue.dir", "[queue]\ndir = 5\n"),
    c("queue.max_wait", "[queue]\nmax_wait = \"long\"\n"),
    c("queue.then", "[queue]\nthen = \"maybe\"\n"),
    c("queue.age_step", "[queue]\nage_step = \"often\"\n"),
    cu(
        "queue.windows.*.from",
        U_WINDOW,
        "[queue.windows.night]\nfrom = \"5am\"\n",
    ),
    cu(
        "queue.windows.*.until",
        U_WINDOW,
        "[queue.windows.night]\nuntil = \"6\"\n",
    ),
    cu(
        "queue.windows.*.end_by",
        U_WINDOW,
        "[queue.windows.night]\nend_by = \"later\"\n",
    ),
    cu(
        "queue.windows.*.end_by",
        U_WINDOW,
        "[queue.windows.night]\nend_by = \"05:00\"\n",
    ),
    cu(
        "queue.windows.*.days",
        U_WINDOW,
        "[queue.windows.night]\ndays = [\"monday\"]\n",
    ),
    cu(
        "queue.windows.*.at_once",
        U_WINDOW,
        "[queue.windows.night]\nat_once = 65\n",
    ),
    c(
        "queue.windows.*.keep_awake",
        "[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"06:00\"\nkeep_awake = \"yes\"\n",
    ),
    c("queue.held.enabled", "[queue.held]\nenabled = \"yes\"\n"),
    c("queue.held.env", "[queue.held]\nenv = [\"A-B\"]\n"),
    c("queue.held.on_end", "[queue.held]\non_end = [\"{id}\"]\n"),
    c("queue.held.max_retries", "[queue.held]\nmax_retries = 11\n"),
    cu(
        "queue.held.notes",
        "[queue.held]\nnotes = \"optional\"\n",
        "[queue.held]\nnotes = \"sometimes\"\n",
    ),
    c(
        "queue.held.notes_headings",
        "[queue.held]\nnotes_headings = [1]\n",
    ),
    c(
        "queue.held.notes_template",
        "[queue.held]\nnotes_template = \"../t.md\"\n",
    ),
    cu("queue.group", U_GROUP, "[queue]\ngroup = 5\n"),
    c(
        "queue.classes.*.at_once",
        "[queue.classes.c]\nat_once = \"two\"\n",
    ),
    c(
        "queue.classes.*.defer",
        "[queue.classes.c]\ndefer = \"nowhere\"\n",
    ),
    c(
        "queue.classes.*.beside",
        "[queue.classes.c]\nbeside.nowhere = {}\n",
    ),
    c(
        "queue.classes.*.beside.*.env.*",
        "[queue.classes.c]\nbeside.c.env.X = 5\n",
    ),
    c("queue.classes.*.kinds", "[queue.classes.c]\nkinds = 5\n"),
    c("queue.classes.*.calls", "[queue.classes.c]\ncalls = 5\n"),
    c(
        "queue.classes.*.when.expected_over",
        "[queue.classes.c]\nwhen.expected_over = \"soon\"\n",
    ),
    c(
        "queue.classes.*.when.expected_under",
        "[queue.classes.c]\nwhen.expected_under = \"soon\"\n",
    ),
    c(
        "queue.classes.*.load_under",
        "[queue.classes.c]\nload_under = \"low\"\n",
    ),
    c(
        "queue.classes.*.free_disk.path",
        "[queue.classes.c]\nfree_disk = { path = 5, at_least = \"1 GB\" }\n",
    ),
    c(
        "queue.classes.*.free_disk.at_least",
        "[queue.classes.c]\nfree_disk = { path = \".\", at_least = \"lots\" }\n",
    ),
    c(
        "queue.classes.*.max_wait",
        "[queue.classes.c]\nmax_wait = \"long\"\n",
    ),
    c(
        "queue.classes.*.then",
        "[queue.classes.c]\nthen = \"maybe\"\n",
    ),
    c(
        "queue.classes.*.policy",
        "[queue.classes.c]\npolicy = \"greedy\"\n",
    ),
    c(
        "queue.classes.*.max_slowdown",
        "[queue.classes.c]\nmax_slowdown = -1.0\n",
    ),
    c(
        "queue.classes.*.background",
        "[queue.classes.c]\nbackground = \"no\"\n",
    ),
    c(
        "queue.groups.*.exempt",
        "[queue.groups.g]\nexempt = \"yes\"\n",
    ),
    c(
        "queue.groups.*.uses_queue",
        "[queue.groups.g]\nuses_queue = \"nowhere\"\n",
    ),
    c("queue.groups.*.class", "[queue.groups.g]\nclass = 5\n"),
    c(
        "queue.groups.*.tiers",
        "[[queue.groups.g.tiers]]\npriority = 1\nwhen.expected_under = \"soon\"\n",
    ),
    c(
        "queue.groups.*.exclusive",
        "[queue.groups.g]\nexclusive = \"no\"\n",
    ),
    c(
        "queue.groups.*.max_wait",
        "[queue.groups.g]\nmax_wait = \"long\"\n",
    ),
    c(
        "queue.groups.*.then",
        "[queue.groups.g]\nthen = \"maybe\"\n",
    ),
    s("shims.*.runs", "[shims.true]\nruns = [\"\"]\n"),
    s("shims.*.real", "[shims.true]\nreal = \"bin/make\"\n"),
    s("shims.*.stamp", "[shims.true]\nstamp = \"sometimes\"\n"),
    s("shims.*.queue", "[shims.true]\nqueue = 5\n"),
    s("shims.*.exclusive", "[shims.true]\nexclusive = \"no\"\n"),
    s("shims.*.priority", "[shims.true]\npriority = \"high\"\n"),
    s("shims.*.max_wait", "[shims.true]\nmax_wait = \"soon\"\n"),
    s("shims.*.then", "[shims.true]\nthen = \"maybe\"\n"),
    s("shims.*.enabled", "[shims.true]\nenabled = \"no\"\n"),
    s("shims.*.background", "[shims.true]\nbackground = \"no\"\n"),
    s("shims.*.defer", "[shims.true]\ndefer = \"no\"\n"),
    s("shims.*.tty_only", "[shims.true]\ntty_only = \"no\"\n"),
    s("shims.*.only", "[shims.true]\nonly = 5\n"),
    s("shims.*.skip", "[shims.true]\nskip = [\"/(/\"]\n"),
    s("shims.*.nested", "[shims.true]\nnested = \"sometimes\"\n"),
    s("shims.*.group", "[shims.true]\ngroup = \"a b\"\n"),
    s("shims.*.kind", "[shims.true]\nkind = \"a\\nb\"\n"),
    s("groups.*.enabled", "[groups.g]\nenabled = \"no\"\n"),
];

/// A later command a sample's file is read by, with what it is asked.
struct Later {
    args: &'static [&'static str],
    /// A shim (`true`, the samples' own) called through the shims, installed first.
    call: bool,
}

/// What every later command is asked to read, once a file is allowed: the configuration, the
/// shims, a call's plan, a shim called, and each command that reads a key only at its use (the
/// queue's held runs, the notes' template, a hold with notes, a wait). A tracker's keys are all
/// read whole as the configuration is built, and no command here asks a tracker over the
/// network.
fn later() -> Vec<Later> {
    let mut v = vec![
        Later {
            args: &["config"],
            call: false,
        },
        Later {
            args: &["shims", "list"],
            call: false,
        },
        Later {
            args: &["config", "--for", "--", "true"],
            call: false,
        },
        Later {
            args: &["shims", "install"],
            call: true,
        },
        Later {
            args: &["await", "--until", "ended", "no-such-kind"],
            call: false,
        },
    ];
    if cfg!(feature = "held") {
        v.extend([
            Later {
                args: &["queue", "held"],
                call: false,
            },
            Later {
                args: &["queue", "notes", "--template"],
                call: false,
            },
            Later {
                args: &[
                    "queue", "hold", "--for", "a", "--notes", "notes.md", "ci", "--", "true",
                ],
                call: false,
            },
        ]);
    }
    v
}

/// Where a later command refuses a sample's file for what it says: it fails naming the
/// sample's key (its last named part), or the file. What a command refuses for another reason
/// (a wait for a kind never run, a hold with no window) names neither.
fn refused(p: &Project, sample: Option<&Sample>, step: &Later) -> Option<String> {
    let first = p.run(step.args, None);
    let mut said = (first.code, first.stderr);
    if step.call && said.0 == 0 {
        let mut call = p.program("true");
        let path = format!(
            "{}:{}",
            p.shims_dir().display(),
            std::env::var("PATH").unwrap_or_default()
        );
        call.env("PATH", path);
        let ran = call.output().unwrap();
        said = (
            ran.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&ran.stderr).into_owned(),
        );
    }
    let leaf = sample.and_then(|x| x.rule.rsplit('.').find(|w| *w != "*"));
    let names = |w: &str| said.1.contains(w);
    let shape =
        leaf.is_some_and(names) || names("linear-time.toml") || names("linear-time.shims.toml");
    (said.0 != 0 && shape).then(|| {
        format!(
            "`lt {}`{}: exit {}: {}",
            step.args.join(" "),
            if step.call {
                ", then the shim called"
            } else {
                ""
            },
            said.0,
            said.1.trim()
        )
    })
}

/// The whole: for every key a rule holds back, no file `lt allow` accepts is refused by a later
/// command. A malformed value is refused by `lt allow` (naming it), or the file it allowed is
/// read by every later command. Every such key has a sample here, by the key (a unit test of
/// `levels::trust` walks the keys and asks for each), so a key added later without one fails.
#[test]
fn no_file_lt_allow_accepts_is_refused_by_a_later_command() {
    const SHIM: &str = "[shims.true]\n";
    const NOTES: &str = "## Why\nbecause\n";
    let mut wrong = vec![];
    // Well-formed, every later command reads it: what the samples break is theirs alone.
    let p = project(Some(U_TRACKER), "", Some(SHIM));
    p.write("notes.md", NOTES);
    p.ok(&["allow", "--yes"]);
    for l in later() {
        if let Some(r) = refused(&p, None, &l) {
            wrong.push(format!("well-formed: {r}"));
        }
    }
    for s in SAMPLES {
        let p = project(s.user, s.config, s.shims.or(Some(SHIM)));
        p.write("notes.md", NOTES);
        let allow = p.run(&["allow", "--yes"], None);
        if allow.code != 0 {
            continue;
        }
        if let Some(r) = later().iter().find_map(|l| refused(&p, Some(s), l)) {
            wrong.push(format!(
                "{} ({:?}{}): allowed, then {r}",
                s.rule,
                s.config,
                s.shims
                    .map(|t| format!(", shims {t:?}"))
                    .unwrap_or_default(),
            ));
        }
    }
    none_wrong("allowed, then refused", &wrong);
}

/// Where a key names a file, `lt allow` judges where it leads as the command that reads it
/// does: a notes' template that is a link leading out of the project is refused, naming the
/// key; one not there (yet) is said in a line, and the file allowed.
#[test]
fn lt_allow_judges_where_the_template_leads() {
    let p = project(
        None,
        "[queue.held]\nnotes = \"optional\"\nnotes_template = \"link.md\"\n",
        None,
    );
    std::os::unix::fs::symlink("/etc/hosts", p.path().join("link.md")).unwrap();
    let e = p.fails(&["allow", "--yes"]);
    assert!(
        e.contains("notes_template") && e.contains("leads outside the project"),
        "{e}"
    );
    assert!(!store(&p).exists(), "nothing allowed");
    let p = project(
        None,
        "[queue.held]\nnotes = \"optional\"\nnotes_template = \"missing.md\"\n",
        None,
    );
    let out = p.ok(&["allow", "--yes"]);
    assert!(
        out.contains("notes_template") && out.contains("is not there"),
        "{out}"
    );
    assert!(store(&p).exists(), "allowed");
}

/// The shims laid together are read at `lt allow` as every command reads them: two shims
/// whose names differ only in case, one the user's and one the project's, are refused there,
/// though each file reads well alone.
#[test]
fn lt_allow_reads_the_shims_laid_together() {
    let p = project(None, "", Some("[shims.tool]\n"));
    p.write(".user-config/linear-time/config.toml", "");
    p.write(
        ".user-config/linear-time/linear-time.shims.toml",
        "[shims.Tool]\n",
    );
    let e = p.fails(&["allow", "--yes"]);
    assert!(e.contains("differ only in case"), "{e}");
    assert!(!store(&p).exists(), "nothing allowed");
}
