// SPDX-License-Identifier: MIT OR Apache-2.0
//! The timer's commands: `lt run`, `estimate`, `add`, `rebuild`, `log`, `backtest` and `stats`.

use super::{Pick, scope};
use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::{
    Estimate, Model, Run, Speech, Timer, expect, median, paths_of, round1, run_bare, speed, taken,
};
use crate::bail;
use crate::clock::duration;
use crate::error::Result;
use crate::fsutil::{self};

// ---------------------------------------------------------------------- the commands

pub fn kind_ok(kind: &str) -> Result<()> {
    let ok = kind
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && kind
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:+-".contains(c));
    if !ok {
        bail!("a kind is one word of letters, digits and . _ : + -, not {kind:?}");
    }
    Ok(())
}

pub fn cmd_run(
    kind: Option<&str>,
    command: &[String],
    units: Option<f64>,
    note: Option<&str>,
    quiet: bool,
    (ask, background, defer): (crate::queue::Ask, Option<bool>, crate::queue::DeferAsk),
) -> Result<i32> {
    if let Some(k) = kind {
        kind_ok(k)?;
    }
    if command.is_empty() {
        bail!("no command: lt run [<kind>] -- <command ...>");
    }
    let timer = crate::config::load(true).and_then(Timer::new);
    match timer {
        Ok(mut t) => Ok({
            t.queue_ask = ask;
            t.background_ask = background;
            t.defer = defer;
            t.run(
                kind,
                command,
                units,
                note,
                if quiet { Speech::Quiet } else { Speech::Stdout },
            )
        }),
        Err(why) => {
            if !quiet {
                eprintln!("lt run: not timed ({why})");
            }
            Ok(run_bare(command))
        }
    }
}

pub fn cmd_estimate(
    kind: Option<&str>,
    command: &[String],
    units: Option<f64>,
    bare: bool,
    as_json: bool,
    explain: bool,
    background: Option<bool>,
) -> Result<()> {
    if kind.is_none() && command.is_empty() {
        bail!("name a kind, or give the command after --");
    }
    let mut t = Timer::new(crate::config::load(true)?)?;
    let cmd = (!command.is_empty()).then_some(command);
    // A background run's estimate is from its own history: as the flag says, else as the
    // queue's class for this run would have it.
    t.background_ask = background;
    t.background = match background {
        Some(b) => b,
        None => {
            t.plan(kind, command, units, None, crate::queue::Ask::default(), 0)
                .background
        }
    };
    // An idle moment: a rebuild that is due and fits the budget is done first.
    t.rebuild_if_due(true);
    let mut e = t.estimate_best(kind, units, cmd, explain);
    let label = kind.map_or_else(|| t.signature(command).0, String::from);
    // Whose runs it rests on, where it is borrowed: the newest few, for `--explain`.
    let rests = match (&mut e, explain) {
        (Some(e), true) => {
            let r = t.rests_on(e, RESTS_SHOWN);
            if let Some(x) = e.explain.as_mut().and_then(Value::as_object_mut) {
                x.insert("rests_on".into(), json!(r.as_ref().map(|r| &r.0)));
            }
            r
        }
        _ => None,
    };
    if bare {
        let Some(e) = e else {
            bail!("nothing in the record to estimate {label:?}")
        };
        println!("{}", crate::clock::tenths(e.minutes));
    } else if as_json {
        let v = e.map(|e| {
            let mut v = serde_json::to_value(&e).unwrap_or(Value::Null);
            if let Some(o) = v.as_object_mut() {
                o.insert(
                    "now".into(),
                    json!(t.clock.show(e.now, Some(crate::clock::Form::Iso))),
                );
                o.insert(
                    "ends".into(),
                    json!(t.clock.show(e.ends, Some(crate::clock::Form::Iso))),
                );
                o.insert("zone".into(), json!(t.clock.zone_name()));
                o.insert("machine".into(), json!(t.machine()));
            }
            v
        });
        println!("{}", v.unwrap_or(Value::Null));
    } else {
        println!("{}", t.say(&label, e.as_ref()));
        if explain && let Some(e) = &e {
            print!("{}", explanation(&t, e));
            print!("{}", rests_words(&t, e, rests.as_ref()));
            let family = t.family_of(kind, command);
            println!("{}", under_load(&t.load_fit(&family)));
        }
    }
    Ok(())
}

/// How many of the runs a borrowed estimate rests on `--explain` names.
const RESTS_SHOWN: usize = 5;

/// `--explain`'s words on whose runs an estimate rests on: its own, or, borrowed, the newest
/// runs of the call or family it is borrowed from, each with its call, its kind, when it ended
/// and how long it took, and how many more.
fn rests_words(
    t: &Timer,
    e: &Estimate,
    rests: Option<&(Vec<crate::timer::RestsOn>, usize)>,
) -> String {
    let Some(b) = &e.borrowed else {
        return format!(
            "  own: rests on {} run{} of {}\n",
            e.runs,
            if e.runs == 1 { "" } else { "s" },
            if e.basis.starts_with("runs of `") {
                e.basis
                    .split('`')
                    .nth(1)
                    .map_or_else(|| "its kind".to_string(), |k| format!("`{k}`"))
            } else {
                "this call".to_string()
            }
        );
    };
    let mut out = format!(
        "  borrowed: rests on {} run{} of {} call{}, {}:\n",
        e.runs,
        if e.runs == 1 { "" } else { "s" },
        b.calls,
        if b.calls == 1 { "" } else { "s" },
        b.not_whose()
    );
    if let Some((shown, more)) = rests {
        for r in shown {
            out.push_str(&format!(
                "    {}{}, ended {}, took {}\n",
                r.call,
                r.kind
                    .as_ref()
                    .map_or_else(String::new, |k| format!(" (kind `{k}`)")),
                t.clock.show(r.t1, Some(crate::clock::Form::Datetime)),
                duration(r.minutes, false)
            ));
        }
        if *more > 0 {
            out.push_str(&format!("    and {more} more\n"));
        }
    }
    out
}

/// `--explain`'s line on load: the slope the queue's `auto` reads, or why it has none.
fn under_load(fit: &std::result::Result<crate::queue::LoadFit, String>) -> String {
    use crate::queue::{FIT_MIN_RUNS, FIT_MIN_SPREAD};
    match fit {
        Ok(f) => format!(
            "  under load: {:.0}% longer for each 1.0 per core more, one run adding {:.2} per core, over {} runs (the queue's auto reads this)",
            100.0 * (f.slope.exp() - 1.0),
            f.adds,
            f.runs
        ),
        Err(why) => format!(
            "  under load: not known yet: {why} (auto trusts it from {FIT_MIN_RUNS} runs ended well whose loads span {FIT_MIN_SPREAD} per core; until then the class's plain rule decides)"
        ),
    }
}

/// `--explain`, in words: the rung, the cluster, each neighbour and what sets it apart.
fn explanation(t: &Timer, e: &Estimate) -> String {
    let mut out = format!(
        "  answered by: {} ({}), range {} to {}\n",
        e.rung,
        e.basis,
        duration(e.low, false),
        duration(e.high, false)
    );
    let Some(x) = &e.explain else { return out };
    if let Some(why) = x["why"].as_str() {
        out.push_str(&format!("  why: {why}\n"));
    }
    if let Some(scope) = x["scope"].as_str() {
        out.push_str(&format!("  from {scope} model\n"));
    }
    if let Some(g) = x.get("gate").filter(|g| !g.is_null()) {
        let pct = |v: &Value| {
            v.as_f64()
                .map_or("-".into(), |m| format!("{:.0}%", 100.0 * m))
        };
        out.push_str(&format!(
            "  the gate, over {} scored runs of {} kept: tree missed {}, neighbours {}\n",
            g["scored"],
            g["runs"],
            pct(&g["tree_missed"]),
            pct(&g["neighbours_missed"])
        ));
    }
    if let Some(c) = x.get("cluster").filter(|c| !c.is_null()) {
        out.push_str(&format!(
            "  cluster: {} runs of `{}`, middle {}\n",
            c["runs"],
            c["family"].as_str().unwrap_or_default(),
            duration(c["middle_min"].as_f64().unwrap_or(0.0), false)
        ));
    }
    if let Some(d) = x["drawn_toward_tree"].as_f64() {
        out.push_str(&format!(
            "  drawn {:.0}% toward the tree's {} (few near neighbours)\n",
            100.0 * d,
            duration(x["tree"].as_f64().unwrap_or(0.0), false)
        ));
    }
    for n in x["neighbours"].as_array().into_iter().flatten() {
        let differs: Vec<String> = n["differs"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| {
                let vals: Vec<&str> = d["values"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                if vals.is_empty() {
                    d["group"].as_str().unwrap_or_default().to_string()
                } else {
                    vals.join(", ")
                }
            })
            .collect();
        out.push_str(&format!(
            "  - ended {}, took {}{}, distance {}{}{}\n",
            t.clock.show(n["ended"].as_f64().unwrap_or(0.0), None),
            duration(n["took_min"].as_f64().unwrap_or(0.0), false),
            if n["took_min"].as_f64() == n["counted_as_min"].as_f64() {
                String::new()
            } else {
                format!(
                    " (counted as {})",
                    duration(n["counted_as_min"].as_f64().unwrap_or(0.0), false)
                )
            },
            n["distance"],
            if n["other_machine"] == true {
                ", another machine"
            } else {
                ""
            },
            if differs.is_empty() {
                String::new()
            } else {
                format!("; differs in {}", differs.join("; "))
            }
        ));
    }
    out
}

pub fn cmd_add(kind: &str, minutes: f64, units: Option<f64>, note: Option<&str>) -> Result<()> {
    kind_ok(kind)?;
    if !(minutes > 0.0 && minutes.is_finite()) {
        bail!("a run takes more than no time");
    }
    let mut t = Timer::new(crate::config::load(true)?)?;
    let t1 = t.clock.epoch();
    let t0 = t1 - minutes * 60.0;
    let note = format!(
        "{}(added by hand)",
        note.map(|n| format!(
            "{} ",
            crate::timer::log::redact_words(n, &t.config.log.redact)
        ))
        .unwrap_or_default()
    );
    let machine = t.machine();
    let rec = json!({"id": fsutil::unique(), "kind": kind, "units": units, "minutes": minutes, "exit": 0, "estimated": null,
                     "t0": round1(t0), "t1": round1(t1), "start": t.clock.show(t0, Some(crate::clock::Form::Iso)),
                     "note": note, "machine": machine});
    t.append(&rec, "runs")?;
    t.after_kept(false);
    println!(
        "{kind}: {} added, ending {}",
        duration(minutes, false),
        t.clock.show(t1, None)
    );
    Ok(())
}

pub fn cmd_rebuild(archived: bool) -> Result<()> {
    let mut t = Timer::new(crate::config::load(true)?)?;
    t.archived = archived;
    let _ = fsutil::remove(&t.config.cache_dir.join("model.json"));
    t.load_model();
    let n = t.records().len();
    println!("the model made again from {n} runs");
    if archived {
        println!(
            "(made with the archive's whole months, and not kept: estimates are not changed by it)"
        );
    }
    Ok(())
}

pub fn cmd_log_status(pick: &Pick) -> Result<()> {
    let t = scope::timer_for_log(pick)?;
    let l = &t.config.log;
    let st = crate::timer::log::status(&t.dir, l, t.clock.epoch(), true);
    println!("the log: {}", t.dir.display());
    match (&st.oldest, &st.newest) {
        (Some(a), Some(b)) => println!(
            "  {} file(s) from {a} to {b}, {}: {} run(s) whole, {} summary line(s) standing for {} more{}",
            st.files,
            crate::timer::log::size(st.bytes),
            st.runs,
            st.summaries,
            st.summarised_runs,
            if st.passed > 0 {
                format!(
                    "; {} line(s) that are no run passed over (`lt doctor --only data` names them)",
                    st.passed
                )
            } else {
                String::new()
            }
        ),
        _ => println!("  no runs kept yet"),
    }
    println!(
        "  caps: keep_runs {}, keep_bytes {}, keep_for {:.0} days; over them the oldest months are {}",
        l.keep_runs,
        crate::timer::log::size(l.keep_bytes),
        l.keep_for_days,
        match l.over {
            crate::config::Over::Summarise => "summarised",
            crate::config::Over::Drop => "dropped",
            crate::config::Over::Archive => "summarised and kept whole in runs/archive/",
        }
    );
    let (months, bytes) = crate::timer::log::archives(&t.dir);
    if months > 0 {
        println!(
            "  kept whole in runs/archive/: {months} month(s), {} (read by --archived)",
            crate::timer::log::size(bytes)
        );
    }
    if st.over.is_empty() {
        println!("  under every cap");
    } else {
        println!(
            "  over: {} (compacted after the next run, or by `lt log compact`)",
            st.over.join("; ")
        );
    }
    Ok(())
}

pub fn cmd_log_compact(pick: &Pick) -> Result<()> {
    let t = scope::timer_for_log(pick)?;
    let Some(done) = crate::timer::log::compact(
        &t.dir,
        &t.config.log,
        t.clock.epoch(),
        &t.clock.month(),
        std::time::Duration::from_secs(60),
    )?
    else {
        bail!("another process held the log's compaction lock for a minute; try again");
    };
    if !done.archived.is_empty() {
        println!("kept whole in the archive: {}", done.archived.join(", "));
    }
    if done.summarised.is_empty() && done.dropped.is_empty() {
        println!("nothing to compact");
    }
    if !done.summarised.is_empty() {
        println!(
            "summarised {} run(s) into {} line(s): {}",
            done.folded,
            done.lines,
            done.summarised.join(", ")
        );
    }
    if !done.dropped.is_empty() {
        println!("dropped {}", done.dropped.join(", "));
    }
    if !done.still_over.is_empty() {
        println!(
            "still over: {} (the present month and the one before are never compacted)",
            done.still_over.join("; ")
        );
    }
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "the replay and its table: each row's counts are made in the one pass over the runs"
)]
pub fn cmd_backtest(archived: bool) -> Result<()> {
    let mut t = Timer::new(crate::config::load(true)?)?;
    t.archived = archived;
    let mut model = Model::default();
    let mut before: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    // Each run's miss by the tree and by the plain middle of its kind's earlier runs (None where
    // that one could not answer), so the two are also weighed over the same runs.
    let mut pairs: Vec<(Option<f64>, Option<f64>)> = vec![];
    let mut borrowed = vec![];
    for r in t.history() {
        if let (Some(0), Some(minutes)) = (r.exit, r.minutes)
            && minutes > 0.0
            && !r.is_summary()
        {
            let words: Option<Vec<String>> = r
                .sig
                .as_ref()
                .map(|s| s.split(' ').map(String::from).collect());
            let mine = r.history();
            let paths = paths_of(r.named_kind(), words.as_deref());
            let e = paths
                .iter()
                .find_map(|p| expect(model.tree(&mine), p, r.units));
            if e.is_none() && model.m.len() > 1 {
                let others: Vec<String> = model.m.keys().filter(|n| **n != mine).cloned().collect();
                'found: for other in others {
                    for p in &paths {
                        if let Some(o) = expect(model.tree(&other), p, r.units)
                            && let Some(k) = speed(&model, &mine, &other, Some(p))
                        {
                            borrowed.push((o.minutes * k - minutes).abs() / minutes);
                            break 'found;
                        }
                    }
                }
            }
            let key = r.kind.clone().unwrap_or_default();
            let middle = before
                .get(&key)
                .map(|prev| (median(&mut prev.clone()) - minutes).abs() / minutes);
            pairs.push((e.map(|e| (e.minutes - minutes).abs() / minutes), middle));
            before.entry(key).or_default().push(minutes);
        }
        taken(&mut model, &r);
    }
    let tree_errs: Vec<f64> = pairs.iter().filter_map(|p| p.0).collect();
    let base: Vec<f64> = pairs.iter().filter_map(|p| p.1).collect();
    let both: Vec<(f64, f64)> = pairs.iter().filter_map(|p| Some((p.0?, p.1?))).collect();
    let alone: Vec<f64> = pairs
        .iter()
        .filter(|p| p.1.is_none())
        .filter_map(|p| p.0)
        .collect();
    println!(
        "Each run predicted from those before it. The rows are over different runs (each says how many); the line after them weighs the first two over the same runs."
    );
    for (name, mut errs) in [
        (
            "the tree (each call's weighted median of its newest runs; a new call its family's)",
            tree_errs,
        ),
        ("the middle of every earlier run of the same kind", base),
        (
            "estimates borrowed from another machine and scaled",
            borrowed,
        ),
        (
            "the tree where the kind had no earlier run (a new call, answered from its family)",
            alone,
        ),
    ] {
        if errs.is_empty() {
            println!("{name}: no run it could estimate");
            continue;
        }
        let mid = median(&mut errs);
        let worst = errs[(errs.len() * 9 / 10).min(errs.len() - 1)];
        let s = if errs.len() == 1 { "" } else { "s" };
        println!(
            "{name}: off by {:.0}% in the middle, {:.0}% at the worst tenth, over {} run{s} it could estimate",
            100.0 * mid,
            100.0 * worst,
            errs.len()
        );
    }
    if both.is_empty() {
        println!("on the same runs: none that both could estimate");
    } else {
        let (mut a, mut b): (Vec<f64>, Vec<f64>) = both.iter().copied().unzip();
        let tenth = |v: &mut Vec<f64>| {
            let m = median(v);
            (m, v[(v.len() * 9 / 10).min(v.len() - 1)])
        };
        let ((am, aw), (bm, bw)) = (tenth(&mut a), tenth(&mut b));
        println!(
            "on the same {} runs, both could estimate: the tree off by {:.0}% in the middle, {:.0}% at the worst tenth; the middle of its kind {:.0}%, {:.0}%",
            both.len(),
            100.0 * am,
            100.0 * aw,
            100.0 * bm,
            100.0 * bw
        );
    }
    let log = t.history();
    match crate::timer::model::build(&log, &t.config.model, None, t.clock.epoch()) {
        None => println!(
            "the neighbours: {}; fewer than {}, so none are tried",
            crate::timer::model::Counted::of(&log).words(),
            t.config.model.min_runs
        ),
        Some(k) => {
            println!(
                "\nThe gate's replay (the later {:.0}% of runs, each predicted from those before; clusters and weights from the earlier part):",
                100.0 * (1.0 - 0.7)
            );
            println!(
                "| Family | Scored | Tree missed | Neighbours missed | Neighbours would answer |"
            );
            println!("|---|---|---|---|---|");
            let pct = |v: Option<f64>| v.map_or("-".into(), |m| format!("{:.0}%", 100.0 * m));
            for (f, g) in &k.gate {
                println!(
                    "| {} | {} | {} | {} | {} |",
                    f.trim_start_matches("kind "),
                    g.scored,
                    pct(g.tree),
                    pct(g.neighbours),
                    if g.neighbours_answer { "yes" } else { "no" }
                );
            }
        }
    }
    Ok(())
}

pub fn cmd_stats(kind: Option<&str>) -> Result<()> {
    let mut t = Timer::new(crate::config::load(true)?)?;
    let mut kinds: BTreeMap<String, Vec<Run>> = BTreeMap::new();
    for r in t.records() {
        let k = r.kind.clone().unwrap_or_default();
        if kind.is_none_or(|want| want == k) {
            // A background run's history is its own: shown apart.
            let k = if r.background == Some(true) {
                format!("{k} (background)")
            } else {
                k
            };
            kinds.entry(k).or_default().push(r.clone());
        }
    }
    if kinds.is_empty() {
        match kind {
            None => bail!("no runs kept yet"),
            Some(k) => bail!("no runs of {k:?} kept"),
        }
    }
    println!(
        "| Kind | Runs (failed) | Middle | Least to most | Per unit | Estimates off by | Last started |"
    );
    println!("|---|---|---|---|---|---|---|");
    for (k, rs) in kinds {
        let (sums, rs): (Vec<Run>, Vec<Run>) = rs.into_iter().partition(Run::is_summary);
        let ok: Vec<&Run> = rs
            .iter()
            .filter(|r| r.exit == Some(0) && r.minutes.is_some())
            .collect();
        let mut times: Vec<f64> = ok.iter().filter_map(|r| r.minutes).collect();
        // A summary counts as its runs, each at its middle (enough of them to weigh as it should).
        let (mut s_ok, mut s_failed) = (0usize, 0usize);
        for r in &sums {
            let n = r.count.unwrap_or(0) as usize;
            s_ok += n;
            s_failed += r.failed.unwrap_or(0) as usize;
            if let Some(m) = r.minutes {
                times.extend(std::iter::repeat_n(m, n.min(50)));
            }
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut per: Vec<f64> = ok
            .iter()
            .filter_map(|r| Some(r.minutes? / r.units.filter(|u| *u > 0.0)?))
            .collect();
        let mut off: Vec<f64> = ok
            .iter()
            .filter_map(|r| Some((r.minutes?, r.estimated?)))
            .filter(|(m, _)| *m >= 1.0)
            .map(|(m, e)| (m - e).abs() / m)
            .collect();
        let last = rs
            .last()
            .and_then(|r| r.t0)
            .map(|t0| t.clock.show(t0, Some(crate::clock::Form::Datetime)))
            .unwrap_or_default();
        let middle = if times.is_empty() {
            " | ".to_string()
        } else {
            format!(
                "{} | {} to {}",
                duration(median(&mut times.clone()), false),
                duration(times[0], false),
                duration(*times.last().expect("not empty"), false)
            )
        };
        let per = if per.is_empty() {
            String::new()
        } else {
            duration(median(&mut per), false)
        };
        let off = if off.is_empty() {
            String::new()
        } else {
            format!("{:.0}% (of {})", 100.0 * median(&mut off), off.len())
        };
        let name: String = k.chars().take(60).collect();
        let summarised = if sums.is_empty() {
            String::new()
        } else {
            format!(", {} summarised", s_ok + s_failed)
        };
        println!(
            "| {name} | {} ({}{summarised}) | {middle} | {per} | {off} | {last} |",
            rs.len() + s_ok + s_failed,
            rs.len() - ok.len() + s_failed
        );
    }
    Ok(())
}
