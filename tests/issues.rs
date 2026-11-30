// SPDX-License-Identifier: MIT OR Apache-2.0
//! The cache on the `files` tracker: the suite every adapter runs, and what is the files
//! tracker's own (its format, a hand edit, keys that are no numbers, a tracker that refuses
//! writes), and choosing among several trackers. Its `main` runs them (`harness = false`), so
//! the binary can also be started to hold a lock as a crashed writer would.

mod common;

use std::path::{Path, PathBuf};

use common::Project;
use common::suite::{self, Bed};
use linear_time::issues::tracker::Tracker;

const CONFIG: &str = "[time]\nzone = \"UTC\"\n[trackers.notes]\nkind = \"files\"\ndir = \"tracker\"\nauthor = \"someone\"\nstale_minutes = 30\n";

struct Files {
    p: Project,
}

impl Files {
    fn new(extra: &str) -> Files {
        let mut p = Project::new(Some(&format!("{CONFIG}{extra}")));
        suite::traced(&mut p);
        p.write(
            "tracker/1.md",
            "+++\ntitle = \"The thing breaks on Tuesdays\"\nstate = \"open\"\nlabels = [\"bug\"]\nauthor = \"someone\"\ncreated = \"2031-03-03T08:00:00Z\"\nupdated = \"2031-03-03T08:30:00Z\"\n+++\nIt breaks.\n\nSee #2 and {{now}}.\n\n+++ comment\nauthor = \"someone\"\ncreated = \"2031-03-03T08:30:00Z\"\n+++\nSeen on Wednesday too.\n",
        );
        p.write(
            "tracker/2.md",
            "+++\ntitle = \"An idea about the timer\"\nstate = \"open\"\nupdated = \"2031-03-03T09:00:00Z\"\n+++\nWhat if it knew `#1`?\n",
        );
        p.write(
            "tracker/4.md",
            "+++\ntitle = \"Old and done\"\nstate = \"closed\"\nreason = \"completed\"\nupdated = \"2031-03-01T09:00:00Z\"\n+++\nClosed long ago.\n",
        );
        Files { p }
    }

    fn file(&self, key: &str) -> String {
        self.p.read(&format!("tracker/{key}.md"))
    }
}

impl Bed for Files {
    fn p(&self) -> &Project {
        &self.p
    }

    fn copy(&self) -> PathBuf {
        self.p.copy_dir("notes")
    }

    fn retitle(&self, key: &str, title: &str) {
        let text = self.file(key);
        // Wherever the front matter has it: the tracker writes an item lt sent back in its own
        // order.
        let Some((head, _)) = text
            .strip_prefix("+++\n")
            .and_then(|t| t.split_once("\n+++\n"))
        else {
            panic!("no front matter: {text}")
        };
        let first = head
            .lines()
            .find(|l| l.starts_with("title = "))
            .unwrap_or_else(|| panic!("no title: {text}"))
            .to_string();
        // A later modification time than the copy's, whatever the file system's resolution.
        std::thread::sleep(std::time::Duration::from_millis(20));
        self.p.write(
            &format!("tracker/{key}.md"),
            &text.replacen(&first, &format!("title = {title:?}"), 1),
        );
    }

    fn comments(&self, key: &str) -> Vec<String> {
        let text = self.file(key);
        text.split("\n+++ comment\n")
            .skip(1)
            .map(|c| c.split_once("+++\n").unwrap().1.trim().to_string())
            .collect()
    }

    /// An item that cannot be read at all (a directory where its file should be): the
    /// tracker's own fault, unlike one whose text does not parse, which is passed over.
    fn break_it(&self) {
        std::fs::create_dir_all(self.p.path().join("tracker/9.md")).unwrap();
    }

    fn delete(&self, key: &str) {
        std::fs::remove_file(self.p.path().join(format!("tracker/{key}.md"))).unwrap();
    }

    fn tracker(&self) -> &'static str {
        "notes"
    }

    /// Its directory gone, as a drive not mounted.
    fn away(&self) {
        std::fs::rename(
            self.p.path().join("tracker"),
            self.p.path().join("tracker.away"),
        )
        .unwrap();
    }

    fn back(&self) {
        std::fs::rename(
            self.p.path().join("tracker.away"),
            self.p.path().join("tracker"),
        )
        .unwrap();
    }

    fn slow_next(&self) -> bool {
        false
    }
}

fn a_write_is_kept_in_the_files_format() {
    let b = Files::new("");
    b.p.ok(&["issue", "sync"]);
    let o = suite::run(&b, &["issue", "comment", "2", "-"], &[], Some("Noted."));
    assert_eq!(o.code, 0, "{}", o.stderr);
    let text = b.file("2");
    assert!(
        text.contains("updated = \"2031-03-04T10:00:00Z\"")
            && text.contains("\n+++ comment\nauthor = \"someone\"\ncreated = \"2031-03-04T10:00:00Z\"\n+++\nNoted.\n"),
        "{text}"
    );
}

/// An archive is read only as the copy of the tracker it was made for: the project pointed at
/// another tracker, the copy is made again and the old archive goes with it, so the other
/// tracker's #4 is shown and never the archived one (a planted or left archive is the
/// first thing to try against anything read back).
fn an_archive_made_for_another_tracker_is_never_read() {
    let b = Files::new(suite::OLD_GOES);
    b.p.ok(&["issue", "sync"]);
    b.p.ok(&["issue", "archive"]);
    assert_eq!(suite::where_is(&b, "4"), "archived");
    for k in ["1", "2", "4"] {
        let text = b
            .file(k)
            .replace("Old and done", "The other tracker's four");
        b.p.write(&format!("elsewhere/{k}.md"), &text);
    }
    suite::reconfigure(&b, "dir = \"tracker\"", "dir = \"elsewhere\"");
    let page = b.p.ok(&["issue", "view", "4"]);
    assert!(page.contains("The other tracker's four"), "{page}");
    let list = b.p.ok(&["issue", "list", "--all"]);
    assert!(!list.contains("Old and done"), "{list}");
    assert!(
        !b.copy().join("archive/2031.zip").exists()
            && !b.copy().join("archive/contents.json").exists(),
        "the other tracker's archive is gone with its copy"
    );
}

/// The archive's property: for any items (open or closed, of any age, labelled to be kept or
/// not, one keyed by a name and not a number in some cases), any rules (the check after a sync
/// on in some) and any steps (archive, a step killed after its zip or its contents, an item
/// changed at the tracker, a comment written to one, unarchive, sync, full sync, the archive's
/// zips removed or overwritten with junk and then mended by a full sync, a change of the
/// adapter's derivation with a sync killed half way), every reading command, `lt issue status`'s
/// count of items among them, answers as it does in a twin project that never archives, after
/// every step; and after each archive step every item is exactly one of loose or archived.
#[expect(
    clippy::too_many_lines,
    reason = "one test: its steps and the checks after each share its state"
)]
fn the_archive_never_changes_an_answer() {
    use proptest::prelude::*;
    use proptest::test_runner::TestRunner;
    #[derive(Debug, Clone)]
    enum Step {
        Archive,
        Kill(&'static str),
        Retitle(usize),
        Write(usize),
        Unarchive(usize),
        Sync,
        Full,
        Damage(bool),
        Rederive,
    }
    let step = prop_oneof![
        3 => Just(Step::Archive),
        2 => prop::sample::select(vec!["zip", "contents"]).prop_map(Step::Kill),
        2 => (0..6usize).prop_map(Step::Retitle),
        1 => (0..6usize).prop_map(Step::Write),
        1 => (0..6usize).prop_map(Step::Unarchive),
        1 => Just(Step::Sync),
        1 => Just(Step::Full),
        1 => any::<bool>().prop_map(Step::Damage),
        1 => Just(Step::Rederive),
    ];
    let item = (any::<bool>(), 0..6u32, any::<bool>());
    let rules = (
        0..4u32,
        prop::option::of(0..4u32),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    );
    let case = (
        prop::collection::vec(item, 2..6),
        rules,
        any::<bool>(),
        prop::collection::vec(step, 1..7),
    );
    let mut runner = TestRunner::new(common::prop_config(12));
    runner
        .run(&case, |(items, (closed, open, keep, month, after_sync), named, steps)| {
            let mut rules = format!(
                "[issues.archive]\nenabled = {after_sync}\nmin_items = 0\nclosed_after = \"{closed} days\"\ngroup = \"{}\"\n",
                if month { "month" } else { "year" }
            );
            if let Some(o) = open {
                rules.push_str(&format!("open_after = \"{o} days\"\n"));
            }
            if keep {
                rules.push_str("keep_labels = [\"keep\"]\n");
            }
            let (a, twin) = (Files::new(&rules), Files::new(""));
            let now: jiff::Timestamp = common::NOW.parse().unwrap();
            let keys: Vec<String> = (1..=items.len())
                .map(|i| if named && i == 1 { "note-a".to_string() } else { i.to_string() })
                .collect();
            for b in [&a, &twin] {
                for k in ["1", "2", "4"] {
                    std::fs::remove_file(b.p.path().join(format!("tracker/{k}.md"))).unwrap();
                }
                for (k, (is_closed, age, labelled)) in keys.iter().zip(&items) {
                    let updated = now - jiff::SignedDuration::from_hours(24 * i64::from(*age) + 1);
                    b.p.write(
                        &format!("tracker/{k}.md"),
                        &format!(
                            "+++\ntitle = \"Item {k}\"\nstate = \"{}\"\nlabels = [{}]\nupdated = \"{updated}\"\n+++\nBody of {k}.\n",
                            if *is_closed { "closed" } else { "open" },
                            if *labelled { "\"keep\"" } else { "" },
                        ),
                    );
                }
                b.p.ok(&["issue", "sync"]);
            }
            let n = keys.len();
            let answers = |b: &Files| {
                let mut out: Vec<String> = keys
                    .iter()
                    .map(|k| b.p.ok(&["issue", "view", k]))
                    .collect();
                out.push(b.p.ok(&["issue", "list", "--all"]));
                out.push(b.p.ok(&["issue", "search", "body"]));
                #[cfg(feature = "sql")]
                out.push(b.p.ok(&["issue", "sql", "select key, title, state from issues order by key"]));
                // Of the status, what holds whether or not anything is archived.
                out.extend(b.p.ok(&["issue", "status"]).lines().filter_map(|l| {
                    if let Some(rest) = l.strip_prefix("items: ") {
                        return Some(rest.split(' ').next().unwrap_or("").to_string());
                    }
                    l.starts_with("writes waiting").then(|| l.to_string())
                }));
                // Each project's own directory is named in what it prints: the same as the twin's.
                let own = b.p.path().display().to_string();
                out.iter().map(|t| t.replace(&own, "PROJECT")).collect::<Vec<_>>()
            };
            let derived_again = |b: &Files| {
                let state = b.copy().join(".state.json");
                let mut st: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(&state).unwrap()).unwrap();
                st["derived_by"] = serde_json::json!("an older adapter");
                std::fs::write(&state, serde_json::to_string_pretty(&st).unwrap()).unwrap();
            };
            for s in &steps {
                match s {
                    Step::Archive => {
                        a.p.ok(&["issue", "archive"]);
                        for k in &keys {
                            suite::where_is(&a, k);
                        }
                    }
                    Step::Kill(stage) => {
                        suite::run(&a, &["issue", "archive"], &[("LT_TEST_ARCHIVE_STOP", stage)], None);
                    }
                    Step::Retitle(i) => {
                        let k = &keys[i % n];
                        for b in [&a, &twin] {
                            b.retitle(k, &format!("Item {k}, renamed"));
                            b.p.ok(&["issue", "sync"]);
                        }
                    }
                    Step::Write(i) => {
                        for b in [&a, &twin] {
                            let o = suite::run(b, &["issue", "comment", &keys[i % n], "-"], &[], Some("Noted."));
                            prop_assert_eq!(o.code, 0, "{}", o.stderr);
                        }
                    }
                    Step::Unarchive(i) => {
                        a.p.ok(&["issue", "unarchive", &keys[i % n]]);
                    }
                    Step::Sync | Step::Full => {
                        let args: &[&str] = if matches!(s, Step::Full) {
                            &["issue", "sync", "--full"]
                        } else {
                            &["issue", "sync"]
                        };
                        a.p.ok(args);
                        twin.p.ok(args);
                    }
                    Step::Damage(remove) => {
                        let dir = a.copy().join("archive");
                        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                            let path = e.path();
                            if path.extension().is_some_and(|x| x == "zip") {
                                if *remove {
                                    let aside = a.p.path().join(format!("aside-{}", e.file_name().to_string_lossy()));
                                    std::fs::rename(&path, aside).unwrap();
                                } else {
                                    std::fs::write(&path, b"junk").unwrap();
                                }
                            }
                        }
                        // doctor's mend, in both.
                        a.p.ok(&["issue", "sync", "--full"]);
                        twin.p.ok(&["issue", "sync", "--full"]);
                    }
                    Step::Rederive => {
                        derived_again(&a);
                        derived_again(&twin);
                        suite::run(&a, &["issue", "sync"], &[("LT_TEST_ARCHIVE_STOP", "rederive")], None);
                        twin.p.ok(&["issue", "sync"]);
                    }
                }
                prop_assert_eq!(answers(&a), answers(&twin), "after {:?}", s);
            }
            a.p.ok(&["issue", "sync"]);
            twin.p.ok(&["issue", "sync"]);
            a.p.ok(&["issue", "archive"]);
            for k in &keys {
                suite::where_is(&a, k);
            }
            prop_assert_eq!(answers(&a), answers(&twin), "at the end");
            Ok(())
        })
        .unwrap_or_else(common::prop_failed);
}

/// The bed's hand edit of a title finds the title where the item's file has it, whoever
/// wrote it last: after a comment through lt the tracker writes the item in its own order.
fn the_beds_retitle_follows_an_item_lt_wrote_back() {
    let b = Files::new("");
    b.p.ok(&["issue", "sync"]);
    let o = suite::run(&b, &["issue", "comment", "2", "-"], &[], Some("Noted."));
    assert_eq!(o.code, 0, "{}", o.stderr);
    b.retitle("2", "Renamed by hand");
    let text = b.file("2");
    assert!(text.contains("title = \"Renamed by hand\""), "{text}");
    assert!(text.contains("Noted."), "{text}");
    b.p.ok(&["issue", "sync"]);
    assert!(b.p.ok(&["issue", "view", "2"]).contains("Renamed by hand"));
}

/// A key a command names is checked as a key read back is: `../x`, an absolute path, one of the
/// copy's own names and a hidden one are each refused, with the reason, by `view`, `comment` and
/// `close`, and nothing in the project or the user's state is read into or written.
fn a_key_a_command_names_passes_the_one_check() {
    let b = Files::new("");
    b.p.ok(&["issue", "sync"]);
    let item = "+++\ntitle = \"Not an item\"\nstate = \"open\"\nupdated = \"2031-03-01T09:00:00Z\"\n+++\nKept.\n";
    b.p.write("x.md", item);
    let abs = b.p.path().join("abs");
    std::fs::write(abs.with_extension("md"), item).unwrap();
    let tree = |root: &Path| {
        let mut out = vec![];
        let mut todo = vec![root.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    todo.push(p);
                } else {
                    out.push((p.clone(), std::fs::read(&p).unwrap_or_default()));
                }
            }
        }
        out.sort();
        out
    };
    let before = tree(&b.p.path());
    let abs = abs.display().to_string();
    for key in ["../x", abs.as_str(), "lists", ".hidden"] {
        for args in [
            vec!["issue", "view", key],
            vec!["issue", "comment", key, "-"],
            vec!["issue", "close", key],
        ] {
            let o = suite::run(&b, &args, &[], Some("A note."));
            assert_ne!(o.code, 0, "{args:?}: {}", o.stdout);
            assert!(o.stderr.contains("no item's key"), "{args:?}: {}", o.stderr);
            assert_eq!(tree(&b.p.path()), before, "{args:?}: something was touched");
        }
    }
}

/// A key read back from the copy's own state is checked as a key from anywhere else: a
/// state naming one that is no item's key is refused whole, said once, named by doctor, and a
/// full sync opens or removes nothing on its word.
fn a_state_naming_what_is_no_items_key_is_refused_whole() {
    let b = Files::new("");
    b.p.ok(&["issue", "sync"]);
    let victim = b.p.state_dir().join("victim.json");
    std::fs::write(&victim, "precious\n").unwrap();
    let path = b.copy().join(".state.json");
    let good: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    for key in ["../../../victim", "lists", "README", ".hidden"] {
        let mut changed = good.clone();
        changed["items"][key] = changed["items"]["4"].clone();
        std::fs::write(&path, serde_json::to_string(&changed).unwrap()).unwrap();
        let list = suite::run(&b, &["issue", "list", "--all"], &[], None);
        assert!(!list.stdout.contains(key), "{key}: listed: {}", list.stdout);
        assert_eq!(
            list.stderr.matches("no item's key").count(),
            1,
            "{key}: said once: {}",
            list.stderr
        );
        let d = suite::run(&b, &["doctor", "--only", "tracker"], &[], None);
        assert!(d.stdout.contains("no item's key"), "{key}: {}", d.stdout);
        let o = suite::run(&b, &["issue", "sync", "--full"], &[], None);
        assert_eq!(o.code, 0, "{key}: {}", o.stderr);
        assert!(
            victim.exists(),
            "{key}: a file outside the copy was removed"
        );
        assert!(!o.stdout.contains(key), "{key}: {}", o.stdout);
        // Made again: the state is the tracker's once more, and reads.
        assert!(
            b.p.ok(&["issue", "view", "4"]).contains("Old and done"),
            "{key}"
        );
        let now = std::fs::read_to_string(&path).unwrap();
        assert!(!now.contains(&format!("\"{key}\"")), "{key}: {now}");
    }
}

/// Contents whose keys or files are not lt's names (a path out of the copy, one of the
/// copy's own names, a zip of no name lt gives) are refused whole: nothing they name is removed
/// or opened, a reading command says so once, and doctor names them.
fn contents_naming_what_is_not_an_archives_are_refused_whole() {
    let b = Files::new(suite::OLD_GOES);
    b.p.ok(&["issue", "sync"]);
    b.p.ok(&["issue", "archive"]);
    let state = b.p.state_dir();
    let victim = state.join("victim.json");
    std::fs::write(&victim, "precious\n").unwrap();
    let hash = linear_time::fsutil::sha256_hex(b"precious\n");
    let contents = b.copy().join("archive/contents.json");
    let good: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&contents).unwrap()).unwrap();
    for (key, file) in [
        ("../../../victim", "2031.zip"),
        ("lists", "2031.zip"),
        ("README", "2031.zip"),
        ("4x", "../../../victim.json"),
    ] {
        let mut changed = good.clone();
        let mut entry = changed["items"]["4"].clone();
        entry["hash"] = serde_json::json!(hash);
        entry["file"] = serde_json::json!(file);
        changed["items"][key] = entry;
        std::fs::write(&contents, serde_json::to_string(&changed).unwrap()).unwrap();
        let lists = std::fs::read(b.copy().join("items/lists.json")).unwrap();
        let o = suite::run(&b, &["issue", "archive"], &[], None);
        assert!(
            victim.exists(),
            "{key}: a file outside the copy was removed"
        );
        assert_eq!(
            std::fs::read(b.copy().join("items/lists.json")).unwrap(),
            lists,
            "{key}"
        );
        assert!(o.stderr.contains("not read"), "{key}: {}", o.stderr);
        assert_ne!(o.code, 0, "{key}: nothing archived over refused contents");
        let d = suite::run(&b, &["doctor", "--only", "tracker"], &[], None);
        assert!(
            d.stdout.contains("names what is not an archive's"),
            "{key}: {}",
            d.stdout
        );
    }
    // The mend doctor names: every item loose again, and the refused contents gone.
    b.p.ok(&["issue", "sync", "--full"]);
    assert!(b.p.ok(&["issue", "view", "4"]).contains("Old and done"));
    assert!(victim.exists());
    b.p.ok(&["issue", "archive"]);
    assert_eq!(suite::where_is(&b, "4"), "archived");
}

/// An item keyed by one of the copy's own names (`lists`, `open`, `README`, ...) is passed
/// over and named, and the rest sync; a stray file among the copy's models breaks no reading
/// command, and doctor names it.
fn the_copys_own_names_are_never_an_items() {
    let b = Files::new("");
    for k in ["lists", "open", "README"] {
        b.p.write(
            &format!("tracker/{k}.md"),
            &format!("+++\ntitle = \"Named {k}\"\nstate = \"open\"\n+++\nBody.\n"),
        );
    }
    let o = suite::run(&b, &["issue", "sync"], &[], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    for k in ["lists.md", "open.md", "README.md"] {
        assert!(o.stderr.contains(k), "{k} named: {}", o.stderr);
    }
    let open = std::fs::read_to_string(b.copy().join("open.md")).unwrap();
    assert!(open.starts_with("# Open items"), "{open}");
    let list = b.p.ok(&["issue", "list", "--all"]);
    assert!(!list.contains("Named"), "{list}");
    assert!(list.contains("The thing breaks"), "{list}");
    std::fs::write(b.copy().join("items/scratch.json"), "{\"note\":\"mine\"}\n").unwrap();
    #[cfg(feature = "sql")]
    {
        let rows =
            b.p.ok(&["issue", "sql", "select count(*) as n from issues"]);
        assert!(rows.contains("| 3 "), "{rows}");
    }
    b.p.ok(&["issue", "search", "breaks"]);
    let d = suite::run(&b, &["doctor", "--only", "tracker"], &[], None);
    assert!(d.stdout.contains("scratch.json"), "{}", d.stdout);
}

/// doctor's `tracker.archive`: all well, then each fault it names (an item its zip holds
/// otherwise than listed, one both loose and archived, a zip that does not read), each failing.
fn doctor_finds_an_archive_that_does_not_read_back() {
    let b = Files::new(suite::OLD_GOES);
    b.p.ok(&["issue", "sync"]);
    let json = std::fs::read(b.copy().join("items/4.json")).unwrap();
    b.p.ok(&["issue", "archive"]);
    let doctor = || suite::run(&b, &["doctor", "--only", "tracker"], &[], None);
    let o = doctor();
    assert!(
        o.stdout
            .contains("1 item(s) archived, each reading back as listed"),
        "{}",
        o.stdout
    );
    let contents = b.copy().join("archive/contents.json");
    let good = std::fs::read_to_string(&contents).unwrap();
    let mut c: serde_json::Value = serde_json::from_str(&good).unwrap();
    c["items"]["4"]["hash"] = serde_json::json!("0".repeat(64));
    std::fs::write(&contents, serde_json::to_string(&c).unwrap()).unwrap();
    let o = doctor();
    assert!(
        o.stdout
            .contains("its zip lacks it, or holds it otherwise than listed"),
        "{}",
        o.stdout
    );
    assert_ne!(o.code, 0);
    std::fs::write(&contents, &good).unwrap();
    std::fs::write(b.copy().join("items/4.json"), &json).unwrap();
    let o = doctor();
    assert!(
        o.stdout.contains("4: both loose and archived"),
        "{}",
        o.stdout
    );
    std::fs::remove_file(b.copy().join("items/4.json")).unwrap();
    std::fs::write(b.copy().join("archive/2031.zip"), b"not a zip").unwrap();
    let o = doctor();
    assert!(
        o.stdout.contains("2031.zip: does not read as a zip"),
        "{}",
        o.stdout
    );
}

fn a_hand_edit_is_picked_up_by_the_next_sync() {
    let b = Files::new("");
    b.p.ok(&["issue", "sync"]);
    std::thread::sleep(std::time::Duration::from_millis(20));
    b.p.write(
        "tracker/notes-a.md",
        "+++\ntitle = \"A note with no number\"\nparent = \"2\"\n+++\nWritten by hand.\n",
    );
    let out = b.p.ok(&["issue", "sync"]);
    assert!(
        out.contains("2 fetched"),
        "the new one and its parent: {out}"
    );
    let note = b.p.ok(&["issue", "view", "notes-a"]);
    assert!(
        note.starts_with("# notes-a: A note with no number")
            && note.contains("- Parent: [#2](2.md)"),
        "{note}"
    );
    assert!(
        b.p.ok(&["issue", "view", "2"])
            .contains("- Sub-items: [notes-a](notes-a.md)")
    );
    assert!(
        b.p.ok(&["issue", "list"])
            .contains("notes-a [open] A note with no number")
    );
}

fn a_tracker_that_cannot_write_refuses_before_sending() {
    let b = Files::new("read_only = true\n");
    b.p.ok(&["issue", "sync"]);
    let before = suite::calls(&b);
    let o = suite::run(&b, &["issue", "comment", "1", "-"], &[], Some("No."));
    assert_ne!(o.code, 0);
    assert!(
        o.stderr.contains("cannot take a comment") && o.stderr.contains("nothing was sent"),
        "{}",
        o.stderr
    );
    assert_eq!(suite::calls(&b), before);
    assert_eq!(b.comments("1").len(), 1);
}

fn one_of_several_trackers_is_chosen() {
    let b = Files::new("[trackers.other]\nkind = \"files\"\ndir = \"elsewhere\"\n");
    b.p.write("elsewhere/7.md", "+++\ntitle = \"Over there\"\n+++\n");
    assert!(
        b.p.fails(&["issue", "list"])
            .contains("several trackers (notes, other)")
    );
    assert!(
        b.p.ok(&["issue", "--tracker", "other", "list"])
            .contains("#7 [open] Over there")
    );
    assert!(
        b.p.ok(&["issue", "list", "--tracker", "notes"])
            .contains("#1 [open]")
    );
    assert!(
        b.p.fails(&["issue", "--tracker", "nope", "list"])
            .contains("no tracker \"nope\"")
    );
    let b = Files::new(
        "[issues]\ndefault = \"other\"\n[trackers.other]\nkind = \"files\"\ndir = \"elsewhere\"\n",
    );
    b.p.write("elsewhere/7.md", "+++\ntitle = \"Over there\"\n+++\n");
    assert!(b.p.ok(&["issue", "list"]).contains("#7"));
}

fn the_old_github_table_says_what_to_write() {
    let p = Project::new(Some("[github]\nrepo = \"a/b\"\n"));
    let e = p.fails(&["issue", "list"]);
    assert!(
        e.contains("[trackers.github]") && e.contains("kind = \"github\""),
        "{e}"
    );
}

fn a_directory_outside_the_project_waits_for_allow() {
    let outside = tempfile::tempdir().unwrap();
    let p = Project::new(Some(&format!(
        "[trackers.notes]\nkind = \"files\"\ndir = {:?}\n",
        outside.path().display().to_string()
    )));
    let e = p.fails(&["issue", "list"]);
    assert!(
        e.contains("trackers.notes.dir") && e.contains("lt allow"),
        "{e}"
    );
    p.ok(&["allow", "--yes"]);
    assert!(
        p.run(&["issue", "list"], None)
            .stderr
            .contains("found in the copy")
    );
}

/// One write, as `lt issue` makes it.
#[derive(Clone, Debug)]
enum Op {
    Comment(usize, String),
    Create(String),
    Label(usize, bool, &'static str),
    Close(usize),
    Retitle(usize, String),
    Sub(usize, usize),
    /// The tracker's directory gone, and back.
    Away,
    Back,
}

/// For any sequence of writes through the adapter, with the tracker going away and coming back
/// between them (`writes = "queue"`), once it is back and the queue is empty, what the copy
/// holds after a sync is what the tracker holds: every item, field for field; and no write
/// was refused or lost on the way.
#[expect(
    clippy::too_many_lines,
    reason = "one test: its steps and the checks after each share its state"
)]
fn any_writes_leave_the_copy_as_the_tracker() {
    use proptest::prelude::*;
    use proptest::test_runner::TestRunner;
    let text = || "[a-z][a-z ]{0,10}";
    let op = prop_oneof![
        (0..4usize, text()).prop_map(|(i, t)| Op::Comment(i, t)),
        text().prop_map(Op::Create),
        (
            0..4usize,
            any::<bool>(),
            prop::sample::select(vec!["bug", "docs"])
        )
            .prop_map(|(i, a, l)| Op::Label(i, a, l)),
        (0..4usize).prop_map(Op::Close),
        (0..4usize, text()).prop_map(|(i, t)| Op::Retitle(i, t)),
        (0..4usize, 0..4usize).prop_map(|(a, b)| Op::Sub(a, b)),
        Just(Op::Away),
        Just(Op::Back),
    ];
    let mut runner = TestRunner::new(common::prop_config(8));
    runner
        .run(&prop::collection::vec(op, 1..7), |ops| {
            let b = Files::new(
                "[trackers.notes.requests]\nwrites = \"queue\"\nretry = { times = 0 }\n",
            );
            b.p.ok(&["issue", "sync"]);
            let mut keys: Vec<String> = vec!["1".into(), "2".into(), "4".into()];
            let mut away = false;
            for (n, op) in ops.iter().enumerate() {
                let key = |i: &usize| keys[i % keys.len()].clone();
                let o = match op {
                    Op::Away if !away => {
                        b.away();
                        away = true;
                        continue;
                    }
                    Op::Back if away => {
                        b.back();
                        away = false;
                        continue;
                    }
                    Op::Comment(i, t) => {
                        suite::run(&b, &["issue", "comment", &key(i), "-"], &[], Some(t))
                    }
                    Op::Create(t) => {
                        let title = format!("{t} {n}");
                        let o =
                            suite::run(&b, &["issue", "create", &title, "-"], &[], Some("New."));
                        if let Some(k) = o.stdout.split_whitespace().next() {
                            keys.push(k.trim_start_matches('#').trim_end_matches(':').to_string());
                        }
                        o
                    }
                    Op::Label(i, add, l) => {
                        let ch = format!("{}{l}", if *add { "+" } else { "-" });
                        suite::run(&b, &["issue", "label", &key(i), &ch], &[], None)
                    }
                    Op::Close(i) => suite::run(&b, &["issue", "close", &key(i)], &[], None),
                    Op::Retitle(i, t) => {
                        suite::run(&b, &["issue", "edit", &key(i), "--title", t], &[], None)
                    }
                    Op::Sub(a, c) if key(a) != key(c) => {
                        suite::run(&b, &["issue", "sub", &key(a), &key(c)], &[], None)
                    }
                    Op::Sub(..) | Op::Away | Op::Back => continue,
                };
                prop_assert_eq!(o.code, 0, "{:?}: {}", op, o.stderr);
                prop_assert!(!o.stderr.contains("refused"), "{:?}: {}", op, o.stderr);
                // A create sent from the queue: its local key is now the real one.
                for l in o.stderr.lines() {
                    if let Some((local, real)) = l
                        .strip_prefix("lt: ")
                        .and_then(|l| l.split_once(" is now #"))
                    {
                        for k in &mut keys {
                            if k == local {
                                *k = real.to_string();
                            }
                        }
                    }
                }
            }
            if away {
                b.back();
            }
            let sent = suite::run(&b, &["issue", "pending", "--send"], &[], None);
            prop_assert!(
                sent.stdout
                    .contains("0 refused and dropped, 0 still waiting"),
                "{} {}",
                sent.stdout,
                sent.stderr
            );
            b.p.ok(&["issue", "sync"]);
            let clock = linear_time::clock::Clock::new(Some("UTC")).unwrap();
            let tracker = linear_time::issues::files::Files::new(
                &b.p.path().join("tracker"),
                Some("someone".into()),
                false,
                &b.copy(),
                clock,
            );
            let mut truth: Vec<linear_time::issues::model::Item> = tracker
                .changed(None)
                .unwrap()
                .items
                .iter()
                .map(|r| tracker.derive(r).unwrap())
                .collect();
            truth.sort_by_key(|i| linear_time::issues::model::order(&i.key));
            let copy = linear_time::issues::copy::items(&b.copy()).unwrap();
            prop_assert_eq!(copy, truth, "after {:?}", ops);
            Ok(())
        })
        .unwrap_or_else(common::prop_failed);
}

/// Found by the property: a sub-item made while the directory is away waited for nothing but
/// was refused (its parent "not found"); it waits, and goes when the directory is back.
const REFUSE: &str = "[trackers.notes.refuse]\nsecrets = '(?i)password|ghp_[A-Za-z0-9]+'\n";

/// What the tracker holds, the fixture's own placeholder taken out (it was written there by
/// hand, not sent).
fn tracker_text(b: &Files) -> String {
    let mut all = String::new();
    for e in std::fs::read_dir(b.p.path().join("tracker"))
        .unwrap()
        .flatten()
    {
        all.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
    }
    all.replace("See #2 and {{now}}.", "")
}

/// A title, a label, an assignee and a milestone are stamped as a body is and checked
/// against `refuse`; a refusal names the pattern's key and where, never what matched.
fn what_goes_out_is_stamped_and_refused_whole() {
    let b = Files::new(REFUSE);
    b.p.ok(&["issue", "sync"]);
    let o =
        b.p.run(&["issue", "create", "first", "-"], Some("a password here"));
    assert_ne!(o.code, 0);
    assert!(
        o.stderr.contains("secrets at line 1, column 3"),
        "{}",
        o.stderr
    );
    assert!(
        !o.stderr.contains("password"),
        "the match is never shown: {}",
        o.stderr
    );
    let o = b.p.run(
        &["issue", "create", "token ghp_abcdef123456 at {{now}}", "-"],
        Some("fine"),
    );
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("the title matches"), "{}", o.stderr);
    assert!(!o.stderr.contains("ghp_abcdef"), "{}", o.stderr);
    let o =
        b.p.run(&["issue", "create", "made at {{date}}", "-"], Some("fine"));
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        tracker_text(&b).contains("made at 2031-03-04"),
        "the title is stamped"
    );
    let o =
        b.p.run(&["issue", "create", "a {{nope}} title", "-"], Some("fine"));
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("placeholder"), "{}", o.stderr);
    let o =
        b.p.run(&["issue", "edit", "1", "--title", "now ghp_zzz9"], None);
    assert_ne!(o.code, 0);
    let o = b.p.run(&["issue", "label", "1", "+ghp_label1"], None);
    assert_ne!(o.code, 0);
    let t = tracker_text(&b);
    assert!(!t.contains("ghp_") && !t.contains("{{"), "{t}");
}

/// A property: whatever writes are made, of whatever texts, by whichever path, nothing a
/// `refuse` pattern matches and no unfilled placeholder reaches the tracker. The writes
/// are a create (with a milestone or not), a comment, a new title, a new body, a label, a
/// milestone and a close; made directly, or queued while the tracker is away and sent once it
/// is back (`writes = "queue"`), the body filled as it is queued or as it is sent
/// (`stamp_at`); and the `refuse` patterns either there from the start or added only after the
/// writes were queued, so that only the check at the send can stop them. A literal `\{{lit}}`
/// is written and must arrive as `{{lit}}`, never escaped and never filled. Where writes were
/// queued, one plain comment and (for the patterns added late) one refused one are always
/// among them, so the send's path is driven every time, not by chance; any command's drain may
/// send what waits, so where the patterns come late the tracker stays away until they have.
#[expect(
    clippy::too_many_lines,
    reason = "one property: its writes, the send and the checks share its state"
)]
fn nothing_refused_or_unfilled_ever_reaches_the_tracker() {
    use proptest::prelude::*;
    use proptest::test_runner::TestRunner;
    let piece = prop::sample::select(vec![
        "plain",
        "ghp_abc123",
        "{{now}}",
        "{{nope}}",
        "\\{{lit}}",
        "PassWord",
        "x",
    ]);
    let text = prop::collection::vec(piece, 1..4).prop_map(|v| v.join(" "));
    // (kind, a one-line text, a body); kind 8 and 9 take the tracker away and bring it back.
    let op = (0..10usize, text.clone(), text);
    // (queued, stamped at the queue, refuse patterns only before the send, the writes)
    let case = (
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        prop::collection::vec(op, 1..7),
    );
    let rx = regex::Regex::new("(?i)password|ghp_[A-Za-z0-9]+").unwrap();
    let mut runner = TestRunner::new(common::prop_config(8));
    runner
        .run(&case, |(queued, at_queue, late, ops)| {
            let requests = if queued {
                format!(
                    "[trackers.notes.requests]\nwrites = \"queue\"\nretry = {{ times = 0 }}\nstamp_at = \"{}\"\n",
                    if at_queue { "queue" } else { "send" }
                )
            } else {
                String::new()
            };
            let late = queued && late;
            let b = Files::new(&format!("{}{requests}", if late { "" } else { REFUSE }));
            b.p.ok(&["issue", "sync"]);
            let mut away = false;
            if queued {
                b.away();
                away = true;
                b.p.run(&["issue", "comment", "1", "-"], Some("queued at {{date}}"));
                if late {
                    b.p.run(&["issue", "comment", "2", "-"], Some("late ghp_late123"));
                }
            }
            for (kind, a, t) in &ops {
                let (label, milestone) = (format!("+{a}"), format!("m {a}"));
                let args: Vec<&str> = match kind {
                    0 => vec!["issue", "create", a, "-"],
                    1 => vec!["issue", "comment", "1", "-"],
                    2 => vec!["issue", "edit", "1", "--title", a],
                    3 => vec!["issue", "label", "2", &label],
                    4 => vec!["issue", "edit", "2", "--milestone", &milestone],
                    5 => vec!["issue", "create", "a title", "-", "--milestone", a],
                    6 => vec!["issue", "edit", "1", "--body-file", "-"],
                    7 => vec!["issue", "close", "2"],
                    8 if queued && !away => {
                        b.away();
                        away = true;
                        continue;
                    }
                    // Where the patterns come only before the send, the tracker stays away
                    // until then: any command's drain sends what waits.
                    9 if away && !late => {
                        b.back();
                        away = false;
                        continue;
                    }
                    _ => vec!["issue", "create", "another title", "-"],
                };
                b.p.run(&args, Some(t));
            }
            if away {
                b.back();
            }
            if late {
                let config = b.p.read("linear-time.toml");
                b.p.write("linear-time.toml", &format!("{config}{REFUSE}"));
            }
            if queued {
                let sent = b.p.run(&["issue", "pending", "--send"], None);
                let n = |what: &str| {
                    regex::Regex::new(&format!(r"(\d+){what}\b"))
                        .unwrap()
                        .captures(&sent.stdout)
                        .and_then(|c| c[1].parse::<usize>().ok())
                };
                if late {
                    // Refused at the send: dropped, or (a body filled as it is sent, whose
                    // check is the fill's) held until it is mended or dropped. Either way not
                    // sent, which the tracker's text below holds too.
                    let stopped = n(" refused and dropped").unwrap_or(0)
                        + n(" still waiting").unwrap_or(0);
                    prop_assert!(
                        stopped >= 1,
                        "the check at the send stopped nothing: {} {}",
                        sent.stdout,
                        sent.stderr
                    );
                }
            }
            let all = tracker_text(&b);
            if queued {
                // The plain comment queued first reached the tracker, by whichever drain.
                prop_assert!(
                    all.contains("queued at 2031-03-04"),
                    "the queued comment never reached the tracker: {}",
                    all
                );
            }
            prop_assert!(!rx.is_match(&all), "refused text sent: {}", all);
            prop_assert!(!all.contains("\\{{"), "an escape sent: {}", all);
            prop_assert!(
                !all.replace("{{lit}}", "").contains("{{"),
                "a placeholder sent unfilled: {}",
                all
            );
            Ok(())
        })
        .unwrap_or_else(common::prop_failed);
}

/// A property: whatever the tracker holds in a title, a body, a comment or a label, no
/// reading command prints a control character a terminal acts on (newline and tab apart).
fn nothing_read_reaches_the_terminal_raw() {
    use proptest::prelude::*;
    use proptest::test_runner::TestRunner;
    let piece = prop::sample::select(vec![
        "plain",
        "\u{1b}]0;TITLE-SET\u{7}",
        "\u{1b}[2J",
        "\u{9b}31m",
        "\u{7f}",
        "a\rb",
        "\u{8}\u{8}",
        "x",
    ]);
    let text = prop::collection::vec(piece, 1..4).prop_map(|v| format!("word {}", v.join(" ")));
    let raw = |s: &str| {
        s.chars()
            .any(|c| (c.is_control() && c != '\n' && c != '\t') || c == '\u{7f}')
    };
    let mut runner = TestRunner::new(common::prop_config(6));
    runner
        .run(
            &(text.clone(), text.clone(), text.clone(), text),
            |(title, body, comment, label)| {
                // A title and a label are one line (M8a): a line break stays in the texts.
                let (title, label) = (title.replace('\r', " "), label.replace('\r', " "));
                let b = Files::new("");
                b.p.ok(&["issue", "sync"]);
                let o = b.p.run(&["issue", "create", &title, "-"], Some(&body));
                prop_assert_eq!(o.code, 0, "{}", o.stderr);
                let key = o
                    .stdout
                    .split_whitespace()
                    .next()
                    .unwrap_or("#5")
                    .trim_start_matches('#')
                    .to_string();
                b.p.run(&["issue", "comment", &key, "-"], Some(&comment));
                b.p.run(&["issue", "label", &key, &format!("+{label}")], None);
                let mut reads: Vec<Vec<String>> = vec![
                    vec!["issue".into(), "view".into(), key.clone()],
                    vec!["issue".into(), "list".into()],
                    vec!["issue".into(), "search".into(), "word".into()],
                ];
                if cfg!(feature = "sql") {
                    for fmt in ["table", "csv", "json", "ndjson"] {
                        reads.push(vec![
                            "issue".into(),
                            "sql".into(),
                            "--format".into(),
                            fmt.into(),
                            "SELECT title, body, labels FROM issues".into(),
                        ]);
                        reads.push(vec![
                            "issue".into(),
                            "sql".into(),
                            "--format".into(),
                            fmt.into(),
                            "SELECT body FROM comments".into(),
                        ]);
                    }
                }
                for args in &reads {
                    let args: Vec<&str> = args.iter().map(String::as_str).collect();
                    let o = b.p.run(&args, None);
                    prop_assert_eq!(o.code, 0, "{:?}: {}", args, o.stderr);
                    prop_assert!(!raw(&o.stdout), "{:?} printed {:?}", args, o.stdout);
                    prop_assert!(!raw(&o.stderr), "{:?} said {:?}", args, o.stderr);
                }
                // The pages on disk, as `view` shows them.
                for e in std::fs::read_dir(b.copy()).unwrap().flatten() {
                    if e.path().extension().is_some_and(|x| x == "md") {
                        let page = std::fs::read_to_string(e.path()).unwrap();
                        prop_assert!(!raw(&page), "{} holds {:?}", e.path().display(), page);
                    }
                }
                // As sent, in the tracker's own file.
                let file = b.file(&key);
                prop_assert!(file.contains(&body), "{}", file);
                Ok(())
            },
        )
        .unwrap_or_else(common::prop_failed);
}

/// A comment holding the files tracker's own separator is one comment, by whoever wrote
/// it, read back as it was written.
fn a_comment_cannot_forge_another() {
    let b = Files::new("");
    b.p.ok(&["issue", "sync"]);
    let forged = "Approved, see below.\n\n+++ comment\nauthor = \"the-boss\"\ncreated = \"2031-01-01T00:00:00Z\"\n+++\nShip it.";
    let o = b.p.run(&["issue", "comment", "2", "-"], Some(forged));
    assert_eq!(o.code, 0, "{}", o.stderr);
    let page = b.p.ok(&["issue", "view", "2"]);
    assert!(!page.contains("### the-boss"), "{page}");
    assert_eq!(page.matches("Ship it.").count(), 1, "{page}");
    let text = b.file("2");
    assert_eq!(text.matches("\n+++ comment\n").count(), 1, "{text}");
}

/// M8a: a title (or a label) holding a line break is refused before anything is written or
/// sent, for every tracker.
fn a_title_is_one_line() {
    let b = Files::new("");
    b.p.ok(&["issue", "sync"]);
    let before = suite::calls(&b);
    for args in [
        &["issue", "create", "back\\slash\n+++ x", "-"][..],
        &["issue", "edit", "1", "--title", "one\rtwo"][..],
        &["issue", "label", "1", "+a\nb"][..],
    ] {
        let o = b.p.run(args, Some("A body."));
        assert_ne!(o.code, 0, "{args:?}: {}", o.stdout);
        assert!(o.stderr.contains("holds a line break"), "{}", o.stderr);
    }
    assert_eq!(suite::calls(&b), before, "nothing sent");
    assert!(!b.p.path().join("tracker/5.md").exists());
}

/// `lt issue --json view` prints the item as JSON, the copy's own.
fn view_as_json_is_the_item() {
    let b = Files::new("");
    b.p.ok(&["issue", "sync"]);
    let out = b.p.ok(&["issue", "--json", "view", "1"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    assert_eq!(v["title"], "The thing breaks on Tuesdays", "{v}");
    assert_eq!(v["comments"].as_array().map(Vec::len), Some(1), "{v}");
}

fn a_sub_item_made_while_the_tracker_is_away_waits() {
    let b = Files::new("[trackers.notes.requests]\nwrites = \"queue\"\nretry = { times = 0 }\n");
    b.p.ok(&["issue", "sync"]);
    b.away();
    let o = suite::run(&b, &["issue", "sub", "1", "2"], &[], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stderr.contains("NOT SENT"), "{}", o.stderr);
    b.back();
    let o = suite::run(&b, &["issue", "pending", "--send"], &[], None);
    assert!(o.stdout.contains("1 sent"), "{} {}", o.stdout, o.stderr);
    assert!(b.file("2").contains("parent = \"1\""), "{}", b.file("2"));
}

/// Found by `any_writes_leave_the_copy_as_the_tracker`: a create queued while the tracker
/// was away, and then a write naming its local key (`pending-1`) once the tracker is back. The
/// write's own drain sends the create first, and the write goes to the key the tracker gave it,
/// whichever write it is: a label, a comment, a close, a sub-item (said by the real key).
fn a_write_to_a_create_its_own_drain_sends_goes_to_the_real_key() {
    for (verb, args, input) in [
        ("label", vec!["issue", "label", "KEY", "+bug"], None),
        ("sub", vec!["issue", "sub", "KEY", "2"], None),
        (
            "comment",
            vec!["issue", "comment", "KEY", "-"],
            Some("Seen."),
        ),
        ("close", vec!["issue", "close", "KEY"], None),
    ] {
        let b =
            Files::new("[trackers.notes.requests]\nwrites = \"queue\"\nretry = { times = 0 }\n");
        b.p.ok(&["issue", "sync"]);
        b.away();
        let o = suite::run(
            &b,
            &["issue", "create", "made away", "-"],
            &[],
            Some("New."),
        );
        assert_eq!(o.code, 0, "{verb}: {}", o.stderr);
        assert!(o.stdout.contains("pending-1"), "{verb}: {}", o.stdout);
        b.back();
        let args: Vec<&str> = args
            .iter()
            .map(|a| if *a == "KEY" { "pending-1" } else { a })
            .collect();
        let o = suite::run(&b, &args, &[], input);
        assert_eq!(o.code, 0, "{verb}: {}", o.stderr);
        assert!(
            o.stderr.contains("pending-1 is now #5"),
            "{verb}: {}",
            o.stderr
        );
        let item = b.file("5");
        let done = match verb {
            "label" => item.contains("\"bug\""),
            "sub" => {
                assert!(
                    o.stdout.contains("#5 has the sub-item #2"),
                    "{verb}: {}",
                    o.stdout
                );
                b.file("2").contains("parent = \"5\"")
            }
            "comment" => b.comments("5").iter().any(|c| c == "Seen."),
            _ => item.contains("state = \"closed\""),
        };
        assert!(done, "{verb}: {item}");
    }
}

/// A create queued while the tracker was away, sent by another command's drain (`lt issue
/// sync`), and then named by its local key from a third: the store keeps which real key each
/// sent create took, so the write goes there and `lt issue view` answers for the local key.
fn a_create_sent_by_another_command_is_still_named_by_its_local_key() {
    let b = Files::new("[trackers.notes.requests]\nwrites = \"queue\"\nretry = { times = 0 }\n");
    b.p.ok(&["issue", "sync"]);
    b.away();
    let o = suite::run(
        &b,
        &["issue", "create", "made away", "-"],
        &[],
        Some("New."),
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("pending-1"), "{}", o.stdout);
    b.back();
    let o = suite::run(&b, &["issue", "sync"], &[], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stderr.contains("pending-1 is now #5"), "{}", o.stderr);
    let o = suite::run(&b, &["issue", "label", "pending-1", "+bug"], &[], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(b.file("5").contains("\"bug\""), "{}", b.file("5"));
    let o = suite::run(
        &b,
        &["issue", "comment", "pending-1", "-"],
        &[],
        Some("Seen."),
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(b.comments("5").iter().any(|c| c == "Seen."));
    let o = suite::run(&b, &["issue", "view", "pending-1"], &[], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stderr.contains("pending-1 was sent as #5"),
        "{}",
        o.stderr
    );
    assert!(o.stdout.contains("made away"), "{}", o.stdout);
    // A local key no create ever had is still refused, by name.
    let o = suite::run(&b, &["issue", "label", "pending-9", "+bug"], &[], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("pending-9"), "{}", o.stderr);
}

/// A create held as "may have been posted" that the person finds was made: `lt issue pending
/// --made N KEY` records it as sent as KEY, and the writes queued for its local key go to KEY,
/// none dropped; the local key then names KEY. A KEY that is local, or another create's
/// already, is refused, and so is `--made` on a write that is no create.
fn a_create_found_made_is_recorded_and_its_writes_follow_it() {
    let b = Files::new("[trackers.notes.requests]\nwrites = \"queue\"\nretry = { times = 0 }\n");
    b.p.ok(&["issue", "sync"]);
    b.away();
    let o = suite::run(
        &b,
        &["issue", "create", "made away", "-"],
        &[],
        Some("New."),
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    let o = suite::run(
        &b,
        &["issue", "comment", "pending-1", "-"],
        &[],
        Some("Behind it."),
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    // Its send's answer lost: held, as a timeout leaves it.
    let store = b.copy().join("outbox.json");
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&store).unwrap()).unwrap();
    v["entries"][0]["maybe_sent"] = serde_json::Value::Bool(true);
    std::fs::write(&store, v.to_string()).unwrap();
    b.back();
    for (args, why) in [
        (
            vec!["issue", "pending", "--made", "1", "pending-7"],
            "local",
        ),
        (vec!["issue", "pending", "--made", "2", "4"], "no create"),
        (
            vec!["issue", "pending", "--made", "1", "../x"],
            "no item's key",
        ),
    ] {
        let o = suite::run(&b, &args, &[], None);
        assert_ne!(o.code, 0, "{why}: {}", o.stdout);
        assert!(o.stderr.contains(why), "{why}: {}", o.stderr);
    }
    let o = suite::run(&b, &["issue", "pending", "--made", "1", "2"], &[], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stdout.contains("pending-1 was made as #2"),
        "{}",
        o.stdout
    );
    let o = suite::run(&b, &["issue", "pending", "--send"], &[], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        b.comments("2").iter().any(|c| c == "Behind it."),
        "{:?}",
        b.comments("2")
    );
    let o = suite::run(&b, &["issue", "view", "pending-1"], &[], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stderr.contains("pending-1 was sent as #2"),
        "{}",
        o.stderr
    );
    // A second create found made as the same key is refused: that key is the first's.
    b.away();
    suite::run(&b, &["issue", "create", "again", "-"], &[], Some("New."));
    b.back();
    let n = {
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&store).unwrap()).unwrap();
        v["entries"][0]["n"].as_u64().unwrap().to_string()
    };
    let o = suite::run(&b, &["issue", "pending", "--made", &n, "2"], &[], None);
    assert_ne!(o.code, 0, "{}", o.stdout);
    assert!(o.stderr.contains("another create"), "{}", o.stderr);
}

/// `--drop` and `--made` wait while another lt sends the waiting writes (it may be sending
/// that very one): with the sender's lock held past `LINEAR_TIME_LOCK_WAIT` each changes
/// nothing and says to try again; once it is let go, they go ahead.
fn drop_and_made_wait_for_another_sender() {
    let b = Files::new("[trackers.notes.requests]\nwrites = \"queue\"\nretry = { times = 0 }\n");
    b.p.ok(&["issue", "sync"]);
    b.away();
    suite::run(
        &b,
        &["issue", "create", "made away", "-"],
        &[],
        Some("New."),
    );
    suite::run(&b, &["issue", "comment", "2", "-"], &[], Some("A note."));
    b.back();
    let store = b.copy().join("outbox.json");
    let before = std::fs::read_to_string(&store).unwrap();
    let mut h = suite::holder_of(&b.copy().join(".outbox-sender.lock"));
    for args in [
        vec!["issue", "pending", "--drop", "2"],
        vec!["issue", "pending", "--made", "1", "2"],
    ] {
        let o = suite::run(&b, &args, &[("LINEAR_TIME_LOCK_WAIT", "0.3")], None);
        assert_ne!(o.code, 0, "{args:?}: {}", o.stdout);
        assert!(
            o.stderr.contains("another lt is sending") && o.stderr.contains("nothing changed"),
            "{args:?}: {}",
            o.stderr
        );
        assert_eq!(std::fs::read_to_string(&store).unwrap(), before, "{args:?}");
    }
    h.kill().unwrap();
    h.wait().unwrap();
    let env = [("LINEAR_TIME_LOCK_WAIT", "5")];
    let o = suite::run(&b, &["issue", "pending", "--drop", "2"], &env, None);
    assert!(o.stdout.contains("dropped, never sent"), "{}", o.stderr);
    let o = suite::run(&b, &["issue", "pending", "--made", "1", "2"], &env, None);
    assert!(
        o.stdout.contains("pending-1 was made as #2"),
        "{}",
        o.stderr
    );
    assert_eq!(b.p.ok(&["issue", "pending"]).trim(), "nothing pending");
}

/// An item whose file does not parse (a hand edit gone wrong) is passed over, named
/// with its error on every command that meets it; the rest of the copy stays current, the
/// item is taken in once mended, and `lt doctor` points at it.
fn a_broken_item_is_passed_over_and_named() {
    let b = Files::new("");
    b.p.ok(&["issue", "sync"]);
    b.p.write(
        "tracker/9.md",
        "+++\ntitle = \"unclosed\n+++\nA bad edit.\n",
    );
    b.retitle("1", "Breaks on Thursdays too");
    let o = suite::run(&b, &["issue", "sync"], &[], None);
    assert_eq!(o.code, 0, "{} {}", o.stdout, o.stderr);
    assert!(
        o.stderr.contains("9.md") && o.stderr.contains("passed over"),
        "{}",
        o.stderr
    );
    let list = b.p.ok(&["issue", "list"]);
    assert!(list.contains("Breaks on Thursdays too"), "{list}");
    assert!(!list.contains("unclosed"), "{list}");
    // Every command that meets it names it, a write among them.
    let o = suite::run(
        &b,
        &["issue", "comment", "2", "-"],
        &[],
        Some("Still here."),
    );
    assert_eq!(o.code, 0, "{} {}", o.stdout, o.stderr);
    assert!(o.stderr.contains("9.md"), "{}", o.stderr);
    // A warning: it ends 1 where asked to be strict (else 0, warnings being advice).
    let o = suite::run(&b, &["doctor", "--only", "tracker", "--strict"], &[], None);
    assert!(
        o.stdout.contains("9.md") && o.stdout.contains("tracker.notes.items"),
        "{}",
        o.stdout
    );
    assert_eq!(o.code, 1, "{}", o.stdout);
    // Mended, it is taken in.
    std::thread::sleep(std::time::Duration::from_millis(20));
    b.p.write(
        "tracker/9.md",
        "+++\ntitle = \"Mended\"\n+++\nA good edit.\n",
    );
    let o = suite::run(&b, &["issue", "sync"], &[], None);
    assert!(!o.stderr.contains("passed over"), "{}", o.stderr);
    assert!(b.p.ok(&["issue", "list"]).contains("9 [open] Mended"));
}

/// `.pages.json`'s names are a page's name or nothing: one that reaches out of the pages'
/// directory (`../../.linear-time/runs/...`, the record's month) refuses the file whole, so a
/// full sync removes nothing by it.
fn a_pages_record_naming_another_file_removes_nothing() {
    let b = Files::new("pages = \"docs/issues\"\n");
    b.p.ok(&["allow", "--yes"]);
    b.p.ok(&["issue", "sync"]);
    // The record's month, in a place lt writes: reached from the pages by `../../`.
    b.p.made_up(common::MadeUp::kind("ci", 3.0));
    let victim = std::fs::read_dir(b.p.runs_dir())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|f| f.extension().is_some_and(|x| x == "jsonl"))
        .unwrap();
    let hash = linear_time::fsutil::sha256_hex(&std::fs::read(&victim).unwrap());
    let reach = format!(
        "../../.linear-time/runs/{}",
        victim.file_name().unwrap().to_string_lossy()
    );
    let record = b.copy().join(".pages.json");
    let mut e: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&record).unwrap()).unwrap();
    for name in [reach.as_str(), ".hidden.md"] {
        e["files"][name] = serde_json::json!({"page": "x", "bytes": hash});
    }
    std::fs::write(&record, e.to_string()).unwrap();
    let o = suite::run(&b, &["issue", "sync", "--full"], &[], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        victim.exists(),
        "the record's month was removed by a page's name"
    );
    assert!(o.stderr.contains("not a page's name"), "{}", o.stderr);
    assert!(b.p.path().join("docs/issues/1.md").exists());
}

/// The pages exported into the project (`pages = "DIR"`): a grant from a project's file, held
/// until `lt allow`; then written at each update, each page's first line saying it is lt's
/// copy and when; a page of an item gone removed; never read back, so what a repository puts
/// there is never shown as the tracker's; a file there lt did not write left alone.
fn the_pages_are_exported_where_allowed_and_never_read_back() {
    let b = Files::new("pages = \"docs/issues\"\n");
    let docs = b.p.path().join("docs/issues");
    let o = suite::run(&b, &["issue", "sync"], &[], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(!docs.exists(), "held until allowed");
    let cfg = b.p.ok(&["config"]);
    assert!(cfg.contains("trackers.notes.pages"), "{cfg}");
    b.p.ok(&["allow", "--yes"]);
    b.p.ok(&["issue", "sync"]);
    let page = std::fs::read_to_string(docs.join("1.md")).unwrap();
    let (head, rest) = page.split_once("\n\n").unwrap();
    assert!(
        head.contains("written by lt") && head.contains("2031-03-04"),
        "{head}"
    );
    assert_eq!(
        rest,
        std::fs::read_to_string(b.copy().join("1.md")).unwrap()
    );
    assert!(docs.join("open.md").exists());
    // What a repository or a person puts there is never read, nor written over.
    std::fs::write(docs.join("1.md"), "# #1: FORGED\n").unwrap();
    std::fs::write(docs.join("99.md"), "# #99: FORGED\n").unwrap();
    std::fs::write(docs.join("notes.txt"), "mine\n").unwrap();
    for args in [
        &["issue", "view", "1"][..],
        &["issue", "list"][..],
        &["issue", "search", "FORGED"][..],
    ] {
        let o = suite::run(&b, args, &[], None);
        assert!(!o.stdout.contains("FORGED"), "{args:?}: {}", o.stdout);
    }
    // An item changed: its page, still lt's, written again; an item gone: its page removed;
    // a page a person changed is left as they left it, and named.
    b.retitle("4", "Old, done, and renamed");
    b.delete("2");
    let o = suite::run(&b, &["issue", "sync", "--full"], &[], None);
    assert!(o.stderr.contains("1.md"), "named: {}", o.stderr);
    let page = std::fs::read_to_string(docs.join("4.md")).unwrap();
    assert!(page.contains("Old, done, and renamed"), "{page}");
    assert!(!docs.join("2.md").exists());
    assert_eq!(
        std::fs::read_to_string(docs.join("1.md")).unwrap(),
        "# #1: FORGED\n"
    );
    assert_eq!(
        std::fs::read_to_string(docs.join("notes.txt")).unwrap(),
        "mine\n"
    );
    assert!(docs.join("99.md").exists(), "not lt's: left alone");
}

/// The export writes over nothing of a person's. A directory holding files of theirs is
/// refused at the first export (and nothing in it changed) until they give it to lt; then
/// only the pages whose files are not there are written, and theirs are named and left. A
/// page of lt's that they edit stays as they left it when its item changes; one they replace
/// stays when its item goes; `lt doctor` names them.
fn the_pages_export_writes_over_nothing_of_a_persons() {
    let b = Files::new("pages = \"docs\"\n");
    let docs = b.p.path().join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    let theirs = [
        ("README.md", "MY OWN README\n"),
        ("1.md", "my notes on 1\n"),
        ("open.md", "my open list\n"),
    ];
    for (n, t) in theirs {
        std::fs::write(docs.join(n), t).unwrap();
    }
    b.p.ok(&["allow", "--yes"]);
    let o = suite::run(&b, &["issue", "sync"], &[], None);
    assert_eq!(o.code, 0, "the copy is made all the same: {}", o.stderr);
    assert!(o.stderr.contains("lt issue pages --claim"), "{}", o.stderr);
    assert!(
        !docs.join("2.md").exists(),
        "nothing written before it is given"
    );
    let o = suite::run(&b, &["issue", "pages", "--claim"], &[], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let o = suite::run(&b, &["issue", "sync"], &[], None);
    assert!(
        o.stderr.contains("README.md") && o.stderr.contains("not lt's"),
        "{}",
        o.stderr
    );
    for (n, t) in theirs {
        assert_eq!(std::fs::read_to_string(docs.join(n)).unwrap(), t, "{n}");
    }
    assert!(docs.join("2.md").exists() && docs.join("4.md").exists());
    // A page of lt's a person edits, then its item changes: theirs now, left.
    std::fs::write(docs.join("4.md"), "my edit of 4\n").unwrap();
    b.retitle("4", "Old, done, and renamed");
    // A page of lt's a person replaces, then its item goes: left.
    std::fs::write(docs.join("2.md"), "my page for 2\n").unwrap();
    b.delete("2");
    suite::run(&b, &["issue", "sync", "--full"], &[], None);
    assert_eq!(
        std::fs::read_to_string(docs.join("4.md")).unwrap(),
        "my edit of 4\n"
    );
    assert_eq!(
        std::fs::read_to_string(docs.join("2.md")).unwrap(),
        "my page for 2\n"
    );
    let d = suite::run(&b, &["doctor", "--only", "tracker"], &[], None);
    assert!(
        d.stdout.contains("4.md") && d.stdout.contains("README.md"),
        "{}",
        d.stdout
    );
}

/// A property: after any sequence of exports and of a person's writes and removals in the
/// directory, every file lt did not write is byte for byte as the person left it.
fn a_persons_files_beside_the_pages_are_never_touched() {
    use proptest::prelude::*;
    use proptest::test_runner::TestRunner;
    #[derive(Clone, Debug)]
    enum Step {
        Sync,
        Full,
        Write(usize, u8),
        Remove(usize),
        Retitle(usize),
        Delete(usize),
    }
    let names = ["1.md", "2.md", "4.md", "README.md", "open.md", "mine.txt"];
    let step = prop_oneof![
        2 => Just(Step::Sync),
        1 => Just(Step::Full),
        3 => (0..names.len(), any::<u8>()).prop_map(|(i, x)| Step::Write(i, x)),
        1 => (0..names.len()).prop_map(Step::Remove),
        1 => (0..3usize).prop_map(Step::Retitle),
        1 => (0..3usize).prop_map(Step::Delete),
    ];
    let mut runner = TestRunner::new(common::prop_config(12));
    runner
        .run(&prop::collection::vec(step, 2..10), |steps| {
            let b = Files::new("pages = \"docs\"\n");
            b.p.ok(&["allow", "--yes"]);
            // Given to lt before anything is there (checked below by what is left as it was).
            b.p.run(&["issue", "pages", "--claim"], None);
            let docs = b.p.path().join("docs");
            let keys = ["1", "2", "4"];
            let mut gone = [false; 3];
            // What the person last left at each name: Some(text), or None where they removed it
            // (and lt may write it again).
            let mut theirs: std::collections::BTreeMap<&str, Option<Vec<u8>>> =
                std::collections::BTreeMap::new();
            for (n, st) in steps.iter().enumerate() {
                match *st {
                    Step::Sync => {
                        suite::run(&b, &["issue", "sync"], &[], None);
                    }
                    Step::Full => {
                        suite::run(&b, &["issue", "sync", "--full"], &[], None);
                    }
                    Step::Write(i, x) => {
                        std::fs::create_dir_all(&docs).unwrap();
                        let text = format!("person's {n} {x}\n").into_bytes();
                        std::fs::write(docs.join(names[i]), &text).unwrap();
                        theirs.insert(names[i], Some(text));
                    }
                    Step::Remove(i) => {
                        let _ = std::fs::remove_file(docs.join(names[i]));
                        theirs.insert(names[i], None);
                    }
                    Step::Retitle(k) if !gone[k] => b.retitle(keys[k], &format!("Retitled {n}")),
                    Step::Delete(k) if !gone[k] => {
                        b.delete(keys[k]);
                        gone[k] = true;
                    }
                    Step::Retitle(_) | Step::Delete(_) => {}
                }
                for (name, left) in &theirs {
                    if let Some(text) = left {
                        let now = std::fs::read(docs.join(name)).ok();
                        prop_assert_eq!(
                            now.as_deref(),
                            Some(text.as_slice()),
                            "{} not as the person left it, after {:?}",
                            name,
                            &steps[..=n]
                        );
                    }
                }
            }
            Ok(())
        })
        .unwrap_or_else(common::prop_failed);
}

/// A search's context as large as the number allows prints every line about each hit, and
/// never overflows.
fn the_widest_context_is_every_line() {
    let b = Files::new("");
    b.p.ok(&["issue", "sync"]);
    let o = suite::run(
        &b,
        &["issue", "search", "Tuesdays", "-C", &u64::MAX.to_string()],
        &[],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("Tuesdays"), "{}", o.stdout);
}

/// An item file whose bytes are not UTF-8 (a stray binary, a Latin-1 file) is passed
/// over as one that does not parse is: named, the rest synced, a full sync keeping its last
/// copy, and `lt doctor` names it.
fn an_item_that_is_not_utf8_is_passed_over_and_named() {
    let b = Files::new("");
    b.p.ok(&["issue", "sync"]);
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(
        b.p.path().join("tracker/2.md"),
        b"+++\ntitle = \"caf\xe9\"\n+++\n\xff\xfe\n",
    )
    .unwrap();
    b.retitle("1", "Breaks on Thursdays too");
    for args in [&["issue", "sync"][..], &["issue", "sync", "--full"][..]] {
        let o = suite::run(&b, args, &[], None);
        assert_eq!(o.code, 0, "{args:?}: {}", o.stderr);
        assert!(
            o.stderr.contains("2.md") && o.stderr.contains("passed over"),
            "{}",
            o.stderr
        );
    }
    let list = b.p.ok(&["issue", "list"]);
    assert!(list.contains("Breaks on Thursdays too"), "{list}");
    assert!(
        list.contains("An idea about the timer"),
        "kept as last read: {list}"
    );
    let o = suite::run(&b, &["doctor", "--only", "tracker"], &[], None);
    assert!(
        o.stdout.contains("2.md") && o.stdout.contains("tracker.notes.items"),
        "{}",
        o.stdout
    );
}

/// An item whose file is there but does not parse is passed over by the tracker, not gone
/// from it: a full sync keeps its last-read copy and names it, and takes it in once mended.
fn a_full_sync_keeps_an_unreadable_item_as_last_read() {
    let b = Files::new("");
    b.p.ok(&["issue", "sync"]);
    std::thread::sleep(std::time::Duration::from_millis(20));
    b.p.write(
        "tracker/1.md",
        "+++\ntitle = \"unclosed\n+++\nA bad edit.\n",
    );
    let o = suite::run(&b, &["issue", "sync", "--full"], &[], None);
    assert_eq!(o.code, 0, "{} {}", o.stdout, o.stderr);
    assert!(
        o.stderr.contains("1.md") && o.stderr.contains("passed over"),
        "{}",
        o.stderr
    );
    assert!(!o.stdout.contains("removed"), "{}", o.stdout);
    let copy = b.copy();
    for f in ["1.md", "items/1.json", "raw/1.json"] {
        assert!(copy.join(f).exists(), "{f} is gone");
    }
    let list = b.p.ok(&["issue", "list"]);
    assert!(
        list.contains("1 [open] The thing breaks on Tuesdays"),
        "{list}"
    );
    assert!(b.p.ok(&["issue", "view", "1"]).contains("It breaks."));
    std::thread::sleep(std::time::Duration::from_millis(20));
    b.p.write(
        "tracker/1.md",
        "+++\ntitle = \"Mended\"\n+++\nA good edit.\n",
    );
    b.p.ok(&["issue", "sync", "--full"]);
    assert!(b.p.ok(&["issue", "list"]).contains("1 [open] Mended"));
}

/// A waiting write whose in-flight mark cannot be kept (the store cannot be written: a
/// full disk, a directory made read-only) is not sent, and waits as it was.
fn a_write_whose_mark_cannot_be_kept_is_not_sent() {
    use std::os::unix::fs::PermissionsExt;
    let b = Files::new("");
    suite::requests(&b, "writes = \"queue\"\nretry = { times = 0 }");
    b.p.ok(&["issue", "sync"]);
    // Sent once while all is well, so every lock file the send takes is there already.
    let o = suite::run(&b, &["issue", "comment", "1", "-"], &[], Some("First."));
    assert_eq!(o.code, 0, "{}", o.stderr);
    let before = b.comments("1").len();
    b.away();
    let o = suite::run(&b, &["issue", "comment", "1", "-"], &[], Some("Held."));
    assert!(o.stderr.contains("NOT SENT"), "{}", o.stderr);
    b.back();
    let copy = b.copy();
    let set = |mode| std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(mode));
    set(0o555).unwrap();
    // Where the directory is still writable (a user who passes permissions), it shows nothing.
    if std::fs::write(copy.join(".probe"), "").is_ok() {
        set(0o755).unwrap();
        eprintln!("(passed over: permissions are not kept for this user)");
        return;
    }
    let o = suite::run(&b, &["issue", "pending", "--send"], &[], None);
    set(0o755).unwrap();
    assert_eq!(b.comments("1").len(), before, "not sent: {}", o.stderr);
    assert!(o.stderr.contains("not sent"), "{}", o.stderr);
    let pending = b.p.ok(&["issue", "pending"]);
    assert!(
        pending.contains("Held") || pending.contains("comment"),
        "still waits: {pending}"
    );
    assert!(!pending.contains("may have been"), "{pending}");
    let o = suite::run(&b, &["issue", "pending", "--send"], &[], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(&b.comments("1")[before..], ["Held."]);
}

/// A query past its time is stopped, saying which setting bounds it.
fn a_query_past_its_time_is_stopped() {
    if !cfg!(feature = "sql") {
        return;
    }
    let b = Files::new("[trackers.notes.index]\nquery_timeout = \"1 s\"\n");
    b.p.ok(&["issue", "sync"]);
    let mut c = b.p.command(&[
        "issue",
        "sql",
        "SELECT length(repeat('x', 2000000000)) AS n",
    ]);
    c.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = c.spawn().unwrap();
    let t0 = std::time::Instant::now();
    while child.try_wait().unwrap().is_none() {
        if t0.elapsed().as_secs() > 90 {
            child.kill().unwrap();
            panic!("the query was never stopped");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let o = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_ne!(o.status.code(), Some(0), "{err}");
    assert!(err.contains("query_timeout"), "{err}");
}

/// The outbox's property (`suite::outbox_property`) on the files tracker, where a sender
/// killed is one killed between its mark and its send (a files write is a local rename).
fn the_outbox_sends_nothing_twice_and_nothing_refused() {
    suite::outbox_property(&|| Box::new(Files::new("")), OUTBOX_CASES);
}

/// 24 cases, about a minute: with the suite's weights, every run caught each fault the outbox's
/// rules were broken to show.
const OUTBOX_CASES: u32 = 24;

#[expect(
    clippy::too_many_lines,
    reason = "one test: its steps and the checks after each share its state"
)]
fn main() {
    suite::hold_if_asked();
    let mut tests: Vec<(String, Box<dyn Fn()>)> = suite::TESTS
        .iter()
        .map(|(name, f)| {
            let f = *f;
            (
                format!("suite::{name}"),
                Box::new(move || f(&Files::new(""))) as Box<dyn Fn()>,
            )
        })
        .collect();
    for (name, f) in [
        (
            "a_write_is_kept_in_the_files_format",
            a_write_is_kept_in_the_files_format as fn(),
        ),
        (
            "a_sub_item_made_while_the_tracker_is_away_waits",
            a_sub_item_made_while_the_tracker_is_away_waits,
        ),
        (
            "a_write_to_a_create_its_own_drain_sends_goes_to_the_real_key",
            a_write_to_a_create_its_own_drain_sends_goes_to_the_real_key,
        ),
        (
            "a_create_sent_by_another_command_is_still_named_by_its_local_key",
            a_create_sent_by_another_command_is_still_named_by_its_local_key,
        ),
        (
            "a_create_found_made_is_recorded_and_its_writes_follow_it",
            a_create_found_made_is_recorded_and_its_writes_follow_it,
        ),
        (
            "drop_and_made_wait_for_another_sender",
            drop_and_made_wait_for_another_sender,
        ),
        (
            "nothing_read_reaches_the_terminal_raw",
            nothing_read_reaches_the_terminal_raw,
        ),
        (
            "a_comment_cannot_forge_another",
            a_comment_cannot_forge_another,
        ),
        ("a_title_is_one_line", a_title_is_one_line),
        ("view_as_json_is_the_item", view_as_json_is_the_item),
        (
            "what_goes_out_is_stamped_and_refused_whole",
            what_goes_out_is_stamped_and_refused_whole,
        ),
        (
            "nothing_refused_or_unfilled_ever_reaches_the_tracker",
            nothing_refused_or_unfilled_ever_reaches_the_tracker,
        ),
        (
            "an_archive_made_for_another_tracker_is_never_read",
            an_archive_made_for_another_tracker_is_never_read,
        ),
        (
            "the_archive_never_changes_an_answer",
            the_archive_never_changes_an_answer,
        ),
        (
            "the_beds_retitle_follows_an_item_lt_wrote_back",
            the_beds_retitle_follows_an_item_lt_wrote_back,
        ),
        (
            "a_pages_record_naming_another_file_removes_nothing",
            a_pages_record_naming_another_file_removes_nothing,
        ),
        (
            "a_key_a_command_names_passes_the_one_check",
            a_key_a_command_names_passes_the_one_check,
        ),
        (
            "a_state_naming_what_is_no_items_key_is_refused_whole",
            a_state_naming_what_is_no_items_key_is_refused_whole,
        ),
        (
            "contents_naming_what_is_not_an_archives_are_refused_whole",
            contents_naming_what_is_not_an_archives_are_refused_whole,
        ),
        (
            "the_copys_own_names_are_never_an_items",
            the_copys_own_names_are_never_an_items,
        ),
        (
            "doctor_finds_an_archive_that_does_not_read_back",
            doctor_finds_an_archive_that_does_not_read_back,
        ),
        (
            "a_hand_edit_is_picked_up_by_the_next_sync",
            a_hand_edit_is_picked_up_by_the_next_sync,
        ),
        (
            "a_broken_item_is_passed_over_and_named",
            a_broken_item_is_passed_over_and_named,
        ),
        (
            "the_pages_are_exported_where_allowed_and_never_read_back",
            the_pages_are_exported_where_allowed_and_never_read_back,
        ),
        (
            "the_pages_export_writes_over_nothing_of_a_persons",
            the_pages_export_writes_over_nothing_of_a_persons,
        ),
        (
            "a_persons_files_beside_the_pages_are_never_touched",
            a_persons_files_beside_the_pages_are_never_touched,
        ),
        (
            "the_widest_context_is_every_line",
            the_widest_context_is_every_line,
        ),
        (
            "an_item_that_is_not_utf8_is_passed_over_and_named",
            an_item_that_is_not_utf8_is_passed_over_and_named,
        ),
        (
            "a_full_sync_keeps_an_unreadable_item_as_last_read",
            a_full_sync_keeps_an_unreadable_item_as_last_read,
        ),
        (
            "a_write_whose_mark_cannot_be_kept_is_not_sent",
            a_write_whose_mark_cannot_be_kept_is_not_sent,
        ),
        (
            "a_query_past_its_time_is_stopped",
            a_query_past_its_time_is_stopped,
        ),
        (
            "the_outbox_sends_nothing_twice_and_nothing_refused",
            the_outbox_sends_nothing_twice_and_nothing_refused,
        ),
        (
            "a_tracker_that_cannot_write_refuses_before_sending",
            a_tracker_that_cannot_write_refuses_before_sending,
        ),
        (
            "one_of_several_trackers_is_chosen",
            one_of_several_trackers_is_chosen,
        ),
        (
            "the_old_github_table_says_what_to_write",
            the_old_github_table_says_what_to_write,
        ),
        (
            "a_directory_outside_the_project_waits_for_allow",
            a_directory_outside_the_project_waits_for_allow,
        ),
        (
            "any_writes_leave_the_copy_as_the_tracker",
            any_writes_leave_the_copy_as_the_tracker,
        ),
    ] {
        tests.push((name.to_string(), Box::new(f)));
    }
    suite::main_with(tests);
}
