// SPDX-License-Identifier: MIT OR Apache-2.0
//! Trust, in one table: every key a level's file may set, and when one from a project's or a
//! directory's file not yet allowed (`lt allow`) is held back, with why.
//!
//! What grants waits: what posts somewhere, writes outside the project, runs a program, or
//! lets a run wait less, go ahead of others or out of the queue. What only restricts, or
//! shapes what is shown, applies at once. A rule compares a key with what is in force without
//! it: the farther levels' value of the same key, else of the key it falls back to (a class's
//! `max_wait` to its queue's), else what is built in. `level` and the shims' loader hold back
//! by it, `lt allow` and `lt doctor` show what it held, and a test holds docs/trust.md's list to
//! it and every key of the configuration to one of its rules.
//!
//! Two words stand for a pair of tables in a key: `{queue}` for `queue` and each
//! `queues.NAME`, `{requests}` for `issues.requests` and each `trackers.NAME.requests`.

use std::path::Path;

use toml::{Table, Value};

use super::Held;

/// How a key's value is read where it is compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// As written.
    Text,
    Number,
    /// A span: a number of seconds, or words (`"2 h"`).
    Seconds,
    /// A size: a number of bytes, or words (`"256 MB"`).
    Bytes,
}

/// A value a rule names.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lit {
    Bool(bool),
    Word(&'static str),
    Num(f64),
}

/// When a key from a file not yet allowed is held back.
#[derive(Clone, Copy)]
pub enum When {
    /// Whatever it says.
    Always,
    /// Where it says this and what is in force without it does not.
    Is(Lit),
    /// Where it says anything but this, and other than what is in force without it.
    Not(Lit),
    /// Where it is larger than what is in force without it.
    More,
    /// Where it is smaller than what is in force without it.
    Less,
    /// Where it differs from what is in force without it, a farther level having set it.
    Changed,
    /// Where the path it names leads outside the project, links followed.
    Outside,
    /// Where the test holds, in the words given.
    Test(fn(&Value) -> bool, &'static str),
    /// Never: it applies at once.
    Never,
}

/// One row of the table.
#[derive(Clone, Copy)]
pub struct Rule {
    /// The key, dotted; `*` stands for any name.
    pub key: &'static str,
    pub when: When,
    pub unit: Unit,
    /// The key in force where no farther level sets this one (its `*`s the key's, in order).
    pub or: Option<&'static str>,
    /// What is built in where no level sets either.
    pub default: Option<fn() -> Lit>,
    /// Held only where a farther level sets something under this key (a shim, a class, a
    /// tracker of the same name): what a file brings anew takes nothing from them.
    pub within: Option<&'static str>,
    pub why: &'static str,
}

const fn rule(key: &'static str, when: When, why: &'static str) -> Rule {
    Rule {
        key,
        when,
        unit: Unit::Text,
        or: None,
        default: None,
        within: None,
        why,
    }
}

impl Rule {
    const fn unit(self, unit: Unit) -> Rule {
        Rule { unit, ..self }
    }
    const fn or(self, key: &'static str) -> Rule {
        Rule {
            or: Some(key),
            ..self
        }
    }
    const fn default(self, d: fn() -> Lit) -> Rule {
        Rule {
            default: Some(d),
            ..self
        }
    }
    const fn within(self, key: &'static str) -> Rule {
        Rule {
            within: Some(key),
            ..self
        }
    }

    /// The rule's key, `or` and `within` for each pair `{queue}` and `{requests}` stand for.
    fn forms(&self) -> Vec<(String, Option<String>, Option<String>)> {
        let pairs: &[(&str, &str)] = if self.key.contains("{queue}") {
            &[("{queue}", "queue"), ("{queue}", "queues.*")]
        } else if self.key.contains("{requests}") {
            &[
                ("{requests}", "issues.requests"),
                ("{requests}", "trackers.*.requests"),
            ]
        } else {
            &[("", "")]
        };
        pairs
            .iter()
            .map(|(word, table)| {
                let put = |s: &str| {
                    if word.is_empty() {
                        s.to_string()
                    } else {
                        s.replace(word, table)
                    }
                };
                (put(self.key), self.or.map(put), self.within.map(put))
            })
            .collect()
    }
}

use Unit::{Bytes, Number, Seconds};
use When::{Always, Changed, Is, Less, More, Never, Not, Outside, Test};

fn requests() -> crate::requests::Requests {
    crate::requests::Requests::default()
}

fn queue() -> crate::queue::QueueConf {
    crate::queue::QueueConf::default()
}

fn a_tier_raised(v: &Value) -> bool {
    v.as_array().is_some_and(|ts| {
        ts.iter().any(|t| {
            t.get("priority")
                .and_then(Value::as_integer)
                .is_some_and(|p| p > 0)
        })
    })
}

/// Why every key of a project's class waits for `lt allow`.
pub const CLASSES: &str =
    "sets a class of the queue: which runs wait together, and how many go at once";
const MOVES_WINDOW: &str =
    "changes when a farther level's window starts held runs, or how many at once";
const NOTES_ASKED: &str = "changes what a farther level asks of a held run's notes";

/// A configuration file's keys (`linear-time.toml`).
pub const CONFIG: &[Rule] = &[
    rule(
        "root",
        Never,
        "marks the project's file, where the walk up stops",
    ),
    rule("time", Never, "the zone times are written in"),
    rule("data.dir", Outside, "keeps the record outside the project"),
    rule(
        "timer.min_seconds",
        Never,
        "the shortest run the record keeps",
    ),
    rule(
        "timer.stop_grace",
        Never,
        "how long a stopped run's processes have before they are killed",
    ),
    rule(
        "timer.history",
        Never,
        "how much of the record an estimate reads",
    ),
    rule(
        "await.max",
        More,
        "lets `lt await` sleep longer than a farther level does",
    )
    .unit(Seconds)
    .default(|| Lit::Num(crate::awaiting::MAX)),
    rule(
        "await.past",
        Test(
            crate::awaiting::past_goes_on,
            "it goes on past the estimate at all",
        ),
        "lets `lt await` sleep past a run's estimate",
    ),
    rule(
        "timer.log.redact.*",
        Changed,
        "changes a pattern a farther level set to keep words out of the record",
    ),
    rule(
        "timer.log.keep_bytes",
        More,
        "keeps a larger record than a farther level does, and reads a larger archive of it",
    )
    .unit(Bytes)
    .default(|| Lit::Num(crate::config::Log::default().keep_bytes as f64)),
    rule(
        "timer.log",
        Never,
        "what the record keeps of a run, and when it is compacted (its size bounded by keep_bytes)",
    ),
    rule(
        "timer.model.share",
        Always,
        "puts this project's command lines beside others' in the user's model",
    ),
    rule(
        "timer.model.rebuild_budget_ms",
        More,
        "spends more of a run's time building the model than a farther level does",
    )
    .unit(Number)
    .default(|| Lit::Num(crate::config::ModelConf::default().rebuild_budget_ms as f64)),
    rule(
        "timer.model.max_bytes",
        More,
        "keeps a larger model in the user's cache than a farther level does",
    )
    .unit(Bytes)
    .default(|| Lit::Num(crate::config::ModelConf::default().max_bytes as f64)),
    rule(
        "timer.model",
        Never,
        "shapes the estimates, which the record the project shares moves already",
    ),
    rule(
        "issues.default",
        Changed,
        "changes which tracker a farther level made the default",
    ),
    rule(
        "{requests}.batch",
        More,
        "asks the tracker for more at a time than a farther level does",
    )
    .unit(Number)
    .or("issues.requests.batch")
    .default(|| Lit::Num(f64::from(requests().batch))),
    rule(
        "{requests}.at_once",
        More,
        "asks the tracker for more at a time than a farther level does",
    )
    .unit(Number)
    .or("issues.requests.at_once")
    .default(|| Lit::Num(f64::from(requests().at_once))),
    rule(
        "{requests}.retry.times",
        More,
        "asks the tracker again more often than a farther level does",
    )
    .unit(Number)
    .or("issues.requests.retry.times")
    .default(|| Lit::Num(f64::from(requests().retry.times))),
    rule(
        "{requests}.min_interval",
        Less,
        "asks the tracker more often than a farther level does",
    )
    .unit(Seconds)
    .or("issues.requests.min_interval")
    .default(|| Lit::Num(requests().min_interval)),
    rule(
        "{requests}.retry.first",
        Less,
        "asks the tracker again sooner than a farther level does",
    )
    .unit(Seconds)
    .or("issues.requests.retry.first")
    .default(|| Lit::Num(requests().retry.first)),
    rule(
        "{requests}.retry.factor",
        Less,
        "asks the tracker again sooner than a farther level does",
    )
    .unit(Number)
    .or("issues.requests.retry.factor")
    .default(|| Lit::Num(requests().retry.factor)),
    rule(
        "{requests}.retry.at_most",
        Less,
        "asks the tracker again sooner than a farther level does",
    )
    .unit(Seconds)
    .or("issues.requests.retry.at_most")
    .default(|| Lit::Num(requests().retry.at_most)),
    rule(
        "{requests}",
        Never,
        "how a call waits, and how writes are queued and shown: none asks the tracker more",
    ),
    rule(
        "issues.archive",
        Never,
        "how the user's own copy keeps old items",
    ),
    rule("trackers.*.repo", Always, "names where things are posted"),
    rule(
        "trackers.*.pages",
        Always,
        "writes the copy's pages (README.md, open.md, closed.md, labels.md, milestones.md and one a item) into a directory",
    ),
    rule(
        "trackers.*.dir",
        Outside,
        "keeps a tracker's items outside the project",
    ),
    rule(
        "trackers.*.dir",
        Changed,
        "moves where a farther level's tracker keeps its items",
    )
    .within("trackers.*"),
    rule(
        "trackers.*.kind",
        Changed,
        "makes a farther level's tracker another kind",
    )
    .within("trackers.*"),
    rule(
        "trackers.*.read_only",
        Is(Lit::Bool(false)),
        "lets a tracker a farther level keeps read-only be written to",
    )
    .default(|| Lit::Bool(false)),
    rule(
        "trackers.*.stale_minutes",
        Less,
        "reads the tracker more often than a farther level does",
    )
    .unit(Number)
    .default(|| Lit::Num(crate::config::STALE_MINUTES)),
    rule(
        "trackers.*.mark",
        Changed,
        "changes a mark a farther level set",
    ),
    rule(
        "trackers.*.refuse.*",
        Changed,
        "changes a pattern a farther level set",
    ),
    rule(
        "trackers.*.archive",
        Never,
        "how the user's own copy keeps old items",
    ),
    rule(
        "trackers.*.author",
        Never,
        "the name a files tracker's writes carry",
    ),
    rule("trackers.*.views", Never, "what the copy's views show"),
    rule("trackers.*.index", Never, "how the copy's index is kept"),
    rule(
        "{queue}.enabled",
        Is(Lit::Bool(false)),
        "lets runs go without waiting",
    )
    .default(|| Lit::Bool(queue().enabled)),
    rule("{queue}.dir", Always, "moves where runs queue"),
    rule(
        "{queue}.max_wait",
        Less,
        "lets a waiting run go sooner than a farther level does",
    )
    .unit(Seconds)
    .default(|| Lit::Num(queue().max_wait)),
    rule(
        "{queue}.then",
        Is(Lit::Word("run")),
        "lets a run that has waited its longest go where a farther level fails it",
    )
    .default(|| Lit::Word("run")),
    rule(
        "{queue}.age_step",
        Less,
        "lets a waiting run overtake others sooner than a farther level does",
    )
    .unit(Seconds)
    .default(|| Lit::Num(queue().age_step)),
    rule(
        "{queue}.poll",
        Never,
        "how often a waiter looks: it waits as long whatever it is",
    ),
    rule("{queue}.say", Never, "what a waiter says"),
    // A new window only makes runs wait: it applies at once. One a farther level set is moved
    // by no file not yet allowed (sooner, longer, more at once).
    rule("queue.windows.*.from", Changed, MOVES_WINDOW).within("queue.windows.*"),
    rule("queue.windows.*.until", Changed, MOVES_WINDOW).within("queue.windows.*"),
    rule("queue.windows.*.end_by", Changed, MOVES_WINDOW).within("queue.windows.*"),
    rule("queue.windows.*.days", Changed, MOVES_WINDOW).within("queue.windows.*"),
    rule("queue.windows.*.at_once", Changed, MOVES_WINDOW).within("queue.windows.*"),
    // A keeper is a program lt starts: set by no file not yet allowed, whoever set it before.
    rule(
        "queue.windows.*.keep_awake",
        Always,
        "starts a program that keeps the machine awake while a held run goes",
    ),
    rule(
        "queue.held.enabled",
        Is(Lit::Bool(true)),
        "turns held runs back on where a farther level turned them off",
    )
    .default(|| Lit::Bool(true)),
    rule(
        "queue.held.env",
        Always,
        "writes the values of the variables it names to disk with each run held",
    ),
    rule(
        "queue.held.on_end",
        Always,
        "runs a program after each held run's end",
    ),
    rule(
        "queue.held.max_retries",
        More,
        "lets an ended run be held again more times than a farther level does",
    )
    .unit(Number)
    .default(|| Lit::Num(1.0)),
    // A project may ask for notes and their shape at once; it cannot change what a farther
    // level asked (loosen it, or tighten it) until allowed.
    rule("queue.held.notes", Changed, NOTES_ASKED),
    rule("queue.held.notes_headings", Changed, NOTES_ASKED),
    rule(
        "queue.held.notes_template",
        Outside,
        "names a template for notes outside the project",
    ),
    rule(
        "queue.group",
        Changed,
        "puts runs in another group than a farther level does",
    )
    .within("queue.groups"),
    // One rule for classes (1.1): a class says which runs wait together and how many go at
    // once, and a project's file not allowed sets none, whatever the farther levels set.
    rule("{queue}.classes.*.*", Always, CLASSES),
    rule(
        "queue.groups.*.exempt",
        Is(Lit::Bool(true)),
        "lets a group's runs never wait",
    )
    .default(|| Lit::Bool(false)),
    rule(
        "queue.groups.*.uses_queue",
        Always,
        "moves a group out of the queue others wait in",
    ),
    rule(
        "queue.groups.*.class",
        Is(Lit::Word("auto")),
        "lets a group's runs start beside others where the record says it pays",
    ),
    rule(
        "queue.groups.*.class",
        Changed,
        "puts a farther level's group's runs in another class",
    )
    .within("queue.groups.*"),
    rule(
        "queue.groups.*.tiers",
        Test(a_tier_raised, "a tier's priority is above 0"),
        "ranks a group's runs above the default",
    ),
    rule(
        "queue.groups.*.exclusive",
        Is(Lit::Bool(false)),
        "lets a group's runs go beside others where a farther level runs them alone",
    ),
    rule(
        "queue.groups.*.max_wait",
        Less,
        "lets a waiting run go sooner than a farther level does",
    )
    .unit(Seconds)
    .or("queue.max_wait")
    .default(|| Lit::Num(queue().max_wait)),
    rule(
        "queue.groups.*.then",
        Is(Lit::Word("run")),
        "lets a run that has waited its longest go where a farther level fails it",
    )
    .or("queue.then")
    .default(|| Lit::Word("run")),
];

const UNTIMED: &str = "times fewer of a farther level's shim's calls, which then do not wait";

/// A shims file's keys (`linear-time.shims.toml`). Where a shim's `runs`, `real` or `stamp`
/// is held, the shim runs untimed.
pub const SHIMS: &[Rule] = &[
    rule("shims.*.runs", Always, "runs a program the file names"),
    rule(
        "shims.*.real",
        Always,
        "names the program run in place of the one called",
    ),
    rule(
        "shims.*.stamp",
        Always,
        "fills placeholders in a call's arguments before it runs",
    ),
    rule(
        "shims.*.queue",
        Not(Lit::Bool(true)),
        "takes its runs out of the queue, or into a class of its choosing",
    ),
    rule(
        "shims.*.exclusive",
        Is(Lit::Bool(false)),
        "lets its runs go beside others where a farther level runs them alone",
    ),
    rule(
        "shims.*.priority",
        More,
        "ranks its runs above a farther level's",
    )
    .unit(Number)
    .default(|| Lit::Num(0.0)),
    rule(
        "shims.*.max_wait",
        Less,
        "lets a waiting run go sooner than a farther level does",
    )
    .unit(Seconds)
    .default(|| Lit::Num(queue().max_wait)),
    rule(
        "shims.*.then",
        Is(Lit::Word("run")),
        "lets a run that has waited its longest go where a farther level fails it",
    ),
    rule("shims.*.enabled", Is(Lit::Bool(false)), UNTIMED)
        .default(|| Lit::Bool(true))
        .within("shims.*"),
    rule(
        "shims.*.background",
        Is(Lit::Bool(false)),
        "gives a shim's runs the usual priority where a farther level puts them in the background",
    )
    .within("shims.*"),
    rule(
        "shims.*.defer",
        Is(Lit::Bool(false)),
        "runs its calls now where a farther level's class defers them to a window",
    )
    .default(|| Lit::Bool(true))
    .within("shims.*"),
    rule("shims.*.tty_only", Is(Lit::Bool(true)), UNTIMED)
        .default(|| Lit::Bool(false))
        .within("shims.*"),
    rule("shims.*.only", Changed, UNTIMED).within("shims.*"),
    rule("shims.*.skip", Changed, UNTIMED).within("shims.*"),
    rule("shims.*.nested", Is(Lit::Word("pass")), UNTIMED)
        .default(|| Lit::Word("keep"))
        .within("shims.*"),
    rule(
        "shims.*.group",
        Changed,
        "puts a farther level's shim's runs in another group",
    )
    .within("shims.*"),
    rule(
        "shims.*.kind",
        Changed,
        "gives a farther level's shim's runs another kind, by which a class may make them wait or defer them",
    )
    .within("shims.*"),
    rule(
        "shims.*.min_seconds",
        Never,
        "the shortest of its runs the record keeps",
    ),
    rule("shims.*.say", Never, "what the shim says"),
    rule("shims.*.style", Never, "how the shim says it"),
    rule(
        "groups.*.enabled",
        Is(Lit::Bool(false)),
        "switches off every shim of the group, whichever level defines it",
    )
    .default(|| Lit::Bool(true)),
];

// ------------------------------------------------------------------------ holding back

/// A key's value, by its parts (a name may hold a dot: `[shims."python3.12"]`).
fn get_at<'a>(t: &'a Table, parts: &[String]) -> Option<&'a Value> {
    let (first, rest) = parts.split_first()?;
    let mut v = t.get(first)?;
    for p in rest {
        v = v.as_table()?.get(p)?;
    }
    Some(v)
}

fn remove_at(t: &mut Table, parts: &[String]) {
    let Some((last, head)) = parts.split_last() else {
        return;
    };
    let mut cur = t;
    for p in head {
        match cur.get_mut(p).and_then(Value::as_table_mut) {
            Some(next) => cur = next,
            None => return,
        }
    }
    cur.remove(last);
}

/// Every key of `t` the pattern names, by its parts, with the names its `*`s stand for.
fn instances(t: &Table, pattern: &str) -> Vec<(Vec<String>, Vec<String>)> {
    fn walk(
        v: &Table,
        parts: &[&str],
        at: &[String],
        names: &[String],
        out: &mut Vec<(Vec<String>, Vec<String>)>,
    ) {
        let Some((first, rest)) = parts.split_first() else {
            return;
        };
        for (k, next) in v
            .iter()
            .filter(|(k, _)| *first == "*" || k.as_str() == *first)
        {
            let mut at = at.to_vec();
            at.push(k.clone());
            let mut names = names.to_vec();
            if *first == "*" {
                names.push(k.clone());
            }
            if rest.is_empty() {
                out.push((at, names));
            } else if let Value::Table(next) = next {
                walk(next, rest, &at, &names, out);
            }
        }
    }
    let parts: Vec<&str> = pattern.split('.').collect();
    let mut out = vec![];
    walk(t, &parts, &[], &[], &mut out);
    out
}

/// A pattern's parts, its `*`s given the names in order (any past the names left as `*`).
fn fill(pattern: &str, names: &[String]) -> Vec<String> {
    let mut names = names.iter();
    pattern
        .split('.')
        .map(|p| {
            if p == "*" {
                names.next().cloned().unwrap_or_else(|| "*".into())
            } else {
                p.to_string()
            }
        })
        .collect()
}

/// A value as a number in the rule's unit.
fn number(v: &Value, unit: Unit) -> Option<f64> {
    match (v, unit) {
        (Value::Integer(i), _) => Some(*i as f64),
        (Value::Float(f), _) => Some(*f),
        (Value::String(s), Unit::Seconds) => crate::queue::seconds(s),
        (Value::String(s), Unit::Bytes) => crate::config::parse_bytes(s).map(|b| b as f64),
        _ => None,
    }
}

fn lit_value(l: Lit) -> Value {
    match l {
        Lit::Bool(b) => Value::Boolean(b),
        Lit::Word(w) => Value::String(w.into()),
        Lit::Num(n) => Value::Float(n),
    }
}

/// Two values the same: as numbers where the rule reads numbers and both are, else as written.
fn same(a: &Value, b: &Value, unit: Unit) -> bool {
    if unit != Unit::Text
        && let (Some(x), Some(y)) = (number(a, unit), number(b, unit))
    {
        // The same value as read from the file (`"2 min"` and `120` seconds): exact, as a
        // value compared with itself, not a computed one.
        #[expect(
            clippy::float_cmp,
            reason = "two values read the same way, compared exactly"
        )]
        return x == y;
    }
    a == b
}

/// One form of a rule, met at one key of a file not yet allowed.
struct Met<'a> {
    rule: &'a Rule,
    key: &'a [String],
    names: &'a [String],
    or: Option<&'a str>,
    within: Option<&'a str>,
}

impl Met<'_> {
    /// Whether `value` is held back, given what the farther levels set (`so_far`).
    fn holds(&self, value: &Value, so_far: &Table, root: &Path) -> bool {
        let r = self.rule;
        if let Some(w) = self.within
            && get_at(so_far, &fill(w, self.names))
                .is_none_or(|v| v.as_table().is_some_and(Table::is_empty))
        {
            return false;
        }
        let farther = get_at(so_far, self.key)
            .or_else(|| self.or.and_then(|o| get_at(so_far, &fill(o, self.names))))
            .cloned()
            .or_else(|| r.default.map(|d| lit_value(d())));
        let beyond = |more: bool| match (
            number(value, r.unit),
            farther.as_ref().and_then(|f| number(f, r.unit)),
        ) {
            (Some(here), Some(f)) => {
                if more {
                    here > f
                } else {
                    here < f
                }
            }
            _ => false,
        };
        match r.when {
            When::Always => true,
            When::Never => false,
            When::Is(l) => {
                let l = lit_value(l);
                same(value, &l, r.unit) && !farther.as_ref().is_some_and(|f| same(f, &l, r.unit))
            }
            When::Not(l) => {
                !same(value, &lit_value(l), r.unit)
                    && !farther.as_ref().is_some_and(|f| same(f, value, r.unit))
            }
            When::More => beyond(true),
            When::Less => beyond(false),
            When::Changed => match &farther {
                Some(f) => !same(f, value, r.unit),
                None => self.within.is_some(),
            },
            When::Outside => value
                .as_str()
                .is_some_and(|d| !crate::fsutil::leads_inside(Path::new(d), root)),
            When::Test(test, _) => test(value),
        }
    }
}

/// Take out of `t`, a file at `file` not yet allowed, whatever the rules hold back, each said
/// in `held`; `so_far` is the farther levels combined, `root` the project's. Returns each key
/// held, by its parts, in `held`'s order.
pub fn hold(
    rules: &[Rule],
    t: &mut Table,
    so_far: &Table,
    root: &Path,
    file: &Path,
    held: &mut Vec<Held>,
) -> Vec<Vec<String>> {
    let mut out = vec![];
    for rule in rules.iter().filter(|r| !matches!(r.when, When::Never)) {
        for (key, or, within) in rule.forms() {
            for (at, names) in instances(t, &key) {
                let Some(v) = get_at(t, &at).cloned() else {
                    continue;
                };
                let met = Met {
                    rule,
                    key: &at,
                    names: &names,
                    or: or.as_deref(),
                    within: within.as_deref(),
                };
                if met.holds(&v, so_far, root) {
                    held.push(Held {
                        path: file.to_path_buf(),
                        key: at.join("."),
                        value: v.to_string(),
                        why: rule.why,
                    });
                    remove_at(t, &at);
                    out.push(at);
                }
            }
        }
    }
    out
}

// ------------------------------------------------------------------------ in words

fn lit_words(l: Lit) -> String {
    match l {
        Lit::Bool(b) => b.to_string(),
        Lit::Word(w) => format!("\"{w}\""),
        Lit::Num(n) => n.to_string(),
    }
}

/// A key as docs/trust.md writes it: a name for each `*`, and `KEY` for a `*` that follows
/// one (every key of a named table: `{queue}.classes.NAME.KEY`).
fn key_words(key: &str) -> String {
    let parts: Vec<&str> = key.split('.').collect();
    parts
        .iter()
        .enumerate()
        .map(|(i, p)| match *p {
            "*" if i > 0 && parts[i - 1] == "*" => "KEY",
            "*" => "NAME",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(".")
}

impl Rule {
    /// When it is held, in words.
    pub fn when_words(&self) -> String {
        let farther = || {
            let mut s = "a farther level's".to_string();
            if let Some(o) = self.or {
                s.push_str(&format!(", else `{}`", key_words(o)));
            }
            if self.default.is_some() {
                s.push_str(", else the built-in");
            }
            s
        };
        let mut w = match self.when {
            When::Always => "always".to_string(),
            When::Never => "never".to_string(),
            When::Is(l) => format!("it is `{}`", lit_words(l)),
            When::Not(l) => format!("it is anything but `{}`", lit_words(l)),
            When::More => format!("it is larger than {}", farther()),
            When::Less => format!("it is smaller than {}", farther()),
            When::Changed => "it changes what a farther level set".to_string(),
            When::Outside => "it leads outside the project".to_string(),
            When::Test(_, words) => words.to_string(),
        };
        if let Some(within) = self.within {
            w.push_str(&format!(
                ", of a `{}` a farther level sets",
                key_words(within)
            ));
        }
        w
    }
}

/// docs/trust.md's table of what is held back: a row for each rule that ever holds.
pub fn readme_table() -> String {
    let mut out =
        String::from("| File | Key | Held back where | Because it |\n| --- | --- | --- | --- |\n");
    for (file, rules) in [("config", CONFIG), ("shims", SHIMS)] {
        for r in rules.iter().filter(|r| !matches!(r.when, When::Never)) {
            out.push_str(&format!(
                "| {file} | `{}` | {} | {} |\n",
                key_words(r.key),
                r.when_words(),
                r.why
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::{self, IntoDeserializer, Visitor};
    use std::cell::RefCell;

    /// Every key a type deserialized from TOML reads, dotted, `*` for a table's names: found
    /// by deserializing it from a stand-in that offers each struct every field it names.
    fn keys_of<T: for<'de> serde::Deserialize<'de>>() -> Vec<String> {
        let out = RefCell::new(vec![]);
        T::deserialize(Walk {
            at: String::new(),
            out: &out,
        })
        .expect("the walk reads every field");
        let mut keys = out.into_inner();
        keys.sort();
        keys.dedup();
        keys
    }

    struct Walk<'a> {
        at: String,
        out: &'a RefCell<Vec<String>>,
    }

    impl Walk<'_> {
        fn leaf(&self) {
            self.out.borrow_mut().push(self.at.clone());
        }
        fn child(&self, k: &str) -> Walk<'_> {
            Walk {
                at: if self.at.is_empty() {
                    k.to_string()
                } else {
                    format!("{}.{k}", self.at)
                },
                out: self.out,
            }
        }
    }

    struct Fields<'a> {
        walk: Walk<'a>,
        names: Vec<String>,
        next: Option<String>,
    }

    impl<'de> de::MapAccess<'de> for Fields<'_> {
        type Error = de::value::Error;
        fn next_key_seed<K: de::DeserializeSeed<'de>>(
            &mut self,
            seed: K,
        ) -> Result<Option<K::Value>, Self::Error> {
            let Some(k) = self.names.pop() else {
                return Ok(None);
            };
            self.next = Some(k.clone());
            seed.deserialize(k.into_deserializer()).map(Some)
        }
        fn next_value_seed<V: de::DeserializeSeed<'de>>(
            &mut self,
            seed: V,
        ) -> Result<V::Value, Self::Error> {
            let k = self.next.take().unwrap_or_default();
            seed.deserialize(self.walk.child(&k))
        }
    }

    struct Seq<'a> {
        walk: Walk<'a>,
        left: usize,
    }

    impl<'de> de::SeqAccess<'de> for Seq<'_> {
        type Error = de::value::Error;
        fn next_element_seed<T: de::DeserializeSeed<'de>>(
            &mut self,
            seed: T,
        ) -> Result<Option<T::Value>, Self::Error> {
            if self.left == 0 {
                return Ok(None);
            }
            self.left -= 1;
            seed.deserialize(Walk {
                at: self.walk.at.clone(),
                out: self.walk.out,
            })
            .map(Some)
        }
    }

    impl<'de> de::Deserializer<'de> for Walk<'_> {
        type Error = de::value::Error;
        fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
            self.leaf();
            v.visit_str("x")
        }
        fn deserialize_bool<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
            self.leaf();
            v.visit_bool(false)
        }
        fn deserialize_i32<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
            self.leaf();
            v.visit_i32(0)
        }
        fn deserialize_i64<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
            self.leaf();
            v.visit_i64(0)
        }
        fn deserialize_u32<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
            self.leaf();
            v.visit_u32(0)
        }
        fn deserialize_u64<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
            self.leaf();
            v.visit_u64(0)
        }
        fn deserialize_f64<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
            self.leaf();
            v.visit_f64(0.0)
        }
        fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
            v.visit_some(self)
        }
        fn deserialize_seq<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
            // A list is replaced whole when levels are laid: one key.
            self.leaf();
            v.visit_seq(Seq {
                walk: Walk {
                    at: format!("{}.[]", self.at),
                    out: &RefCell::new(vec![]),
                },
                left: 0,
            })
        }
        fn deserialize_tuple<V: Visitor<'de>>(
            self,
            len: usize,
            v: V,
        ) -> Result<V::Value, Self::Error> {
            self.leaf();
            let quiet = RefCell::new(vec![]);
            v.visit_seq(Seq {
                walk: Walk {
                    at: self.at.clone(),
                    out: &quiet,
                },
                left: len,
            })
        }
        fn deserialize_map<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
            v.visit_map(Fields {
                walk: self,
                names: vec!["*".into()],
                next: None,
            })
        }
        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            v: V,
        ) -> Result<V::Value, Self::Error> {
            v.visit_map(Fields {
                walk: self,
                names: fields.iter().rev().map(|f| (*f).to_string()).collect(),
                next: None,
            })
        }
        fn deserialize_enum<V: Visitor<'de>>(
            self,
            _: &'static str,
            variants: &'static [&'static str],
            v: V,
        ) -> Result<V::Value, Self::Error> {
            self.leaf();
            v.visit_enum(variants[0].into_deserializer())
        }
        serde::forward_to_deserialize_any! {
            i8 i16 u8 u16 f32 char str string bytes byte_buf unit unit_struct
            newtype_struct tuple_struct identifier ignored_any
        }
    }

    /// Whether a rule's key, in one of its forms, is the key or a table above it.
    fn covers(pattern: &str, key: &str) -> bool {
        let p: Vec<&str> = pattern.split('.').collect();
        let k: Vec<&str> = key.split('.').collect();
        // A `*` that follows another stands for any key, as `{queue}.classes.*.*` covers every
        // key of a class, nested ones too; any other part is matched as it is written.
        p.len() <= k.len()
            && p.iter()
                .zip(&k)
                .enumerate()
                .all(|(i, (a, b))| a == b || (*a == "*" && i > 0 && p[i - 1] == "*"))
    }

    /// Keys the types offer that the configuration refuses outright, so no level sets them and
    /// no row is owed: each with its reason.
    const REFUSED: &[(&str, &str)] = &[
        (
            "queues.*.group",
            "a group is [queue]'s: the configuration refuses it under [queues.NAME]",
        ),
        (
            "queues.*.groups",
            "a group is [queue]'s: the configuration refuses it under [queues.NAME]",
        ),
        (
            "queues.*.windows",
            "a window is [queue]'s: the configuration refuses it under [queues.NAME]",
        ),
        (
            "queues.*.held",
            "held runs are [queue]'s: the configuration refuses them under [queues.NAME]",
        ),
    ];

    fn check_every_key(rules: &[Rule], keys: &[String], what: &str) {
        let forms: Vec<String> = rules
            .iter()
            .flat_map(super::Rule::forms)
            .map(|f| f.0)
            .collect();
        let loose: Vec<&String> = keys
            .iter()
            .filter(|k| !forms.iter().any(|f| covers(f, k)))
            .filter(|k| !REFUSED.iter().any(|(r, _)| covers(r, k)))
            .collect();
        assert!(
            loose.is_empty(),
            "{what}: keys in no rule of levels/trust.rs (say whether each is held, and why): {loose:?}"
        );
        let stale: Vec<&String> = forms
            .iter()
            .filter(|f| !keys.iter().any(|k| covers(f, k)))
            .collect();
        assert!(stale.is_empty(), "{what}: rules for no key: {stale:?}");
    }

    #[test]
    fn every_key_of_the_configuration_is_held_or_granted_by_one_rule() {
        let keys = keys_of::<crate::config::FileT>();
        // The walk reached the deepest tables, not only the top.
        for k in [
            "queues.*.classes.*.when.expected_over",
            "queue.groups.*.tiers",
            "trackers.*.requests.retry.at_most",
            "timer.model.use",
            "time.zone",
        ] {
            assert!(keys.iter().any(|x| x == k), "{k} not walked: {keys:?}");
        }
        check_every_key(CONFIG, &keys, "linear-time.toml");
    }

    /// Every key a rule holds back (one not `Never`) has a malformed sample in the shape
    /// check's whole test (`tests/shape.rs`, `SAMPLES`), by the key, so a key added later
    /// without one fails here, whether its rule names it or covers its table. `queues.NAME`'s
    /// keys are `queue`'s, and both requests tables `{requests}`, read by the same checks.
    #[test]
    fn every_key_held_back_has_a_sample_in_the_shape_test() {
        let samples: std::collections::BTreeSet<String> =
            regex::Regex::new(r#"\b(?:c|cu|s)\(\s*"([^"]+)""#)
                .unwrap()
                .captures_iter(include_str!("../../tests/shape.rs"))
                .map(|c| c[1].to_string())
                .collect();
        let named = |k: &str| {
            let k = k.replacen("queues.*.", "queue.", 1);
            let k = k.replacen("issues.requests.", "{requests}.", 1).replacen(
                "trackers.*.requests.",
                "{requests}.",
                1,
            );
            samples.contains(&k).then_some(()).ok_or(k)
        };
        let mut missing = vec![];
        for (rules, keys) in [
            (CONFIG, keys_of::<crate::config::FileT>()),
            (SHIMS, keys_of::<crate::shims::LevelFile>()),
        ] {
            let forms: Vec<(String, When)> = rules
                .iter()
                .flat_map(|r| r.forms().into_iter().map(move |f| (f.0, r.when)))
                .collect();
            for k in keys {
                let held = forms
                    .iter()
                    .any(|(f, w)| !matches!(w, When::Never) && covers(f, &k));
                if held
                    && !REFUSED.iter().any(|(r, _)| covers(r, &k))
                    && let Err(k) = named(&k)
                {
                    missing.push(k);
                }
            }
        }
        missing.sort();
        missing.dedup();
        assert!(
            missing.is_empty(),
            "keys held back with no sample in tests/shape.rs: {missing:?}"
        );
    }

    #[test]
    fn every_key_of_a_shims_file_is_held_or_granted_by_one_rule() {
        let keys = keys_of::<crate::shims::LevelFile>();
        for k in ["shims.*.tty_only", "shims.*.queue", "groups.*.enabled"] {
            assert!(keys.iter().any(|x| x == k), "{k} not walked: {keys:?}");
        }
        check_every_key(SHIMS, &keys, "linear-time.shims.toml");
    }

    #[test]
    fn the_readme_lists_what_the_table_holds() {
        let readme = include_str!("../../docs/trust.md");
        let start = "<!-- The table of what waits: written from src/levels/trust.rs, held to it by a test. -->\n";
        let at = readme.find(start).expect("docs/trust.md's table") + start.len();
        let end = readme[at..]
            .find("\n\n")
            .map_or(readme.len(), |e| at + e + 1);
        assert_eq!(
            &readme[at..end],
            readme_table(),
            "docs/trust.md's table differs from levels/trust.rs: put the right side in"
        );
    }

    fn held_of(rules: &[Rule], farther: &str, here: &str) -> Vec<String> {
        let so_far: Table = toml::from_str(farther).unwrap();
        let mut t: Table = toml::from_str(here).unwrap();
        let mut held = vec![];
        hold(
            rules,
            &mut t,
            &so_far,
            Path::new("/p"),
            Path::new("/p/x"),
            &mut held,
        );
        held.into_iter().map(|h| h.key).collect()
    }

    #[test]
    fn a_rule_compares_with_what_is_in_force_without_the_file() {
        let user = "[queue]\nenabled = true\nmax_wait = \"10 min\"\n[queue.classes.heavy]\nkinds = [\"heavy\"]\nat_once = 1\n";
        assert_eq!(
            held_of(CONFIG, "", "[queues.q]\nmax_wait = \"1 h\"\n"),
            ["queues.q.max_wait"]
        );
        // One rule for classes: every key of a class from a file not allowed waits, whatever a
        // farther level sets (no class, another, the same) and whatever the key says.
        for farther in ["", user] {
            for (here, key) in [
                (
                    "[queue.classes.heavy]\nmax_wait = \"1 h\"\n",
                    "queue.classes.heavy.max_wait",
                ),
                (
                    "[queue.classes.heavy]\nkinds = [\"heavy\"]\n",
                    "queue.classes.heavy.kinds",
                ),
                (
                    "[queue.classes.aaa]\nkinds = [\"heavy\"]\n",
                    "queue.classes.aaa.kinds",
                ),
                (
                    "[queues.q.classes.c]\nthen = \"run\"\n",
                    "queues.q.classes.c.then",
                ),
            ] {
                assert_eq!(
                    held_of(CONFIG, farther, here),
                    [key],
                    "{farther:?} {here:?}"
                );
            }
        }
        // Is: only where it changes what is in force.
        assert_eq!(
            held_of(CONFIG, user, "[queue]\nenabled = false\n"),
            ["queue.enabled"]
        );
        assert_eq!(
            held_of(CONFIG, "", "[queue]\nenabled = false\n"),
            Vec::<String>::new()
        );
        assert_eq!(
            held_of(CONFIG, "", "[queue]\nthen = \"run\"\n"),
            Vec::<String>::new()
        );
        // The requests' retries and the record's bound.
        assert_eq!(
            held_of(
                CONFIG,
                "",
                "[issues.requests.retry]\nfirst = \"0.1 s\"\nfactor = 1.0\nat_most = \"5 s\"\n"
            ),
            [
                "issues.requests.retry.first",
                "issues.requests.retry.factor",
                "issues.requests.retry.at_most"
            ]
        );
        assert_eq!(
            held_of(CONFIG, "", "[issues.requests.retry]\nfirst = \"10 s\"\n"),
            Vec::<String>::new()
        );
        assert_eq!(
            held_of(CONFIG, "", "[timer.log]\nkeep_bytes = \"1 GB\"\n"),
            ["timer.log.keep_bytes"]
        );
        assert_eq!(
            held_of(CONFIG, "", "[timer.log]\nkeep_bytes = \"1 MB\"\n"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_shim_a_farther_level_defines_keeps_its_timing() {
        let user = "[shims.sleep]\nkind = \"heavy\"\nqueue = \"heavy\"\n[groups.g]\n";
        for (here, key) in [
            ("enabled = false", "enabled"),
            ("tty_only = true", "tty_only"),
            ("skip = [\"/.*/\"]", "skip"),
            ("only = [\"x\"]", "only"),
            ("nested = \"pass\"", "nested"),
            ("group = \"free\"", "group"),
            ("kind = \"light\"", "kind"),
            ("queue = false", "queue"),
            ("max_wait = \"1 s\"", "max_wait"),
        ] {
            assert_eq!(
                held_of(SHIMS, user, &format!("[shims.sleep]\n{here}\n")),
                [format!("shims.sleep.{key}")],
                "{here}"
            );
        }
        // A shim the file brings anew takes nothing from a farther level's.
        assert_eq!(
            held_of(
                SHIMS,
                user,
                "[shims.mine]\nenabled = false\nskip = [\"x\"]\n"
            ),
            Vec::<String>::new()
        );
        assert_eq!(
            held_of(SHIMS, user, "[groups.g]\nenabled = false\n"),
            ["groups.g.enabled"]
        );
    }
}
