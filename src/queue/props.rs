use super::*;
use proptest::prelude::*;

/// Three classes: one alone at a time, one four at once beside it, one beside nothing.
fn classes() -> BTreeMap<String, Class> {
    let heavy = Class {
        name: "heavy".into(),
        at_once: Some(1),
        ..Class::default()
    };
    let light = Class {
        name: "light".into(),
        at_once: Some(4),
        beside: Some(BTreeMap::from([("heavy".to_string(), BTreeMap::new())])),
        ..Class::default()
    };
    let lone = Class {
        name: "lone".into(),
        at_once: Some(2),
        beside: Some(BTreeMap::new()),
        ..Class::default()
    };
    BTreeMap::from([
        ("heavy".into(), heavy),
        ("light".into(), light),
        ("lone".into(), lone),
    ])
}

const NAMES: [&str; 3] = ["heavy", "light", "lone"];

#[derive(Clone, Debug)]
enum Op {
    Arrive {
        class: usize,
        priority: i32,
        exclusive: bool,
    },
    End(usize),
    Die(usize),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => (0..3usize, 0..3i32, proptest::bool::weighted(0.2))
            .prop_map(|(class, priority, exclusive)| Op::Arrive { class, priority, exclusive }),
        2 => (0..8usize).prop_map(Op::End),
        1 => (0..8usize).prop_map(Op::Die),
    ]
}

/// Every waiter, in line, asked in turn whether it may start; those that may, start.
fn tick(all: &mut [Ticket], c: &BTreeMap<String, Class>, started: &mut Vec<Ticket>) {
    let m = Machine::default();
    loop {
        let mut order: Vec<usize> = (0..all.len()).filter(|&i| !all[i].running()).collect();
        order.sort_by(|&a, &b| all[a].place(0.0, 0.0).cmp(&all[b].place(0.0, 0.0)));
        let go = order
            .into_iter()
            .find(|&i| matches!(decide(&all[i], all, c, &m), Decision::Go(_)));
        let Some(i) = go else { break };
        all[i].started = Some(0.0);
        started.push(all[i].clone());
    }
}

fn check(all: &[Ticket], c: &BTreeMap<String, Class>) -> std::result::Result<(), TestCaseError> {
    let running: Vec<&Ticket> = all.iter().filter(|t| t.running()).collect();
    for a in &running {
        for b in &running {
            if a.id != b.id {
                prop_assert!(
                    may_run_beside(c, &a.class, &b.class),
                    "{} beside {}",
                    a.class,
                    b.class
                );
                if a.class == b.class {
                    prop_assert!(!a.exclusive, "an exclusive {} has company", a.class);
                }
            }
        }
    }
    for (name, class) in c {
        let n = running.iter().filter(|t| &t.class == name).count();
        prop_assert!(
            class.at_once.is_none_or(|k| n <= k as usize),
            "{n} of {name} at once"
        );
    }
    Ok(())
}

proptest! {
    #![proptest_config(crate::prop_config(200))]

    /// For any arrivals, endings and deaths: nothing that excludes each other runs at
    /// once, no class passes at_once, every waiter starts once the runs end, and within
    /// a class runs start in their place in line.
    #[test]
    fn the_queue_keeps_its_rules(ops in proptest::collection::vec(op(), 1..40)) {
        let c = classes();
        let mut all: Vec<Ticket> = vec![];
        let mut started = vec![];
        let mut n = 0;
        for o in ops {
            match o {
                Op::Arrive { class, priority, exclusive } => {
                    n += 1;
                    all.push(Ticket {
                        id: format!("{n:06}"),
                        pid: n,
                        host: "h".into(),
                        class: NAMES[class].into(),
                        label: format!("r{n}"),
                        expected: Some(1.0),
                        came: 0.0,
                        started: None,
                        exclusive,
                        priority,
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
                    });
                }
                Op::End(i) => {
                    let running: Vec<usize> = (0..all.len()).filter(|&j| all[j].running()).collect();
                    if !running.is_empty() {
                        all.remove(running[i % running.len()]);
                    }
                }
                Op::Die(i) => {
                    if !all.is_empty() {
                        let k = i % all.len();
                        all.remove(k);
                    }
                }
            }
            tick(&mut all, &c, &mut started);
            check(&all, &c)?;
        }
        // Every waiter starts, once what runs ends.
        for _ in 0..200 {
            all.retain(|t| !t.running());
            if all.is_empty() {
                break;
            }
            tick(&mut all, &c, &mut started);
            check(&all, &c)?;
        }
        prop_assert!(all.iter().all(Ticket::running) || all.is_empty(), "left waiting: {all:?}");
        // Within a class and a priority, starts are in the order of arrival (ids are
        // arrivals): one that came first never starts after one that came later.
        for (i, s) in started.iter().enumerate() {
            for later in &started[i + 1..] {
                prop_assert!(
                    !(later.class == s.class && later.priority == s.priority && later.id < s.id),
                    "{} started before {} of its class, which came first",
                    s.label,
                    later.label
                );
            }
        }
    }

    /// Aging: a ticket that has waited (q - p + 1) steps longer than one of a priority q
    /// above its own p is ahead of it.
    #[test]
    fn a_low_tier_is_not_starved(p in 0..5i32, up in 1..5i32, step in 1.0..600.0f64, extra in 0.0..3600.0f64, later in 0.0..3600.0f64) {
        let q = p + up;
        let old = Ticket { id: "000001".into(), priority: p, arrived: 0.0, ..ticket() };
        let t1 = f64::from(q - p + 1) * step + extra;
        let new = Ticket { id: "000002".into(), priority: q, arrived: t1, ..ticket() };
        let now = t1 + later;
        prop_assert!(old.place(now, step) < new.place(now, step));
    }
}

fn ticket() -> Ticket {
    Ticket {
        id: String::new(),
        pid: 1,
        host: "h".into(),
        class: "heavy".into(),
        label: String::new(),
        expected: None,
        came: 0.0,
        started: None,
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
