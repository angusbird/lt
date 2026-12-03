// SPDX-License-Identifier: MIT OR Apache-2.0
//! A run's turn: prepared, waited for, its expected start, and what is said of the queue meanwhile.

use std::path::PathBuf;

use super::{
    Ask, Auto, AutoKind, DEFAULT_MAX_SLOWDOWN, Decision, GroupFrom, LoadFit, Machine, QueueConf,
    Queues, Rule, Say, Sel, Then, Ticket, Why, auto, auto_line, beside_env, class_and_rule, decide,
    dir_of, group_and_source, load_a_core, machine, real_now, slots_of, ticket_path, tickets,
    write_ticket,
};
use crate::clock::{Clock, duration};
use crate::error::{Error, Result};
use crate::fsutil;

/// A started run's place in the queue: its ticket, removed when this is dropped.
pub struct Turn {
    path: PathBuf,
    pub class: String,
    pub group: Option<String>,
    pub tier: String,
    pub env: Vec<(String, String)>,
    /// How long it waited for its turn, in minutes (rounded as a run's are), kept on its
    /// start and run lines beside its class.
    pub wait_minutes: f64,
}

impl Turn {
    /// Its command's process group, kept in its ticket once the command has started (finding
    /// (c)): under the queue's lock, and only while its ticket is there, so a ticket taken out
    /// (`lt queue leave`) is never written back.
    pub fn keep_group(&self, pgid: i64, pgid_start: Option<u64>) {
        let Some(dir) = self.path.parent() else {
            return;
        };
        let Ok(Some(lock)) =
            fsutil::Lock::take(&dir.join(".lock"), std::time::Duration::from_secs(10))
        else {
            return;
        };
        if let Some(mut t) = std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|s| serde_json::from_str::<Ticket>(&s).ok())
        {
            t.pgid = Some(pgid);
            t.pgid_start = pgid_start;
            let _ = write_ticket(dir, &t);
        }
        drop(lock);
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let _ = fsutil::remove(&self.path);
    }
}

/// What came of asking for a turn.
pub enum Outcome {
    /// Not queued: run at once.
    NotQueued,
    /// Its turn: run, with these variables, while this is kept. Also a run that waited
    /// `max_wait` with `then = "run"`: its ticket already gone and no variables, kept so its
    /// line still says the class it waited in and how long.
    Go(Turn),
    /// Not run, with this exit status: it waited `max_wait` with `then = "fail"` (`GAVE_UP`),
    /// or its ticket was taken out of the queue (`TAKEN_OUT`).
    Refused(i32),
}

/// The exit status of a run not made because its wait ran out (`then = "fail"`).
pub const GAVE_UP: i32 = 75;

/// The exit status of a run not made because its ticket was taken out of the queue (`lt queue
/// leave`).
// lt's own: outside sysexits' 64 to 78, where 76 is EX_PROTOCOL (75, EX_TEMPFAIL, is meant).
pub const TAKEN_OUT: i32 = 79;

/// The exit status of a run held for its class's window in place of running (`defer`).
// lt's own, beside 75 and 79 (sysexits' 77 is EX_NOPERM): a run that did nothing never exits 0.
pub const DEFERRED: i32 = 77;

/// One run's request, with what is known of it.
pub struct Request<'a> {
    pub ask: Ask,
    pub kind: Option<&'a str>,
    pub label: &'a str,
    pub call: &'a str,
    pub expected: Option<f64>,
    /// Take a place in line and go when it would start, without marking it running
    /// (`lt queue wait`).
    pub gate_only: bool,
    /// How its time bears on load, from the record; where none, why.
    pub fit: std::result::Result<LoadFit, String>,
}

/// A run's place in the queue as the configuration and its request make it, before it waits.
#[derive(Clone)]
pub struct Prepared {
    pub conf: QueueConf,
    pub dir: PathBuf,
    pub class: String,
    /// The rule that gave the class.
    pub rule: Rule,
    /// Where the group came from, where it has one.
    pub group_from: Option<GroupFrom>,
    pub me: Ticket,
    pub max_wait: f64,
    pub then: Then,
    /// Decided by `auto` (the class's `policy`, or `queue = "auto"`), with its `max_slowdown`.
    pub auto: Option<f64>,
}

/// What a request comes to: not queued (with what to say on the run's way, where it is worth
/// saying, and why in any case), or its ticket.
#[derive(Clone)]
pub enum Prep {
    NotQueued { said: Option<String>, why: String },
    Queued(Box<Prepared>),
}

/// The queue, class, group, priority and ticket of a run, as `turn` would make them.
pub fn prepare(qs: &Queues, clock: &Clock, req: &Request) -> Prep {
    let group = group_and_source(qs, req.ask.group.as_deref());
    prepare_in(qs, clock, req, group)
}

/// As `prepare`, for a run whose group is known, or that has none: what this process's
/// environment names is not asked.
#[expect(
    clippy::too_many_lines,
    reason = "one step a part of a ticket (queue, class, group, tier, priority), each from the flag over the shim over the group"
)]
pub fn prepare_in(
    qs: &Queues,
    clock: &Clock,
    req: &Request,
    found: Option<(String, GroupFrom)>,
) -> Prep {
    let quiet = |why: &str| Prep::NotQueued {
        said: None,
        why: why.to_string(),
    };
    // The group's keys under the run's own (the flag's over the shim's), and its queue.
    let group_from = found.as_ref().map(|(_, f)| *f);
    let gname = found.map(|(g, _)| g);
    let group = gname.as_ref().and_then(|g| qs.default.groups.get(g));
    if let Some(g) = group.filter(|g| g.exempt) {
        return quiet(&format!("its group {} is exempt", g.name));
    }
    let mut ask = match group {
        Some(g) => req.ask.clone().over(&g.ask),
        None => req.ask.clone(),
    };
    ask.group.clone_from(&gname);
    let conf = match group.and_then(|g| g.uses_queue.as_ref()) {
        Some(q) => {
            let Some(c) = qs.named.get(q) else {
                let w = format!("the group's queue {q:?} is no [queues.NAME]");
                return Prep::NotQueued {
                    said: Some(w.clone()),
                    why: w,
                };
            };
            c
        }
        None => &qs.default,
    };
    let sel = match (&ask.sel, conf.enabled) {
        (Some(s), _) => s.clone(),
        (None, true) => Sel::Match,
        (None, false) => {
            return quiet(
                "the queue is not enabled ([queue] enabled), and the run asks for no class",
            );
        }
    };
    if sel == Sel::Off {
        return quiet("it asks never to wait (--no-queue, or queue = false)");
    }
    let (class, rule) = match class_and_rule(conf, &sel, req.kind, req.call, req.expected) {
        Some(c) => c,
        None if ask.sel.is_some() => (
            "default".to_string(),
            Rule {
                key: "default".into(),
                words: "asked to queue, and no class matches: the class default".into(),
            },
        ),
        None => return quiet("no class matches it"),
    };
    let Some(dir) = dir_of(conf) else {
        let w = "no directory for the queue: neither XDG_STATE_HOME nor HOME".to_string();
        return Prep::NotQueued {
            said: Some(w.clone()),
            why: w,
        };
    };
    let c = conf.classes.get(&class);
    let max_wait = ask
        .max_wait
        .or_else(|| c.and_then(|c| c.max_wait))
        .unwrap_or(conf.max_wait);
    let then = ask
        .then
        .or_else(|| c.and_then(|c| c.then))
        .unwrap_or(conf.then);
    let auto = (sel == Sel::Auto || c.is_some_and(|c| c.auto)).then(|| {
        c.and_then(|c| c.max_slowdown)
            .unwrap_or(DEFAULT_MAX_SLOWDOWN)
    });
    let load = load_a_core();
    let (priority, tier) = match (ask.priority, group) {
        (Some(p), _) => (p, "the shim's own".to_string()),
        (None, Some(g)) => g
            .tiers
            .iter()
            .enumerate()
            .find_map(|(i, t)| {
                t.holds(req.expected, load)
                    .map(|w| (t.priority, format!("tier {} ({w})", i + 1)))
            })
            .unwrap_or((0, "no tier held".to_string())),
        (None, None) => (0, String::new()),
    };
    let now_ns = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let me = Ticket {
        id: format!("{now_ns:024}-{}", std::process::id()),
        pid: std::process::id(),
        host: fsutil::hostname(),
        class: class.clone(),
        label: req.label.to_string(),
        expected: req.expected,
        came: clock.epoch(),
        started: None,
        exclusive: ask.exclusive.unwrap_or(false),
        priority,
        group: ask.group.clone(),
        tier,
        arrived: real_now(),
        cwd: std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default(),
        fit: req.fit.as_ref().ok().copied(),
        fit_note: req.fit.as_ref().err().cloned().unwrap_or_default(),
        auto: auto.is_some(),
        // SAFETY: getppid only reads this process's parent's number.
        parent: unsafe { libc::getppid() } as u32,
        // SAFETY: getsid(0) only reads this process's own session's number.
        session: i64::from(unsafe { libc::getsid(0) }),
        // SAFETY: getuid only reads this process's user's number.
        uid: unsafe { libc::getuid() },
        pid_start: fsutil::process_started(std::process::id()).unwrap_or(0),
        pgid: None,
        pgid_start: None,
        background: false,
        load_share: None,
        run: None,
        root: None,
        borrowed: None,
    };
    Prep::Queued(Box::new(Prepared {
        conf: conf.clone(),
        dir,
        class,
        rule,
        group_from,
        me,
        max_wait,
        then,
        auto,
    }))
}

/// Whether `me` may start now, the plain rule's answer with `auto`'s laid over it where the
/// class asks for it.
pub(super) fn decide_now(
    me: &Ticket,
    all: &[Ticket],
    conf: &QueueConf,
    m: &Machine,
    now: f64,
    auto_at: Option<f64>,
) -> (Decision, Option<Auto>) {
    let d = decide(me, all, &conf.classes, m);
    match (&d, auto_at) {
        (Decision::Wait(why), Some(max)) => {
            let a = auto(me, all, why, m.load, now, max);
            if a.kind == AutoKind::Go {
                let env = conf
                    .classes
                    .get(&me.class)
                    .map(|c| beside_env(me, all, c))
                    .unwrap_or_default();
                (Decision::Go(env), Some(a))
            } else {
                (d, Some(a))
            }
        }
        _ => (d, None),
    }
}

/// When a run asking this would be expected to start if it queued now (epoch seconds, the
/// configured clock's): now where it would not wait or would not be queued; an error naming
/// what it would wait on where that cannot be said. Writes nothing.
pub fn expected_start_of(qs: &Queues, clock: &Clock, req: &Request) -> Result<f64> {
    match prepare(qs, clock, req) {
        Prep::NotQueued { .. } => Ok(clock.epoch()),
        Prep::Queued(p) => {
            let w = would(&p, clock)?;
            w.start.ok_or_else(|| {
                Error(format!(
                    "when it would start cannot be said: in the class {} it would wait on {}",
                    p.class,
                    w.on.join(" and ")
                ))
            })
        }
    }
}

/// What a run prepared would meet if it queued now, after every ticket there is.
pub struct Would {
    /// It would start at once.
    pub go: bool,
    /// The variables it would start with (a class it may run beside names them).
    pub env: Vec<(String, String)>,
    /// What a waiter would be told, line by line.
    pub lines: Vec<String>,
    /// When it would be expected to start (epoch seconds); None where that cannot be said.
    pub start: Option<f64>,
    /// What it would wait on that has no expected end, in words.
    pub on: Vec<String>,
    /// `auto`'s verdict, where the class asks for it.
    pub auto: Option<Auto>,
}

/// What `p` would meet now: through `decide` and `auto`, as a waiter that came last. Writes
/// nothing.
pub fn would(p: &Prepared, clock: &Clock) -> Result<Would> {
    let mut all = tickets(&p.dir, p.conf.age_step)?;
    let mut me = p.me.clone();
    // After every ticket there is: it came last.
    me.id = format!(
        "{}~",
        all.iter().map(|t| t.id.as_str()).max().unwrap_or(&me.id)
    );
    me.pid = 0;
    all.push(me.clone());
    let m = machine(&p.conf);
    let now = clock.epoch();
    Ok(match decide_now(&me, &all, &p.conf, &m, now, p.auto) {
        (Decision::Go(env), auto) => Would {
            go: true,
            env,
            lines: auto.iter().map(|a| auto_line(clock, a)).collect(),
            start: Some(now),
            on: vec![],
            auto,
        },
        (Decision::Wait(why), auto) => {
            let start = expected_start(
                clock,
                &me,
                &all,
                &why,
                p.conf.age_step,
                slots_of(&me, &p.conf.classes),
            );
            let on = if start.is_some() {
                vec![]
            } else {
                why.iter()
                    .map(|w| match w {
                        Why::Load(..) => "the machine's load".to_string(),
                        Why::Disk(..) => "free disk".to_string(),
                        _ => "a run with no estimate".to_string(),
                    })
                    .collect()
            };
            let mut lines = describe(
                clock,
                &me,
                &all,
                &why,
                p.conf.age_step,
                slots_of(&me, &p.conf.classes),
            );
            lines.extend(auto.iter().map(|a| auto_line(clock, a)));
            Would {
                go: false,
                env: vec![],
                lines,
                start,
                on,
                auto,
            }
        }
    })
}

/// Wait for a run's turn, as the configuration and the request say; said on standard error.
pub fn turn(qs: &Queues, clock: &Clock, req: &Request) -> Outcome {
    turn_prepared(prepare(qs, clock, req), clock, req.gate_only)
}

/// Wait for the turn `prepare` gave a run (the one answer `lt run` and `lt config --for` read).
#[expect(
    clippy::too_many_lines,
    reason = "the wait's loop: the decision, what is said, the giving up and the start, each needing the loop's state"
)]
pub fn turn_prepared(prep: Prep, clock: &Clock, gate_only: bool) -> Outcome {
    let p = match prep {
        Prep::NotQueued { said, .. } => {
            if let Some(w) = said {
                eprintln!("lt: not queued ({w})");
            }
            return Outcome::NotQueued;
        }
        Prep::Queued(p) => p,
    };
    let Prepared {
        conf,
        dir,
        class,
        rule,
        mut me,
        max_wait,
        then,
        auto: auto_at,
        ..
    } = *p;
    let conf = &conf;
    // A class asked for by a name no [queue.classes] gives (a misspelling, as a rule) is a
    // class of its own taking one at a time: said, not met in silence.
    if rule.key == "asked" && class != "default" && !conf.classes.contains_key(&class) {
        match conf.held_classes.get(&class) {
            Some(file) => eprintln!(
                "lt: the class {class} waits for `lt allow` in {}: it queues as a class of its own meanwhile, one at a time",
                file.display()
            ),
            None => eprintln!(
                "lt: no class {class:?} in [queue.classes]: it queues as a class of its own, one at a time (`lt config` lists the classes)"
            ),
        }
    }
    if let Err(e) = fsutil::make_dir(&dir) {
        eprintln!("lt: not queued ({}: {e})", dir.display());
        return Outcome::NotQueued;
    }
    if let Err(e) = write_ticket(&dir, &me) {
        eprintln!("lt: not queued ({e})");
        return Outcome::NotQueued;
    }
    let Ok(path) = ticket_path(&dir, &me.id) else {
        eprintln!(
            "lt: not queued (its ticket's id {:?} is no ticket's)",
            me.id
        );
        return Outcome::NotQueued;
    };
    let began = std::time::Instant::now();
    let mut said = Said::default();
    loop {
        let decided = {
            // Held for the instant of deciding alone; one that cannot be had in ten seconds
            // (a holder stuck) is gone without, as a queue fails open.
            let lock = fsutil::Lock::take(&dir.join(".lock"), std::time::Duration::from_secs(10))
                .ok()
                .flatten();
            // Its ticket taken out (`lt queue leave`): it leaves, and runs nothing.
            if !path.exists() {
                drop(lock);
                eprintln!(
                    "lt: taken out of the queue (`lt queue leave`): not run (exit {TAKEN_OUT})"
                );
                return Outcome::Refused(TAKEN_OUT);
            }
            let all = match tickets(&dir, conf.age_step) {
                Ok(a) => a,
                Err(e) => {
                    eprintln!("lt: not queued ({e})");
                    let _ = fsutil::remove(&path);
                    return Outcome::NotQueued;
                }
            };
            let (d, verdict) = decide_now(&me, &all, conf, &machine(conf), clock.epoch(), auto_at);
            if let Decision::Go(_) = &d
                && !gate_only
            {
                me.started = Some(clock.epoch());
                if write_ticket(&dir, &me).is_err() {
                    me.started = None;
                }
            }
            drop(lock);
            (d, all, verdict)
        };
        let waited = began.elapsed().as_secs_f64();
        match decided {
            (Decision::Go(env), _, verdict) => {
                if let Some(v) = &verdict
                    && conf.say != Say::None
                {
                    eprintln!("{}", auto_line(clock, v));
                }
                // Said where it waited a while, or where it said it was waiting.
                if (waited >= 1.0 || said.shape.is_some()) && conf.say != Say::None {
                    let end = me
                        .expected
                        .map(|m| {
                            format!(
                                "; expected to end about {}",
                                clock.show(clock.epoch() + m * 60.0, None)
                            )
                        })
                        .unwrap_or_default();
                    eprintln!(
                        "lt: started {} after {}{end}",
                        clock.show(clock.epoch(), None),
                        duration(waited / 60.0, false)
                    );
                }
                if gate_only {
                    let _ = fsutil::remove(&path);
                }
                return Outcome::Go(Turn {
                    path,
                    class,
                    group: me.group.clone(),
                    tier: me.tier.clone(),
                    env,
                    wait_minutes: wait_minutes(waited),
                });
            }
            (Decision::Wait(why), all, verdict) => {
                if waited >= max_wait {
                    let _ = fsutil::remove(&path);
                    let w = duration(waited / 60.0, false);
                    if then == Then::Fail {
                        eprintln!(
                            "lt: waited {w}, as long as max_wait allows: not run (then = \"fail\")"
                        );
                        return Outcome::Refused(GAVE_UP);
                    }
                    eprintln!("lt: waited {w}, as long as max_wait allows: running now");
                    return Outcome::Go(Turn {
                        path,
                        class,
                        group: me.group.clone(),
                        tier: me.tier.clone(),
                        env: vec![],
                        wait_minutes: wait_minutes(waited),
                    });
                }
                let extra = verdict.as_ref().map(|v| auto_line(clock, v));
                said.say(conf, clock, &me, &all, &why, waited, extra.as_deref());
            }
        }
        std::thread::sleep(std::time::Duration::from_secs_f64(conf.poll.max(0.05)));
    }
}

/// A wait of so many seconds in minutes, rounded to the thousandth as a run's minutes are.
pub(super) fn wait_minutes(seconds: f64) -> f64 {
    (seconds / 60.0 * 1000.0).round() / 1000.0
}

/// What a waiter last said, so it says again only what changed.
#[derive(Default)]
struct Said {
    shape: Option<String>,
    start: Option<f64>,
    at: f64,
}

impl Said {
    #[allow(clippy::too_many_arguments)] // what was said is said again only where one changed
    pub(super) fn say(
        &mut self,
        conf: &QueueConf,
        clock: &Clock,
        me: &Ticket,
        all: &[Ticket],
        why: &[Why],
        waited: f64,
        extra: Option<&str>,
    ) {
        if matches!(conf.say, Say::None | Say::Start) {
            return;
        }
        let mut lines = describe(
            clock,
            me,
            all,
            why,
            conf.age_step,
            slots_of(me, &conf.classes),
        );
        lines.extend(extra.map(String::from));
        let shape = format!("{why:?}{extra:?}")
            .chars()
            .filter(|c| !c.is_ascii_digit() && *c != '.')
            .collect::<String>();
        let start = expected_start(
            clock,
            me,
            all,
            why,
            conf.age_step,
            slots_of(me, &conf.classes),
        );
        let moved = match (self.start, start) {
            (Some(a), Some(b)) => (a - b).abs() > (0.2 * (b - clock.epoch())).max(60.0),
            (a, b) => a.is_some() != b.is_some(),
        };
        let every = matches!(conf.say, Say::Every(s) if waited - self.at >= s);
        if self.shape.as_deref() == Some(shape.as_str()) && !moved && !every {
            return;
        }
        // Its first line names its run, so a caller can await it by id.
        if self.shape.is_none()
            && let (Some(first), Some(run)) = (lines.first_mut(), &me.run)
        {
            first.push_str(&format!(" (run {run})"));
        }
        for l in lines {
            eprintln!("{l}");
        }
        self.shape = Some(shape);
        self.start = start;
        self.at = waited;
    }
}

/// When a waiter is expected to start: when the last of what blocks it is expected to end, and
/// each of its class ahead of it in turn after that. None where one of those has no estimate.
pub fn expected_start(
    clock: &Clock,
    me: &Ticket,
    all: &[Ticket],
    why: &[Why],
    age_step: f64,
    slots: Option<usize>,
) -> Option<f64> {
    let real = real_now();
    let now = clock.epoch();
    let end = |t: &Ticket| -> Option<f64> {
        let m = t.expected?;
        Some(t.started.unwrap_or(now) + m * 60.0)
    };
    // What it may not run beside holds it until the last of those ends.
    let mut floor = now;
    for w in why {
        if let Why::NotBeside(_) = w {
            for t in all.iter().filter(|t| t.running() && t.id != me.id) {
                floor = floor.max(end(t)?);
            }
        }
        if let Why::Load(..) | Why::Disk(..) = w {
            return None;
        }
    }
    let ahead = all.iter().filter(|t| {
        !t.running() && t.place(real, age_step) < me.place(real, age_step) && t.class == me.class
    });
    // The class's slots, each the time it is free: a free one now, a taken one at its run's
    // end; past the bound, the k-th earliest end frees the k-th slot. An exclusive run holds
    // them all until it ends.
    let mine: Vec<&Ticket> = all
        .iter()
        .filter(|t| t.running() && t.id != me.id && t.class == me.class)
        .collect();
    let Some(n) = slots else {
        return Some(floor);
    };
    let n = n.max(1);
    let mut free: Vec<f64> = if mine.iter().any(|t| t.exclusive) {
        let last = mine.iter().map(|t| end(t)).collect::<Option<Vec<f64>>>()?;
        vec![last.into_iter().fold(now, f64::max)]
    } else {
        let mut ends: Vec<Option<f64>> = mine.iter().map(|t| end(t)).collect();
        if ends.len() >= n {
            ends.sort_by(|a, b| {
                a.unwrap_or(f64::INFINITY)
                    .total_cmp(&b.unwrap_or(f64::INFINITY))
            });
            ends.drain(..ends.len() - n);
            ends.into_iter().collect::<Option<Vec<f64>>>()?
        } else {
            let known: Vec<f64> = ends.into_iter().flatten().collect();
            std::iter::repeat_n(now, n - known.len())
                .chain(known)
                .collect()
        }
    };
    let take = |free: &mut Vec<f64>| -> f64 {
        let (i, s) = free
            .iter()
            .copied()
            .enumerate()
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((0, now));
        if !free.is_empty() {
            free.remove(i);
        }
        s.max(floor)
    };
    for t in ahead {
        let s = take(&mut free);
        free.push(s + t.expected? * 60.0);
    }
    Some(take(&mut free).max(now))
}

/// A waiter's lines: what is ahead of it, when it is expected to start and end, and what of the
/// machine it waits on.
#[expect(
    clippy::too_many_lines,
    reason = "one line a part of the queue's state, in the order `lt queue` prints them"
)]
pub fn describe(
    clock: &Clock,
    me: &Ticket,
    all: &[Ticket],
    why: &[Why],
    age_step: f64,
    slots: Option<usize>,
) -> Vec<String> {
    let now = clock.epoch();
    let real = real_now();
    let about = |t: &Ticket| -> String {
        if let Some(g) = t.left() {
            return format!("left behind: {}", t.left_line(g));
        }
        match (t.started, t.expected) {
            (Some(s), Some(m)) => {
                let left = s + m * 60.0 - now;
                if left > 0.0 {
                    format!("about {} left", duration(left / 60.0, false))
                } else {
                    "past its estimate".into()
                }
            }
            (None, Some(m)) => format!("about {}", duration(m, false)),
            (_, None) => "no estimate".into(),
        }
    };
    let ahead: Vec<&Ticket> = all
        .iter()
        .filter(|t| t.id != me.id)
        .filter(|t| {
            why.iter().any(|w| match w {
                Why::Full(_) => t.running() && t.class == me.class,
                Why::NotBeside(_) => t.running() && t.class != me.class,
                Why::Behind(_) => {
                    !t.running() && t.place(real, age_step) < me.place(real, age_step)
                }
                _ => false,
            })
        })
        .collect();
    let mut lines = vec![];
    if !ahead.is_empty() {
        let each: Vec<String> = ahead
            .iter()
            .map(|t| {
                let since = if let Some(s) = t.started {
                    format!("since {}", clock.show(s, None))
                } else {
                    format!("waiting since {}", clock.show(t.came, None))
                };
                let class = if t.class == me.class {
                    String::new()
                } else {
                    format!(" ({})", t.class)
                };
                format!("`{}`{class} {since}, {}", t.label, about(t))
            })
            .collect();
        lines.push(format!(
            "lt: queued behind {} ({}): {}",
            ahead.len(),
            me.class,
            each.join("; ")
        ));
    }
    for w in why {
        match w {
            Why::Load(l, limit) => lines.push(format!(
                "lt: the machine's load is {l:.1} per core; {} waits for under {limit:.1}",
                me.class
            )),
            Why::Disk(free, need, p) => lines.push(format!(
                "lt: {} has {} free; {} waits for {}",
                p.display(),
                crate::timer::log::size(*free),
                me.class,
                crate::timer::log::size(*need)
            )),
            _ => {}
        }
    }
    if !me.tier.is_empty() || me.group.is_some() {
        lines.push(format!(
            "lt: in group {}, priority {} ({})",
            me.group.as_deref().unwrap_or("none"),
            me.priority,
            if me.tier.is_empty() {
                "by default"
            } else {
                me.tier.as_str()
            }
        ));
    }
    match expected_start(clock, me, all, why, age_step, slots) {
        Some(s) => {
            let end = me
                .expected
                .map(|m| format!(" and end about {}", clock.show(s + m * 60.0, None)))
                .unwrap_or_default();
            lines.push(format!(
                "lt: expected to start about {}{end} ({}), by the estimates above",
                clock.show(s, None),
                clock.zone_name()
            ));
        }
        None => lines.push(
            "lt: when it will start cannot be said: what it waits on has no estimate, or is the machine's"
                .into(),
        ),
    }
    lines
}
