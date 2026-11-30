// SPDX-License-Identifier: MIT OR Apache-2.0
//! The record as a log: what a run records by provider, redaction, and the caps (summarising
//! and dropping the oldest months).

mod common;

use common::Project;
use serde_json::{Value, json};

/// Runs of `kind` that never happened, kept in the file of a month long past.
fn old_month(p: &Project, month: &str, kind: &str, minutes: &[f64]) {
    let (y, m): (i32, u32) = (month[..4].parse().unwrap(), month[5..].parse().unwrap());
    let t = jiff::civil::date(y as i16, m as i8, 10)
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
        .as_second() as f64;
    let path = p
        .runs_dir()
        .join(format!("runs-test-machine-{month}.jsonl"));
    for (i, min) in minutes.iter().enumerate() {
        let t1 = t + i as f64 * 3600.0;
        let rec = json!({"id": format!("old-{month}-{i}"), "kind": kind, "sig": format!("make {kind}"),
            "minutes": min, "exit": 0, "t0": t1 - min * 60.0, "t1": t1, "machine": "test-machine"});
        linear_time::fsutil::append_line(&path, &rec.to_string()).unwrap();
    }
}

fn kept_line(p: &Project) -> Value {
    p.lines("runs").pop().expect("a run kept")
}

#[test]
fn credentials_never_reach_the_log_and_the_command_gets_them_whole() {
    let p = Project::utc();
    let seen = p.path().join("seen");
    let words = [
        "run",
        "deploy",
        "--",
        "sh",
        "-c",
        r#"printf '%s\n' "$@" > seen"#,
        "x",
        "--password",
        "hunter2",
        "--token=Zk3x9QmT7vLp2RsW8nYb4HcJ6dFg1KeA",
        "https://me:pw@example.com/repo",
    ];
    p.ok(&words);
    let got = std::fs::read_to_string(seen).unwrap();
    assert!(got.contains("hunter2") && got.contains("me:pw@"), "{got}");
    let line =
        std::fs::read_to_string(p.runs_dir().join("runs-test-machine-2031-03.jsonl")).unwrap();
    for secret in ["hunter2", "Zk3x9QmT7vLp2RsW8nYb4HcJ6dFg1KeA", "me:pw"] {
        assert!(!line.contains(secret), "{secret} kept: {line}");
    }
    let rec = kept_line(&p);
    assert!(rec["argv"].to_string().contains("<secret>"), "{rec}");
    let starts =
        std::fs::read_to_string(p.state_dir().join("runs/starts-test-machine-2031-03.jsonl"))
            .unwrap();
    assert!(!starts.contains("hunter2"), "{starts}");
}

#[test]
fn a_named_pattern_keeps_a_word_as_its_name() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log.redact]\nhost = '^db[0-9]+\\.corp$'\n",
    ));
    p.ok(&[
        "run",
        "q",
        "--note",
        "on db7.corp",
        "--",
        "true",
        "db7.corp",
    ]);
    let rec = kept_line(&p);
    assert_eq!(rec["argv"], json!(["true", "<host>"]));
    assert_eq!(rec["note"], "on <host>");
    // The run's id is random hex, which may hold "db7" by chance (main's CI met "60ddb7f2651d"):
    // every field but the id.
    let mut fields = rec.clone();
    fields.as_object_mut().unwrap().remove("id");
    assert!(!fields.to_string().contains("db7"), "{rec}");
}

#[test]
fn each_provider_can_be_switched_off() {
    let p = Project::utc();
    p.ok(&["run", "a", "--", "true", "41"]);
    let all = kept_line(&p);
    for key in ["numbers", "cores", "memory_gb", "hour", "in_flight", "argv"] {
        assert!(all.get(key).is_some(), "{key} not recorded: {all}");
    }
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log]\nfeatures = [\"call\"]\n",
    ));
    p.ok(&["run", "a", "--", "true", "41"]);
    let some = kept_line(&p);
    assert_eq!(some["numbers"], json!([41.0]));
    for key in ["cores", "memory_gb", "hour", "load1", "in_flight", "dirty"] {
        assert!(some.get(key).is_none(), "{key} recorded: {some}");
    }
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log]\nfeatures = []\nargv = 0\n",
    ));
    p.ok(&["run", "a", "--", "true", "41"]);
    let none = kept_line(&p);
    assert!(
        none.get("argv").is_none() && none.get("numbers").is_none(),
        "{none}"
    );
    assert_eq!(
        none["sig"], "true N",
        "the call is kept whatever is switched off"
    );
}

fn git(p: &Project, args: &[&str]) {
    let ok = common::git(&p.path())
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?}");
}

#[test]
fn the_tree_since_the_last_run_and_its_budget() {
    let p = Project::new(Some(
        // A budget that a loaded machine's git meets: the budget itself is tested below.
        "[time]\nzone = \"UTC\"\n[timer.log]\nbuild_dirs = [\"build\"]\ntree_budget_ms = 10000\n",
    ));
    git(&p, &["init", "-q"]);
    p.write(".gitignore", ".linear-time/\n.user-*/\n");
    p.write("a.txt", "one\n");
    git(&p, &["add", "-A"]);
    git(&p, &["commit", "-qm", "one"]);
    p.ok(&["run", "b", "--", "true"]);
    let first = kept_line(&p);
    assert!(first.get("since_last_min").is_none(), "{first}");
    assert_eq!(first["build_dir"], false);
    p.write("a.txt", "one\ntwo\nthree\n");
    p.write("b.txt", "new\n");
    git(&p, &["add", "-A"]);
    git(&p, &["commit", "-qm", "two"]);
    std::fs::create_dir(p.path().join("build")).unwrap();
    p.ok(&["run", "b", "--", "true"]);
    let second = kept_line(&p);
    assert_eq!(second["changed_files"], 2, "{second}");
    assert_eq!(second["changed_lines"], 3, "{second}");
    assert_eq!(second["since_last_min"], 0.0);
    assert_eq!(second["last_failed"], false);
    assert_eq!(second["build_dir"], true);
    assert!(second.get("build_age_min").is_some());
    // No time for the tree: its values are left out, and the run is kept all the same.
    let p2 = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log]\ntree_budget_ms = 0\n",
    ));
    git(&p2, &["init", "-q"]);
    p2.ok(&["run", "b", "--", "true"]);
    let cut = kept_line(&p2);
    assert!(
        cut.get("dirty").is_none() && cut.get("changed_lines").is_none(),
        "{cut}"
    );
    assert_eq!(cut["exit"], 0);
}

#[test]
fn a_long_command_loses_its_last_words_first() {
    let p = Project::utc();
    let long: Vec<String> = (0..40)
        .map(|i| format!("word{i}-{}", "x".repeat(30)))
        .collect();
    let mut call = vec!["run", "w", "--", "true"];
    call.extend(long.iter().map(String::as_str));
    p.ok(&call);
    let rec = kept_line(&p);
    let argv = rec["argv"].as_array().unwrap();
    assert!(argv.len() > 3 && argv.len() < 41, "{}", argv.len());
    assert_eq!(argv[0], "true");
    assert!(rec.to_string().len() < 1000);
}

#[test]
fn an_old_month_is_summarised_and_the_estimate_stays_near() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log]\nkeep_for = \"6 months\"\n",
    ));
    let times: Vec<f64> = (0..30).map(|i| 10.0 + f64::from(i % 5)).collect();
    old_month(&p, "2030-01", "ci", &times);
    old_month(&p, "2031-01", "ci", &[12.0, 11.0]);
    let before: Value = serde_json::from_str(&p.ok(&["estimate", "--json", "ci"])).unwrap();
    let status = p.ok(&["log", "status"]);
    assert!(
        status.contains("over: runs of 2030-01 older than keep_for"),
        "{status}"
    );
    let done = p.ok(&["log", "compact"]);
    assert!(
        done.contains("summarised 27 run(s) into 1 line(s)"),
        "{done}"
    );
    let file = p.read(".linear-time/runs/runs-test-machine-2030-01.jsonl");
    assert_eq!(file.lines().count(), 1 + 1 + 3, "{file}");
    assert!(p.ok(&["log", "status"]).contains("under every cap"));
    assert!(p.ok(&["log", "compact"]).contains("nothing to compact"));
    let after: Value = serde_json::from_str(&p.ok(&["estimate", "--json", "ci"])).unwrap();
    let (b, a) = (
        before["minutes"].as_f64().unwrap(),
        after["minutes"].as_f64().unwrap(),
    );
    assert!((a - b).abs() <= 0.1 * b, "before {b}, after {a}");
    assert_eq!(after["runs"], before["runs"]);
    let table = p.ok(&["stats", "ci"]);
    assert!(table.contains("| ci | 32 (0, 27 summarised) |"), "{table}");
    // The newest runs stay whole, so a reference to the latest still answers.
    let o = p.run(&["stamp", "-"], Some("{{took ci}}"));
    assert_eq!(o.stdout, "11 min", "{}", o.stderr);
}

/// A blank line in the record (which two writers at once can leave on Linux) moves nothing
/// that reads it: the estimate's count of runs, the table of `lt stats`, the doctor's check of
/// every line, the rebuilt tree, and a compaction's count of what it summarised.
#[test]
fn a_blank_line_in_the_record_moves_nothing() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log]\nkeep_for = \"6 months\"\n",
    ));
    old_month(&p, "2030-01", "ci", &[10.0, 11.0, 12.0, 13.0, 14.0, 15.0]);
    old_month(&p, "2031-03", "ci", &[12.0, 11.0]);
    for month in ["2030-01", "2031-03"] {
        let rel = format!(".linear-time/runs/runs-test-machine-{month}.jsonl");
        let text = p.read(&rel);
        p.write(&rel, &format!("\n{}", text.replace('\n', "\n\n")));
    }
    let est: Value = serde_json::from_str(&p.ok(&["estimate", "--json", "ci"])).unwrap();
    assert_eq!(est["runs"], 8, "{est}");
    let table = p.ok(&["stats", "ci"]);
    assert!(table.contains("| ci | 8 "), "{table}");
    let doctor = p.ok(&["doctor", "--only", "data.log"]);
    assert!(doctor.starts_with("ok"), "{doctor}");
    assert!(p.ok(&["rebuild"]).contains("from 8 runs"));
    let done = p.ok(&["log", "compact"]);
    assert!(
        done.contains("summarised 3 run(s) into 1 line(s)"),
        "{done}"
    );
}

/// The number in "over N runs it could estimate" of a backtest's first line.
fn backtested(p: &Project, args: &[&str]) -> u64 {
    let out = p.ok(args);
    let line = out
        .lines()
        .find(|l| l.starts_with("the tree"))
        .unwrap_or_default()
        .to_string();
    line.rsplit("over ")
        .next()
        .and_then(|t| t.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("{out}"))
}

/// A month's archive, which a repository can ship, is read only up to twice
/// `keep_bytes` inflated: one that inflates past it is refused, said, and the month read from
/// its summary, so a small file never stops `--archived`.
#[test]
fn an_archive_that_inflates_past_its_bound_is_refused() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log]\nkeep_for = \"6 months\"\nover = \"archive\"\nkeep_bytes = \"64 KB\"\n",
    ));
    let times: Vec<f64> = (0..30).map(|i| 10.0 + f64::from(i % 5)).collect();
    old_month(&p, "2030-01", "ci", &times);
    old_month(&p, "2031-01", "ci", &[12.0, 11.0]);
    p.ok(&["log", "compact"]);
    let gz = p.runs_dir().join("archive/test-machine-2030-01.jsonl.gz");
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    std::io::Write::write_all(&mut e, &vec![b'\n'; 1 << 20]).unwrap();
    std::fs::write(&gz, e.finish().unwrap()).unwrap();
    assert!(
        std::fs::metadata(&gz).unwrap().len() < 8 * 1024,
        "small on disk"
    );
    let o = p.run(&["backtest", "--archived"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stderr.contains("test-machine-2030-01.jsonl.gz") && o.stderr.contains("not read"),
        "{}",
        o.stderr
    );
    // Read from the summary, as a plain backtest is.
    assert_eq!(backtested(&p, &["backtest", "--archived"]), 5);
}

/// The archive's bound is twice `keep_bytes`, so a project's file not yet allowed may not
/// raise it (a repository that ships an archive may ship the file too): a larger `keep_bytes`
/// from it is held back until `lt allow`, a smaller one applies at once.
#[test]
fn a_projects_file_cannot_raise_the_archives_bound_until_allowed() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log]\nkeep_for = \"6 months\"\nover = \"archive\"\nkeep_bytes = \"1000 GB\"\n",
    ));
    p.write(
        ".user-config/linear-time/config.toml",
        "[timer.log]\nkeep_bytes = \"64 KB\"\n",
    );
    let times: Vec<f64> = (0..30).map(|i| 10.0 + f64::from(i % 5)).collect();
    old_month(&p, "2030-01", "ci", &times);
    old_month(&p, "2031-01", "ci", &[12.0, 11.0]);
    p.ok(&["log", "compact"]);
    let gz = p.runs_dir().join("archive/test-machine-2030-01.jsonl.gz");
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    std::io::Write::write_all(&mut e, &vec![b'\n'; 1 << 20]).unwrap();
    std::fs::write(&gz, e.finish().unwrap()).unwrap();
    let config = p.ok(&["config"]);
    assert!(
        config.contains("held back until `lt allow`: timer.log.keep_bytes ="),
        "{config}"
    );
    let o = p.run(&["backtest", "--archived"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stderr.contains("not read"),
        "the user's bound holds: {}",
        o.stderr
    );
    // Allowed, the project's bound is the one in force.
    p.ok(&["allow", "--yes"]);
    let o = p.run(&["backtest", "--archived"], None);
    assert!(!o.stderr.contains("not read"), "{}", o.stderr);
}

/// A summarised month's first line says it was summarised: it is no run, of no kind, and never
/// counted as one (found by the record's archive's property: `stats` showed it as a failed run
/// of no kind, and every reading of the record took it in).
#[test]
fn a_summarised_months_first_line_is_no_run() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log]\nkeep_for = \"6 months\"\n",
    ));
    old_month(&p, "2030-01", "build", &[1.0]);
    p.ok(&["log", "compact"]);
    let first = p.read(".linear-time/runs/runs-test-machine-2030-01.jsonl");
    assert!(first.starts_with(r#"{"event":"summarised""#), "{first}");
    let stats = p.ok(&["stats"]);
    assert!(
        !stats.contains("|  | 1 (1)"),
        "the header counted as a run: {stats}"
    );
    assert!(stats.contains("| build | 1 (0"), "{stats}");
    let rebuilt = p.ok(&["rebuild"]);
    assert!(rebuilt.contains("from 1 runs"), "{rebuilt}");
}

/// A model made with `--archived` is that command's alone: the estimates after it read the model
/// of the record as kept, as before it (found by the record's archive's property: `rebuild
/// --archived` left its model in the cache under the plain model's key, so every later estimate
/// read the archived runs until the record next changed).
#[test]
fn a_model_made_from_the_archive_is_never_an_estimates() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log]\nkeep_for = \"6 months\"\nover = \"archive\"\n",
    ));
    old_month(
        &p,
        "2030-01",
        "build",
        &[1.0, 2.0, 1.0, 1.0, 9.0, 9.0, 1.0, 1.0],
    );
    p.ok(&["log", "compact"]);
    let before = p.ok(&["estimate", "build", "--json"]);
    let rebuilt = p.ok(&["rebuild", "--archived"]);
    assert!(rebuilt.contains("from 8 runs"), "{rebuilt}");
    assert!(
        rebuilt.contains("estimates are not changed by it"),
        "{rebuilt}"
    );
    assert_eq!(p.ok(&["estimate", "build", "--json"]), before);
    p.ok(&["rebuild"]);
    assert_eq!(p.ok(&["estimate", "build", "--json"]), before);
}

/// A month's archive is read only for a month that is summarised, and only where every
/// line is a run of the machine and the month its name says: an archive a repository ships
/// beside a whole month, or one holding another month's or machine's runs, is not read.
#[test]
fn an_archive_is_read_only_for_its_own_summarised_month() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log]\nkeep_for = \"6 months\"\nover = \"archive\"\n",
    ));
    let times: Vec<f64> = (0..30).map(|i| 10.0 + f64::from(i % 5)).collect();
    old_month(&p, "2030-01", "ci", &times);
    old_month(&p, "2031-01", "ci", &[12.0, 11.0]);
    p.ok(&["log", "compact"]);
    let gz = |name: &str, lines: &str| {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut e, lines.as_bytes()).unwrap();
        std::fs::write(p.runs_dir().join("archive").join(name), e.finish().unwrap()).unwrap();
    };
    let run = |id: &str, machine: &str, t1: f64| {
        json!({"id": id, "kind": "ci", "sig": "make ci", "minutes": 5.0, "exit": 0,
            "t0": t1 - 300.0, "t1": t1, "machine": machine})
        .to_string()
            + "\n"
    };
    let count = || backtested(&p, &["backtest", "--archived"]);
    assert_eq!(count(), 31, "the month's own archive, read");
    // Beside the whole month of 2031-01: never read in its place.
    let jan_2031 = 1_925_000_000.0;
    gz(
        "test-machine-2031-01.jsonl.gz",
        &(0..20)
            .map(|i| run(&format!("x{i}"), "test-machine", jan_2031 + f64::from(i)))
            .collect::<String>(),
    );
    assert_eq!(count(), 31, "an archive beside a whole month is not read");
    // The summarised month's archive holding another machine's runs, or another month's.
    let whole = std::fs::read(p.runs_dir().join("archive/test-machine-2030-01.jsonl.gz")).unwrap();
    for (what, lines) in [
        ("another machine's", run("y", "elsewhere", 1_894_300_000.0)),
        ("another month's", run("z", "test-machine", 1_900_000_000.0)),
    ] {
        gz("test-machine-2030-01.jsonl.gz", &lines);
        let o = p.run(&["backtest", "--archived"], None);
        assert!(o.stderr.contains("not read"), "{what}: {}", o.stderr);
        assert_eq!(count(), 5, "{what}: the month read from its summary");
    }
    std::fs::write(
        p.runs_dir().join("archive/test-machine-2030-01.jsonl.gz"),
        whole,
    )
    .unwrap();
    assert_eq!(count(), 31);
}

#[test]
fn over_archive_keeps_a_month_whole_and_only_archived_reads_read_it() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log]\nkeep_for = \"6 months\"\nover = \"archive\"\n",
    ));
    let times: Vec<f64> = (0..30).map(|i| 10.0 + f64::from(i % 5)).collect();
    old_month(&p, "2030-01", "ci", &times);
    old_month(&p, "2031-01", "ci", &[12.0, 11.0]);
    let month = p.runs_dir().join("runs-test-machine-2030-01.jsonl");
    let whole = std::fs::read(&month).unwrap();
    let done = p.ok(&["log", "compact"]);
    assert!(
        done.contains("kept whole in the archive: test-machine-2030-01.jsonl.gz"),
        "{done}"
    );
    assert!(done.contains("summarised 27 run(s)"), "{done}");
    // The month is summarised as under "summarise"; its runs are whole in the archive.
    assert_eq!(
        p.read(".linear-time/runs/runs-test-machine-2030-01.jsonl")
            .lines()
            .count(),
        5
    );
    let gz = p.runs_dir().join("archive/test-machine-2030-01.jsonl.gz");
    let mut back = vec![];
    std::io::Read::read_to_end(
        &mut flate2::read::GzDecoder::new(std::fs::File::open(&gz).unwrap()),
        &mut back,
    )
    .unwrap();
    assert_eq!(back, whole, "the archive is the month as it was");
    // No other reading sees it: the estimate and a plain backtest read the summary.
    // --archived reads the 27 runs the summary folded, and nothing else does: every run but
    // the first is then estimated from those before it; without, the five kept whole are (the
    // summary standing before the first).
    assert_eq!(backtested(&p, &["backtest"]), 5);
    assert_eq!(backtested(&p, &["backtest", "--archived"]), 31);
    let rebuilt = p.ok(&["rebuild", "--archived"]);
    assert!(rebuilt.contains("from 32 runs"), "{rebuilt}");
    let rebuilt = p.ok(&["rebuild"]);
    // Without: the summary's lines and the runs kept whole (the month's first line, which says
    // it was summarised, is no run: this said 7 while it was counted as one).
    assert!(rebuilt.contains("from 6 runs"), "{rebuilt}");
    let status = p.ok(&["log", "status"]);
    assert!(
        status.contains("kept whole in runs/archive/: 1 month(s)"),
        "{status}"
    );
    assert!(status.contains("under every cap"), "{status}");
    // A second compaction has nothing to do and leaves the archive as it is.
    assert!(p.ok(&["log", "compact"]).contains("nothing to compact"));
    assert_eq!(
        std::fs::read(&gz).unwrap().len() as u64,
        std::fs::metadata(&gz).unwrap().len()
    );
}

/// A compaction cut short after the archive was written and before the month was summarised
/// (here: an archive of other bytes left there) writes the archive again from the month.
#[test]
fn an_archive_left_by_a_compaction_cut_short_is_written_again() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log]\nkeep_for = \"6 months\"\nover = \"archive\"\n",
    ));
    old_month(&p, "2030-01", "ci", &[10.0; 8]);
    let whole = std::fs::read(p.runs_dir().join("runs-test-machine-2030-01.jsonl")).unwrap();
    let gz = p.runs_dir().join("archive/test-machine-2030-01.jsonl.gz");
    std::fs::create_dir_all(gz.parent().unwrap()).unwrap();
    std::fs::write(&gz, b"half an archive").unwrap();
    p.ok(&["log", "compact"]);
    let mut back = vec![];
    std::io::Read::read_to_end(
        &mut flate2::read::GzDecoder::new(std::fs::File::open(&gz).unwrap()),
        &mut back,
    )
    .unwrap();
    assert_eq!(back, whole);
    // No temporary file is left beside it.
    let names: Vec<String> = std::fs::read_dir(gz.parent().unwrap())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["test-machine-2030-01.jsonl.gz".to_string()]);
}

/// The `.gitignore` block `lt init` gives leaves the archive out of the repository.
#[test]
fn the_gitignore_block_leaves_the_archive_out() {
    let p = Project::utc();
    git(&p, &["init", "-q"]);
    p.write(".gitignore", &format!("{}\n", linear_time::cli::GITIGNORE));
    p.write(".linear-time/runs/archive/m-2030-01.jsonl.gz", "x");
    p.write(".linear-time/runs/runs-m-2030-01.jsonl", "{}\n");
    let ignored = |rel: &str| {
        common::git(&p.path())
            .args(["check-ignore", "-q", rel])
            .status()
            .unwrap()
            .success()
    };
    assert!(ignored(".linear-time/runs/archive/m-2030-01.jsonl.gz"));
    assert!(!ignored(".linear-time/runs/runs-m-2030-01.jsonl"));
}

#[test]
fn over_a_size_cap_the_oldest_go_but_never_the_last_two_months() {
    let p = Project::new(Some(
        "[time]\nzone = \"UTC\"\n[timer.log]\nkeep_bytes = \"1 KB\"\nover = \"drop\"\n",
    ));
    let many: Vec<f64> = vec![5.0; 20];
    old_month(&p, "2030-11", "a", &many);
    old_month(&p, "2030-12", "a", &many);
    old_month(&p, "2031-02", "a", &many);
    // A run kept finds the log over its cap and compacts it then and there.
    p.ok(&["run", "a", "--", "true"]);
    let names: Vec<String> = std::fs::read_dir(p.runs_dir())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("runs-"))
        .collect();
    assert!(!names.iter().any(|n| n.contains("2030-")), "{names:?}");
    assert!(names.iter().any(|n| n.contains("2031-02")), "{names:?}");
    assert!(names.iter().any(|n| n.contains("2031-03")), "{names:?}");
    let status = p.ok(&["log", "status"]);
    assert!(
        status.contains("over:") && status.contains("keep_bytes"),
        "{status}"
    );
    let still = p.ok(&["log", "compact"]);
    assert!(still.contains("never compacted"), "{still}");
}

#[test]
fn the_caps_and_features_mistakes_are_named() {
    for (text, says) in [
        ("[timer.log]\nfeatures = [\"lod\"]\n", "no feature \"lod\""),
        (
            "[timer.log]\nkeep_bytes = \"lots\"\n",
            "keep_bytes is a size",
        ),
        (
            "[timer.log]\nkeep_for = \"3 fortnights\"\n",
            "keep_for is a span",
        ),
        ("[timer.log]\nover = \"cut\"\n", "over is"),
        ("[timer.log.redact]\nx = '('\n", "not a regular expression"),
        ("[timer.log]\nkeep = 3\n", "keep"),
    ] {
        let p = Project::new(Some(text));
        let err = p.fails(&["log", "status"]);
        assert!(err.contains(says), "{text}: {err}");
    }
    let p = Project::new(Some("[timer.log]\nkeep_bytes = 1048576\nkeep_for = 30\n"));
    let c = p.ok(&["config"]);
    assert!(
        c.contains("keep_bytes = 1048576") && c.contains("keep_for = \"30 days\""),
        "{c}"
    );
}

mod props {
    use super::common::prop_config;
    use linear_time::config::{Log, Over};
    use proptest::prelude::*;
    use serde_json::{Value, json};
    use std::collections::BTreeMap;
    use std::path::Path;

    const NOW: f64 = 1_930_384_800.0; // 2031-03-04 10:00 UTC

    fn lines_in(dir: &Path) -> BTreeMap<String, String> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| {
                (
                    e.file_name().to_string_lossy().into_owned(),
                    std::fs::read_to_string(e.path()).unwrap_or_default(),
                )
            })
            .filter(|(n, _)| n.starts_with("runs-"))
            .collect()
    }

    fn total(files: &BTreeMap<String, String>) -> u64 {
        files
            .values()
            .flat_map(|t| t.lines())
            .map(|l| {
                let v: Value = serde_json::from_str(l).unwrap();
                match v["event"].as_str() {
                    Some("summarised") => 0,
                    Some("summary") => v["count"].as_u64().unwrap() + v["failed"].as_u64().unwrap(),
                    _ => 1,
                }
            })
            .sum()
    }

    proptest! {
        #![proptest_config(prop_config(24))]

        /// Several writers appending at once, lines of any length up to the cap: every line
        /// comes out whole and none is lost. A blank line may come between them (on Linux, a
        /// line crossing a page boundary is seen half written by the next writer's look for a
        /// torn last line, which then begins its own with a newline): every reader passes over
        /// a blank line, and so does this.
        #[test]
        fn appends_at_once_neither_tear_nor_lose(writers in 2..6usize, each in 1..40usize, len in 1..900usize) {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("runs-m-2031-03.jsonl");
            std::thread::scope(|s| {
                for w in 0..writers {
                    let path = &path;
                    s.spawn(move || {
                        for i in 0..each {
                            let pad = "x".repeat((len + 7 * i + w) % 900);
                            let line = json!({"w": w, "i": i, "pad": pad}).to_string();
                            linear_time::fsutil::append_line(path, &line).unwrap();
                        }
                    });
                }
            });
            let text = std::fs::read_to_string(&path).unwrap();
            let mut seen = std::collections::BTreeSet::new();
            for l in text.lines().filter(|l| !l.is_empty()) {
                let v: Value = serde_json::from_str(l).map_err(|e| TestCaseError::fail(format!("torn: {e}: {l:?}")))?;
                seen.insert((v["w"].as_u64().unwrap(), v["i"].as_u64().unwrap()));
            }
            prop_assert_eq!(seen.len(), writers * each);
            prop_assert_eq!(text.lines().filter(|l| !l.is_empty()).count(), writers * each);
        }

        /// For any log and any caps: the present month and the one before are untouched; a
        /// summarised log still counts every run; and where the log is still over a cap, there
        /// was nothing left that could be compacted.
        #[test]
        fn the_caps_hold_for_any_log(
            months in prop::collection::vec((0..27u32, 0..40usize, 0..3usize), 1..8),
            keep_runs in 5..200u64,
            keep_months in 1..30u32,
            over in prop::sample::select(vec![Over::Summarise, Over::Drop, Over::Archive]),
        ) {
            let drop = over == Over::Drop;
            let dir = tempfile::tempdir().unwrap();
            for (m, n, kinds) in &months {
                // From 2029-01 to 2031-03.
                let (y, mo) = (2029 + m / 12, m % 12 + 1);
                let path = dir.path().join(format!("runs-m-{y}-{mo:02}.jsonl"));
                let t = NOW - f64::from(26 - m) * 30.0 * 86400.0;
                for i in 0..*n {
                    let k = i % (kinds + 1);
                    let rec = json!({"kind": format!("k{k}"), "sig": format!("make k{k}"), "machine": "m",
                        "minutes": 1.0 + i as f64, "exit": i32::from(i % 7 == 6), "t1": t + i as f64, "t0": t});
                    linear_time::fsutil::append_line(&path, &rec.to_string()).unwrap();
                }
            }
            let log = Log {
                keep_runs,
                keep_for_days: f64::from(keep_months) * 30.44,
                over,
                ..Log::default()
            };
            let before = lines_in(dir.path());
            linear_time::timer::log::compact(dir.path(), &log, NOW, "2031-03", std::time::Duration::ZERO)
                .unwrap()
                .expect("no one else compacts");
            let after = lines_in(dir.path());
            for (name, text) in &before {
                if name.ends_with("2031-02.jsonl") || name.ends_with("2031-03.jsonl") {
                    prop_assert_eq!(after.get(name), Some(text), "{} changed", name);
                }
            }
            if !drop {
                prop_assert_eq!(total(&after), total(&before));
            }
            // Archived, every month summarised is whole in its archive, and none other is there.
            for (name, text) in &before {
                let path = dir.path().join(name);
                let kept = linear_time::timer::log::archived_text(dir.path(), &path, u64::MAX);
                let was_summarised = text.starts_with(r#"{"event":"summarised""#);
                let is_summarised = after.get(name).is_some_and(|t| t.starts_with(r#"{"event":"summarised""#));
                if over == Over::Archive && is_summarised && !was_summarised {
                    prop_assert_eq!(kept.as_ref(), Some(text), "{} not kept whole", name);
                } else {
                    prop_assert!(kept.is_none(), "{} archived under {:?}", name, over);
                }
            }
            let st = linear_time::timer::log::status(dir.path(), &log, NOW, true);
            if !st.over.is_empty() {
                for (name, text) in &after {
                    let open = name.ends_with("2031-02.jsonl") || name.ends_with("2031-03.jsonl");
                    prop_assert!(open || (!drop && text.starts_with(r#"{"event":"summarised""#)),
                        "over ({:?}) with {} left as it was", st.over, name);
                }
            }
        }
    }
}

/// The words kept write the project's root as `…` and the home as `~`, a word that is the
/// root itself too, as the signature does.
/// The root as the person spells it (through a link to it, as `/tmp` is on macOS) is
/// written short in the record as the root lt resolves is: `$PWD` says the spelling.
#[test]
fn the_root_as_spelled_is_written_short_too() {
    let p = Project::new(Some("[time]\nzone = \"UTC\"\n"));
    let elsewhere = tempfile::tempdir().unwrap();
    let link = elsewhere.path().join("spelled");
    std::os::unix::fs::symlink(p.path(), &link).unwrap();
    let spelled = link.display().to_string();
    let inside = format!("{spelled}/src/x.rs");
    let o = p
        .command(&["run", "q", "--", "true", &inside, &spelled])
        .current_dir(&link)
        .env("PWD", &link)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let rec = kept_line(&p);
    assert_eq!(rec["argv"], json!(["true", "…/src/x.rs", "…"]), "{rec}");
}

#[test]
fn argv_keeps_no_home_or_project_path() {
    let p = Project::new(Some("[time]\nzone = \"UTC\"\n"));
    let root = p.path().display().to_string();
    // A home of its own, outside the project (the harness's is inside it).
    let elsewhere = tempfile::tempdir().unwrap();
    let home = elsewhere
        .path()
        .canonicalize()
        .unwrap()
        .display()
        .to_string();
    let inside = format!("{root}/src/x.rs");
    let flag = format!("--dir={root}");
    let at_home = format!("{home}/notes.txt");
    let o = p
        .command(&[
            "run", "q", "--", "true", "-C", &root, &inside, &flag, &at_home,
        ])
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let rec = kept_line(&p);
    assert_eq!(
        rec["argv"],
        json!(["true", "-C", "…", "…/src/x.rs", "--dir=…", "~/notes.txt"]),
        "{rec}"
    );
    assert!(!rec["sig"].to_string().contains(&root), "{rec}");
}

/// The record's archive's property: for any old months of runs and any steps (a compaction, one
/// killed after a month is archived and before it is summarised, runs added this month), the
/// estimates, `stats`, `backtest` and `rebuild` answer under `over = "archive"` as under
/// `over = "summarise"`, after every step; and `backtest --archived` and `rebuild --archived`
/// answer as a twin that keeps every run whole (its caps never reached). Lines that are no run
/// (an empty object, a start, an event this version does not know, a run cut short), put into
/// the archiving record alone, change none of its answers.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one property: the record's steps and the answers checked after each share the case's state"
)]
fn the_records_archive_never_changes_an_answer() {
    use proptest::prelude::*;
    use proptest::test_runner::TestRunner;
    #[derive(Debug, Clone)]
    enum Step {
        Compact,
        Kill,
        Add(bool, Vec<u8>),
        /// A line that is no run, put into one of the archiving record's months alone.
        Stray(usize, usize),
    }
    let months: Vec<String> = (0..12)
        .map(|i| format!("{}-{:02}", 2030 + i / 12, i % 12 + 1))
        .chain(["2031-01".to_string(), "2031-02".to_string()])
        .collect();
    let runs = prop::collection::vec(1..30u8, 1..10);
    let month = (prop::sample::select(months), any::<bool>(), runs.clone());
    let step = prop_oneof![
        2 => Just(Step::Compact),
        2 => Just(Step::Kill),
        1 => (any::<bool>(), runs).prop_map(|(k, r)| Step::Add(k, r)),
        1 => (0..4usize, 0..8usize).prop_map(|(l, f)| Step::Stray(l, f)),
    ];
    let case = (
        prop::collection::vec(month, 1..5),
        prop::collection::vec(step, 1..5),
    );
    let mut runner = TestRunner::new(common::prop_config(12));
    runner
        .run(&case, |(old, steps)| {
            let made = |over: &str, keep: &str| {
                Project::new(Some(&format!(
                    "[time]\nzone = \"UTC\"\n[timer.log]\nkeep_for = \"{keep}\"\nover = \"{over}\"\n"
                )))
            };
            let (a, s, w) = (
                made("archive", "6 months"),
                made("summarise", "6 months"),
                made("summarise", "100 years"),
            );
            let kind = |ci: bool| if ci { "ci" } else { "build" };
            let mut added = 0;
            for (m, ci, r) in &old {
                let minutes: Vec<f64> = r.iter().map(|x| f64::from(*x)).collect();
                for p in [&a, &s, &w] {
                    old_month(p, m, kind(*ci), &minutes);
                }
            }
            // What reads the record as kept (summaries and all): the estimates, stats, backtest
            // and the model made again.
            let answers = |p: &Project| {
                let mut out = vec![];
                for k in ["ci", "build"] {
                    out.push(p.run(&["estimate", k, "--json"], None).stdout);
                }
                out.push(p.run(&["stats"], None).stdout);
                out.push(p.run(&["backtest"], None).stdout);
                out.push(p.run(&["rebuild"], None).stdout);
                out
            };
            // What reads every run there was: with --archived, or from a record never summarised.
            let whole = |p: &Project, flag: &[&str]| {
                vec![
                    p.run(&[&["backtest"][..], flag].concat(), None).stdout,
                    // Its first line, the runs it was made from (--archived says more after it).
                    p.run(&[&["rebuild"][..], flag].concat(), None)
                        .stdout
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_string(),
                ]
            };
            for st in &steps {
                match st {
                    Step::Compact => {
                        for p in [&a, &s, &w] {
                            p.ok(&["log", "compact"]);
                        }
                    }
                    Step::Kill => {
                        let mut c = a.command(&["log", "compact"]);
                        c.env("LT_TEST_ARCHIVE_STOP", "month");
                        let _ = c.output().unwrap();
                    }
                    Step::Stray(line, file) => {
                        let stray = [
                            "{}".to_string(),
                            json!({"event": "start", "id": "s", "kind": "ci", "t0": 1_930_100_000.0, "machine": "test-machine"}).to_string(),
                            json!({"event": "note", "text": "a later version's"}).to_string(),
                            json!({"id": "cut", "kind": "build", "t0": 1_930_100_000.0, "machine": "test-machine"}).to_string(),
                        ];
                        let mut files: Vec<_> = std::fs::read_dir(a.runs_dir())
                            .unwrap()
                            .flatten()
                            .map(|e| e.path())
                            .filter(|f| f.extension().is_some_and(|x| x == "jsonl"))
                            .collect();
                        files.sort();
                        if let Some(f) = files.get(file % files.len().max(1)) {
                            linear_time::fsutil::append_line(f, &stray[*line]).unwrap();
                        }
                    }
                    Step::Add(ci, r) => {
                        let minutes: Vec<f64> = r.iter().map(|x| f64::from(*x)).collect();
                        // Runs this month, each a distinct id.
                        added += 1;
                        for p in [&a, &s, &w] {
                            let path = p.runs_dir().join("runs-test-machine-2031-03.jsonl");
                            for (i, min) in minutes.iter().enumerate() {
                                let t1 = 1_930_100_000.0 + f64::from(added) * 3_600.0 + i as f64 * 60.0;
                                let rec = json!({"id": format!("new-{added}-{i}"), "kind": kind(*ci),
                                    "sig": format!("make {}", kind(*ci)), "minutes": min, "exit": 0,
                                    "t0": t1 - min * 60.0, "t1": t1, "machine": "test-machine"});
                                linear_time::fsutil::append_line(&path, &rec.to_string()).unwrap();
                            }
                        }
                    }
                }
                prop_assert_eq!(answers(&a), answers(&s), "after {:?}", st);
                prop_assert_eq!(
                    whole(&a, &["--archived"]),
                    whole(&w, &[]),
                    "--archived, after {:?}",
                    st
                );
            }
            Ok(())
        })
        .unwrap_or_else(common::prop_failed);
}

/// A line of the record is a run by its shape alone. An empty object, a start line, an
/// event this version does not know and a run's fields cut short change no answer of `stats`,
/// `log` or an estimate, and `lt doctor` says how many were passed over, and of what events.
#[test]
fn a_line_that_is_no_run_is_passed_over_and_counted() {
    let p = Project::new(Some("[time]\nzone = \"UTC\"\n"));
    for m in [10.0, 12.0, 11.0] {
        p.made_up(common::MadeUp::kind("build", m));
    }
    let answers = |p: &Project| {
        (
            p.ok(&["stats"]),
            p.ok(&["estimate", "build"]),
            p.ok(&["backtest"]),
        )
    };
    let before = answers(&p);
    let file = std::fs::read_dir(p.runs_dir())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|f| f.extension().is_some_and(|x| x == "jsonl"))
        .unwrap();
    let mut text = std::fs::read_to_string(&file).unwrap();
    for line in [
        "{}",
        r#"{"event":"start","id":"s1","kind":"build","t0":1930384800.0,"machine":"test-machine"}"#,
        r#"{"event":"note","text":"hi"}"#,
        r#"{"id":"cut","kind":"build","t0":1930384800.0}"#,
        // What a run's shape asks of each field, and of the fields a reader reads.
        r#"{"minutes":1,"exit":0}"#,
        r#"{"kind":"build","minutes":-30,"exit":0}"#,
        r#"{"kind":5,"minutes":1,"exit":0}"#,
        r#"{"kind":"build","minutes":1,"exit":0,"t0":"x"}"#,
        // Numbers no run has: longer than a year, a start before 2000 or after 2200.
        r#"{"kind":"build","minutes":1e308,"exit":0}"#,
        r#"{"kind":"build","minutes":600000,"exit":0}"#,
        r#"{"kind":"build","minutes":1,"exit":0,"t0":-5.0,"t1":55.0}"#,
        r#"{"kind":"build","minutes":1,"exit":0,"t0":1e12,"t1":1e12}"#,
        // Finding (b): a queue's wait bounded as a run's minutes are, and its class a word.
        r#"{"kind":"build","minutes":1,"exit":0,"wait_minutes":1e308}"#,
        r#"{"kind":"build","minutes":1,"exit":0,"wait_minutes":-1}"#,
        r#"{"kind":"build","minutes":1,"exit":0,"class":7}"#,
    ] {
        text.push_str(line);
        text.push('\n');
    }
    std::fs::write(&file, text).unwrap();
    assert_eq!(answers(&p), before);
    let st = p.ok(&["log", "status"]);
    assert!(
        st.contains("3 run(s) whole") && st.contains("15 line(s) that are no run passed over"),
        "{st}"
    );
    let d = p.run(&["doctor", "--only", "data"], None);
    assert!(
        d.stdout.contains("15 lines of the record are no run")
            && d.stdout.contains("note 1")
            && d.stdout.contains("start 1"),
        "{}",
        d.stdout
    );
}
