// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt issue`'s dispatch: each subcommand through the cache, with what it prints (`--json`, `sql`, `index`, `pending`).

use std::collections::BTreeSet;
#[cfg(feature = "sql")]
use std::path::PathBuf;
#[cfg(feature = "sql")]
use std::time::Duration;

#[cfg(feature = "sql")]
use super::cache::LOCK;
use super::cache::{Cache, key_of, shown};
use super::copy;
use super::find;
use super::model::display;
use super::outbox::Op;
use super::tracker::Edit;
use super::writes::{Wrote, said};
use crate::bail;
use crate::cli::IssueCmd;
#[cfg(feature = "sql")]
use crate::error::io;
use crate::error::{Error, Result};
#[cfg(feature = "sql")]
use crate::fsutil::Lock;

/// `lt issue --json view`: the item as the copy keeps it (with what waits laid over it, as
/// `--pending` says), made safe to print.
fn print_item_json(item: &super::model::Item) -> Result<()> {
    let text = serde_json::to_string_pretty(item).map_err(|e| Error(e.to_string()))?;
    println!("{}", crate::term::visible_json(&text));
    Ok(())
}

/// A page with the writes laid over its item said at its head, where there are any.
fn with_head(page: &str, item: &super::model::Item) -> String {
    let laid: Vec<String> = item
        .extra
        .get("pending")
        .and_then(serde_json::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    if laid.is_empty() {
        return page.to_string();
    }
    head_lines(page, "Not yet sent, shown as if made", &laid)
}

/// A page with these lines put after its title, as a quote.
fn head_lines(page: &str, what: &str, lines: &[String]) -> String {
    let (title, rest) = page.split_once('\n').unwrap_or((page, ""));
    format!(
        "{title}\n\n> **{what}** (`lt issue pending` lists them): {}.\n{rest}",
        lines.join("; ")
    )
}

#[cfg(not(feature = "sql"))]
#[allow(clippy::too_many_arguments, clippy::needless_pass_by_value)] // the command's own arguments, unused in this build
fn sql_command(
    _c: &Cache,
    _query: Option<String>,
    _file: Option<String>,
    _schema: bool,
    _view: Option<String>,
    _format: &str,
    _live: bool,
    _offline: bool,
) -> Result<()> {
    bail!("{}", crate::cli::NO_SQL)
}

#[cfg(feature = "sql")]
#[allow(clippy::too_many_arguments, clippy::needless_pass_by_value)] // the command's own arguments, as clap gives them
fn sql_command(
    c: &Cache,
    query: Option<String>,
    file: Option<String>,
    schema: bool,
    view: Option<String>,
    format: &str,
    live: bool,
    offline: bool,
) -> Result<()> {
    use super::sql;
    if schema {
        print!("{}", sql::schema_text());
        return Ok(());
    }
    let text = match (query, file, &view) {
        (Some(q), _, _) => q,
        (None, Some(f), _) if f == "-" => {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut s)
                .map_err(|e| Error(format!("standard input: {e}")))?;
            s
        }
        (None, Some(f), _) => {
            let p = PathBuf::from(&f);
            std::fs::read_to_string(&p).map_err(|e| io(&p, &e))?
        }
        (None, None, Some(v)) => {
            if !c.tc.views.contains_key(v) {
                let known: Vec<&str> = c.tc.views.keys().map(String::as_str).collect();
                bail!(
                    "no view {v:?} in [trackers.{}.views]{}",
                    c.tc.name,
                    if known.is_empty() {
                        " (none is saved)".to_string()
                    } else {
                        format!(" (saved: {})", known.join(", "))
                    }
                );
            }
            format!("SELECT * FROM {v}")
        }
        (None, None, None) => bail!("give a query, -f FILE, --view NAME or --schema"),
    };
    if live {
        c.sync(false)?;
    } else if !offline {
        c.fresh();
    }
    if copy::read_state(&c.dir).is_none() {
        bail!("the copy is empty: `lt issue sync` makes it");
    }
    let as_of = c.as_of()?;
    let fmt = match format {
        "csv" => sql::Format::Csv,
        "json" => sql::Format::Json,
        "ndjson" => sql::Format::Ndjson,
        _ => sql::Format::Table,
    };
    if matches!(fmt, sql::Format::Csv | sql::Format::Ndjson) {
        eprintln!("({as_of})");
    }
    let laid = c.laid()?;
    let tables = if !laid.items.is_empty() {
        // Writes wait: the tables are the copy with them laid over, built from the JSON.
        let terms = (c.tc.index.level == crate::config::Level::TablesText)
            .then_some(c.tc.index.text.as_slice());
        sql::from_laid(&c.dir, c.tc.name.as_str(), &laid.items, terms)?
    } else if c.tc.index.level == crate::config::Level::None {
        sql::from_json(&c.dir, c.tc.name.as_str())?
    } else {
        let lock_path = c.dir.join(LOCK);
        super::index::tables(&c.dir, c.tc.name.as_str(), &c.tc.index, || {
            Lock::take(&lock_path, Duration::ZERO).ok().flatten()
        })?
    };
    let json = matches!(fmt, sql::Format::Json | sql::Format::Ndjson);
    let out = sql::query(tables, &c.tc.views, &text, fmt, &as_of, &c.tc.index)?;
    if json {
        print!("{}", crate::term::visible_json(&out));
    } else {
        print!("{}", crate::term::visible(&out));
    }
    Ok(())
}

#[cfg(not(feature = "sql"))]
fn index_command(_c: &Cache, _cmd: &crate::cli::IndexCmd) -> Result<()> {
    bail!("{}", crate::cli::NO_SQL)
}

#[cfg(feature = "sql")]
fn index_command(c: &Cache, cmd: &crate::cli::IndexCmd) -> Result<()> {
    use super::index;
    use crate::cli::IndexCmd;
    match cmd {
        IndexCmd::Status => println!("{}", index::status(&c.dir, &c.tc.index)),
        IndexCmd::Drop | IndexCmd::Rebuild => {
            let Some(lock) = c.lock()? else {
                bail!("the copy is busy (another update holds it): try again")
            };
            let dropped = index::drop_all(&c.dir)?;
            if matches!(cmd, IndexCmd::Drop) {
                drop(lock);
                println!(
                    "{}",
                    if dropped {
                        "the index is dropped: nothing is lost, the next query or sync builds it"
                    } else {
                        "there was no index"
                    }
                );
                return Ok(());
            }
            if c.tc.index.level == crate::config::Level::None {
                bail!(
                    "[trackers.{}.index] level is \"none\": no index is kept",
                    c.tc.name
                );
            }
            let n = index::refresh(&c.dir, c.tc.name.as_str(), &c.tc.index)?;
            drop(lock);
            println!("the index is built again: {n} chunks");
        }
    }
    Ok(())
}

/// For a write queued before lt kept which tracker each is for: what can be told of
/// what it was for (the tracker's name it was queued under, where it was queued from) and how
/// the person sends it, once they know. Empty for any other write.
pub(super) fn unaddressed_hint(c: &Cache, e: &super::outbox::Entry) -> String {
    if !e.made_for.is_empty() {
        return String::new();
    }
    let from = e
        .base
        .as_ref()
        .map(|b| format!(", from {}", b.display()))
        .unwrap_or_default();
    format!(
        " (queued under the tracker named {}{from}; the tracker of that name now is {}): if it was for that one, `lt issue pending --resend {} --to '{}'` sends it there",
        c.tc.name,
        c.tracker.address(),
        e.n,
        c.tracker.address()
    )
}

/// The sender's lock, held while the person takes a write out (`--drop`) or says a create was
/// made (`--made`): another lt's drain may be sending that very write, and would find it gone
/// when its answer came, the item the tracker made known to no record. Waited for as the
/// copy's lock is; where another lt still sends, nothing is changed.
fn sending_stopped(c: &Cache) -> Result<crate::fsutil::Lock> {
    let wait = Cache::lock_wait();
    c.outbox().sender(wait)?.ok_or_else(|| {
        Error(format!(
            "another lt is sending the waiting writes, and was still at it after {} s: nothing changed; try again once it is done (`lt issue pending` shows what still waits)",
            wait.as_secs_f64()
        ))
    })
}

/// Write numbers as a list: `1, 3`.
fn shown_numbers(ns: &[u64]) -> String {
    ns.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// `lt issue pending`: the writes that wait, in the order they are sent, each with its age and
/// last failure, and the refreshes that wait; `--send` sends them now, `--drop N` takes one out.
#[expect(
    clippy::too_many_lines,
    reason = "one arm a flag of `lt issue pending`, and the listing between them"
)]
fn pending_command(
    c: &Cache,
    send: bool,
    drop: Option<u64>,
    resend: &[u64],
    to: Option<&str>,
    json: bool,
) -> Result<()> {
    if let Some(n) = drop {
        let _sending = sending_stopped(c)?;
        let said = c.outbox().change(|s| s.drop_entry(n))?;
        if said.is_empty() {
            bail!("no write waits as {n} (`lt issue pending` lists what waits)");
        }
        for s in said {
            println!("dropped, never sent: {s}");
        }
        return Ok(());
    }
    if send || !resend.is_empty() {
        let store = c.outbox().read()?;
        let address = c.tracker.address();
        let mut unaddressed = vec![];
        for n in resend {
            let Some(e) = store.entries.iter().find(|e| e.n == *n) else {
                bail!("no write waits as {n} (`lt issue pending` lists what waits)");
            };
            if e.made_for.is_empty() {
                unaddressed.push(*n);
            }
        }
        // A write queued before lt kept which tracker each is for is sent only once
        // the person names the tracker it was for, and only where that is the one configured
        // now: it is then marked as for it, and sent as any other.
        if !unaddressed.is_empty() {
            let Some(named) = to else {
                bail!(
                    "{} queued before lt kept which tracker a write is for: say which it was for, and it is sent only where that is the tracker configured now: `lt issue pending --resend {} --to '{address}'`",
                    shown_numbers(&unaddressed),
                    shown_numbers(&unaddressed).replace(", ", " ")
                );
            };
            if !super::outbox::names_address(named, &address) {
                bail!(
                    "--to names {named}, but the tracker configured now is {address}: nothing sent (lt never sends a write to a tracker other than the one configured)"
                );
            }
            c.outbox().change(|s| {
                for e in &mut s.entries {
                    if unaddressed.contains(&e.n) && e.made_for.is_empty() {
                        e.made_for.clone_from(&address);
                    }
                }
            })?;
        }
        let d = c.drain_resending(true, &resend.iter().copied().collect());
        if !json {
            println!(
                "{} sent, {} refused and dropped, {} still waiting",
                d.sent,
                d.refused.len(),
                d.left
            );
        }
    }
    let store = c.outbox().read()?;
    let refreshes: Vec<String> = c.pending().into_iter().collect();
    if json {
        println!(
            "{}",
            serde_json::json!({"writes": store.entries, "refreshes": refreshes})
        );
        return Ok(());
    }
    let clock = c.config.clock()?;
    if store.entries.is_empty() && refreshes.is_empty() {
        println!("nothing pending");
        return Ok(());
    }
    if !store.entries.is_empty() {
        println!(
            "writes waiting to be sent, in order ({}):",
            clock.zone_name()
        );
        let now = clock.epoch();
        for e in &store.entries {
            let tries = match e.tries {
                0 => String::new(),
                n => format!(", tried {n} time{}", if n == 1 { "" } else { "s" }),
            };
            let last = e
                .error
                .as_ref()
                .map(|w| format!("; last: {}", w.lines().next().unwrap_or("")))
                .unwrap_or_default();
            let elsewhere = super::outbox::queued_elsewhere(e, &c.tracker.address())
                .map(|why| {
                    format!(
                        "; HELD, never sent: it {why}{}; --drop {}",
                        unaddressed_hint(c, e),
                        e.n
                    )
                })
                .unwrap_or_default();
            let maybe = if e.maybe_sent {
                format!(
                    "; MAY HAVE BEEN POSTED: look at the tracker, then --resend {} if it is not there or --drop {} if it is",
                    e.n, e.n
                )
            } else {
                String::new()
            };
            println!(
                "  {:>3}  {}, queued {} ({} ago){tries}{last}{maybe}{elsewhere}",
                e.n,
                e.op.describe(),
                clock.show(e.asked, None),
                crate::clock::duration((now - e.asked).max(0.0) / 60.0, false)
            );
        }
    }
    if !refreshes.is_empty() {
        println!("refreshes waiting: {}", shown(&refreshes));
    }
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "one arm a subcommand of `lt issue`: the dispatch, read as a table"
)]
pub fn dispatch(
    tracker: Option<&str>,
    json: bool,
    pending: Option<crate::requests::Pending>,
    cmd: IssueCmd,
) -> Result<()> {
    if let IssueCmd::Path = cmd {
        let config = crate::config::load(true)?;
        let t = config.tracker(tracker)?;
        println!("{}", config.issues_dir(&t.name).display());
        return Ok(());
    }
    let mut c = Cache::open(tracker)?;
    if let Some(p) = pending {
        c.show = p;
    }
    let c = c;
    match cmd {
        IssueCmd::Path => unreachable!("answered before the copy is opened"),
        IssueCmd::View { key, live, utc } => {
            let mut key = key_of(&key)?;
            // A create sent since it was queued: its local key answers for the item it became.
            if key.starts_with("pending-")
                && let Some(real) = c
                    .outbox()
                    .read()?
                    .sent_keys(&c.tracker.address())
                    .remove(&key)
            {
                eprintln!(
                    "lt: {key} was sent as {}",
                    shown(std::slice::from_ref(&real))
                );
                key = real;
            }
            let queued = c.pending().contains(&key);
            let waiting = c.ours()?.touching(&[key.as_str()]).len();
            if waiting > 0 && c.show != crate::requests::Pending::Hidden {
                eprintln!(
                    "({waiting} write(s) to {} wait to be sent: `lt issue pending`)",
                    shown(std::slice::from_ref(&key))
                );
            }
            let laid = c.laid()?;
            if key.starts_with("pending-") {
                let Some(item) = laid.items.get(&key) else {
                    bail!(
                        "{key}: not in the copy; a create waiting under that key is shown only with --pending applied (`lt issue pending` lists what waits)"
                    );
                };
                if json {
                    print_item_json(item)?;
                    return Ok(());
                }
                let times = if utc { copy::Times::Stored } else { c.times()? };
                let page = with_head(
                    &super::render::render_item(item, &BTreeSet::new(), c.tracker.as_ref(), &times),
                    item,
                );
                print!("{}", crate::term::visible(&page));
                return Ok(());
            }
            if live || queued || !copy::has(&c.dir, &key) {
                c.drain(false);
                if copy::read_state(&c.dir).is_none() {
                    c.sync(false)?;
                }
                let Some(lock) = c.lock()? else {
                    bail!("the copy is busy (another update holds it): try again")
                };
                let keys: BTreeSet<String> = [key.clone()].into_iter().collect();
                c.update(Some(&keys), false)?;
                c.index_after_update();
                drop(lock);
            } else {
                c.fresh();
            }
            // Rendered at read from the model kept, so a page is in the zone in force now (or
            // as stored, with --utc) whatever zone the file on disk was last written in.
            let mut item = copy::item(&c.dir, &key).ok_or_else(|| {
                // An archived item whose entry does not read is mended by a full sync alone: a
                // plain one fetches only what changed.
                let archived = super::archive::archived(&c.dir).contains(&key);
                Error(format!(
                    "{}: {}",
                    display(&key, None),
                    if archived {
                        "archived, but its entry does not read; `lt issue sync --full` fetches it again"
                    } else {
                        "not in the copy; `lt issue sync`"
                    }
                ))
            })?;
            // Laid again after a live read, over what the tracker now says.
            let store = c.ours()?;
            let marked: Vec<String> = match c.show {
                crate::requests::Pending::Applied => {
                    super::outbox::lay(&mut item, &store.entries);
                    vec![]
                }
                crate::requests::Pending::Marked => store
                    .touching(&[key.as_str()])
                    .iter()
                    .map(|e| format!("{} (queued as {})", e.op.describe(), e.n))
                    .collect(),
                crate::requests::Pending::Hidden => vec![],
            };
            if json {
                print_item_json(&item)?;
                return Ok(());
            }
            let known: BTreeSet<String> = copy::read_state(&c.dir)
                .map(|s| s.items.into_keys().collect())
                .unwrap_or_default();
            let times = if utc { copy::Times::Stored } else { c.times()? };
            let page = super::render::render_item(&item, &known, c.tracker.as_ref(), &times);
            let page = if marked.is_empty() {
                with_head(&page, &item)
            } else {
                head_lines(&page, "Waiting to be sent, not shown below", &marked)
            };
            print!("{}", crate::term::visible(&page));
        }
        IssueCmd::List { filters } => {
            c.fresh();
            c.say_age();
            let n = find::list(&c.dir, &filters, &c.times()?, &c.laid()?)?;
            eprintln!("{n} found in the copy");
        }
        IssueCmd::Search {
            words,
            filters,
            within,
            context,
            titles,
            archived,
        } => {
            c.fresh();
            c.say_age();
            let times = c.times()?;
            let laid = c.laid()?;
            // Archived items are searched like any other unless the rules leave them out.
            let skip = if archived || c.tc.archive.search {
                BTreeSet::new()
            } else {
                let loose = copy::loose_keys(&c.dir);
                super::archive::archived(&c.dir)
                    .into_iter()
                    .filter(|k| !loose.contains(k))
                    .collect()
            };
            let (n, skipped, unread) = find::search(
                &c.dir, &words, &filters, &within, context, titles, &times, &laid, &skip,
            )?;
            eprintln!("{n} found in the copy");
            if unread > 0 {
                eprintln!(
                    "({unread} item{} could not be read from the copy, so not searched: `lt doctor --only tracker` says why, and `lt issue sync --full` mends it)",
                    if unread == 1 { "" } else { "s" }
                );
            }
            if skipped > 0 {
                eprintln!(
                    "({skipped} archived item{} not searched: `--archived` searches them)",
                    if skipped == 1 { "" } else { "s" }
                );
            }
        }
        IssueCmd::Comment { key, body } => {
            let key = key_of(&key)?;
            c.need(c.can().comment, "take a comment")?;
            let b = c.body(&body, true)?;
            let op = Op::Comment {
                key,
                body: b.text.clone(),
            };
            said(&c.write(op, Some(&b))?, "commented", json);
        }
        IssueCmd::Create {
            title,
            body,
            label,
            milestone,
            assignee,
        } => {
            c.need(c.can().create, "create an item")?;
            if milestone.is_some() {
                c.need(c.can().milestones, "keep milestones")?;
            }
            let b = c.body(&body, false)?;
            let title = c.stamp_short(&title, "the title")?;
            let short = |v: Vec<String>, what: &str| -> Result<Vec<String>> {
                v.iter().map(|x| c.stamp_short(x, what)).collect()
            };
            let op = Op::Create {
                key: String::new(),
                title,
                body: b.text.clone(),
                labels: short(label, "a label")?,
                assignees: short(assignee, "an assignee")?,
                milestone: milestone
                    .map(|m| c.stamp_short(&m, "the milestone"))
                    .transpose()?,
            };
            match c.write(op, Some(&b))? {
                Wrote::Sent(keys) => {
                    let key = keys.first().cloned().unwrap_or_default();
                    let url = copy::item(&c.dir, &key).and_then(|i| i.url);
                    if json {
                        println!(
                            "{}",
                            serde_json::json!({"sent": true, "keys": [key], "url": url})
                        );
                    } else {
                        let url = url.map(|u| format!(" {u}")).unwrap_or_default();
                        println!("{}{url}", shown(&[key]));
                    }
                }
                q @ Wrote::Queued { .. } => said(&q, "created", json),
            }
        }
        IssueCmd::Edit {
            key,
            title,
            body_file,
            add_label,
            remove_label,
            add_assignee,
            remove_assignee,
            milestone,
        } => {
            let key = key_of(&key)?;
            c.need(c.can().edit, "edit an item")?;
            if milestone.is_some() {
                c.need(c.can().milestones, "keep milestones")?;
            }
            let b = body_file.as_ref().map(|f| c.body(f, false)).transpose()?;
            let body = b.as_ref().map(|b| b.text.clone());
            let short = |v: Vec<String>, what: &str| -> Result<Vec<String>> {
                v.iter().map(|x| c.stamp_short(x, what)).collect()
            };
            let edit = Edit {
                title: title.map(|t| c.stamp_short(&t, "the title")).transpose()?,
                body,
                add_labels: short(add_label, "a label")?,
                remove_labels: short(remove_label, "a label")?,
                add_assignees: short(add_assignee, "an assignee")?,
                remove_assignees: short(remove_assignee, "an assignee")?,
                milestone: milestone
                    .map(|m| c.stamp_short(&m, "the milestone"))
                    .transpose()?,
            };
            if edit.title.is_none()
                && edit.body.is_none()
                && edit.add_labels.is_empty()
                && edit.remove_labels.is_empty()
                && edit.add_assignees.is_empty()
                && edit.remove_assignees.is_empty()
                && edit.milestone.is_none()
            {
                bail!("nothing to change: give --title, --body-file, --add-label and the rest");
            }
            let op = Op::Edit {
                key,
                change: edit,
                label: false,
            };
            said(&c.write(op, b.as_ref())?, "edited", json);
        }
        IssueCmd::Label { key, changes } => {
            let key = key_of(&key)?;
            c.need(c.can().label, "label an item")?;
            let mut edit = Edit::default();
            for ch in changes {
                if let Some(l) = ch.strip_prefix('+') {
                    edit.add_labels.push(c.stamp_short(l, "a label")?);
                } else if let Some(l) = ch.strip_prefix('-') {
                    edit.remove_labels.push(c.stamp_short(l, "a label")?);
                } else {
                    bail!("{ch:?}: +<label> adds and -<label> removes");
                }
            }
            let op = Op::Edit {
                key,
                change: edit,
                label: true,
            };
            said(&c.write(op, None)?, "labelled", json);
        }
        IssueCmd::Close { key, reason } => {
            let key = key_of(&key)?;
            c.need(c.can().close, "close an item")?;
            if reason != "completed" {
                c.need(c.can().close_reason, "close with a reason")?;
            }
            said(&c.write(Op::Close { key, reason }, None)?, "closed", json);
        }
        IssueCmd::Sub { parent, child } => {
            let (parent, child) = (key_of(&parent)?, key_of(&child)?);
            c.need(c.can().sub_items, "keep sub-items")?;
            // Said by the keys it was sent to: a local key named may have been sent meanwhile.
            match c.write(Op::Sub { parent, child }, None)? {
                Wrote::Sent(keys) if !json && keys.len() == 2 => println!(
                    "{} has the sub-item {}",
                    shown(&keys[..1]),
                    shown(&keys[1..])
                ),
                w => said(&w, "sub-item kept", json),
            }
        }
        IssueCmd::Refresh { keys } => {
            let keys: Vec<String> = keys.iter().map(|k| key_of(k)).collect::<Result<_>>()?;
            if copy::read_state(&c.dir).is_none() {
                c.sync(false)?;
            } else {
                c.drain(false);
                if !c.refresh(&keys) {
                    bail!("not refreshed: {} wait for the next sync", shown(&keys));
                }
            }
            println!("refreshed: {}", shown(&keys));
        }
        IssueCmd::Pending {
            send,
            drop,
            made,
            resend,
            to,
        } => {
            if let Some(m) = made {
                let [n, key] = m.as_slice() else {
                    bail!("--made takes N and KEY")
                };
                let n: u64 = n
                    .parse()
                    .map_err(|_| Error(format!("--made {n}: N is a write's number")))?;
                let key = key_of(key)?;
                let address = c.tracker.address();
                let _sending = sending_stopped(&c)?;
                let said = c.outbox().change(|s| s.made(n, &key, &address))??;
                for s in said {
                    println!("{s}");
                }
                return Ok(());
            }
            pending_command(&c, send, drop, &resend, to.as_deref(), json)?;
        }
        IssueCmd::Sql {
            query,
            file,
            schema,
            view,
            format,
            live,
            offline,
        } => sql_command(&c, query, file, schema, view, &format, live, offline)?,
        IssueCmd::Index { cmd } => index_command(&c, &cmd)?,
        IssueCmd::Pages { claim } => {
            let Some(to) = c.tc.pages.clone() else {
                bail!(
                    "[trackers.{}] names no pages directory (or it waits for `lt allow`): `pages = \"DIR\"`, a directory of its own",
                    c.tc.name
                );
            };
            if claim {
                super::pages::claim_pages(&c.dir, &to)?;
                println!(
                    "{} is lt's to write the pages in: it writes over and removes only what it wrote",
                    to.display()
                );
            }
            let (claimed, kept, left) = super::pages::pages_state(&c.dir, &to);
            println!(
                "{}: {kept} page(s) of lt's{}",
                to.display(),
                if claimed {
                    ""
                } else {
                    "; not given to lt yet (`lt issue pages --claim`)"
                }
            );
            if !left.is_empty() {
                println!("not lt's, left as they are: {}", left.join(", "));
            }
        }
        IssueCmd::Sync { full } => {
            println!("{}", c.sync(full)?.line());
        }
        IssueCmd::Archive { dry_run } => c.archive_now(dry_run)?,
        IssueCmd::Status => c.status()?,
        IssueCmd::Unarchive { keys } => {
            let wanted: BTreeSet<String> = keys.iter().map(|k| key_of(k)).collect::<Result<_>>()?;
            let back = c.unarchive(&wanted)?;
            let not: Vec<String> = wanted
                .iter()
                .filter(|k| !back.contains(k))
                .map(|k| display(k, k.parse().ok()))
                .collect();
            if !back.is_empty() {
                let shown: Vec<String> = back.iter().map(|k| display(k, k.parse().ok())).collect();
                println!("loose again: {}", shown.join(", "));
            }
            if !not.is_empty() {
                println!("not archived: {}", not.join(", "));
            }
        }
    }
    Ok(())
}
