use super::turn::decide_now;
use super::*;
use crate::clock::Clock;

const NOW: f64 = 1_930_384_800.0;

fn fit(slope: f64, adds: f64) -> LoadFit {
    LoadFit {
        slope,
        mean_load: 0.5,
        adds,
        runs: 20,
    }
}

/// The expected start counts the class's slots: the k-th earliest end frees the k-th.
#[test]
fn the_expected_start_counts_the_classs_slots() {
    let clock = Clock::fixed("UTC", "2031-03-04T10:00:00Z").unwrap();
    assert_eq!(clock.epoch(), NOW);
    let me = t("me", "c", 5.0, None, None);
    let run = |id: &str, left: f64| t(id, "c", left, Some(NOW), None);
    // Four at once, three running: a free slot now, whatever else it waits on.
    let all = vec![run("a", 10.0), run("b", 20.0), run("c", 30.0), me.clone()];
    assert_eq!(
        expected_start(&clock, &me, &all, &[], 600.0, Some(4)),
        Some(NOW)
    );
    // Two at once, three running: the second earliest end frees one.
    let why = [Why::Full(vec!["a".into()])];
    assert_eq!(
        expected_start(&clock, &me, &all, &why, 600.0, Some(2)),
        Some(NOW + 20.0 * 60.0)
    );
    // One waiting ahead takes the first slot freed; this one the next.
    let mut ahead = t("earlier", "c", 15.0, None, None);
    ahead.came = NOW - 60.0;
    ahead.arrived = -60.0;
    let mut me2 = me.clone();
    me2.came = NOW;
    let all = vec![run("a", 10.0), run("b", 20.0), ahead, me2.clone()];
    assert_eq!(
        expected_start(&clock, &me2, &all, &why, 600.0, Some(2)),
        Some(NOW + 20.0 * 60.0)
    );
}

proptest::proptest! {
    /// With n at once and fewer than n running, nothing waiting ahead and nothing else in
    /// the way, the expected start is now.
    #[test]
    fn a_free_slot_starts_now(n in 1usize..8, ends in proptest::collection::vec(0.5f64..120.0, 0..7)) {
        let clock = Clock::fixed("UTC", "2031-03-04T10:00:00Z").unwrap();
        let me = t("me", "c", 5.0, None, None);
        let mut all: Vec<Ticket> = ends
            .iter()
            .take(n - 1)
            .enumerate()
            .map(|(i, m)| t(&format!("r{i}"), "c", *m, Some(NOW), None))
            .collect();
        all.push(me.clone());
        proptest::prop_assert_eq!(expected_start(&clock, &me, &all, &[], 600.0, Some(n)), Some(NOW));
    }
}

fn t(id: &str, class: &str, expected: f64, started: Option<f64>, f: Option<LoadFit>) -> Ticket {
    Ticket {
        id: id.into(),
        pid: 1,
        host: "h".into(),
        class: class.into(),
        label: id.into(),
        expected: Some(expected),
        came: NOW,
        started,
        exclusive: false,
        priority: 0,
        group: None,
        tier: String::new(),
        arrived: 0.0,
        cwd: String::new(),
        fit: f,
        fit_note: "3 runs of its family ended well with the load kept; 8 needed".into(),
        auto: true,
        parent: 0,
        session: 0,
        uid: 0,
        pid_start: 0,
        pgid: None,
        pgid_start: None,
        background: false,
        load_share: None,
        run: None,
        root: None,
        borrowed: None,
    }
}

#[test]
fn the_fit_reads_the_slope_and_what_a_run_adds() {
    let samples: Vec<Sample> = (0..12)
        .map(|i| {
            let load = f64::from(i) * 0.15;
            Sample {
                minutes: 10.0 * (0.7 * load).exp(),
                load,
                cpu_cores: Some(0.4),
            }
        })
        .collect();
    let f = fit_load(&samples).unwrap();
    assert!((f.slope - 0.7).abs() < 1e-9, "{f:?}");
    assert!((f.adds - 0.4).abs() < 1e-9);
    assert_eq!(f.runs, 12);
    let few = fit_load(&samples[..5]).unwrap_err();
    assert!(few.contains("5 runs") && few.contains("8 needed"), "{few}");
    let flat: Vec<Sample> = samples.iter().map(|s| Sample { load: 0.3, ..*s }).collect();
    assert!(
        fit_load(&flat)
            .unwrap_err()
            .contains("within 0.00 per core")
    );
    let blind: Vec<Sample> = samples
        .iter()
        .map(|s| Sample {
            cpu_cores: None,
            ..*s
        })
        .collect();
    assert!(fit_load(&blind).unwrap_err().contains("processor time"));
    // Load never makes a run faster.
    let faster: Vec<Sample> = samples
        .iter()
        .map(|s| Sample {
            minutes: 10.0 * (-0.5 * s.load).exp(),
            ..*s
        })
        .collect();
    assert_eq!(fit_load(&faster).unwrap().slope, 0.0);
}

#[test]
fn two_heavy_runs_together_wait() {
    // Each takes the machine (adds 1.0 per core) and doubles under it: together they take
    // longer than in turn, and the holder would grow by half.
    let holder = t("a", "heavy", 20.0, Some(NOW - 600.0), Some(fit(0.69, 1.0)));
    let me = t("b", "heavy", 10.0, None, Some(fit(0.69, 1.0)));
    let all = [holder, me.clone()];
    let a = auto(
        &me,
        &all,
        &[Why::Full(vec!["a".into()])],
        Some(1.0),
        NOW,
        0.25,
    );
    assert_eq!(a.kind, AutoKind::Wait, "{a:?}");
    assert!(a.why.contains("slow `a` by"), "{}", a.why);
    assert!(a.slows[0].1 > 0.25);
}

/// A run `auto` lets go is given the variables its class's `beside` names for the
/// classes running beside it, as one the plain rule lets go is.
#[test]
fn a_run_auto_lets_go_keeps_its_beside_variables() {
    let env = BTreeMap::from([("JOBS".to_string(), "2".to_string())]);
    let classes = BTreeMap::from([
        (
            "light".to_string(),
            Class {
                name: "light".into(),
                at_once: Some(1),
                beside: Some(BTreeMap::from([("heavy".to_string(), env)])),
                ..Class::default()
            },
        ),
        (
            "heavy".to_string(),
            Class {
                name: "heavy".into(),
                at_once: Some(1),
                ..Class::default()
            },
        ),
    ]);
    let conf = QueueConf {
        classes,
        ..QueueConf::default()
    };
    let holder = t("a", "light", 60.0, Some(NOW - 300.0), Some(fit(0.69, 1.0)));
    let heavy = t("h", "heavy", 60.0, Some(NOW - 300.0), Some(fit(0.0, 0.0)));
    let me = t("b", "light", 1.0, None, Some(fit(0.2, 0.05)));
    let all = [holder, heavy, me.clone()];
    let m = Machine {
        now: NOW,
        load: Some(1.0),
        ..Machine::default()
    };
    let (d, a) = decide_now(&me, &all, &conf, &m, NOW, Some(0.25));
    assert_eq!(a.map(|a| a.kind), Some(AutoKind::Go));
    assert_eq!(d, Decision::Go(vec![("JOBS".into(), "2".into())]));
}

#[test]
fn a_short_run_beside_a_long_one_goes() {
    let holder = t("a", "heavy", 60.0, Some(NOW - 300.0), Some(fit(0.69, 1.0)));
    let me = t("b", "heavy", 1.0, None, Some(fit(0.2, 0.05)));
    let all = [holder, me.clone()];
    let a = auto(
        &me,
        &all,
        &[Why::Full(vec!["a".into()])],
        Some(1.0),
        NOW,
        0.25,
    );
    assert_eq!(a.kind, AutoKind::Go, "{a:?}");
    assert!(a.end_now.unwrap() < a.end_wait.unwrap());
    assert!(a.slows[0].1 < 0.01, "{:?}", a.slows);
}

#[test]
fn where_the_record_cannot_say_the_plain_rule_decides() {
    let holder = t("a", "heavy", 60.0, Some(NOW - 300.0), Some(fit(0.69, 1.0)));
    let me = t("b", "heavy", 1.0, None, None);
    let all = [holder.clone(), me.clone()];
    let full = [Why::Full(vec!["a".into()])];
    let a = auto(&me, &all, &full, Some(1.0), NOW, 0.25);
    assert_eq!(a.kind, AutoKind::Plain);
    assert!(a.why.contains("8 needed"), "{}", a.why);
    // A holder with nothing on its ticket.
    let bare = Ticket {
        fit: None,
        ..holder.clone()
    };
    let me = t("b", "heavy", 1.0, None, Some(fit(0.2, 0.05)));
    let a = auto(&me, &[bare, me.clone()], &full, Some(1.0), NOW, 0.25);
    assert_eq!(a.kind, AutoKind::Plain);
    // Never past an earlier waiter, a load, a disk need, or an exclusive run.
    for why in [
        Why::Behind(vec!["x".into()]),
        Why::Load(2.0, 1.0),
        Why::Disk(1, 2, PathBuf::from("/")),
    ] {
        let a = auto(&me, &all, &[full[0].clone(), why], Some(1.0), NOW, 0.25);
        assert_eq!(a.kind, AutoKind::Plain, "{a:?}");
    }
    let alone = Ticket {
        exclusive: true,
        ..holder
    };
    let a = auto(&me, &[alone, me.clone()], &full, Some(1.0), NOW, 0.25);
    assert_eq!(a.kind, AutoKind::Plain);
    assert!(a.why.contains("exclusive"));
}

mod props {
    use super::*;
    use proptest::prelude::*;

    fn a_fit() -> impl Strategy<Value = Option<LoadFit>> {
        prop_oneof![
            1 => Just(None),
            6 => (0.0..3.0f64, 0.0..1.0f64, 0.0..2.0f64).prop_map(|(slope, adds, mean_load)| Some(LoadFit { slope, mean_load, adds, runs: 10 })),
        ]
    }

    proptest! {
        #![proptest_config(crate::prop_config(300))]

        /// `auto` starts a run only where, by its own reckoning, it ends sooner than by
        /// waiting and slows no run it joins past `max_slowdown`; and a larger
        /// `max_slowdown` never turns a start into a wait.
        #[test]
        fn it_goes_only_where_it_pays_and_harms_none_past_the_bound(
            holders in prop::collection::vec((1.0..120.0f64, 0.0..119.0f64, a_fit()), 1..4),
            mine in (0.1..120.0f64, a_fit()),
            load in 0.0..3.0f64,
            max in 0.0..1.0f64,
            more in 0.0..1.0f64,
        ) {
            let mut all: Vec<Ticket> = holders
                .iter()
                .enumerate()
                .map(|(i, (m, ago, f))| t(&format!("h{i}"), "heavy", *m, Some(NOW - ago.min(*m) * 60.0), *f))
                .collect();
            let me = t("me", "heavy", mine.0, None, mine.1);
            all.push(me.clone());
            let why = [Why::Full(vec![])];
            let a = auto(&me, &all, &why, Some(load), NOW, max);
            if a.kind == AutoKind::Go {
                prop_assert!(a.end_now.unwrap() < a.end_wait.unwrap());
                prop_assert!(a.slows.iter().all(|(_, s)| *s <= max), "{:?}", a);
                let b = auto(&me, &all, &why, Some(load), NOW, max + more);
                prop_assert_eq!(b.kind, AutoKind::Go);
            }
            if all.iter().any(|t| t.fit.is_none()) {
                prop_assert_eq!(a.kind, AutoKind::Plain);
            }
        }
    }
}
