// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs held for later (`lt queue hold`, `held`, `show`, `cancel`) and their windows: the plan's
//! times and warnings on the stood-still clock (2031-03-04 10:00 UTC, a Tuesday), the
//! configuration's refusals, `{{queue start #N}}`, and a build without the feature.

mod common;

use common::{MadeUp, Project};

const NIGHT: &str = "[time]\nzone = \"UTC\"\n[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"08:30\"\nend_by = \"09:00\"\n";

fn project(windows: &str) -> Project {
    let p = Project::new(Some(windows));
    for _ in 0..5 {
        p.made_up(MadeUp::kind("ci", 30.0));
        p.made_up(MadeUp::kind("bench", 60.0));
    }
    p
}

/// The configuration is read in every build, and refuses a window it cannot open.
#[test]
fn a_window_it_cannot_open_is_refused_by_name() {
    for (text, says) in [
        ("from = \"00:05\"\n", "from and until are both needed"),
        (
            "from = \"0:05\"\nuntil = \"08:30\"\n",
            "a time of day, two digits each",
        ),
        (
            "from = \"08:30\"\nuntil = \"08:30\"\n",
            "a window must last",
        ),
        (
            "from = \"22:00\"\nuntil = \"06:00\"\nend_by = \"05:00\"\n",
            "end_by comes before until",
        ),
        (
            "from = \"00:05\"\nuntil = \"08:30\"\ndays = [\"tues\"]\n",
            "\"tues\" is none of mon",
        ),
        (
            "from = \"00:05\"\nuntil = \"08:30\"\ndays = []\n",
            "opens never",
        ),
        (
            "from = \"00:05\"\nuntil = \"08:30\"\nat_once = 0\n",
            "at least 1",
        ),
        (
            "from = \"+1:30\"\nuntil = \"08:30\"\n",
            "a time of day, two digits each",
        ),
        (
            "from = \"00:05\"\nuntil = \"08:30\"\nat_once = 65\n",
            "at most 64",
        ),
    ] {
        let p = Project::new(Some(&format!("[queue.windows.night]\n{text}")));
        let e = p.fails(&["now"]);
        assert!(
            e.contains("[queue.windows.night]") && e.contains(says),
            "{text}: {e}"
        );
    }
    let p = Project::new(Some(
        "[queues.other.windows.night]\nfrom = \"00:05\"\nuntil = \"08:30\"\n",
    ));
    assert!(
        p.fails(&["now"])
            .contains("windows and held runs are [queue]'s")
    );
}

/// `defer` names a window that is set, and is `[queue]`'s alone: refused where it is read,
/// naming the class and the window, in every build.
#[test]
fn a_defer_naming_no_window_or_under_another_queue_is_refused() {
    // The user's own level: a project's class waits for `lt allow`, and is checked once allowed.
    let p = Project::new(Some(NIGHT));
    let user = p.path().join(".user-config/linear-time");
    std::fs::create_dir_all(&user).unwrap();
    std::fs::write(
        user.join("config.toml"),
        "[queue.classes.heavy]\nkinds = [\"ci\"]\ndefer = \"nowhere\"\n",
    )
    .unwrap();
    let e = p.fails(&["now"]);
    assert!(
        e.contains("[queue.classes.heavy]")
            && e.contains("defer = \"nowhere\"")
            && e.contains("no window"),
        "{e}"
    );
    let p = Project::new(Some(&format!(
        "{NIGHT}[queues.other.classes.c]\nkinds = [\"ci\"]\ndefer = \"night\"\n"
    )));
    let e = p.fails(&["now"]);
    assert!(
        e.contains("[queues.other]") && e.contains("windows and held runs are [queue]'s"),
        "{e}"
    );
}

#[cfg(feature = "held")]
mod held {
    use super::*;

    #[test]
    fn a_held_run_is_given_its_number_and_its_place_in_the_plan() {
        let p = project(NIGHT);
        let o = p.ok(&[
            "queue",
            "hold",
            "--for",
            "main's full ci",
            "--asker",
            "ana",
            "ci",
            "--",
            "make",
            "ci",
        ]);
        // Said before the plan is made, so a failure after it leaves no doubt that it is held.
        assert!(o.starts_with("held #1 for the window night: ci\n"), "{o}");
        assert!(
            o.contains("#1 ci for \"main's full ci\", asked by ana: about 30 min ("),
            "{o}"
        );
        assert!(o.contains("opens 2031-03-05 00:05, starts nothing after 2031-03-05 08:30, should be done by 2031-03-05 09:00"), "{o}");
        let o = p.ok(&[
            "queue",
            "hold",
            "--for",
            "the benchmarks",
            "bench",
            "--",
            "make",
            "bench",
        ]);
        assert!(o.starts_with("held #2 for the window night"), "{o}");
        let o = p.ok(&["queue", "held"]);
        assert!(
            o.contains("#1 ci for \"main's full ci\", asked by ana: about 30 min"),
            "{o}"
        );
        assert!(o.contains("2031-03-05 00:05 to 2031-03-05 00:35"), "{o}");
        assert!(
            o.contains("#2 bench for \"the benchmarks\": about 1 h 00 min"),
            "{o}"
        );
        assert!(o.contains("2031-03-05 00:35 to 2031-03-05 01:35"), "{o}");
        assert!(!o.contains("warning"), "{o}");
        let show = p.ok(&["queue", "show", "#1"]);
        for want in [
            "#1 ci: held",
            "for: main's full ci",
            "asked by: ana",
            "runs: make ci",
            "in: .",
            "held by ana",
        ] {
            assert!(show.contains(want), "{want}: {show}");
        }
        let v: serde_json::Value =
            serde_json::from_str(p.ok(&["queue", "held", "--json"]).trim()).unwrap();
        assert_eq!(v["plans"][0]["rows"][1]["id"], 2, "{v}");
    }

    /// Where the queue has classes, each run's line says the class its start would wait in
    /// (a class it named when held, else the one its kind or call matches), and the plan warns
    /// of a run no class names: it would wait in the class `default`. `--json` gives each row's
    /// class and why. Without classes, the lines are as before.
    #[test]
    fn the_plan_names_each_runs_class_and_warns_of_default() {
        let p = project(&format!(
            "{NIGHT}[queue.classes.heavy]\nkinds = [\"ci\"]\nat_once = 1\n[queue.classes.light]\nkinds = [\"lint\"]\n"
        ));
        p.ok(&["allow", "--yes"]);
        p.ok(&["queue", "hold", "--for", "a", "ci", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "b", "bench", "--", "true"]);
        let o = p.ok(&["queue", "held"]);
        let line = |n: &str| {
            o.lines()
                .find(|l| l.trim_start().starts_with(n))
                .unwrap_or_else(|| panic!("{n}: {o}"))
                .to_string()
        };
        assert!(line("#1").ends_with("; in the class heavy"), "{o}");
        assert!(line("#2").ends_with("; in the class default"), "{o}");
        assert!(
            o.contains("warning: #2 would wait in the class default: no class's kinds, calls or when match it"),
            "{o}"
        );
        assert!(!o.contains("warning: #1"), "{o}");
        let v: serde_json::Value =
            serde_json::from_str(p.ok(&["queue", "held", "--json"]).trim()).unwrap();
        assert_eq!(v["plans"][0]["rows"][0]["class"], "heavy", "{v}");
        assert_eq!(v["plans"][0]["rows"][1]["class"], "default", "{v}");
        assert!(v["plans"][0]["rows"][0]["class_why"].is_string(), "{v}");
    }

    /// A held run whose estimate would rest on one other call alone (its call's family holds
    /// runs of a single call that is not its own) has none in the plan: said why, and its times
    /// are a floor (the shape of a wrapper script's one quick run lending its seconds to a long
    /// step). One answered by its very call under other kinds is taken, and marked borrowed.
    #[test]
    fn the_plan_takes_no_estimate_resting_on_one_other_call() {
        let p = project(NIGHT);
        p.made_up(MadeUp {
            kind: Some("trial"),
            ..MadeUp::call("step.sh --raw -- echo hi", 0.05)
        });
        for _ in 0..4 {
            p.made_up(MadeUp {
                kind: Some("older"),
                ..MadeUp::call("wrap.sh go", 20.0)
            });
        }
        p.ok(&[
            "queue",
            "hold",
            "--for",
            "a",
            "long-step",
            "--",
            "step.sh",
            "--kind",
            "inner",
            "--",
            "sleep",
            "9",
        ]);
        p.ok(&[
            "queue", "hold", "--for", "b", "newer", "--", "wrap.sh", "go",
        ]);
        let o = p.ok(&["queue", "held"]);
        assert!(
            o.contains("#1 long-step for \"a\": no estimate: the only runs like it are of one other call, `step.sh --raw -- echo hi` (1 run);"),
            "{o}"
        );
        assert!(
            o.contains("#2 newer for \"b\": about 20 min (")
                && o.contains("borrowed: from 4 runs of the call `wrap.sh go` under other kinds")
                && o.contains("none of `newer`'s own"),
            "{o}"
        );
        // A stamp says the same of it, and of the run after it.
        let st = p.run(&["stamp", "-"], Some("{{queue end #1}}"));
        assert_ne!(st.code, 0, "{}", st.stdout);
        assert!(
            st.stderr.contains("#1 has no estimate (the only runs like it are of one other call, `step.sh --raw -- echo hi`, 1 run)"),
            "{}",
            st.stderr
        );
        let st = p.run(&["stamp", "-"], Some("{{queue start #2}}"));
        assert_ne!(st.code, 0, "{}", st.stdout);
        assert!(
            st.stderr.contains("#1 before #2 in its window has no estimate (the only runs like it are of one other call, `step.sh --raw -- echo hi`, 1 run)"),
            "{}",
            st.stderr
        );
        assert!(
            o.contains("warning: #1 has no estimate: the only runs like it are of one other call"),
            "{o}"
        );
        assert!(o.contains("warning: #2 has a borrowed estimate"), "{o}");
        let v: serde_json::Value =
            serde_json::from_str(p.ok(&["queue", "held", "--json"]).trim()).unwrap();
        let rows = &v["plans"][0]["rows"];
        assert!(rows[0]["minutes"].is_null(), "{v}");
        assert_eq!(rows[0]["refused"]["calls"], 1, "{v}");
        assert_eq!(rows[1]["borrowing"]["from"], "call", "{v}");
        // `borrowed` stays a string, as lt 1.1.0 gave it: the words it is borrowed from.
        assert_eq!(rows[1]["borrowed"], "wrap.sh go", "{v}");
    }

    #[test]
    fn two_at_once_go_side_by_side() {
        let p = project(&format!("{NIGHT}at_once = 2\n"));
        p.ok(&["queue", "hold", "--for", "a", "bench", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "b", "ci", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "c", "ci", "--", "true"]);
        let o = p.ok(&["queue", "held"]);
        assert!(
            o.contains("#1 bench for \"a\"") && o.contains("00:05 to 2031-03-05 01:05"),
            "{o}"
        );
        // #3 takes the lane #2 frees at 00:35, not the one #1 holds till 01:05.
        let three = o.lines().find(|l| l.contains("#3")).unwrap();
        assert!(
            three.ends_with("2031-03-05 00:35 to 2031-03-05 01:05"),
            "{three}"
        );
    }

    #[test]
    fn the_plan_says_what_will_not_fit() {
        let p = project(
            "[time]\nzone = \"UTC\"\n[queue.windows.short]\nfrom = \"00:05\"\nuntil = \"01:00\"\nend_by = \"01:30\"\n",
        );
        p.ok(&["queue", "hold", "--for", "a", "bench", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "b", "bench", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "c", "never-run", "--", "true"]);
        let o = p.ok(&["queue", "held"]);
        assert!(
            o.contains(
                "warning: #3 would start about 2031-03-05 02:05, after until (2031-03-05 01:00)"
            ),
            "{o}"
        );
        assert!(o.contains("warning: its runs would end about 2031-03-05 02:05, after end_by (2031-03-05 01:30)"), "{o}");
        // No run of its own: no estimate (a kind's family is itself alone: the record's other
        // kinds lend it nothing), never shown as if it had one, and the times after it a floor.
        assert!(
            o.contains("#3 never-run for \"c\": no estimate; 2031-03-05 02:05 to 2031-03-05 02:05"),
            "{o}"
        );
        assert!(!o.contains("wider family"), "{o}");
        let p = Project::new(Some(NIGHT));
        p.ok(&["queue", "hold", "--for", "a", "never-run", "--", "true"]);
        let o = p.ok(&["queue", "held"]);
        assert!(
            o.contains("warning: #1 has no estimate (no run of its kind or of a call like it): the times are a floor"),
            "{o}"
        );
    }

    #[test]
    fn a_window_across_midnight_open_now_plans_from_now_and_keeps_its_days() {
        // 10:00 on a Tuesday: a window from 22:00 to 11:00 opened on Monday and is going.
        let p = project(
            "[time]\nzone = \"UTC\"\n[queue.windows.long]\nfrom = \"22:00\"\nuntil = \"11:00\"\ndays = [\"mon\"]\n",
        );
        let o = p.ok(&["queue", "hold", "--for", "x", "ci", "--", "true"]);
        assert!(
            o.contains("opens 2031-03-03 22:00, starts nothing after 11:00"),
            "{o}"
        );
        assert!(o.contains("10:00 to 10:30"), "{o}");
        // Only Monday's: past 11:00 it is next Monday's.
        let p = project(
            "[time]\nzone = \"UTC\"\n[queue.windows.long]\nfrom = \"22:00\"\nuntil = \"09:00\"\ndays = [\"mon\"]\n",
        );
        let o = p.ok(&["queue", "hold", "--for", "x", "ci", "--", "true"]);
        assert!(o.contains("opens 2031-03-10 22:00"), "{o}");
    }

    #[test]
    fn a_cancelled_run_leaves_the_plan_and_cannot_be_cancelled_twice() {
        let p = project(NIGHT);
        p.ok(&["queue", "hold", "--for", "a", "bench", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "b", "ci", "--", "true"]);
        assert!(
            p.ok(&["queue", "cancel", "1", "--by", "ana"])
                .contains("#1 cancelled")
        );
        let o = p.ok(&["queue", "held"]);
        assert!(
            !o.contains("#1 ")
                && o.contains("#2 ci for \"b\": about 30 min (")
                && o.contains("00:05 to 2031-03-05 00:35"),
            "{o}"
        );
        assert!(
            p.fails(&["queue", "cancel", "#1"])
                .contains("#1 is cancelled, not held")
        );
        assert!(p.ok(&["queue", "show", "1"]).contains("cancelled by ana"));
        assert!(
            p.fails(&["queue", "show", "7"])
                .contains("no held run #7 here")
        );
        assert!(
            p.fails(&["queue", "show", "x7"])
                .contains("is no held run's id")
        );
    }

    #[test]
    fn a_stamp_reads_a_held_runs_start_and_end() {
        let p = project(NIGHT);
        p.ok(&["queue", "hold", "--for", "a", "bench", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "b", "ci", "--", "true"]);
        let o = p.run(
            &["stamp", "-"],
            Some("{{queue start #2}} {{queue end #2}} {{queue end #1|iso}}"),
        );
        assert_eq!(o.code, 0, "{}", o.stderr);
        assert_eq!(
            o.stdout,
            "2031-03-05 01:05 2031-03-05 01:35 2031-03-05T01:05:00+00:00"
        );
        p.ok(&["queue", "hold", "--for", "c", "never-run", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "d", "ci", "--", "true"]);
        let o = p.run(&["stamp", "-"], Some("{{queue start #4}}"));
        assert_ne!(o.code, 0);
        assert!(
            o.stderr
                .contains("#3 before #4 in its window has no estimate"),
            "{}",
            o.stderr
        );
        p.ok(&["queue", "cancel", "2"]);
        let o = p.run(&["stamp", "-"], Some("{{queue start #2}}"));
        assert!(
            o.stderr.contains("#2 is cancelled: it will not start"),
            "{}",
            o.stderr
        );
    }

    #[test]
    fn hold_asks_for_a_window_it_can_use() {
        let p = project("[time]\nzone = \"UTC\"\n");
        assert!(
            p.fails(&["queue", "hold", "--for", "a", "ci", "--", "true"])
                .contains("no window to hold a run for")
        );
        let p = project(&format!(
            "{NIGHT}[queue.windows.noon]\nfrom = \"12:00\"\nuntil = \"13:00\"\n"
        ));
        assert!(
            p.fails(&["queue", "hold", "--for", "a", "ci", "--", "true"])
                .contains("name the window (--window): there are night, noon")
        );
        assert!(
            p.fails(&[
                "queue", "hold", "--window", "nigt", "--for", "a", "ci", "--", "true"
            ])
            .contains("did you mean \"night\"")
        );
        assert!(
            p.fails(&[
                "queue", "hold", "--window", "night", "--for", " ", "ci", "--", "true"
            ])
            .contains("--for says what the run is for")
        );
        let p = project(&format!("{NIGHT}[queue.held]\nenabled = false\n"));
        assert!(
            p.fails(&["queue", "hold", "--for", "a", "ci", "--", "true"])
                .contains("[queue.held] enabled = false")
        );
        assert!(
            p.fails(&["queue", "held"])
                .contains("[queue.held] enabled = false")
        );
    }

    /// What a held run will run with is kept as it was: the named variables, set or unset, `PATH`,
    /// the configuration's variable; on disk for the user alone; shown by name, never by value.
    #[test]
    fn a_held_run_keeps_its_environment_for_the_user_alone() {
        use std::os::unix::fs::PermissionsExt;
        let p = project(&format!(
            "{NIGHT}[queue.held]\nenv = [\"LT_HELD_SET\", \"LT_HELD_UNSET\"]\n"
        ));
        let hold = || {
            let mut c = p.command(&["queue", "hold", "--for", "a", "ci", "--", "true"]);
            c.env("LT_HELD_SET", "kept value")
                .env_remove("LT_HELD_UNSET");
            let o = c.output().unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        };
        let read = |n: &str| -> serde_json::Value {
            let f = p.state_dir().join("held").join(n).join("run.json");
            serde_json::from_str(&std::fs::read_to_string(f).unwrap()).unwrap()
        };
        // A project's file names variables to write to disk only once it is allowed.
        hold();
        assert_eq!(read("1")["env"], serde_json::json!({}), "{}", read("1"));
        p.ok(&["allow", "--yes"]);
        hold();
        let dir = p.state_dir().join("held").join("2");
        let run = read("2");
        assert_eq!(run["version"], 1, "{run}");
        assert_eq!(run["env"]["LT_HELD_SET"], "kept value", "{run}");
        assert!(
            run["env"]["LT_HELD_UNSET"].is_null() && run["env"].get("LT_HELD_UNSET").is_some(),
            "{run}"
        );
        assert!(run["path"].is_string(), "{run}");
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join("run.json")), 0o600);
        let show = p.ok(&["queue", "show", "2"]);
        assert!(
        show.contains("environment kept: PATH (as held, the shims first), LT_HELD_SET, LT_HELD_UNSET (unset)"),
        "{show}"
    );
        assert!(!show.contains("kept value"), "{show}");
    }

    #[test]
    fn lts_own_variables_and_path_are_not_named_in_env() {
        for name in [
            "PATH",
            "LINEAR_TIME_GROUP",
            "LINEAR_TIME_DEPTH",
            "LINEAR_TIME_CONFIG",
        ] {
            // A name's shape is no matter of trust: refused wherever the file is read, allowed
            // or not, so `lt allow` never accepts a file every later command refuses.
            let p = Project::new(Some(&format!("[queue.held]\nenv = [\"{name}\"]\n")));
            let e = p.fails(&["now"]);
            if name == "PATH" {
                assert!(e.contains("PATH is kept by lt itself"), "{e}");
            } else {
                // lt's own variables: the two it keeps are named, and that it keeps no other.
                assert!(
                    e.contains(&format!("{name}: lt's own variables are not named here")),
                    "{e}"
                );
                assert!(
                    e.contains("keeps LINEAR_TIME_CONFIG and LINEAR_TIME_GROUP as they were"),
                    "{e}"
                );
            }
            assert!(p.fails(&["allow", "--yes"]).contains("[queue.held] env"));
        }
        let p = Project::new(Some("[queue.held]\nenv = [\"A-B\"]\n"));
        assert!(p.fails(&["now"]).contains("is no variable's name"));
        // lt's own are `LINEAR_TIME_*`: a name that only begins alike is the user's.
        Project::new(Some("[queue.held]\nenv = [\"LINEAR_TIMES\"]\n")).ok(&["now"]);
    }

    /// A kept variable's value, PATH's and the configuration's never leave the file: not in
    /// `show`, `show --json`, `held --json` or `hold --json`.
    #[test]
    fn no_kept_value_is_printed_in_any_form() {
        let p = project(&format!("{NIGHT}[queue.held]\nenv = [\"LT_MARK\"]\n"));
        p.ok(&["allow", "--yes"]);
        let mut c = p.command(&["queue", "hold", "--json", "--for", "a", "ci", "--", "true"]);
        c.env("LT_MARK", "marker-6f1e");
        let o = c.output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let run: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(p.state_dir().join("held/1/run.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            run["env"]["LT_MARK"], "marker-6f1e",
            "kept whole on disk: {run}"
        );
        let path = run["path"].as_str().unwrap().to_string();
        let outs = [
            String::from_utf8_lossy(&o.stdout).into_owned(),
            p.ok(&["queue", "show", "1"]),
            p.ok(&["queue", "show", "1", "--json"]),
            p.ok(&["queue", "held", "--json"]),
        ];
        for out in &outs {
            assert!(!out.contains("marker-6f1e"), "{out}");
            assert!(!out.contains(&path), "PATH's value printed: {out}");
        }
        let v: serde_json::Value = serde_json::from_str(outs[2].trim()).unwrap();
        assert_eq!(v["env"]["LT_MARK"], "kept", "{v}");
        assert_eq!(v["path"], "kept", "{v}");
    }

    /// What lt prints of a held run's command and its words is redacted as the record's is;
    /// on disk it is whole, or the run could not be started.
    #[test]
    fn a_held_runs_command_is_printed_redacted_and_kept_whole() {
        let p = project(NIGHT);
        let o = p.ok(&[
            "queue",
            "hold",
            "--for",
            "deploy with --password hunter2",
            "--asker",
            "ana",
            "ci",
            "--",
            "deploy",
            "--password",
            "hunter2",
        ]);
        let outs = [
            o,
            p.ok(&["queue", "show", "1"]),
            p.ok(&["queue", "show", "1", "--json"]),
            p.ok(&["queue", "held"]),
            p.ok(&["queue", "held", "--json"]),
        ];
        for out in &outs {
            assert!(!out.contains("hunter2"), "{out}");
        }
        let run = std::fs::read_to_string(p.state_dir().join("held/1/run.json")).unwrap();
        assert!(run.contains("hunter2"), "{run}");
    }

    #[test]
    fn a_named_queue_refuses_every_held_key() {
        let p = Project::new(Some("[queues.other.held]\nenv = [\"X\"]\n"));
        assert!(
            p.fails(&["now"])
                .contains("windows and held runs are [queue]'s")
        );
    }

    /// A held-back `env` is said on `hold`, each time: nothing it names was kept.
    #[test]
    fn hold_says_when_env_waits_for_allow() {
        let p = project(&format!("{NIGHT}[queue.held]\nenv = [\"LT_X\"]\n"));
        let o = p.run(&["queue", "hold", "--for", "a", "ci", "--", "true"], None);
        assert_eq!(o.code, 0, "{}", o.stderr);
        assert!(
            o.stderr.contains("[queue.held] env")
                && o.stderr.contains("waits for `lt allow`")
                && o.stderr.contains("nothing it names was kept with #1"),
            "{}",
            o.stderr
        );
        p.ok(&["allow", "--yes"]);
        let o = p.run(&["queue", "hold", "--for", "a", "ci", "--", "true"], None);
        assert!(!o.stderr.contains("lt allow"), "{}", o.stderr);
    }

    /// The version of `run.json`'s format guards this lt's own readers: a run of a later version, and one with an event this
    /// lt does not know, are listed and shown, and never planned, cancelled or stamped.
    #[test]
    fn a_later_form_or_an_unknown_event_is_left_alone() {
        let p = project(NIGHT);
        p.ok(&["queue", "hold", "--for", "a", "ci", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "b", "ci", "--", "true"]);
        let held = p.state_dir().join("held");
        // #2 started by a later lt.
        let ev = held.join("2/events.jsonl");
        let mut text = std::fs::read_to_string(&ev).unwrap();
        text.push_str("{\"event\":\"started\",\"t\":1930384900.0}\n");
        std::fs::write(&ev, text).unwrap();
        // #3 held by a later lt, in a version with a field this one does not know.
        std::fs::create_dir(held.join("3")).unwrap();
        let mut run: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(held.join("1/run.json")).unwrap())
                .unwrap();
        run["version"] = 2.into();
        run["id"] = 3.into();
        run["later"] = "a field of version 2".into();
        std::fs::write(held.join("3/run.json"), run.to_string()).unwrap();
        std::fs::write(
            held.join("3/events.jsonl"),
            "{\"event\":\"held\",\"t\":1930384800.0}\n",
        )
        .unwrap();
        let o = p.ok(&["queue", "held"]);
        assert!(o.contains("#1 ci for \"a\""), "{o}");
        assert!(!o.contains("#2 ci for") && !o.contains("#3 ci for"), "{o}");
        assert!(
            o.contains("#2: started (an event this lt does not know): this lt leaves it alone"),
            "{o}"
        );
        assert!(
            o.contains("#3: held by a later lt (version 2): this lt leaves it alone"),
            "{o}"
        );
        assert!(p.ok(&["queue", "show", "2"]).contains("#2 ci: started"));
        assert!(
            p.ok(&["queue", "show", "3"])
                .contains("#3 ci: held by a later lt (version 2)")
        );
        assert!(
            p.fails(&["queue", "cancel", "2"])
                .contains("#2 is started, not held")
        );
        assert!(
            p.fails(&["queue", "cancel", "3"])
                .contains("held by a later lt (version 2)")
        );
        for n in ["2", "3"] {
            let o = p.run(&["stamp", "-"], Some(&format!("{{{{queue start #{n}}}}}")));
            assert_ne!(o.code, 0, "#{n}: {}", o.stdout);
            assert!(o.stderr.contains("this lt leaves it alone"), "{}", o.stderr);
        }
        // Nothing appended to either.
        assert!(
            !std::fs::read_to_string(held.join("3/events.jsonl"))
                .unwrap()
                .contains("cancelled")
        );
    }

    /// A run half written (its directory, no run.json) is named and passed over.
    #[test]
    fn a_half_written_run_is_named() {
        let p = project(NIGHT);
        p.ok(&["queue", "hold", "--for", "a", "ci", "--", "true"]);
        std::fs::create_dir(p.state_dir().join("held/2")).unwrap();
        let o = p.ok(&["queue", "held"]);
        assert!(
            o.contains("#2: half written (no run.json), passed over"),
            "{o}"
        );
    }

    /// The user's off switch is not undone by a project's file not yet allowed, nor a window the
    /// user set moved by one; a new window applies at once.
    #[test]
    fn a_projects_file_turns_nothing_back_on_and_moves_no_window_until_allowed() {
        let p = project(
            "[time]\nzone = \"UTC\"\n[queue.held]\nenabled = true\n[queue.windows.night]\nfrom = \"22:00\"\nuntil = \"23:00\"\n[queue.windows.noon]\nfrom = \"12:00\"\nuntil = \"13:00\"\n",
        );
        p.write(
            ".user-config/linear-time/config.toml",
            "[queue.held]\nenabled = false\n",
        );
        assert!(
            p.fails(&["queue", "hold", "--for", "a", "ci", "--", "true"])
                .contains("[queue.held] enabled = false")
        );
        p.write(
            ".user-config/linear-time/config.toml",
            "[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"08:30\"\n",
        );
        let o = p.ok(&["queue", "held", "--window", "night"]);
        assert!(o.contains("opens 2031-03-05 00:05"), "{o}");
        // A new window applies at once (today's, shown by its time alone).
        let o = p.ok(&["queue", "held", "--window", "noon"]);
        assert!(o.contains("the window noon: opens 12:00"), "{o}");
        p.ok(&["allow", "--yes"]);
        let o = p.ok(&["queue", "held", "--window", "night"]);
        assert!(o.contains("the window night: opens 22:00"), "{o}");
    }

    /// Runs held for a window no longer set are said whether or not any window is left.
    #[test]
    fn runs_held_for_a_window_removed_are_still_said() {
        let p = project(NIGHT);
        p.ok(&["queue", "hold", "--for", "a", "ci", "--", "true"]);
        p.write("linear-time.toml", "root = true\n[time]\nzone = \"UTC\"\n");
        let o = p.ok(&["queue", "held"]);
        assert!(
            o.contains("held for a window that is no longer set: #1 (for \"night\")"),
            "{o}"
        );
    }

    /// A stamp for a run the plan leaves for the next opening fails, naming why.
    #[test]
    fn a_stamp_for_a_run_past_until_fails() {
        let p = project(
            "[time]\nzone = \"UTC\"\n[queue.windows.short]\nfrom = \"00:05\"\nuntil = \"01:00\"\n",
        );
        p.ok(&["queue", "hold", "--for", "a", "bench", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "b", "bench", "--", "true"]);
        for which in ["start", "end"] {
            let o = p.run(&["stamp", "-"], Some(&format!("{{{{queue {which} #2}}}}")));
            assert_ne!(o.code, 0, "{}", o.stdout);
            assert!(
                o.stderr.contains("#2 would start after until")
                    && o.stderr.contains("left for the next opening"),
                "{}",
                o.stderr
            );
        }
    }

    /// With held runs turned off, `show` and `cancel` still clear what is held; a stamp refuses.
    #[test]
    fn turned_off_show_and_cancel_still_work_and_a_stamp_refuses() {
        let p = project(NIGHT);
        p.ok(&["queue", "hold", "--for", "a", "ci", "--", "true"]);
        p.write(
            "linear-time.toml",
            &format!("root = true\n{NIGHT}[queue.held]\nenabled = false\n"),
        );
        assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: held"));
        let o = p.run(&["stamp", "-"], Some("{{queue start #1}}"));
        assert_ne!(o.code, 0, "{}", o.stdout);
        assert!(o.stderr.contains("enabled = false"), "{}", o.stderr);
        p.ok(&["queue", "cancel", "1"]);
    }

    /// Two windows that overlap, each holding runs, are warned of: each is planned alone.
    #[test]
    fn overlapping_windows_that_both_hold_runs_are_warned_of() {
        let p = project(&format!(
            "{NIGHT}[queue.windows.early]\nfrom = \"00:00\"\nuntil = \"06:00\"\n"
        ));
        let o = p.ok(&["queue", "held"]);
        assert!(!o.contains("overlap"), "{o}");
        p.ok(&[
            "queue", "hold", "--window", "night", "--for", "a", "ci", "--", "true",
        ]);
        p.ok(&[
            "queue", "hold", "--window", "early", "--for", "b", "ci", "--", "true",
        ]);
        let o = p.ok(&["queue", "held"]);
        assert!(
            o.contains("warning: the windows early and night overlap and both hold runs"),
            "{o}"
        );
    }

    /// A window whose `from` falls in the spring change's gap never opens after its `until`.
    #[test]
    fn a_window_in_the_spring_gap_opens_by_its_until() {
        let p = project(
            "[time]\nzone = \"America/Chicago\"\n[queue.windows.gap]\nfrom = \"02:30\"\nuntil = \"03:00\"\ndays = [\"sun\"]\n",
        );
        let o = p.ok(&["queue", "hold", "--for", "a", "ci", "--", "true"]);
        assert!(
            o.contains("opens 2031-03-09 03:00, starts nothing after 2031-03-09 03:00"),
            "{o}"
        );
    }

    /// `--queue NAME` is no word of the held runs' commands: refused, not ignored.
    #[test]
    fn the_held_commands_refuse_a_named_queue() {
        let p = project(NIGHT);
        p.ok(&["queue", "hold", "--for", "a", "ci", "--", "true"]);
        for args in [
            &[
                "queue", "--queue", "x", "hold", "--for", "a", "ci", "--", "true",
            ][..],
            &["queue", "held", "--queue", "x"],
            &["queue", "show", "1", "--queue", "x"],
            &["queue", "cancel", "1", "--queue", "x"],
        ] {
            assert!(
                p.fails(args).contains("held runs are [queue]'s alone"),
                "{args:?}"
            );
        }
    }

    /// The held runs are counted where a state is removed: never without `--force`.
    #[test]
    fn a_state_holding_held_runs_is_removed_only_with_force() {
        let p = project(NIGHT);
        p.ok(&["queue", "hold", "--for", "a", "ci", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "b", "ci", "--", "true"]);
        p.ok(&["queue", "cancel", "2"]);
        let dir = p.state_dir().display().to_string();
        let e = p.fails(&["state", "remove", &dir]);
        assert!(e.contains("1 run(s) held, never started"), "{e}");
        p.ok(&["state", "remove", "--force", &dir]);
    }

    /// The checkout's held runs are held under one configuration: a hold under another is
    /// refused, naming both, while any is still held.
    #[test]
    fn held_runs_are_held_under_one_configuration() {
        let p = project(NIGHT);
        p.ok(&["queue", "hold", "--for", "a", "ci", "--", "true"]);
        let file = p.path().join("linear-time.toml").display().to_string();
        let hold = || {
            let mut c = p.command(&["queue", "hold", "--for", "b", "ci", "--", "true"]);
            c.env("LINEAR_TIME_CONFIG", &file);
            c.output().unwrap()
        };
        let o = hold();
        let e = String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success());
        assert!(
            e.contains("held under LINEAR_TIME_CONFIG unset") && e.contains(&file),
            "{e}"
        );
        p.ok(&["queue", "cancel", "1"]);
        let o = hold();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }

    /// Two holders at once under two configurations: exactly one holds, the other is refused.
    #[test]
    fn of_two_holders_under_two_configurations_one_holds() {
        for round in 0..10 {
            let p = project(NIGHT);
            let file = p.path().join("linear-time.toml").display().to_string();
            let kids: Vec<_> = [None, Some(file)]
                .into_iter()
                .map(|config| {
                    let mut c = p.command(&["queue", "hold", "--for", "x", "ci", "--", "true"]);
                    if let Some(f) = config {
                        c.env("LINEAR_TIME_CONFIG", f);
                    }
                    c.stdout(std::process::Stdio::piped())
                        .stderr(std::process::Stdio::piped());
                    c.spawn().unwrap()
                })
                .collect();
            let outs: Vec<_> = kids
                .into_iter()
                .map(|k| k.wait_with_output().unwrap())
                .collect();
            let held = outs.iter().filter(|o| o.status.success()).count();
            assert_eq!(held, 1, "round {round}: {outs:?}");
            let refused = outs.iter().find(|o| !o.status.success()).unwrap();
            assert!(
                String::from_utf8_lossy(&refused.stderr).contains("were held under"),
                "round {round}: {refused:?}"
            );
        }
    }

    /// The configuration runs are held under is recorded as an absolute path, made from the
    /// holder's working directory: a relative `LINEAR_TIME_CONFIG` and the absolute path to the
    /// same file agree, and the record needs no directory to be read.
    #[test]
    fn a_relative_and_an_absolute_configuration_path_agree() {
        let p = project(NIGHT);
        let file = p.path().join("linear-time.toml");
        for named in ["linear-time.toml", &file.display().to_string()] {
            let o = p
                .command(&["queue", "hold", "--for", "x", "ci", "--", "true"])
                .env("LINEAR_TIME_CONFIG", named)
                .output()
                .unwrap();
            assert!(
                o.status.success(),
                "{named}: {}",
                String::from_utf8_lossy(&o.stderr)
            );
        }
        let rec: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(p.state_dir().join("held/config.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(rec["config"], file.display().to_string(), "{rec}");
    }

    /// Two writers holding at once get a number each, never one between them.
    #[test]
    fn two_holders_at_once_take_two_numbers() {
        let p = project(NIGHT);
        let kids: Vec<_> = (0..6)
            .map(|i| {
                let mut c = p.command(&[
                    "queue",
                    "hold",
                    "--for",
                    &format!("w{i}"),
                    "ci",
                    "--",
                    "true",
                ]);
                c.stdout(std::process::Stdio::piped());
                c.spawn().unwrap()
            })
            .collect();
        let mut ids: Vec<String> = kids
            .into_iter()
            .map(|k| {
                let o = k.wait_with_output().unwrap();
                String::from_utf8_lossy(&o.stdout)
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .to_string()
            })
            .collect();
        ids.sort();
        assert_eq!(ids, ["#1", "#2", "#3", "#4", "#5", "#6"]);
    }

    // Notes (`lt queue hold --notes FILE`, `lt queue notes N`): kept whole in the held run for
    // the user alone, their SHA-256 on the run and its lines, never their text.

    const NOTES: &str =
        "# Why\nthe nightly bench, for the release\n\n## Expected\nfaster than last week\n";

    fn sha256(text: &[u8]) -> String {
        use sha2::Digest;
        sha2::Sha256::digest(text)
            .iter()
            .fold(String::new(), |mut hex, b| {
                use std::fmt::Write;
                let _ = write!(hex, "{b:02x}");
                hex
            })
    }

    fn hold_with_notes(p: &Project, notes: &str) -> common::Out {
        p.run(
            &[
                "queue", "hold", "--for", "bench", "--notes", notes, "ci", "--", "true",
            ],
            None,
        )
    }

    fn nothing_held(p: &Project) -> bool {
        !p.state_dir().join("held/1").exists()
    }

    /// Notes are copied into the held run (the user's alone), printed whole by `lt queue notes
    /// N`; `show` says only that they are kept, their lines and first heading; their SHA-256 is
    /// on `run.json`, `show --json` and the run's lines in the record, and their text nowhere
    /// else.
    #[test]
    fn notes_are_kept_whole_for_the_user_alone_and_only_their_hash_goes_out() {
        use std::os::unix::fs::PermissionsExt;
        let p = project(NIGHT);
        p.ok(&["allow", "--yes"]);
        p.write("notes.md", NOTES);
        let o = hold_with_notes(&p, "notes.md");
        assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
        let kept = p.state_dir().join("held/1/notes.md");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), NOTES);
        let mode = std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{mode:o}");
        let sha = sha256(NOTES.as_bytes());
        let run: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(p.state_dir().join("held/1/run.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(run["notes_sha"], sha.as_str(), "{run}");
        // Changed after: what is kept is what was given.
        p.write("notes.md", "something else\n");
        assert_eq!(p.ok(&["queue", "notes", "1"]), NOTES);
        let show = p.ok(&["queue", "show", "1"]);
        assert!(show.contains("notes: 5 lines ("), "{show}");
        assert!(!show.contains("Why"), "no heading: {show}");
        assert!(!show.contains("faster"), "{show}");
        let json: serde_json::Value =
            serde_json::from_str(p.ok(&["queue", "show", "1", "--json"]).trim()).unwrap();
        assert_eq!(json["notes_sha"], sha.as_str(), "{json}");
        assert!(!json.to_string().contains("faster"), "{json}");
        let o = p.run(&["run", "--held-run", "1"], None);
        assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
        let lines = p.lines("runs");
        let line = lines
            .iter()
            .find(|l| l["held"] == 1)
            .unwrap_or_else(|| panic!("no line of #1: {lines:?}"));
        assert_eq!(line["notes_sha"], sha.as_str(), "{line}");
        assert!(!line.to_string().contains("faster"), "{line}");
        // A run held with none has no notes_sha, and `notes` says it has none.
        p.ok(&["queue", "hold", "--for", "plain", "ci", "--", "true"]);
        let run: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(p.state_dir().join("held/2/run.json")).unwrap(),
        )
        .unwrap();
        assert!(run.get("notes_sha").is_none(), "{run}");
        assert!(p.fails(&["queue", "notes", "2"]).contains("no notes"));
    }

    /// A retry keeps the notes.
    #[test]
    fn a_retried_run_keeps_its_notes() {
        let p = project(NIGHT);
        p.ok(&["allow", "--yes"]);
        p.write("notes.md", NOTES);
        let o = hold_with_notes(&p, "notes.md");
        assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
        let o = p.run(&["run", "--held-run", "1"], None);
        assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
        p.ok(&["queue", "retry", "1"]);
        assert_eq!(p.ok(&["queue", "notes", "1"]), NOTES);
        let json: serde_json::Value =
            serde_json::from_str(p.ok(&["queue", "show", "1", "--json"]).trim()).unwrap();
        assert_eq!(
            json["notes_sha"],
            sha256(NOTES.as_bytes()).as_str(),
            "{json}"
        );
    }

    /// Each refusal names what is wrong, and holds nothing: notes past 256 KiB, notes not
    /// UTF-8, `notes = "required"` and none given, `notes = "none"` and some given, a required
    /// heading absent, a required heading with nothing under it, a section of the template's
    /// left unchanged.
    #[test]
    fn notes_that_do_not_do_what_the_project_asks_are_refused_and_nothing_is_held() {
        let refused = |config: &str, notes: Option<&[u8]>, says: &str| {
            let p = project(&format!("{NIGHT}{config}"));
            p.ok(&["allow", "--yes"]);
            p.write(
                "template.md",
                "## Why\n(say why)\n\n## Expected\n(say what)\n",
            );
            let o = match notes {
                Some(bytes) => {
                    std::fs::write(p.path().join("notes.md"), bytes).unwrap();
                    hold_with_notes(&p, "notes.md")
                }
                None => p.run(&["queue", "hold", "--for", "x", "ci", "--", "true"], None),
            };
            assert_eq!(o.code, 2, "{config} {says}: {}{}", o.stdout, o.stderr);
            assert!(o.stderr.contains(says), "{says}: {}", o.stderr);
            assert!(nothing_held(&p), "{says}: nothing held");
        };
        let big = vec![b'x'; 256 * 1024 + 1];
        refused("", Some(&big), "256 KiB");
        refused("", Some(b"caf\xe9\n"), "UTF-8");
        refused("[queue.held]\nnotes = \"required\"\n", None, "--notes");
        refused(
            "[queue.held]\nnotes = \"none\"\n",
            Some(NOTES.as_bytes()),
            "notes = \"none\"",
        );
        let headings = "[queue.held]\nnotes_headings = [\"Why\", \"Risks\"]\n";
        refused(headings, Some(NOTES.as_bytes()), "Risks");
        refused(
            "[queue.held]\nnotes_headings = [\"Why\"]\n",
            Some(b"# Why\n\n## Expected\nfaster\n"),
            "nothing under",
        );
        refused(
            "[queue.held]\nnotes_template = \"template.md\"\n",
            Some(b"## Why\n(say why)\n\n## Expected\nfaster\n"),
            "unchanged",
        );
        // Exactly at the bound, and each ask met, it holds.
        let p = project(&format!(
            "{NIGHT}[queue.held]\nnotes = \"required\"\nnotes_headings = [\"Why\", \"Expected\"]\n"
        ));
        p.ok(&["allow", "--yes"]);
        p.write("notes.md", NOTES);
        let o = hold_with_notes(&p, "notes.md");
        assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
        let p = project(NIGHT);
        let mut at = "# Why\n".to_string();
        at.push_str(&"x".repeat(256 * 1024 - at.len()));
        p.write("notes.md", &at);
        let o = hold_with_notes(&p, "notes.md");
        assert_eq!(o.code, 0, "exactly 256 KiB: {}", o.stderr);
    }

    /// `lt queue notes --template` prints the project's template; one whose path leads outside
    /// the project is refused.
    #[test]
    fn the_template_is_printed_and_one_outside_the_project_refused() {
        let p = project(&format!(
            "{NIGHT}[queue.held]\nnotes_template = \"template.md\"\n"
        ));
        p.ok(&["allow", "--yes"]);
        p.write("template.md", "## Why\n(say why)\n");
        assert_eq!(
            p.ok(&["queue", "notes", "--template"]),
            "## Why\n(say why)\n"
        );
        // Its form is checked as the file is read, allowed or not: never allowed so.
        let p = project(&format!(
            "{NIGHT}[queue.held]\nnotes_template = \"../template.md\"\n"
        ));
        let out = p.fails(&["allow", "--yes"]);
        assert!(out.contains("notes_template"), "{out}");
        let out = p.fails(&["queue", "notes", "--template"]);
        assert!(
            out.contains("a template is a file inside the project"),
            "{out}"
        );
    }

    /// A template that is a link leading outside the project is refused, by `--template` and
    /// at a hold, judged where it leads.
    #[test]
    fn a_template_linked_to_outside_the_project_is_refused() {
        let p = project(&format!(
            "{NIGHT}[queue.held]\nnotes_template = \"template.md\"\n"
        ));
        p.ok(&["allow", "--yes"]);
        let outside = p.path().parent().unwrap().join(format!(
            "outside-{}.md",
            p.path().file_name().unwrap().to_string_lossy()
        ));
        std::fs::write(&outside, "## Why\n(say why)\n").unwrap();
        std::os::unix::fs::symlink(&outside, p.path().join("template.md")).unwrap();
        let out = p.fails(&["queue", "notes", "--template"]);
        assert!(out.contains("outside"), "{out}");
        p.write("notes.md", NOTES);
        let o = hold_with_notes(&p, "notes.md");
        assert_eq!(o.code, 2, "{}{}", o.stdout, o.stderr);
        assert!(o.stderr.contains("outside"), "{}", o.stderr);
        assert!(nothing_held(&p));
        let _ = std::fs::remove_file(&outside);
    }

    /// The template is read as notes are: at most 256 KiB of UTF-8, refused in lt's own words.
    #[test]
    fn a_template_too_large_or_not_utf8_is_refused_in_lts_words() {
        for (bytes, says) in [
            (vec![b'x'; 256 * 1024 + 1], "256 KiB"),
            (b"caf\xe9\n".to_vec(), "UTF-8"),
        ] {
            let p = project(&format!(
                "{NIGHT}[queue.held]\nnotes_template = \"template.md\"\n"
            ));
            p.ok(&["allow", "--yes"]);
            std::fs::write(p.path().join("template.md"), &bytes).unwrap();
            let out = p.fails(&["queue", "notes", "--template"]);
            assert!(
                out.contains(says) && out.contains("template"),
                "{says}: {out}"
            );
            assert!(!out.contains("stream did not contain"), "{out}");
        }
    }

    /// A line inside a fenced code block is no heading, in the notes and in the template alike.
    #[test]
    fn a_heading_inside_a_code_block_is_no_heading() {
        let p = project(&format!(
            "{NIGHT}[queue.held]\nnotes_headings = [\"Why\"]\n"
        ));
        p.ok(&["allow", "--yes"]);
        p.write("notes.md", "## Context\n```\n# Why\nbecause\n```\n");
        let o = hold_with_notes(&p, "notes.md");
        assert_eq!(o.code, 2, "a fenced line is no heading: {}", o.stdout);
        assert!(o.stderr.contains("Why"), "{}", o.stderr);
        let p = project(&format!(
            "{NIGHT}[queue.held]\nnotes_template = \"template.md\"\n"
        ));
        p.ok(&["allow", "--yes"]);
        p.write("template.md", "## Example\n```\n## Why\n(say why)\n```\n");
        p.write(
            "notes.md",
            "## Example\n```\n## Why\n(say why)\n```\nmine\n",
        );
        let o = hold_with_notes(&p, "notes.md");
        assert_eq!(
            o.code, 0,
            "no section of the template is left: {}",
            o.stderr
        );
    }

    /// `notes` and `show` compare the kept notes with their SHA-256: notes changed since are
    /// still printed, and said to differ; notes gone are said gone, never "held with none".
    #[test]
    fn notes_changed_or_gone_since_they_were_held_are_said_so() {
        let p = project(NIGHT);
        p.ok(&["allow", "--yes"]);
        p.write("notes.md", NOTES);
        let o = hold_with_notes(&p, "notes.md");
        assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
        let kept = p.state_dir().join("held/1/notes.md");
        std::fs::write(&kept, "changed by hand\n").unwrap();
        let o = p.run(&["queue", "notes", "1"], None);
        assert_eq!(o.code, 0, "{}", o.stderr);
        assert_eq!(o.stdout, "changed by hand\n");
        assert!(o.stderr.contains("changed since"), "{}", o.stderr);
        let show = p.ok(&["queue", "show", "1"]);
        assert!(show.contains("changed since"), "{show}");
        std::fs::remove_file(&kept).unwrap();
        let out = p.fails(&["queue", "notes", "1"]);
        assert!(out.contains("gone"), "{out}");
        assert!(!out.contains("held with none"), "{out}");
        let show = p.ok(&["queue", "show", "1"]);
        assert!(show.contains("notes: gone"), "{show}");
    }

    /// `notes` and `notes_headings` from a project's file not allowed: asking for more applies
    /// at once where no farther level set them; changing what your own level set waits for
    /// `lt allow`.
    #[test]
    fn a_projects_file_not_allowed_may_ask_for_notes_but_not_loosen_yours() {
        // Tightening, nothing set farther: applies at once.
        let p = project(&format!("{NIGHT}[queue.held]\nnotes = \"required\"\n"));
        let out = p.fails(&["queue", "hold", "--for", "x", "ci", "--", "true"]);
        assert!(out.contains("--notes"), "{out}");
        let p = project(&format!(
            "{NIGHT}[queue.held]\nnotes_headings = [\"Risks\"]\n"
        ));
        p.write("notes.md", NOTES);
        let o = hold_with_notes(&p, "notes.md");
        assert_eq!(o.code, 2, "{}{}", o.stdout, o.stderr);
        assert!(o.stderr.contains("Risks"), "{}", o.stderr);
        // Loosening yours: waits.
        let p = project(&format!(
            "{NIGHT}[queue.held]\nnotes = \"optional\"\nnotes_headings = []\n"
        ));
        p.write(
            ".user-config/linear-time/config.toml",
            "[queue.held]\nnotes = \"required\"\nnotes_headings = [\"Risks\"]\n",
        );
        let out = p.fails(&["queue", "hold", "--for", "x", "ci", "--", "true"]);
        assert!(out.contains("--notes"), "{out}");
        p.write("notes.md", NOTES);
        let o = hold_with_notes(&p, "notes.md");
        assert_eq!(o.code, 2, "{}{}", o.stdout, o.stderr);
        assert!(o.stderr.contains("Risks"), "{}", o.stderr);
        // Allowed, the project's own stand.
        p.ok(&["allow", "--yes"]);
        p.ok(&["queue", "hold", "--for", "x", "ci", "--", "true"]);
    }
}

/// A build without the feature reads the windows and says what it lacks.
#[cfg(not(feature = "held"))]
#[test]
fn a_build_without_held_runs_says_so() {
    let p = project(NIGHT);
    p.ok(&["now"]);
    assert!(
        p.fails(&["queue", "held"])
            .contains("built without the `held` feature")
    );
    let o = p.run(&["stamp", "-"], Some("{{queue start #1}}"));
    assert!(
        o.stderr.contains("built without the `held` feature"),
        "{}",
        o.stderr
    );
}
