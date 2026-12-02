use super::*;

fn parse(text: &str) -> Result<Config> {
    Config::parse(Path::new("/p/linear-time.toml"), text)
}

#[test]
fn requests_lay_the_trackers_table_over_the_baseline() {
    let c = parse(
        "[issues.requests]\nbatch = 20\nmin_interval = \"500 ms\"\non_limit = \"fail\"\n\
             [trackers.a]\nkind = \"files\"\ndir = \"a\"\n[trackers.a.requests]\nbatch = 5\n\
             retry = { times = 1 }\n[trackers.b]\nkind = \"files\"\ndir = \"b\"\n",
    )
    .unwrap();
    let a = &c.trackers["a"].requests;
    let b = &c.trackers["b"].requests;
    assert_eq!((a.batch, b.batch), (5, 20));
    assert!((a.min_interval - 0.5).abs() < 1e-9);
    assert_eq!(a.on_limit, crate::requests::OnLimit::Fail);
    assert_eq!((a.retry.times, b.retry.times), (1, 3));
    assert!(
        (a.retry.first - 2.0).abs() < 1e-9,
        "the built-in, under both"
    );
    for (text, says) in [
        ("[issues.requests]\nbatch = 0\n", "1 or more"),
        (
            "[issues.requests]\nmin_interval = \"soon\"\n",
            "min_interval = \"soon\"",
        ),
        (
            "[issues.requests]\non_limit = \"later\"\n",
            "on_limit is \"wait\", \"queue\" or \"fail\"",
        ),
        ("[issues.requests]\nflush = \"soon\"\n", "flush is"),
        ("[issues.requests]\nwrites = \"maybe\"\n", "writes is"),
        (
            "[issues.requests]\nretry = { factor = 0.5 }\n",
            "retry.factor",
        ),
        ("[issues.requests]\nbatches = 3\n", "batches"),
    ] {
        let e = parse(&format!(
            "{text}[trackers.a]\nkind = \"files\"\ndir = \"a\"\n"
        ))
        .unwrap_err();
        assert!(e.0.contains(says), "{text}: {e}");
    }
}

#[test]
fn defaults() {
    let c = parse("").unwrap();
    assert_eq!(c.data_dir, Path::new("/p/.linear-time"));
    assert_eq!(c.runs_dir(), Path::new("/p/.linear-time/runs"));
    assert_eq!(c.min_seconds, 12.0);
    assert!(c.trackers.is_empty());
    assert!(c.tracker(None).is_err());
}

/// Every value the example gives as a default is the default: each line of it, set
/// alone in its table, changes nothing `lt config` shows. The lines that are examples
/// (a value of the user's to choose) are named here, so a new one is a choice made on
/// purpose.
#[test]
fn the_examples_defaults_are_the_defaults() {
    const EXAMPLES: &[&str] = &[
        "time.zone",
        "timer.log.build_dirs",
        "issues.default",
        "queue.group",
        "await.past",
    ];
    // Tables of examples only: a tracker, a class, a redaction, a view.
    let example_table = |t: &str| {
        t.starts_with("trackers.")
            || t.starts_with("queue.classes.")
            || t.starts_with("queue.groups.")
            || t == "timer.log.redact"
    };
    // Every field, not only what `lt config` prints (the requests, `say` and the rest).
    let all = |c: Config| {
        format!(
            "{:?}",
            Config {
                levels: crate::levels::Merged::default(),
                ..c
            }
        )
    };
    let key = Regex::new(r"^#? ?([a-z_]+) = ").unwrap();
    let table = Regex::new(r"^#? ?\[([a-z_.]+)\]").unwrap();
    let none = all(parse("").unwrap());
    let mut section = String::new();
    let mut checked = 0;
    for line in EXAMPLE.lines() {
        if let Some(t) = table.captures(line) {
            section = t[1].to_string();
            continue;
        }
        let Some(k) = key.captures(line) else {
            continue;
        };
        let path = if section.is_empty() {
            k[1].to_string()
        } else {
            format!("{section}.{}", &k[1])
        };
        if example_table(&section) || EXAMPLES.contains(&path.as_str()) || path == "root" {
            continue;
        }
        let entry = line.trim_start_matches('#').trim_start();
        // A line of prose that happens to begin `key = ` is no TOML.
        if toml::from_str::<toml::Table>(entry).is_err() {
            continue;
        }
        let text = if section.is_empty() {
            format!("{entry}\n")
        } else {
            format!("[{section}]\n{entry}\n")
        };
        let c = parse(&text).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(
            all(c),
            none,
            "{path}: the example's {entry:?} is not the default"
        );
        checked += 1;
    }
    assert!(checked > 40, "the example's defaults are found: {checked}");
}

/// A repository's part is never `.` or `..`, nor begins with a dot, so no path of
/// GitHub's API can be climbed out of.
#[test]
fn a_repo_part_is_no_path_step() {
    for bad in ["../..", "./x", "x/..", ".hidden/x", "x/.git"] {
        let e = parse(&format!("[trackers.t]\nkind = 'github'\nrepo = {bad:?}\n"))
            .err()
            .unwrap_or_else(|| panic!("{bad} accepted"));
        assert!(e.0.contains("repo"), "{bad}: {e}");
    }
    assert!(parse("[trackers.t]\nkind = 'github'\nrepo = 'some-one/thing.rs'\n").is_ok());
}

#[test]
fn the_example_loads_and_a_full_file_reads() {
    parse(EXAMPLE).unwrap();
    let c = parse(
            "[time]\nzone = \"Europe/Paris\"\n[data]\ndir = \"/abs\"\n[timer]\nmin_seconds = 3\n\
             [trackers.main]\nkind = \"github\"\nrepo = \"someone/thing\"\nstale_minutes = 5\nmark = '^\\[bot\\]: '\n[trackers.main.refuse]\nsecret = '(?i)secret'\n\
             [trackers.notes]\nkind = \"files\"\ndir = \"notes\"\n[issues]\ndefault = \"main\"\n",
        )
        .unwrap();
    assert_eq!(c.data_dir, Path::new("/abs"));
    let g = c.tracker(None).unwrap();
    assert_eq!(
        g.kind,
        TrackerKind::Github {
            repo: "someone/thing".into()
        }
    );
    assert!(
        matches!(&c.tracker(Some("notes")).unwrap().kind, TrackerKind::Files { dir, .. } if dir == Path::new("/p/notes"))
    );
    assert!(c.tracker(Some("other")).is_err());
    assert!(g.mark.as_ref().unwrap().is_match("[bot]: hello"));
    assert!(g.refuse[0].1.is_match("a SECRET"));
}

#[test]
fn every_mistake_is_named() {
    for (text, words) in [
        ("[time]\nzome = 'UTC'\n", "zome"),
        ("[timers]\n", "timers"),
        ("[timer]\nmin_seconds = 'x'\n", "min_seconds"),
        ("[time]\nzone = 'Mars/Olympus'\n", "Mars/Olympus"),
        (
            "[trackers.t]\nkind = 'github'\nrepo = 'nope'\n",
            "owner/name",
        ),
        (
            "[trackers.t]\nkind = 'github'\nstale_minutes = 3\n",
            "needs repo",
        ),
        ("[trackers.t]\nrepo = 'a/b'\n", "needs kind"),
        ("[trackers.t]\nkind = 'jira'\n", "jira"),
        ("[trackers.t]\nkind = 'files'\n", "needs dir"),
        ("[trackers.T]\nkind = 'files'\ndir = 'x'\n", "lower case"),
        ("[issues]\ndefault = 'x'\n", "no [trackers.NAME]"),
        (
            "[trackers.t]\nkind = 'github'\nrepo = 'a/b'\nmark = '('\n",
            "not a regular expression",
        ),
        (
            "[trackers.t]\nkind = 'github'\nrepo = 'a/b'\n[trackers.t.refuse]\nx = '['\n",
            "not a regular expression",
        ),
        (
            "[trackers.t]\nkind = 'github'\nrepo = 'a/b'\n[trackers.t.index]\nlevel = 'all'\n",
            "level",
        ),
        (
            "[trackers.t]\nkind = 'github'\nrepo = 'a/b'\n[trackers.t.index]\nbodies = 'x'\n",
            "bodies",
        ),
        (
            "[trackers.t]\nkind = 'github'\nrepo = 'a/b'\n[trackers.t.index]\nchunk = 0\n",
            "chunk",
        ),
        (
            "[trackers.t]\nkind = 'github'\nrepo = 'a/b'\n[trackers.t.index]\ntext = ['labels']\n",
            "text",
        ),
        (
            "[trackers.t]\nkind = 'github'\nrepo = 'a/b'\n[trackers.t.index]\nsort = 'number'\n",
            "sort",
        ),
        ("time = 1\n", "time"),
        ("a = \n", "/p/linear-time.toml"),
    ] {
        let e = parse(text)
            .err()
            .unwrap_or_else(|| panic!("{text:?} was taken"))
            .0;
        assert!(e.contains(words), "{text:?}: {e}");
    }
}
