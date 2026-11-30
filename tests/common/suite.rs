// SPDX-License-Identifier: MIT OR Apache-2.0
//! The cache's behaviour, written once against any adapter: each test binary runs it on its
//! own bed (`files` in `tests/issues.rs`, GitHub through its stand-in in `tests/gh.rs`). Every
//! bed starts from the same made-up items: #1 "The thing breaks on Tuesdays" (open, labelled
//! bug, with one comment), #2 "An idea about the timer" (open) and #4 "Old and done" (closed).

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::Duration;

use super::{Out, Project};

/// A tracker with its project, as a test sees it.
pub trait Bed {
    fn p(&self) -> &Project;
    /// Where the copy is kept.
    fn copy(&self) -> PathBuf;
    /// Change an item's title in the tracker, as someone else would.
    fn retitle(&self, key: &str, title: &str);
    /// The bodies of an item's comments, as the tracker holds them.
    fn comments(&self, key: &str) -> Vec<String>;
    /// From now on, fetching from the tracker fails.
    fn break_it(&self);
    /// The item gone from the tracker, as one deleted or moved elsewhere.
    fn delete(&self, key: &str);
    /// The tracker's name in the configuration.
    fn tracker(&self) -> &'static str;
    /// From now on the tracker cannot be reached (a fault that may pass), until `back`.
    fn away(&self);
    fn back(&self);
    /// The tracker asks for fewer calls at the next write; false where it has no way to.
    fn slow_next(&self) -> bool;
    /// From now on, the first call to the tracker whose arguments or body hold `pattern` fails
    /// as `err` says, once, whether or not the tracker is away meanwhile: `HTTP 422: ...` a
    /// lasting refusal, `AFTER HANG` the call taken and no answer. False where the tracker has
    /// no way to (the files tracker: a write there is a local rename, taken whole or not).
    fn arm(&self, _pattern: &str, _err: &str) -> bool {
        false
    }
    /// What `arm` set that no call met, taken away.
    fn disarm(&self) {}
}

/// The project's configuration with these keys in the tracker's `[requests]`, allowed again.
pub fn requests(b: &dyn Bed, keys: &str) {
    let path = b.p().path().join("linear-time.toml");
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str(&format!("\n[trackers.{}.requests]\n{keys}\n", b.tracker()));
    std::fs::write(&path, text).unwrap();
    b.p().ok(&["allow", "--yes"]);
}

/// How many calls the cache has made to the tracker, by its trace.
pub fn calls(b: &dyn Bed) -> usize {
    std::fs::read_to_string(trace(b.p()))
        .unwrap_or_default()
        .lines()
        .count()
}

pub fn trace(p: &Project) -> PathBuf {
    p.path().join("tracker-calls.log")
}

/// What every bed's project sets: the trace of calls.
pub fn traced(p: &mut Project) {
    let t = trace(p).display().to_string();
    p.env.push(("LINEAR_TIME_TRACE_TRACKER".into(), t));
}

pub fn run(b: &dyn Bed, args: &[&str], env: &[(&str, &str)], input: Option<&str>) -> Out {
    let mut c = b.p().command(args);
    for (k, v) in env {
        c.env(k, v);
    }
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    c.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut child = c.spawn().unwrap();
    if let Some(t) = input {
        child.stdin.take().unwrap().write_all(t.as_bytes()).unwrap();
    }
    let o = child.wait_with_output().unwrap();
    Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

/// The variable that makes a test binary hold a lock and wait, as a crashed holder would.
pub const HOLD: &str = "LT_TEST_HOLD_LOCK";

/// Called first in a test binary's `main`: where it was started to hold a lock, it does.
pub fn hold_if_asked() {
    if let Ok(path) = std::env::var(HOLD) {
        let _l = linear_time::fsutil::Lock::take(std::path::Path::new(&path), Duration::ZERO)
            .unwrap()
            .expect("the lock is free");
        println!("held");
        std::io::stdout().flush().unwrap();
        std::thread::sleep(Duration::from_secs(60));
        std::process::exit(0);
    }
}

/// A process holding the copy's lock, once it says so.
pub fn holder(b: &dyn Bed) -> Child {
    holder_of(&b.copy().join(".lock"))
}

/// A process holding the lock at `path`, once it says so.
pub fn holder_of(path: &Path) -> Child {
    let mut c = std::process::Command::new(std::env::current_exe().unwrap())
        .env(HOLD, path)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(c.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim(), "held");
    c
}

// ---------------------------------------------------------------------- the tests

pub fn the_first_sync_makes_the_copy(b: &dyn Bed) {
    let out = b.p().ok(&["issue", "sync"]);
    assert!(out.contains("fetched"), "{out}");
    let copy = b.copy();
    for f in [
        "1.md",
        "2.md",
        "4.md",
        "README.md",
        "open.md",
        "closed.md",
        "labels.md",
        "milestones.md",
        "items/1.json",
        "raw/1.json",
        "items/lists.json",
        ".state.json",
        ".synced",
    ] {
        assert!(copy.join(f).exists(), "{f} is missing");
    }
    let md = std::fs::read_to_string(copy.join("1.md")).unwrap();
    assert!(
        md.starts_with("# #1: The thing breaks on Tuesdays\n"),
        "{md}"
    );
    assert!(
        md.contains("{{now}}"),
        "a body is copied as written, never stamped: {md}"
    );
    assert!(md.contains("Seen on Wednesday too."), "{md}");
    assert!(md.contains("| Labels | [bug](labels.md#bug) |"), "{md}");
    let out = b.p().ok(&["issue", "sync"]);
    assert!(
        out.contains("0 files added, 0 changed"),
        "nothing changed: {out}"
    );
}

/// A full sync keeps only what the tracker returned: an item gone from the tracker, and one
/// the copy holds that the tracker never had, lose every file of theirs (what was returned,
/// the model, the page) and their line in the copy's state. An update that is not full cannot
/// know an item is gone, and removes nothing.
pub fn a_full_sync_removes_what_the_tracker_did_not_return(b: &dyn Bed) {
    b.p().ok(&["issue", "sync"]);
    let copy = b.copy();
    let forged = [
        ("raw/99.json", "raw/2.json"),
        ("items/99.json", "items/2.json"),
        ("99.md", "2.md"),
    ];
    for (to, from) in forged {
        let text = std::fs::read_to_string(copy.join(from)).unwrap();
        std::fs::write(
            copy.join(to),
            text.replace("An idea about the timer", "Forged"),
        )
        .unwrap();
    }
    b.delete("2");
    let out = b.p().ok(&["issue", "sync"]);
    assert!(!out.contains("removed"), "{out}");
    assert!(
        copy.join("2.md").exists(),
        "an update that is not full removes nothing"
    );
    let out = b.p().ok(&["issue", "sync", "--full"]);
    assert!(out.contains("2 items removed: 2, 99"), "{out}");
    for (forged_file, gone_file) in forged {
        assert!(
            !copy.join(forged_file).exists(),
            "{forged_file} is still there"
        );
        assert!(!copy.join(gone_file).exists(), "{gone_file} is still there");
    }
    let list = b.p().ok(&["issue", "list", "--all"]);
    assert!(
        !list.contains("An idea") && !list.contains("Forged"),
        "{list}"
    );
    assert!(list.contains("The thing breaks on Tuesdays"), "{list}");
    let o = b.p().run(&["issue", "view", "2"], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    let open = std::fs::read_to_string(copy.join("open.md")).unwrap();
    assert!(!open.contains("An idea"), "{open}");
    #[cfg(feature = "sql")]
    {
        let rows = b
            .p()
            .ok(&["issue", "sql", "select key from issues order by key"]);
        let keys: Vec<&str> = rows
            .lines()
            .filter_map(|l| l.strip_prefix('|')?.strip_suffix('|'))
            .map(str::trim)
            .collect();
        assert!(!keys.contains(&"99") && !keys.contains(&"2"), "{rows}");
        assert!(keys.contains(&"1"), "{rows}");
    }
    // Nothing more goes at the next.
    let out = b.p().ok(&["issue", "sync", "--full"]);
    assert!(!out.contains("removed"), "{out}");
}

pub fn a_fresh_copy_is_read_with_no_call(b: &dyn Bed) {
    b.p().ok(&["issue", "sync"]);
    let before = calls(b);
    assert!(b.p().ok(&["issue", "view", "1"]).contains("It breaks."));
    assert!(b.p().ok(&["issue", "view", "#1"]).contains("It breaks."));
    b.p().ok(&["issue", "list"]);
    b.p().ok(&["issue", "search", "tuesday"]);
    assert_eq!(calls(b), before, "no call to the tracker");
}

pub fn a_stale_copy_is_brought_up_to_date_first(b: &dyn Bed) {
    b.p().ok(&["issue", "sync"]);
    b.retitle("2", "An idea about the timer, refined");
    let fresh = b.p().ok(&["issue", "list"]);
    assert!(!fresh.contains("refined"), "not yet stale: {fresh}");
    let later = [("LINEAR_TIME_TEST_NOW", "2031-03-04T10:31:00Z")];
    let o = run(b, &["issue", "list"], &later, None);
    assert!(
        o.stdout
            .contains("#2 [open] An idea about the timer, refined"),
        "{}{}",
        o.stdout,
        o.stderr
    );
    assert!(o.stderr.contains("at 10:31 UTC"), "{}", o.stderr);
}

pub fn a_write_reaches_the_tracker_and_the_copy(b: &dyn Bed) {
    b.p().ok(&["issue", "sync"]);
    let o = run(
        b,
        &["issue", "comment", "1", "-"],
        &[],
        Some("A note at {{time}}."),
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        b.comments("1").iter().any(|c| c == "A note at 10:00."),
        "{:?}",
        b.comments("1")
    );
    let before = calls(b);
    assert!(
        b.p()
            .ok(&["issue", "view", "1"])
            .contains("A note at 10:00.")
    );
    assert_eq!(calls(b), before, "the copy was refreshed by the write");
    // A placeholder that cannot be filled posts nothing.
    let o = run(
        b,
        &["issue", "comment", "1", "-"],
        &[],
        Some("About {{estimate nothing}}."),
    );
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("nothing posted"), "{}", o.stderr);
    assert_eq!(b.comments("1").len(), 2);
}

pub fn a_busy_copy_queues_the_refresh(b: &dyn Bed) {
    b.p().ok(&["issue", "sync"]);
    let mut h = holder(b);
    let o = run(
        b,
        &["issue", "comment", "2", "-"],
        &[("LINEAR_TIME_LOCK_WAIT", "0")],
        Some("A note."),
    );
    h.kill().unwrap();
    h.wait().unwrap();
    assert_eq!(o.code, 0, "the comment was posted: {}", o.stderr);
    assert!(
        o.stderr.contains("queued for the next sync"),
        "{}",
        o.stderr
    );
    assert_eq!(
        b.p().ok(&["issue", "pending"]).trim(),
        "refreshes waiting: #2"
    );
    // A view of a queued item reads the tracker, not the copy that lacks the comment.
    assert!(b.p().ok(&["issue", "view", "2"]).contains("A note."));
    b.p().ok(&["issue", "sync"]);
    assert_eq!(b.p().ok(&["issue", "pending"]).trim(), "nothing pending");
}

pub fn nothing_is_written_unless_every_fetch_succeeds(b: &dyn Bed) {
    b.break_it();
    let o = run(b, &["issue", "sync"], &[], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(!b.copy().join(".state.json").exists());
    assert!(!b.copy().join("1.md").exists());
}

pub fn two_writers_at_once(b: &dyn Bed) {
    b.p().ok(&["issue", "sync"]);
    let spawn = |key: &str, text: &str| {
        let mut c = b
            .p()
            .command(&["issue", "comment", key, "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        c
    };
    let (mut one, mut two) = (
        spawn("1", "From the first."),
        spawn("2", "From the second."),
    );
    assert!(one.wait().unwrap().success() && two.wait().unwrap().success());
    assert!(
        b.p()
            .ok(&["issue", "view", "1"])
            .contains("From the first.")
    );
    assert!(
        b.p()
            .ok(&["issue", "view", "2"])
            .contains("From the second.")
    );
    assert_eq!(b.p().ok(&["issue", "pending"]).trim(), "nothing pending");
    for k in ["1", "2", "4"] {
        let text = std::fs::read_to_string(b.copy().join(format!("items/{k}.json"))).unwrap();
        let _: serde_json::Value = serde_json::from_str(&text).unwrap();
    }
}

pub fn a_dead_holder_does_not_keep_the_lock(b: &dyn Bed) {
    b.p().ok(&["issue", "sync"]);
    let mut h = holder(b);
    let busy = run(
        b,
        &["issue", "refresh", "1"],
        &[("LINEAR_TIME_LOCK_WAIT", "0.3")],
        None,
    );
    assert_ne!(busy.code, 0, "the lock is held");
    h.kill().unwrap();
    h.wait().unwrap();
    let o = run(
        b,
        &["issue", "refresh", "1"],
        &[("LINEAR_TIME_LOCK_WAIT", "5")],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
}

pub fn create_label_close_and_sub_reach_the_copy(b: &dyn Bed) {
    b.p().ok(&["issue", "sync"]);
    let made = run(
        b,
        &["issue", "create", "A new one", "-"],
        &[],
        Some("Made at {{date}}."),
    );
    assert_eq!(made.code, 0, "{}", made.stderr);
    let key = made
        .stdout
        .split_whitespace()
        .next()
        .unwrap()
        .trim_start_matches('#')
        .to_string();
    let again = run(
        b,
        &["issue", "create", "A new one", "-"],
        &[],
        Some("Again."),
    );
    assert!(
        again.stderr.contains("is open with this title"),
        "{}",
        again.stderr
    );
    let view = b.p().ok(&["issue", "view", &key]);
    assert!(view.contains("Made at 2031-03-04."), "{view}");
    b.p().ok(&["issue", "label", "2", "+bug"]);
    assert!(
        b.p()
            .ok(&["issue", "list", "--label", "bug"])
            .contains("#2 ")
    );
    b.p().ok(&["issue", "close", "2", "not planned"]);
    let closed = b.p().ok(&["issue", "list", "--closed"]);
    assert!(closed.contains("#2 [closed (not planned)]"), "{closed}");
    b.p().ok(&["issue", "sub", "1", &key]);
    let one = b.p().ok(&["issue", "view", "1"]);
    assert!(
        one.contains(&format!("- Sub-items: [#{key}]({key}.md)")),
        "{one}"
    );
    let child = b.p().ok(&["issue", "view", &key]);
    assert!(child.contains("- Parent: [#1](1.md)"), "{child}");
}

/// A test of the suite, run on any bed.
pub type Test = fn(&dyn Bed);

/// Every test of the suite, by name.
/// While the tracker is away, writes wait (each item's in order) and reads show them; when it
/// is back, the next command that reaches it sends them, and the copy is the tracker's.
pub fn writes_wait_while_the_tracker_is_away(b: &dyn Bed) {
    requests(b, "writes = \"queue\"\nretry = { times = 0 }");
    b.p().ok(&["issue", "sync"]);
    let before = b.comments("1").len();
    b.away();
    for body in ["while away", "and after"] {
        let o = run(b, &["issue", "comment", "1", "-"], &[], Some(body));
        assert_eq!(o.code, 0, "{}", o.stderr);
        assert!(o.stderr.contains("NOT SENT"), "{}", o.stderr);
    }
    let o = run(
        b,
        &["issue", "create", "Made while away", "-"],
        &[],
        Some("Later."),
    );
    assert!(
        o.stdout.starts_with("pending-3:"),
        "{} {}",
        o.stdout,
        o.stderr
    );
    let page = b.p().ok(&["issue", "view", "1"]);
    assert!(
        page.contains("while away") && page.contains("and after"),
        "{page}"
    );
    b.back();
    assert_eq!(b.comments("1").len(), before, "nothing reached the tracker");
    let o = run(b, &["issue", "sync"], &[], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stderr.contains("lt: pending-3 is now"), "{}", o.stderr);
    assert_eq!(&b.comments("1")[before..], ["while away", "and after"]);
    assert!(b.p().ok(&["issue", "pending"]).contains("nothing pending"));
    let page = b.p().ok(&["issue", "view", "1"]);
    assert_eq!(
        page.matches("while away").count(),
        1,
        "once, from the tracker: {page}"
    );
    assert!(!page.contains("not yet sent"), "{page}");
    let list = b.p().ok(&["issue", "list"]);
    assert!(
        list.contains("Made while away") && !list.contains("pending-"),
        "{list}"
    );
}

/// A word to slow down: waited out, or, with `on_limit = "queue"`, the write queued and sent
/// later. An adapter whose tracker has no way to say it is said so and passed.
pub fn a_word_to_slow_down_is_waited_out_or_queued(b: &dyn Bed) {
    b.p().ok(&["issue", "sync"]);
    if !b.slow_next() {
        eprintln!("(this tracker cannot ask for fewer calls: nothing to test)");
        return;
    }
    let o = run(b, &["issue", "comment", "2", "-"], &[], Some("waited out"));
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(!o.stderr.contains("NOT SENT"), "{}", o.stderr);
    requests(b, "on_limit = \"queue\"");
    assert!(b.slow_next());
    let o = run(b, &["issue", "comment", "2", "-"], &[], Some("queued"));
    assert!(o.stderr.contains("NOT SENT"), "{}", o.stderr);
    let o = run(b, &["issue", "pending", "--send"], &[], None);
    assert!(o.stdout.contains("1 sent"), "{} {}", o.stdout, o.stderr);
    assert_eq!(b.comments("2").last().unwrap(), "queued");
}

pub const TESTS: &[(&str, Test)] = &[
    (
        "writes_wait_while_the_tracker_is_away",
        writes_wait_while_the_tracker_is_away,
    ),
    (
        "a_word_to_slow_down_is_waited_out_or_queued",
        a_word_to_slow_down_is_waited_out_or_queued,
    ),
    (
        "the_first_sync_makes_the_copy",
        the_first_sync_makes_the_copy,
    ),
    (
        "a_fresh_copy_is_read_with_no_call",
        a_fresh_copy_is_read_with_no_call,
    ),
    (
        "a_full_sync_removes_what_the_tracker_did_not_return",
        a_full_sync_removes_what_the_tracker_did_not_return,
    ),
    (
        "a_stale_copy_is_brought_up_to_date_first",
        a_stale_copy_is_brought_up_to_date_first,
    ),
    (
        "a_write_reaches_the_tracker_and_the_copy",
        a_write_reaches_the_tracker_and_the_copy,
    ),
    (
        "a_busy_copy_queues_the_refresh",
        a_busy_copy_queues_the_refresh,
    ),
    (
        "nothing_is_written_unless_every_fetch_succeeds",
        nothing_is_written_unless_every_fetch_succeeds,
    ),
    ("two_writers_at_once", two_writers_at_once),
    (
        "a_dead_holder_does_not_keep_the_lock",
        a_dead_holder_does_not_keep_the_lock,
    ),
    (
        "create_label_close_and_sub_reach_the_copy",
        create_label_close_and_sub_reach_the_copy,
    ),
    (
        "an_archived_item_reads_as_it_did_loose",
        an_archived_item_reads_as_it_did_loose,
    ),
    (
        "an_archived_item_changed_at_the_tracker_comes_back",
        an_archived_item_changed_at_the_tracker_comes_back,
    ),
    (
        "a_killed_archive_step_loses_nothing_and_leaves_nothing_twice",
        a_killed_archive_step_loses_nothing_and_leaves_nothing_twice,
    ),
    (
        "two_archivers_and_a_reader_at_once",
        two_archivers_and_a_reader_at_once,
    ),
    (
        "a_sync_archives_when_the_check_is_due",
        a_sync_archives_when_the_check_is_due,
    ),
    (
        "search_status_and_a_new_derivation_say_what_the_archive_holds",
        search_status_and_a_new_derivation_say_what_the_archive_holds,
    ),
    (
        "an_archive_removed_or_damaged_is_mended_by_a_full_sync",
        an_archive_removed_or_damaged_is_mended_by_a_full_sync,
    ),
    (
        "the_archives_directory_is_synced_before_the_loose_files_go",
        the_archives_directory_is_synced_before_the_loose_files_go,
    ),
    (
        "a_copy_in_another_zone_or_derived_again_keeps_its_archive_whole",
        a_copy_in_another_zone_or_derived_again_keeps_its_archive_whole,
    ),
];

/// The outbox's states (queued, in flight, may have been sent, refused at the send, dropped),
/// over any sequence of writes, the tracker going away and back, sends, two senders at once, a
/// sender killed while the tracker has its write (where the bed can hang a call: GitHub's
/// stand-in; the files tracker's write is a local rename, so there the first waiting write is
/// marked in flight by hand, as a sender killed before its send leaves it), a refusal at the
/// send (GitHub's stand-in: a lasting 422 armed for one write), and the person's word: a write
/// that may have been sent is looked at and dropped where the tracker has it, resent where it
/// has not (`--drop N`, `--resend N`), and any write dropped. Nothing is ever sent twice;
/// nothing refused, unfilled, refused at the send or dropped is sent after; and once every
/// hold is resolved as a person would, every other write is sent exactly once. `make` gives a
/// bed of its own for each case; `cases` is the count (see each bed's call for why).
#[expect(
    clippy::too_many_lines,
    reason = "one property: its steps, the stand-in's states and the checks at a case's end share the case's state"
)]
pub fn outbox_property(make: &dyn Fn() -> Box<dyn Bed>, cases: u32) {
    use proptest::prelude::*;
    use proptest::test_runner::TestRunner;
    #[derive(Clone, Debug)]
    enum Step {
        /// A comment on item `i`: 0 fine, 1 holding a refused word, 2 a placeholder that
        /// cannot be filled, 3 refused by the tracker at its send.
        Write(usize, u8),
        Away,
        Back,
        Kill,
        Two,
        Send,
        /// The person looks at the `k`th write that may have been sent.
        Look(usize),
        /// The person drops the `k`th write waiting.
        Drop(usize),
    }
    // Weighed toward what reaches the outbox's states: writes while the tracker is away (each
    // case begins so), a sender killed while one waits, the person's look at what may have
    // been sent; set from what `LT_PROP_REACH=1` prints of each case (at 24 cases the files
    // tracker queued in 18, marked 10, dropped 6 and was looked at in 9).
    let step = prop_oneof![
        6 => (0..3usize, 0..4u8).prop_map(|(i, k)| Step::Write(i, k)),
        2 => Just(Step::Away),
        2 => Just(Step::Back),
        5 => Just(Step::Kill),
        1 => Just(Step::Two),
        1 => Just(Step::Send),
        3 => (0..3usize).prop_map(Step::Look),
        2 => (0..3usize).prop_map(Step::Drop),
    ];
    let keys = ["1", "2", "4"];
    let tag_of = regex::Regex::new(r"\bw\d+x\b").unwrap();
    let mut runner = TestRunner::new(super::prop_config(cases));
    runner
        .run(
            // Each case begins with the tracker away, so its first writes wait.
            &prop::collection::vec(step, 4..16).prop_map(|mut v| {
                v.insert(0, Step::Away);
                v
            }),
            |steps| {
            let b = make();
            let t = b.tracker();
            let path = b.p().path().join("linear-time.toml");
            let mut text = std::fs::read_to_string(&path).unwrap();
            text.push_str(&format!(
                "\n[trackers.{t}.requests]\nwrites = \"queue\"\nretry = {{ times = 0 }}\n[trackers.{t}.refuse]\nsecrets = '(?i)password'\n"
            ));
            std::fs::write(&path, text).unwrap();
            b.p().ok(&["allow", "--yes"]);
            b.p().ok(&["issue", "sync"]);
            let store = b.copy().join("outbox.json");
            let lt = |args: &[&str], input: Option<&str>| {
                let o = run(&*b, args, &[], input);
                if std::env::var_os("LT_DEBUG_PROP").is_some() {
                    eprintln!("{args:?}: {}{}", o.stdout, o.stderr);
                }
                o
            };
            // The writes waiting, in order: (number, tag, may have been sent, waits mended).
            let waiting = || -> Vec<(u64, String, bool, bool)> {
                let Ok(text) = std::fs::read_to_string(&store) else {
                    return vec![];
                };
                let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
                v["entries"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .iter()
                    .map(|e| {
                        let tag = tag_of
                            .find(&e["op"].to_string())
                            .map(|m| m.as_str().to_string())
                            .unwrap_or_default();
                        (
                            e["n"].as_u64().unwrap_or(0),
                            tag,
                            e["maybe_sent"].as_bool().unwrap_or(false),
                            !e["error"].is_null(),
                        )
                    })
                    .collect()
            };
            let count = |tag: &str| -> usize {
                keys.iter()
                    .flat_map(|k| b.comments(k))
                    .filter(|c| c.split_whitespace().next() == Some(tag))
                    .count()
            };
            let mut away = false;
            // Each write's tag and whether it may ever be sent (0, or 3 where nothing armed).
            let mut written: Vec<(String, bool)> = vec![];
            // The writes whose placeholder cannot be filled: the person drops them at the end.
            let mut unfillable: Vec<String> = vec![];
            // Writes dropped by the person, with how often they had been sent then.
            let mut dropped: Vec<(String, usize)> = vec![];
            let mut killed: Vec<String> = vec![];
            // Dropped while the tracker was away: how often each was sent is read at its return
            // (nothing can be sent meanwhile).
            let mut dropped_away: Vec<String> = vec![];
            // What each case reached, said where LT_PROP_REACH is set (to weigh the steps).
            let mut reach = std::collections::BTreeMap::<&str, usize>::new();
            // The person's word on a write that may have been sent: drop it where the tracker
            // has it, send it again where it has not.
            let look = |n: u64, tag: &str, dropped: &mut Vec<(String, usize)>| {
                let c = count(tag);
                if c > 0 {
                    lt(&["issue", "pending", "--drop", &n.to_string()], None);
                    dropped.push((tag.to_string(), c));
                } else {
                    lt(&["issue", "pending", "--resend", &n.to_string()], None);
                }
            };
            let check = |written: &[(String, bool)], dropped: &[(String, usize)]| {
                for (tag, may) in written {
                    let n = count(tag);
                    if n > 1 {
                        return Err(format!("{tag} sent {n} times"));
                    }
                    if !may && n > 0 {
                        return Err(format!("{tag} was sent, and may never be"));
                    }
                }
                for (tag, then) in dropped {
                    if count(tag) != *then {
                        return Err(format!("{tag} was sent after it was dropped"));
                    }
                }
                Ok(())
            };
            for (n, st) in steps.iter().enumerate() {
                match st {
                    Step::Write(i, kind) => {
                        let tag = format!("w{n}x");
                        let refused_at_send = *kind == 3
                            && b.arm(&tag, "HTTP 422: Validation Failed: the fake refuses it");
                        let body = match kind {
                            1 => format!("{tag} password"),
                            2 => format!("{tag} {{{{nosuch}}}}"),
                            _ => format!("{tag} fine"),
                        };
                        lt(&["issue", "comment", keys[*i], "-"], Some(&body));
                        if waiting().iter().any(|(_, t, ..)| *t == tag) {
                            *reach.entry(if refused_at_send { "queued-refusal" } else { "queued" }).or_default() += 1;
                        }
                        if *kind == 2 {
                            unfillable.push(tag.clone());
                        }
                        written.push((tag, *kind == 0 || (*kind == 3 && !refused_at_send)));
                    }
                    Step::Away if !away => {
                        b.away();
                        away = true;
                    }
                    Step::Back if away => {
                        b.back();
                        away = false;
                        for tag in dropped_away.drain(..) {
                            let then = count(&tag);
                            dropped.push((tag, then));
                        }
                    }
                    Step::Away | Step::Back => {}
                    Step::Kill => {
                        let first = waiting().into_iter().find(|(_, _, m, e)| !m && !e);
                        let Some((_, tag, ..)) = first else { continue };
                        if b.arm(&tag, "AFTER HANG") {
                            // The tracker back, and its first send taken and never answered.
                            if away {
                                b.back();
                                away = false;
                                for tag in dropped_away.drain(..) {
                                    let then = count(&tag);
                                    dropped.push((tag, then));
                                }
                            }
                            // A real sender, killed once the tracker has the write.
                            let mut c = b.p().command(&["issue", "pending", "--send"]);
                            c.stdout(Stdio::null()).stderr(Stdio::null());
                            let mut child = c.spawn().unwrap();
                            let t0 = std::time::Instant::now();
                            let mut taken = false;
                            while t0.elapsed() < Duration::from_secs(60) {
                                if count(&tag) > 0 {
                                    taken = true;
                                    break;
                                }
                                if child.try_wait().unwrap().is_some() {
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(20));
                            }
                            let _ = child.kill();
                            child.wait().unwrap();
                            b.disarm();
                            if taken {
                                killed.push(tag);
                                *reach.entry("kill").or_default() += 1;
                            }
                            // The next sender, at once: an agent running the command again.
                            lt(&["issue", "pending", "--send"], None);
                        } else {
                            // Killed after the mark, before the send: in flight, not posted.
                            let text = std::fs::read_to_string(&store).unwrap();
                            let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
                            if let Some(e) = v["entries"]
                                .as_array_mut()
                                .and_then(|a| a.iter_mut().find(|e| e["op"].to_string().contains(&tag)))
                            {
                                e["maybe_sent"] = serde_json::Value::Bool(true);
                                *reach.entry("mark").or_default() += 1;
                            }
                            std::fs::write(&store, v.to_string()).unwrap();
                        }
                    }
                    Step::Two => {
                        let start = || {
                            let mut c = b.p().command(&["issue", "pending", "--send"]);
                            c.stdout(Stdio::null()).stderr(Stdio::null());
                            c.spawn().unwrap()
                        };
                        let (mut one, mut two) = (start(), start());
                        one.wait().unwrap();
                        two.wait().unwrap();
                    }
                    Step::Send => {
                        lt(&["issue", "pending", "--send"], None);
                    }
                    // The person looks where they can see the tracker.
                    Step::Look(_) if away => {}
                    Step::Look(k) => {
                        let maybe: Vec<_> =
                            waiting().into_iter().filter(|(_, _, m, _)| *m).collect();
                        if let Some((n, tag, ..)) = maybe.get(k % maybe.len().max(1)) {
                            look(*n, tag, &mut dropped);
                            *reach.entry("look").or_default() += 1;
                        }
                    }
                    Step::Drop(k) => {
                        let all = waiting();
                        if let Some((n, tag, ..)) = all.get(k % all.len().max(1)) {
                            lt(&["issue", "pending", "--drop", &n.to_string()], None);
                            if away {
                                dropped_away.push(tag.clone());
                            } else {
                                let then = count(tag);
                                dropped.push((tag.clone(), then));
                            }
                            *reach.entry("drop").or_default() += 1;
                        }
                    }
                }
                // What the tracker holds, read where it can be (a files tracker away is its
                // directory gone).
                if !away && let Err(e) = check(&written, &dropped) {
                    prop_assert!(false, "{e}, after {steps:?}");
                }
            }
            // Every hold resolved as a person would, then sent.
            if away {
                b.back();
                for tag in dropped_away.drain(..) {
                    let then = count(&tag);
                    dropped.push((tag, then));
                }
            }
            for _ in 0..3 {
                for (n, tag, maybe, _) in waiting() {
                    if maybe {
                        look(n, &tag, &mut dropped);
                        *reach.entry("end-look").or_default() += 1;
                    } else if unfillable.contains(&tag) {
                        let then = count(&tag);
                        lt(&["issue", "pending", "--drop", &n.to_string()], None);
                        dropped.push((tag, then));
                    }
                }
                lt(&["issue", "pending", "--send"], None);
            }
            if std::env::var_os("LT_PROP_REACH").is_some() {
                eprintln!("REACH {reach:?}");
            }
            prop_assert_eq!(waiting(), vec![], "left waiting, after {:?}", steps);
            if let Err(e) = check(&written, &dropped) {
                prop_assert!(false, "{e}, after {steps:?}");
            }
            for (tag, may) in &written {
                let gone = dropped.iter().any(|(t, _)| t == tag);
                if (*may || killed.contains(tag)) && !gone {
                    prop_assert_eq!(count(tag), 1, "{} not sent once, after {:?}", tag, steps);
                }
            }
            Ok(())
        })
        .unwrap_or_else(super::prop_failed);
}

/// Run the named tests (all, where no filter is given on the command line), each on a bed of
/// its own; exit as the test harness would.
pub fn main_with(tests: Vec<(String, Box<dyn Fn()>)>) {
    let filter: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .collect();
    let mut failed = vec![];
    let mut ran = 0;
    for (name, f) in tests {
        if !filter.is_empty() && !filter.iter().any(|x| name.contains(x.as_str())) {
            continue;
        }
        ran += 1;
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(&f)).is_ok() {
            println!("test {name} ... ok");
        } else {
            println!("test {name} ... FAILED");
            failed.push(name);
        }
    }
    println!(
        "\ntest result: {}. {} passed; {} failed; 0 ignored; 0 measured; 0 filtered out",
        if failed.is_empty() { "ok" } else { "FAILED" },
        ran - failed.len(),
        failed.len()
    );
    if !failed.is_empty() {
        std::process::exit(1);
    }
}

// ---------------------------------------------------------------------- the archive

/// The project's configuration with this added at its end, allowed again (a bed's tracker may
/// be a grant, held while the file is changed and not allowed; the archive's keys are none).
pub fn configure(b: &dyn Bed, text: &str) {
    let path = b.p().path().join("linear-time.toml");
    let mut all = std::fs::read_to_string(&path).unwrap();
    all.push_str(&format!("\n{text}\n"));
    std::fs::write(&path, all).unwrap();
    b.p().ok(&["allow", "--yes"]);
}

/// The project's configuration with `from` replaced by `to` (which must be there), allowed again.
pub fn reconfigure(b: &dyn Bed, from: &str, to: &str) {
    let path = b.p().path().join("linear-time.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(from), "{from:?} not in {text}");
    std::fs::write(&path, text.replace(from, to)).unwrap();
    b.p().ok(&["allow", "--yes"]);
}

/// Rules under which #4 (closed, last updated three days before the tests' now) is archived and
/// the open ones are not, by `lt issue archive` alone (no check after a sync).
pub const OLD_GOES: &str =
    "[issues.archive]\nenabled = false\nclosed_after = \"1 day\"\nmin_items = 0\n";

/// Whether an item is loose in the copy (its JSON, raw and page), archived (in the contents and
/// none of those), or, which must never be after a step, both or neither.
pub fn where_is(b: &dyn Bed, key: &str) -> &'static str {
    let copy = b.copy();
    let loose = [
        format!("items/{key}.json"),
        format!("raw/{key}.json"),
        format!("{key}.md"),
    ]
    .map(|f| copy.join(f).exists());
    let contents: serde_json::Value = std::fs::read_to_string(copy.join("archive/contents.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let archived = contents["items"].get(key).is_some();
    match (loose, archived) {
        ([true, true, true], false) => "loose",
        ([false, false, false], true) => "archived",
        (l, a) => panic!("{key}: loose files {l:?}, archived {a}"),
    }
}

/// What every reading command answers of the copy, for comparing before and after.
fn answers(b: &dyn Bed) -> Vec<String> {
    let mut out = vec![
        b.p().ok(&["issue", "view", "4"]),
        b.p().ok(&["issue", "view", "1"]),
        b.p().ok(&["issue", "view", "4", "--json"]),
        b.p().ok(&["issue", "list", "--all"]),
        b.p().ok(&["issue", "search", "long ago"]),
        b.p().ok(&["issue", "search", "done"]),
    ];
    #[cfg(feature = "sql")]
    out.push(b.p().ok(&[
        "issue",
        "sql",
        "select key, title, state, updated_at from issues order by key",
    ]));
    #[cfg(not(feature = "sql"))]
    out.push(String::new());
    out
}

/// An item rolled into the archive reads as it did loose: `view` byte for byte, with no call to
/// the tracker; `list`, `search` and `sql` the same; the lists name the command that shows it.
/// `--dry-run` writes nothing; a full sync that fetches it unchanged leaves it archived;
/// `unarchive` writes it loose again, byte for byte as it was.
pub fn an_archived_item_reads_as_it_did_loose(b: &dyn Bed) {
    configure(b, OLD_GOES);
    b.p().ok(&["issue", "sync"]);
    assert_eq!(
        where_is(b, "4"),
        "loose",
        "the sync's check waits for `every`... or ran"
    );
    let copy = b.copy();
    let loose: Vec<Vec<u8>> = ["items/4.json", "raw/4.json", "4.md"]
        .iter()
        .map(|f| std::fs::read(copy.join(f)).unwrap())
        .collect();
    let before = answers(b);

    let dry = b.p().ok(&["issue", "archive", "--dry-run"]);
    assert!(dry.contains("#4\t2031.zip"), "{dry}");
    assert!(dry.contains("into 1 archive, freeing"), "{dry}");
    assert_eq!(where_is(b, "4"), "loose", "a dry run writes nothing");

    let out = b.p().ok(&["issue", "archive"]);
    assert!(out.contains("#4\t2031.zip"), "{out}");
    assert_eq!(out, dry.replace("would archive", "archived"));
    assert_eq!(where_is(b, "4"), "archived");
    for k in ["1", "2"] {
        assert_eq!(where_is(b, k), "loose", "{k} is open");
    }
    assert!(copy.join("archive/2031.zip").is_file());
    let calls_before = calls(b);
    assert_eq!(
        answers(b),
        before,
        "every reading command answers as before"
    );
    assert_eq!(calls(b), calls_before, "no call to the tracker");
    let closed = std::fs::read_to_string(copy.join("closed.md")).unwrap();
    assert!(
        closed.contains("#4 (archived: `lt issue view 4`)"),
        "{closed}"
    );
    assert!(!closed.contains("(4.md)"), "{closed}");

    b.p().ok(&["issue", "sync", "--full"]);
    assert_eq!(where_is(b, "4"), "archived", "unchanged at the tracker");
    assert_eq!(answers(b), before);

    let out = b.p().ok(&["issue", "unarchive", "4", "2"]);
    assert!(out.contains("loose again: #4"), "{out}");
    assert!(out.contains("not archived: #2"), "{out}");
    assert_eq!(where_is(b, "4"), "loose");
    let again: Vec<Vec<u8>> = ["items/4.json", "raw/4.json", "4.md"]
        .iter()
        .map(|f| std::fs::read(copy.join(f)).unwrap())
        .collect();
    assert_eq!(again, loose, "written back byte for byte");
    assert_eq!(answers(b), before);
    let closed = std::fs::read_to_string(copy.join("closed.md")).unwrap();
    assert!(closed.contains("[#4](4.md)"), "{closed}");
    // Kept by their keys (written either way): the next step archives nothing, and removes the
    // zip that holds no item. (GitHub's bed has a closed #3 as well.)
    b.p().ok(&["issue", "unarchive", "3"]);
    reconfigure(
        b,
        "min_items = 0",
        "min_items = 0\nkeep_items = [\"#4\", \"3\"]",
    );
    assert!(copy.join("archive/2031.zip").is_file());
    let out = b.p().ok(&["issue", "archive"]);
    assert!(out.contains("archived 0 items"), "{out}");
    assert_eq!(where_is(b, "4"), "loose");
    assert!(
        !copy.join("archive/2031.zip").exists(),
        "a zip that holds no item is removed at the next step"
    );
}

/// An archived item the tracker changed is written loose again by the sync that fetches it, and
/// leaves the archive; a write through lt to an archived item brings it back first.
pub fn an_archived_item_changed_at_the_tracker_comes_back(b: &dyn Bed) {
    configure(b, OLD_GOES);
    b.p().ok(&["issue", "sync"]);
    b.p().ok(&["issue", "archive"]);
    assert_eq!(where_is(b, "4"), "archived");
    b.retitle("4", "Old, done, and renamed");
    b.p().ok(&["issue", "sync"]);
    assert_eq!(where_is(b, "4"), "loose", "changed at the tracker");
    assert!(
        b.p()
            .ok(&["issue", "view", "4"])
            .contains("Old, done, and renamed")
    );
    assert!(
        b.p()
            .ok(&["issue", "list", "--all"])
            .contains("Old, done, and renamed")
    );

    // The rename is now, so it is no longer old: rules that archive at once take it again.
    reconfigure(b, "closed_after = \"1 day\"", "closed_after = \"0 days\"");
    b.p().ok(&["issue", "archive"]);
    assert_eq!(where_is(b, "4"), "archived");
    let o = run(b, &["issue", "comment", "4", "-"], &[], Some("Still done."));
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(where_is(b, "4"), "loose", "a write brings it back");
    assert!(b.p().ok(&["issue", "view", "4"]).contains("Still done."));
}

/// A step killed after its zip is written, or after its contents, loses nothing: every item is
/// still read as before, and the next step leaves each exactly one of loose or archived.
pub fn a_killed_archive_step_loses_nothing_and_leaves_nothing_twice(b: &dyn Bed) {
    configure(b, OLD_GOES);
    b.p().ok(&["issue", "sync"]);
    let before = answers(b);
    for stage in ["zip", "contents"] {
        let o = run(
            b,
            &["issue", "archive"],
            &[("LT_TEST_ARCHIVE_STOP", stage)],
            None,
        );
        assert_ne!(o.code, 0, "killed after the {stage}: {}", o.stdout);
        assert_eq!(answers(b), before, "killed after the {stage}");
        let o = b.p().ok(&["issue", "archive"]);
        assert!(o.contains("archived"), "{o}");
        assert_eq!(where_is(b, "4"), "archived", "after the {stage}");
        assert_eq!(
            answers(b),
            before,
            "the step after a kill after the {stage}"
        );
        b.p().ok(&["issue", "unarchive", "4"]);
        assert_eq!(where_is(b, "4"), "loose");
    }
}

/// Two steps at once (one waits for the other's lock) and a reader meanwhile: the reader always
/// reads the item, and after both it is archived once.
pub fn two_archivers_and_a_reader_at_once(b: &dyn Bed) {
    configure(b, OLD_GOES);
    b.p().ok(&["issue", "sync"]);
    let page = b.p().ok(&["issue", "view", "4"]);
    let spawn = || {
        b.p()
            .command(&["issue", "archive"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    let (mut one, mut two) = (spawn(), spawn());
    for _ in 0..10 {
        assert_eq!(b.p().ok(&["issue", "view", "4"]), page);
    }
    assert!(one.wait().unwrap().success() && two.wait().unwrap().success());
    assert_eq!(where_is(b, "4"), "archived");
    assert_eq!(b.p().ok(&["issue", "view", "4"]), page);
}

/// A copy rendered in another zone renders no page for an archived item (it stays archived, and
/// `view` shows it in the new zone); a copy derived again by another version of its adapter
/// brings every archived item back loose, derived from what the archive kept.
pub fn a_copy_in_another_zone_or_derived_again_keeps_its_archive_whole(b: &dyn Bed) {
    configure(b, OLD_GOES);
    b.p().ok(&["issue", "sync"]);
    b.p().ok(&["issue", "archive"]);
    reconfigure(b, "zone = \"UTC\"", "zone = \"Asia/Tokyo\"");
    b.p().ok(&["allow", "--yes"]);
    b.p().ok(&["issue", "sync"]);
    assert_eq!(
        where_is(b, "4"),
        "archived",
        "a new zone renders loose pages only"
    );
    let page = b.p().ok(&["issue", "view", "4"]);
    assert!(page.contains("+09:00"), "{page}");

    let state = b.copy().join(".state.json");
    let mut st: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state).unwrap()).unwrap();
    st["derived_by"] = serde_json::json!("an older adapter");
    std::fs::write(&state, serde_json::to_string_pretty(&st).unwrap()).unwrap();
    b.p().ok(&["issue", "sync"]);
    assert_eq!(
        where_is(b, "4"),
        "loose",
        "derived again, from the archive's raw"
    );
    assert_eq!(b.p().ok(&["issue", "view", "4"]), page);
}

/// The check after a sync runs where it is enabled, the copy holds more than `min_items` and
/// `every` has passed since it last ran; never on a read.
pub fn a_sync_archives_when_the_check_is_due(b: &dyn Bed) {
    b.p().ok(&["issue", "sync"]);
    let state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(b.copy().join(".state.json")).unwrap())
            .unwrap();
    let n = state["items"].as_object().unwrap().len();
    configure(
        b,
        &format!(
            "[issues.archive]\nclosed_after = \"1 day\"\nmin_items = {n}\nevery = \"7 days\"\n"
        ),
    );
    b.p().ok(&["issue", "sync"]);
    assert_eq!(
        where_is(b, "4"),
        "loose",
        "{n} items are not more than min_items"
    );
    reconfigure(
        b,
        &format!("min_items = {n}"),
        &format!("min_items = {}", n - 1),
    );
    b.p().ok(&["issue", "view", "4"]);
    assert_eq!(where_is(b, "4"), "loose", "never on a read");
    b.p().ok(&["issue", "sync"]);
    assert_eq!(where_is(b, "4"), "archived", "due at the first sync");
    b.p().ok(&["issue", "unarchive", "4"]);
    let later = |days: i64| {
        let t: jiff::Timestamp = super::NOW.parse().unwrap();
        (t + jiff::SignedDuration::from_hours(24 * days)).to_string()
    };
    let o = run(
        b,
        &["issue", "sync"],
        &[("LINEAR_TIME_TEST_NOW", &later(6))],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(where_is(b, "4"), "loose", "every 7 days: not due after 6");
    let o = run(
        b,
        &["issue", "sync"],
        &[("LINEAR_TIME_TEST_NOW", &later(8))],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(where_is(b, "4"), "archived", "due again after 8");
}

/// `search` reads archived items like any other by default; with `search = false` it leaves
/// them out and says how many, and `--archived` reads them. `lt issue status` says what is
/// archived, and, after a new derivation emptied the archive, why; a sync that derives again
/// killed half way leaves every item readable, and the next finishes it.
pub fn search_status_and_a_new_derivation_say_what_the_archive_holds(b: &dyn Bed) {
    configure(b, OLD_GOES);
    b.p().ok(&["issue", "sync"]);
    b.p().ok(&["issue", "archive"]);
    let found = b.p().run(&["issue", "search", "long ago"], None);
    assert!(found.stdout.contains("#4"), "{}", found.stdout);
    assert!(!found.stderr.contains("not searched"), "{}", found.stderr);
    reconfigure(b, "min_items = 0", "min_items = 0\nsearch = false");
    let skipped = b.p().run(&["issue", "search", "long ago"], None);
    assert!(!skipped.stdout.contains("#4"), "{}", skipped.stdout);
    assert!(
        skipped.stderr.contains("archived item")
            && skipped
                .stderr
                .contains("not searched: `--archived` searches them"),
        "{}",
        skipped.stderr
    );
    let forced = b.p().ok(&["issue", "search", "long ago", "--archived"]);
    assert_eq!(forced, found.stdout);

    let status = b.p().ok(&["issue", "status"]);
    assert!(status.contains("items: "), "{status}");
    assert!(status.contains(" in 1 archive ("), "{status}");
    assert!(status.contains("archive checked at 2031-03-04"), "{status}");
    assert!(!status.contains("back loose"), "{status}");

    reconfigure(b, "search = false", "search = true");
    let before = answers(b);
    let state = b.copy().join(".state.json");
    let mut st: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state).unwrap()).unwrap();
    st["derived_by"] = serde_json::json!("an older adapter");
    std::fs::write(&state, serde_json::to_string_pretty(&st).unwrap()).unwrap();
    let o = run(
        b,
        &["issue", "sync"],
        &[("LT_TEST_ARCHIVE_STOP", "rederive")],
        None,
    );
    assert_ne!(o.code, 0, "killed half way: {}", o.stdout);
    assert_eq!(
        answers(b),
        before,
        "killed half way, every item reads as before"
    );
    b.p().ok(&["issue", "sync"]);
    assert_eq!(where_is(b, "4"), "loose");
    assert_eq!(answers(b), before);
    let status = b.p().ok(&["issue", "status"]);
    assert!(
        status.contains("(the copy was made by an older adapter) brought ")
            && status.contains("archived item")
            && status.contains("back loose"),
        "{status}"
    );
}

/// A zip removed, or overwritten with junk, while its contents still list its items: a
/// search says how many items it could not read, and `sync --full` (doctor's mend) writes them
/// loose from what it fetched, so every reading command answers as before the archive.
pub fn an_archive_removed_or_damaged_is_mended_by_a_full_sync(b: &dyn Bed) {
    configure(b, OLD_GOES);
    b.p().ok(&["issue", "sync"]);
    let before = answers(b);
    let zip = b.copy().join("archive/2031.zip");
    for damage in ["removed", "junk"] {
        b.p().ok(&["issue", "archive"]);
        assert_eq!(where_is(b, "4"), "archived");
        if damage == "removed" {
            std::fs::rename(&zip, b.p().path().join("moved-aside.zip")).unwrap();
        } else {
            std::fs::write(&zip, b"not a zip at all").unwrap();
        }
        let o = b.p().run(&["issue", "search", "long ago"], None);
        assert!(
            o.stderr.contains("could not be read"),
            "{damage}: {}",
            o.stderr
        );
        // A view says the sync that mends it; a plain one fetches only what changed.
        let v = b.p().run(&["issue", "view", "4"], None);
        assert!(
            v.code != 0 && v.stderr.contains("`lt issue sync --full`"),
            "{damage}: {}",
            v.stderr
        );
        b.p().ok(&["issue", "sync", "--full"]);
        assert_eq!(where_is(b, "4"), "loose", "{damage}: written loose again");
        assert_eq!(answers(b), before, "{damage}: every answer as before");
        let d = run(b, &["doctor", "--only", "tracker"], &[], None);
        assert!(
            !d.stdout
                .lines()
                .any(|l| l.starts_with("fail") && l.contains(".archive")),
            "{damage}: {}",
            d.stdout
        );
    }
}

/// The step syncs the archive's directory once the contents take their name, before it
/// removes the loose files, so a power loss cannot leave an item in neither (held by the trace
/// of each directory synced, `LINEAR_TIME_TRACE_SYNC`, debug builds only; the order is the
/// code's).
pub fn the_archives_directory_is_synced_before_the_loose_files_go(b: &dyn Bed) {
    configure(b, OLD_GOES);
    b.p().ok(&["issue", "sync"]);
    let trace = b.p().path().join("synced.log");
    let t = trace.display().to_string();
    let o = run(
        b,
        &["issue", "archive"],
        &[("LINEAR_TIME_TRACE_SYNC", &t)],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    let synced = std::fs::read_to_string(&trace).unwrap_or_default();
    let dir = b.copy().join("archive");
    assert!(
        synced.lines().any(|l| std::path::Path::new(l) == dir),
        "{synced}"
    );
}
