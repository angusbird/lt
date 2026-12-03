use super::*;

fn class(name: &str, at_once: Option<u32>) -> Class {
    Class {
        name: name.into(),
        at_once,
        ..Class::default()
    }
}

fn t(id: &str, class: &str, running: bool) -> Ticket {
    Ticket {
        id: id.into(),
        pid: 1,
        host: "h".into(),
        class: class.into(),
        label: id.into(),
        expected: Some(10.0),
        came: 0.0,
        started: running.then_some(0.0),
        exclusive: false,
        priority: 0,
        group: None,
        tier: String::new(),
        arrived: 0.0,
        cwd: String::new(),
        fit: None,
        fit_note: String::new(),
        auto: false,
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

fn classes() -> BTreeMap<String, Class> {
    let mut heavy = class("heavy", Some(1));
    heavy.load_under = Some(1.0);
    let mut light = class("light", Some(4));
    light.beside = Some(BTreeMap::from([(
        "heavy".to_string(),
        BTreeMap::from([("CARGO_BUILD_JOBS".to_string(), "2".to_string())]),
    )]));
    BTreeMap::from([("heavy".into(), heavy), ("light".into(), light)])
}

#[test]
fn a_full_class_waits_and_a_light_one_goes_beside_with_its_variables() {
    let c = classes();
    let all = vec![
        t("a", "heavy", true),
        t("b", "heavy", false),
        t("c", "light", false),
    ];
    let m = Machine::default();
    assert!(
        matches!(decide(&all[1], &all, &c, &m), Decision::Wait(w) if matches!(w[0], Why::Full(_)))
    );
    assert_eq!(
        decide(&all[2], &all, &c, &m),
        Decision::Go(vec![("CARGO_BUILD_JOBS".into(), "2".into())])
    );
}

#[test]
fn arrival_order_within_a_class_and_no_overtaking_by_what_may_not_run_beside() {
    let mut c = classes();
    c.insert("other".into(), {
        let mut o = class("other", Some(2));
        o.beside = Some(BTreeMap::new());
        o
    });
    let all = vec![
        t("1", "heavy", false),
        t("2", "heavy", false),
        t("3", "other", false),
    ];
    let m = Machine::default();
    assert!(matches!(decide(&all[0], &all, &c, &m), Decision::Go(_)));
    assert!(matches!(decide(&all[1], &all, &c, &m), Decision::Wait(_)));
    // `other` runs beside nothing: the heavy waiters ahead of it go first.
    assert!(
        matches!(decide(&all[2], &all, &c, &m), Decision::Wait(w) if matches!(w[0], Why::Behind(_)))
    );
}

/// Background runs (2026-11-28): the load lt's own background runs make, as
/// their records give it, is not held against a usual run, which they yield to; a
/// background run waits on the whole load, as before.
#[test]
fn a_usual_run_does_not_wait_on_the_load_of_lts_background_runs() {
    let mut c = classes();
    c.get_mut("heavy").unwrap().load_under = Some(0.6);
    let mut bg = t("bg", "light", true);
    bg.background = true;
    bg.load_share = Some(0.5);
    let usual = t("usual", "heavy", false);
    let mut also_bg = t("also", "heavy", false);
    also_bg.background = true;
    let all = vec![bg, usual, also_bg];
    let m = Machine {
        load: Some(0.9),
        ..Machine::default()
    };
    assert_eq!(background_load(&all[1], &all), 0.5);
    assert!(
        !matches!(decide(&all[1], &all, &c, &m), Decision::Wait(w) if w.iter().any(|w| matches!(w, Why::Load(..)))),
        "0.9 less the background's 0.5 is under 0.6"
    );
    assert!(
        matches!(decide(&all[2], &all, &c, &m), Decision::Wait(w) if w.iter().any(|w| matches!(w, Why::Load(..)))),
        "a background run waits on the whole load"
    );
}

#[test]
fn load_and_disk_are_waited_on() {
    let mut c = classes();
    c.get_mut("heavy").unwrap().free_disk = Some((PathBuf::from("/x"), 100));
    let all = vec![t("a", "heavy", false)];
    let m = Machine {
        load: Some(1.5),
        free: BTreeMap::from([(PathBuf::from("/x"), 10)]),
        ..Machine::default()
    };
    let Decision::Wait(w) = decide(&all[0], &all, &c, &m) else {
        panic!("it went")
    };
    assert!(matches!(w[0], Why::Load(..)) && matches!(w[1], Why::Disk(..)));
}

#[test]
fn an_exclusive_run_keeps_its_class_alone() {
    let c = classes();
    let mut a = t("a", "light", true);
    a.exclusive = true;
    let all = vec![a, t("b", "light", false)];
    assert!(matches!(
        decide(&all[1], &all, &c, &Machine::default()),
        Decision::Wait(_)
    ));
}

#[test]
fn classes_by_name_beat_classes_by_time() {
    let mut conf = QueueConf::default();
    let mut long = class("long", None);
    long.expected_over = Some(3.0);
    let mut ci = class("ci", None);
    ci.kinds = vec!["ci".into()];
    ci.calls = vec!["cargo test".into()];
    conf.classes = BTreeMap::from([("long".into(), long), ("ci".into(), ci)]);
    let of = |k: Option<&str>, call: &str, m: Option<f64>| class_of(&conf, &Sel::Match, k, call, m);
    assert_eq!(of(Some("ci"), "make", Some(10.0)).as_deref(), Some("ci"));
    assert_eq!(
        of(None, "cargo test -p x", Some(10.0)).as_deref(),
        Some("ci")
    );
    assert_eq!(
        of(None, "cargo testing", Some(10.0)).as_deref(),
        Some("long")
    );
    assert_eq!(of(None, "make", Some(1.0)), None);
    assert_eq!(of(None, "make", None), None);
    assert_eq!(class_of(&conf, &Sel::Off, Some("ci"), "x", None), None);
}
