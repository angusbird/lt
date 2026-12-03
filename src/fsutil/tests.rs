use super::*;
use std::fs;
use std::time::Duration;

/// A place, a directory outside it with a file of value, and the rule in force in this
/// test's thread alone.
fn guarded() -> (tempfile::TempDir, tempfile::TempDir, PathBuf) {
    let place = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim");
    std::fs::write(&victim, "precious").unwrap();
    guard_writes();
    assert!(
        write_by_rename(&place.path().join("early"), b"x").is_err(),
        "no place yet"
    );
    set_places(&[Place::dir(place.path())]);
    set_places(&[Place::dir(outside.path())]);
    (place, outside, victim)
}

/// In the data directory only its `runs/` is a place: a write beside it (an old
/// layout's `issues/` or `shims/`) is refused, not merely never made; and the data
/// directory itself a link, where it is strict, is never followed.
#[test]
fn only_the_records_directory_is_a_place_in_the_data_directory() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join(".linear-time");
    let elsewhere = root.path().join("elsewhere");
    std::fs::create_dir_all(elsewhere.join("runs")).unwrap();
    guard_writes();
    set_places(&[Place::dir_within(&data, &data.join("runs"), true)]);
    append_line(&data.join("runs/runs-x.jsonl"), "{}").unwrap();
    assert!(write_by_rename(&data.join("issues/notes/outbox.json"), b"{}").is_err());
    assert!(make_dir(&data.join("shims")).is_err());
    assert!(write_by_rename(&data.join("stray.json"), b"{}").is_err());
    std::fs::remove_dir_all(&data).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &data).unwrap();
    assert!(append_line(&data.join("runs/runs-y.jsonl"), "{}").is_err());
    assert_eq!(
        std::fs::read_dir(elsewhere.join("runs")).unwrap().count(),
        0
    );
}

/// With the rule in force, nothing is written outside the places, whether asked
/// for outright or led there by a link at any component; inside, all is as before.
#[test]
fn the_rule_keeps_every_write_in_its_places() {
    let (place, outside, victim) = guarded();
    let p = place.path();
    // Inside: every kind of write.
    write_by_rename(&p.join("a/b.json"), b"{}").unwrap();
    append_line(&p.join("a/c.jsonl"), "{}").unwrap();
    drop(Lock::take(&p.join("a/.lock"), Duration::ZERO).unwrap());
    make_dir(&p.join("d/e")).unwrap();
    remove(&p.join("a/b.json")).unwrap();
    remove_dir_all(&p.join("d")).unwrap();
    // Outside, asked for outright.
    assert!(write_by_rename(&outside.path().join("x"), b"x").is_err());
    assert!(make_dir(&outside.path().join("y")).is_err());
    assert!(remove(&victim).is_err());
    // A link at the last component, and a link to a directory on the way.
    std::os::unix::fs::symlink(&victim, p.join("link.lock")).unwrap();
    std::os::unix::fs::symlink(&victim, p.join("link.jsonl")).unwrap();
    std::os::unix::fs::symlink(outside.path(), p.join("dir")).unwrap();
    let e = Lock::take(&p.join("link.lock"), Duration::ZERO)
        .err()
        .unwrap();
    assert!(e.0.contains("is a link"), "{e}");
    assert!(append_line(&p.join("link.jsonl"), "{}").is_err());
    assert!(write_by_rename(&p.join("dir/new"), b"x").is_err());
    assert!(append_line(&p.join("dir/victim"), "{}").is_err());
    assert!(Lock::take(&p.join("dir/.lock"), Duration::ZERO).is_err());
    assert!(make_dir(&p.join("dir/sub")).is_err());
    assert!(remove(&p.join("dir/victim")).is_err());
    assert!(
        remove_dir_all(&p.join("dir")).is_ok(),
        "the link itself goes"
    );
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious");
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 1);
    // A link that leads nowhere is refused, never written through, and so is a loop of links:
    // each said in its own words.
    std::os::unix::fs::symlink(outside.path().join("nowhere"), p.join("gone")).unwrap();
    let e = write_by_rename(&p.join("gone/x"), b"x").unwrap_err();
    assert!(e.0.contains("a link that leads nowhere"), "{}", e.0);
    assert_eq!(resolve(&p.join("gone/x")), Err(Unresolved::Dangling));
    std::os::unix::fs::symlink(p.join("round"), p.join("round")).unwrap();
    let e = write_by_rename(&p.join("round/x"), b"x").unwrap_err();
    assert!(e.0.contains("a loop of links"), "{}", e.0);
    assert_eq!(resolve(&p.join("round/x")), Err(Unresolved::Loop));
    // What the person names is a place.
    named(&outside.path().join("named.md"), false);
    write_by_rename(&outside.path().join("named.md"), b"ok").unwrap();
    assert!(
        write_by_rename(&outside.path().join("other.md"), b"x").is_err(),
        "a named file is that file alone"
    );
}

/// Below a place no link is followed, even one that stays inside it; nothing in a
/// git directory is a place, whatever names it; a project's own place may not itself be
/// a link.
#[test]
fn no_link_below_a_place_and_never_a_git_directory() {
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    std::fs::create_dir_all(r.join(".git/hooks")).unwrap();
    std::fs::create_dir_all(r.join("data/runs")).unwrap();
    std::os::unix::fs::symlink(r.join(".git/hooks"), r.join("data/shims")).unwrap();
    std::os::unix::fs::symlink(r.join("data/runs"), r.join("data/alias")).unwrap();
    std::os::unix::fs::symlink(r.join(".git/hooks"), r.join("linked-data")).unwrap();
    guard_writes();
    set_places(&[
        Place::strict_dir(&r.join("data")),
        Place::strict_dir(&r.join("linked-data")),
        Place::File(r.join("kept.toml")),
        Place::dir(&r.join(".git")),
    ]);
    write_by_rename(&r.join("data/runs/a"), b"x").unwrap();
    write_by_rename(&r.join("kept.toml"), b"x").unwrap();
    let e = write_by_rename(&r.join("data/shims/pre-commit"), b"x")
        .err()
        .unwrap();
    assert!(
        e.0.contains("git directory") || e.0.contains("is a link"),
        "{e}"
    );
    let e = write_by_rename(&r.join("data/alias/b"), b"x")
        .err()
        .unwrap();
    assert!(e.0.contains("is a link"), "inside, and still refused: {e}");
    assert!(write_by_rename(&r.join("linked-data/c"), b"x").is_err());
    assert!(
        write_by_rename(&r.join(".git/config"), b"x").is_err(),
        "named, and never"
    );
    assert!(write_by_rename(&r.join("other.toml"), b"x").is_err());
    named(&r.join(".git/x"), false);
    assert!(write_by_rename(&r.join(".git/x"), b"x").is_err());
    assert_eq!(std::fs::read_dir(r.join(".git/hooks")).unwrap().count(), 0);
}

/// A lock is never truncated or written: a file already there keeps what it holds.
#[test]
fn a_lock_writes_nothing() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("held.lock");
    std::fs::write(&f, "kept").unwrap();
    drop(Lock::take(&f, Duration::ZERO).unwrap());
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "kept");
}

/// Off (a library's caller, or a test that does not turn it on), nothing is held back.
#[test]
fn without_the_rule_a_caller_writes_where_it_asks() {
    let d = tempfile::tempdir().unwrap();
    write_by_rename(&d.path().join("x"), b"x").unwrap();
}

#[test]
fn nearest_word() {
    assert_eq!(
        nearest("estimte", ["estimate", "ends", "date"]),
        Some("estimate")
    );
    assert_eq!(nearest("dte", ["date", "time", "now"]), Some("date"));
    assert_eq!(nearest("zebra", ["date", "time", "now"]), None);
}

#[test]
fn rename_keeps_mode_and_leaves_no_temporary() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f");
    fs::write(&p, "old").unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    write_by_rename(&p, b"new").unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), "new");
    assert_eq!(
        fs::metadata(&p).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
}

#[test]
fn a_held_lock_is_waited_on_and_a_dropped_one_taken() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("lock");
    let first = Lock::take(&p, Duration::ZERO).unwrap();
    assert!(first.is_some());
    assert!(
        Lock::take(&p, Duration::from_millis(250))
            .unwrap()
            .is_none()
    );
    drop(first);
    assert!(Lock::take(&p, Duration::ZERO).unwrap().is_some());
}

#[test]
fn this_process_is_alive() {
    assert!(pid_alive(i64::from(std::process::id())));
    assert!(!pid_alive(0));
    // Its start is read, and stays the same while it lives.
    let me = process_started(std::process::id());
    assert!(me.is_some_and(|s| s > 0));
    assert_eq!(process_started(std::process::id()), me);
}

/// A directory another process makes while `real_path` looks at it is a directory, never "a
/// link that leads nowhere". Its look canonicalized the path (not there yet), then found it
/// there (made a moment after) and took it for a dangling link, so the guard refused a write
/// into a directory being made by another `lt` at the same moment: one of many `lt add`s at
/// once failed on Linux. Here one thread makes directories one after another; before each, it
/// says which it makes next and waits until the others have each begun resolving a path below
/// it, so they are in the midst of their looks when it is made. None may be taken for a link.
#[test]
fn a_directory_made_meanwhile_is_never_a_dangling_link() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    const READERS: usize = 4;
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let n = 2_000;
    let next = AtomicUsize::new(0);
    let looks = AtomicUsize::new(0);
    let done = AtomicBool::new(false);
    let wrong = std::sync::Mutex::new(vec![]);
    std::thread::scope(|s| {
        s.spawn(|| {
            for i in 0..n {
                looks.store(0, SeqCst);
                next.store(i, SeqCst);
                // Each reader on this directory at least twice, or a moment at most.
                let since = std::time::Instant::now();
                while looks.load(SeqCst) < 2 * READERS && since.elapsed() < Duration::from_millis(2)
                {
                    std::hint::spin_loop();
                }
                fs::create_dir(base.join(format!("d{i}"))).unwrap();
            }
            done.store(true, SeqCst);
        });
        for _ in 0..READERS {
            s.spawn(|| {
                while !done.load(SeqCst) {
                    let i = next.load(SeqCst);
                    let p = base.join(format!("d{i}")).join("runs");
                    if real_path(&p).is_none() {
                        wrong.lock().unwrap().push(p.display().to_string());
                    }
                    if next.load(SeqCst) == i {
                        looks.fetch_add(1, SeqCst);
                    }
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(
        wrong.is_empty(),
        "{} resolutions took a directory being made for a dangling link, first {:?}",
        wrong.len(),
        wrong.first()
    );
}

/// Waits until the child `pid` has exited, without reaping it: it is then a zombie, which
/// `kill(pid, 0)` still answers for until its parent reaps it.
fn exited_not_reaped(pid: u32) {
    // SAFETY: a zeroed siginfo_t is a valid value of a plain C struct.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: waitid writes the siginfo_t given; WNOWAIT leaves the child to be reaped.
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            libc::id_t::from(pid),
            &raw mut info,
            libc::WEXITED | libc::WNOWAIT,
        )
    };
    assert_eq!(r, 0, "{}", std::io::Error::last_os_error());
}

/// A process that has exited and is not yet reaped (a zombie) is over: not alive, with no start,
/// not the process it was, whatever `kill(pid, 0)` says of it. Its parent may reap it late (a
/// shell at its next prompt, a drain at its next look).
#[test]
fn a_process_exited_and_not_yet_reaped_is_not_alive() {
    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", "sleep 0.2"])
        .spawn()
        .unwrap();
    let pid = child.id();
    let start = process_started(pid);
    assert!(start.is_some());
    exited_not_reaped(pid);
    assert!(!pid_alive(i64::from(pid)));
    assert_eq!(process_started(pid), None);
    assert!(!process_is(i64::from(pid), start));
    child.wait().unwrap();
}

/// A group whose leader has exited and is not yet reaped, with another of it still running, is
/// still the group it was: the zombie leader is gone, and the member left counts.
#[test]
fn a_group_whose_leader_is_a_zombie_lives_while_a_member_runs() {
    use std::os::unix::process::CommandExt;
    let mut leader = std::process::Command::new("/bin/sh")
        .args(["-c", "sleep 30 & sleep 0.3"])
        .process_group(0)
        .spawn()
        .unwrap();
    let g = leader.id();
    let start = process_started(g);
    assert!(start.is_some());
    exited_not_reaped(g);
    let lives = group_lives(i64::from(g), start);
    // SAFETY: KILL to the test's own group alone, the member it left.
    unsafe { libc::kill(-libc::pid_t::try_from(g).unwrap(), libc::SIGKILL) };
    leader.wait().unwrap();
    assert!(lives, "its member still runs");
}

/// A group whose leader has exited and been reaped, with a member it left running (a shell that
/// backgrounded a child and exited), lives: `kill(-g, 0)`'s answer stands there, as it did
/// before zombies were told apart.
#[test]
fn a_group_whose_leader_is_reaped_lives_while_a_member_runs() {
    use std::os::unix::process::CommandExt;
    // The leader waits on its input, so its start is read while it lives; closed, it exits.
    let mut leader = std::process::Command::new("/bin/sh")
        .args(["-c", "sleep 30 & read -r _"])
        .stdin(std::process::Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let g = leader.id();
    let start = process_started(g);
    assert!(start.is_some());
    drop(leader.stdin.take());
    leader.wait().unwrap();
    let lives = group_lives(i64::from(g), start);
    // SAFETY: KILL to the test's own group alone, the member it left.
    unsafe { libc::kill(-libc::pid_t::try_from(g).unwrap(), libc::SIGKILL) };
    assert!(lives, "its member still runs");
}

/// A group whose only process is its leader, exited and not yet reaped, does not live: a
/// process that has exited is not running, whoever has yet to reap it (`kill(-g, 0)` still
/// answers for such a group on Linux).
#[test]
fn a_group_whose_only_process_is_its_zombie_leader_does_not_live() {
    use std::os::unix::process::CommandExt;
    let mut leader = std::process::Command::new("/bin/sh")
        .args(["-c", "sleep 0.2"])
        .process_group(0)
        .spawn()
        .unwrap();
    let g = leader.id();
    let start = process_started(g);
    assert!(start.is_some());
    exited_not_reaped(g);
    let lives = group_lives(i64::from(g), start);
    leader.wait().unwrap();
    assert!(!lives, "nothing of it runs");
}

/// A command that has ended past its deadline is not read: the deadline is asked before the
/// child is reaped, so how quickly it ended changes nothing. The child here has exited (waited
/// for without reaping it) before the deadline, already past, is asked.
#[test]
fn a_child_ended_past_its_deadline_is_not_read() {
    use std::process::{Command, Stdio};
    let child = Command::new("sh")
        .args(["-c", "echo dirty"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = libc::id_t::try_from(child.id()).unwrap();
    // SAFETY: waitid with WNOWAIT only waits for the child to exit, leaving it to be reaped.
    let waited = unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        libc::waitid(
            libc::P_PID,
            pid,
            &raw mut info,
            libc::WEXITED | libc::WNOWAIT,
        )
    };
    assert_eq!(waited, 0, "the child exited");
    let past = std::time::Instant::now();
    assert_eq!(process::read_within(child, past), None);
}
