// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writes through the copy: each one stamped, checked and sent once, or kept in the outbox and sent by its drain; the copy refreshed for what was written.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::cache::{Cache, shown};
use super::commands::unaddressed_hint;
use super::copy;
use super::find;
use super::outbox::{Op, Outbox};
use super::tracker::{Capabilities, New};
use crate::bail;
use crate::error::{Error, Result, io};
use crate::fsutil::write_by_rename;
use crate::stamp::Stamper;
use crate::timer::Timer;

impl Cache {
    // ------------------------------------------------------------- writes that wait

    pub(super) fn outbox(&self) -> Outbox {
        Outbox::new(&self.dir)
    }

    /// Send one write as it stands; the keys whose copy it changed.
    fn send_op(&self, op: &Op) -> Result<Vec<String>> {
        self.op_refused(op)?;
        match op {
            Op::Comment { key, body } => {
                self.t(&format!("comment {key}")).comment(key, body)?;
                Ok(vec![key.clone()])
            }
            Op::Create {
                title,
                body,
                labels,
                assignees,
                milestone,
                ..
            } => {
                // Made again as it is sent: one may have been opened since it was queued.
                if let Some((k, _)) = self
                    .t("open_titles")
                    .open_titles()?
                    .into_iter()
                    .find(|(_, t)| t == title)
                {
                    bail!("refused: {} is open with this title", shown(&[k]));
                }
                let key = self.t("create").create(&New {
                    title,
                    body,
                    labels,
                    assignees,
                    milestone: milestone.as_deref(),
                })?;
                Ok(vec![key])
            }
            Op::Edit { key, change, .. } => {
                self.t(&format!("edit {key}")).edit(key, change)?;
                Ok(vec![key.clone()])
            }
            Op::Close { key, reason } => {
                self.t(&format!("close {key}")).close(key, reason)?;
                Ok(vec![key.clone()])
            }
            Op::Sub { parent, child } => {
                self.t(&format!("sub {parent} {child}"))
                    .sub(parent, child)?;
                Ok(vec![parent.clone(), child.clone()])
            }
        }
    }

    /// What a read shows of the writes waiting, as `show` says.
    pub(super) fn laid(&self) -> Result<find::Laid> {
        use crate::requests::Pending;
        let mut laid = find::Laid::default();
        if self.show == Pending::Hidden {
            return Ok(laid);
        }
        let store = self.ours()?;
        let keys: BTreeSet<String> = store
            .entries
            .iter()
            .flat_map(|e| e.op.keys().into_iter().map(String::from))
            .collect();
        if self.show == Pending::Marked {
            for k in keys {
                laid.marked
                    .insert(k.clone(), store.touching(&[k.as_str()]).len());
            }
            return Ok(laid);
        }
        for k in keys.iter().filter(|k| !k.starts_with("pending-")) {
            if let Some(mut item) = copy::item(&self.dir, k) {
                super::outbox::lay(&mut item, &store.entries);
                laid.items.insert(k.clone(), item);
            }
        }
        for item in super::outbox::created(&store.entries) {
            laid.items.insert(item.key.clone(), item);
        }
        Ok(laid)
    }

    /// Whether a failure is one to queue the write for, as the settings say.
    pub(super) fn queues(&self, err: &Error) -> bool {
        use crate::requests::{Failure, OnLimit, Writes};
        match self.tracker.failure(&err.0) {
            Failure::Lasting => false,
            Failure::Passing | Failure::Unsent => self.req.writes == Writes::Queue,
            Failure::SlowDown => {
                self.req.writes == Writes::Queue || self.req.on_limit == OnLimit::Queue
            }
        }
    }

    /// A write: sent now, or, where an earlier write to its item waits or the tracker cannot
    /// take it now and the settings say so, queued. A refusal is an error and never queued.
    pub(super) fn write(&self, op: Op, body: Option<&Body>) -> Result<Wrote> {
        // A faked clock would post its time as now's: nothing is sent, or queued.
        if let Some(at) = crate::clock::faked() {
            bail!(
                "{} is set ({at}): the clock is faked, and lt sends nothing to a tracker while it is; unset it",
                crate::clock::FAKE
            );
        }
        // An archived item written to comes back loose first; the copy refreshed after the send
        // keeps it so.
        let named: BTreeSet<String> = op
            .keys()
            .into_iter()
            .filter(|k| super::archive::archived(&self.dir).contains(*k))
            .map(str::to_string)
            .collect();
        if !named.is_empty() {
            self.unarchive(&named)?;
        }
        // A key a drain has made real (`pending-1` sent, now `#5`), this command's or another
        // `lt`'s, names the same item: the write goes to the real key, as it would had the
        // create been sent before the write was asked for.
        let drained = self.drain(true);
        let mut op = op;
        op.rename(&drained.renamed);
        let address = self.tracker.address();
        let now = self.config.clock()?.epoch();
        let base = body.map(|b| b.base.clone());
        // Decided from a read without the store's lock, then again under it as the write is
        // queued (`Store::queue`): a drain may send the earlier writes between the two. Where
        // it did, the write is sent after all; a few rounds, then it waits behind what is new.
        let mut rounds = 0;
        let (n, ahead, why, maybe) = loop {
            rounds += 1;
            let store = self.holding()?;
            op.rename(&store.sent_keys(&address));
            let keys = op.keys();
            let earlier = store.touching(&keys);
            if let Some(k) = keys
                .iter()
                .find(|k| k.starts_with("pending-") && store.touching(&[k]).is_empty())
            {
                bail!(
                    "{k}: no queued create has that key, and no create sent is known by it (`lt issue pending` lists what waits)"
                );
            }
            let behind = !earlier.is_empty();
            let why = if let Some(e) = earlier.first() {
                format!(
                    "an earlier write to the same item waits ({}, queued as {}), and one item's writes keep their order",
                    e.op.describe(),
                    e.n
                )
            } else {
                match self.send_op(&op) {
                    Ok(touched) => {
                        if let Some(b) = body {
                            keep_posted(b.path.as_ref(), &b.text);
                        }
                        self.refresh(&touched);
                        return Ok(Wrote::Sent(touched));
                    }
                    Err(e) if self.queues(&e) => e.0,
                    Err(e) => return Err(e),
                }
            };
            let (queued, stamped) = self.as_queued(&op, body);
            // A send that may have reached the tracker is kept, never sent again by itself.
            let maybe = why.contains(crate::requests::MAY_HAVE_POSTED);
            let (decided, ahead) = self.outbox().change(|s| {
                let ahead = s.entries.len();
                let d = s.queue(
                    queued,
                    behind && rounds < 3,
                    &address,
                    now,
                    stamped,
                    base.clone(),
                );
                if let super::outbox::Queue::Queued(n) = d
                    && let Some(e) = s.entries.iter_mut().find(|e| e.n == n)
                {
                    e.maybe_sent = maybe;
                }
                (d, ahead)
            })?;
            match decided {
                super::outbox::Queue::Queued(n) => break (n, ahead, why, maybe),
                super::outbox::Queue::Unmade(k) => {
                    bail!(
                        "{k}: no queued create has that key, and no create sent is known by it (`lt issue pending` lists what waits)"
                    )
                }
                super::outbox::Queue::Free => {}
            }
        };
        let store = self.outbox().read()?;
        let entry = store
            .entries
            .iter()
            .find(|e| e.n == n)
            .ok_or_else(|| Error("the queued write is gone from the store".into()))?;
        Ok(Wrote::Queued {
            n,
            key: entry.op.keys()[0].to_string(),
            what: entry.op.describe(),
            ahead,
            why,
            maybe,
        })
    }

    /// A write as it is kept to wait: its body as written where it is filled at the send
    /// (`stamp_at = "send"`), and whether it is filled already.
    fn as_queued(&self, op: &Op, body: Option<&Body>) -> (Op, bool) {
        let mut queued = op.clone();
        let stamped = match body {
            Some(b) if self.req.stamp_at == crate::requests::StampAt::Send => {
                if let Some(t) = queued.body_mut() {
                    t.clone_from(&b.raw);
                }
                false
            }
            _ => true,
        };
        // Kept escaped, so the strict fill at the send gives each filled text back whole; a
        // body left to be filled then is kept as written.
        for (t, is_body) in queued.texts_mut() {
            if stamped || !is_body {
                *t = super::outbox::escape(t);
            }
        }
        (queued, stamped)
    }

    /// Send the writes that wait, in order, and make the refreshes `flush` says are due; each
    /// said on standard error. Another `lt` sending them already: nothing done here. With
    /// `refresh`, the copy of what was sent is refreshed (not where the caller syncs after).
    pub fn drain(&self, refresh: bool) -> Drained {
        self.drain_resending(refresh, &BTreeSet::new())
    }

    /// `drain`, sending again too the writes numbered in `resend` that may have been sent
    /// already (the person's word that they were not).
    #[expect(
        clippy::too_many_lines,
        reason = "the outbox's drain under its lock, one step an entry's state: split, the steps would pass the lock's state between them"
    )]
    pub fn drain_resending(&self, refresh: bool, resend: &BTreeSet<u64>) -> Drained {
        let mut d = Drained::default();
        let ob = self.outbox();
        // One sender at a time, by a lock of its own held for the whole drain; the store's
        // lock is held only to pick, mark and record each write, never across a send, so a
        // write queued meanwhile by another `lt` is kept.
        let Ok(Some(sending)) = ob.sender(Duration::ZERO) else {
            return d;
        };
        // A faked clock: nothing that waits is sent, and all of it keeps waiting.
        if let Some(at) = crate::clock::faked() {
            let why = format!(
                "{} is set ({at}): the clock is faked, and lt sends nothing to a tracker while it is",
                crate::clock::FAKE
            );
            d.left = ob.read().map_or(0, |s| s.entries.len());
            if d.left > 0 {
                eprintln!("lt: {} write(s) not sent: {why}", d.left);
            }
            d.stopped = Some(why);
            return d;
        }
        let mut renamed: BTreeMap<String, String> = BTreeMap::new();
        let mut held: BTreeSet<String> = BTreeSet::new();
        let mut unmade: BTreeSet<String> = BTreeSet::new();
        let mut passed: BTreeSet<u64> = BTreeSet::new();
        let mut touched: Vec<String> = vec![];
        let address = self.tracker.address();
        let mut first = true;
        loop {
            // Under the store's lock: the next write to send, marked in flight and kept
            // before it is sent, so a sender killed while the tracker has it (its answer not
            // yet come) leaves it held, never sent twice by itself. A mark that cannot be
            // kept sends nothing.
            let picked = ob.change(|store| {
                if std::mem::take(&mut first) {
                    for r in std::mem::take(&mut store.refused) {
                        eprintln!(
                            "lt: refused when it was sent, and dropped: {} (queued as {}): {}",
                            r.what, r.n, r.why
                        );
                        d.refused.push(r.what);
                    }
                }
                let known = store.sent_keys(&address);
                let mut i = 0;
                while i < store.entries.len() {
                    let e = &mut store.entries[i];
                    e.op.rename(&known);
                    if passed.contains(&e.n) {
                        i += 1;
                        continue;
                    }
                    let keys: Vec<String> =
                        e.op.keys().iter().map(ToString::to_string).collect();
                    if keys.iter().any(|k| unmade.contains(k)) {
                        let gone = store.entries.remove(i);
                        eprintln!(
                            "lt: dropped: {} (queued as {}): the item it is for was never made",
                            gone.op.describe(),
                            gone.n
                        );
                        d.refused.push(gone.op.describe());
                        continue;
                    }
                    passed.insert(e.n);
                    // Queued for another tracker: never sent here, whatever the person says
                    // of it but `--drop`.
                    if let Some(why) = super::outbox::queued_elsewhere(e, &address) {
                        eprintln!(
                            "lt: held: {} (queued as {}) {why}{}: lt never sends it elsewhere; `lt issue pending --drop {}` when you have looked",
                            e.op.describe(),
                            e.n,
                            unaddressed_hint(self, e),
                            e.n
                        );
                        // Its items are another tracker's: this tracker's writes to items of the
                        // same keys need not wait on it, and would wait for ever. One with no
                        // address may yet be sent here by `--to`, so it holds them.
                        if e.made_for.is_empty() {
                            held.extend(keys);
                        }
                        i += 1;
                        continue;
                    }
                    if d.stopped.is_some() || keys.iter().any(|k| held.contains(k)) {
                        held.extend(keys);
                        i += 1;
                        continue;
                    }
                    if e.maybe_sent && !resend.contains(&e.n) {
                        eprintln!(
                            "lt: held: {} (queued as {}) may have been posted already: look at the tracker; if it is not there, `lt issue pending --resend {}`; if it is, {}",
                            e.op.describe(),
                            e.n,
                            e.n,
                            found_made(matches!(e.op, Op::Create { .. }), e.n)
                        );
                        d.maybe.push(e.n);
                        held.extend(keys);
                        i += 1;
                        continue;
                    }
                    let base = e.base.clone().unwrap_or_else(|| PathBuf::from("."));
                    let label = format!("the queued write {}", e.n);
                    if !e.stamped {
                        let is_comment = e.op.is_comment();
                        if let Some(text) = e.op.body_mut() {
                            match self.stamp_text(text, &base, &label, is_comment) {
                                // Kept as filled, escaped for the fill below and any later.
                                Ok(t) => *text = super::outbox::escape(&t),
                                Err(err) => {
                                    e.error = Some(err.0.clone());
                                    eprintln!(
                                        "lt: not sent, and waiting until mended or dropped: {} (queued as {}): {err}",
                                        e.op.describe(),
                                        e.n
                                    );
                                    held.extend(keys);
                                    i += 1;
                                    continue;
                                }
                            }
                        }
                        e.stamped = true;
                    }
                    // The check at the send: every text filled strictly, whatever the entry
                    // says of itself; one that cannot be holds the write, as above.
                    let mut op = e.op.clone();
                    let mut unfilled = None;
                    for (t, _) in op.texts_mut() {
                        match self.fill_strict(t, &base, &label) {
                            Ok(f) => *t = f,
                            Err(err) => {
                                unfilled = Some(err);
                                break;
                            }
                        }
                    }
                    if let Some(err) = unfilled {
                        e.error = Some(err.0.clone());
                        eprintln!(
                            "lt: not sent, and waiting until mended or dropped: {} (queued as {}): {err}",
                            e.op.describe(),
                            e.n
                        );
                        held.extend(keys);
                        i += 1;
                        continue;
                    }
                    let before = e.maybe_sent;
                    e.maybe_sent = true;
                    return Some((e.n, op, before, keys));
                }
                None
            });
            let (n, op, before, keys) = match picked {
                Ok(Some(p)) => p,
                Ok(None) => break,
                Err(err) => {
                    let why = format!("a write's mark as being sent could not be kept ({err})");
                    eprintln!("lt: not sent: {why}");
                    d.stopped = Some(why);
                    break;
                }
            };
            let sent = self.send_op(&op);
            // Under the store's lock again: the answer recorded at once, so a process killed
            // after it sends nothing again.
            let recorded = ob.change(|store| {
                let Some(i) = store.entries.iter().position(|e| e.n == n) else {
                    return;
                };
                store.entries[i].maybe_sent = before;
                match &sent {
                    Ok(made) => {
                        let gone = store.entries.remove(i);
                        if let (Op::Create { key, .. }, Some(real)) = (&gone.op, made.first()) {
                            renamed.insert(key.clone(), real.clone());
                            store.record_sent(key, real, &address);
                            eprintln!("lt: {key} is now {}", shown(std::slice::from_ref(real)));
                            for later in &mut store.entries {
                                later.op.rename(&renamed);
                            }
                        }
                        eprintln!("lt: sent: {} (queued as {})", gone.op.describe(), gone.n);
                        d.sent += 1;
                        touched.extend(made.iter().cloned());
                    }
                    // What waits is tried again whatever `writes` says now; only a refusal
                    // drops it.
                    Err(err)
                        if self.tracker.failure(&err.0) != crate::requests::Failure::Lasting =>
                    {
                        let e = &mut store.entries[i];
                        e.tries += 1;
                        e.maybe_sent |= err.0.contains(crate::requests::MAY_HAVE_POSTED);
                        e.error = Some(err.0.clone());
                        d.stopped = Some(err.0.clone());
                        held.extend(keys.iter().cloned());
                    }
                    Err(err) => {
                        let gone = store.entries.remove(i);
                        eprintln!(
                            "lt: refused when it was sent, and dropped: {} (queued as {}): {err}",
                            gone.op.describe(),
                            gone.n
                        );
                        if let Op::Create { key, .. } = &gone.op {
                            unmade.insert(key.clone());
                        }
                        d.refused.push(gone.op.describe());
                    }
                }
            });
            if let Err(e) = recorded {
                // The store still marks it in flight: held, never sent twice by itself.
                eprintln!("lt: {e}");
                d.stopped.get_or_insert_with(|| e.0.clone());
                break;
            }
        }
        d.left = ob.read().map_or(0, |s| s.entries.len());
        if let Some(why) = &d.stopped {
            eprintln!(
                "lt: {} write(s) still wait: the tracker could not take them now ({why})",
                d.left
            );
        }
        drop(sending);
        if refresh {
            touched.sort();
            touched.dedup();
            if !touched.is_empty() {
                self.refresh(&touched);
            }
            self.flush_refreshes();
        }
        d.renamed = renamed;
        d
    }

    /// The refreshes that wait, made where `flush` says they are due.
    fn flush_refreshes(&self) {
        use crate::requests::Flush;
        let waiting = self.pending_since();
        if waiting.is_empty() || copy::read_state(&self.dir).is_none() {
            return;
        }
        let now = self.config.clock().map_or(0.0, |c| c.epoch());
        let due = match self.req.flush {
            Flush::Now => true,
            Flush::After(n) => waiting.len() >= n as usize,
            Flush::Every(s) => waiting.values().any(|t| now - t >= s),
        };
        if !due {
            return;
        }
        let Ok(Some(lock)) = self.lock() else { return };
        // Read again under the lock: another `lt` may have refreshed some, or added more.
        let keys: BTreeSet<String> = self.pending_since().into_keys().collect();
        if !keys.is_empty() && self.update(Some(&keys), false).is_ok() {
            let _ = self.forget_pending(&keys);
            self.index_after_update();
        }
        drop(lock);
    }

    /// Refused before anything is sent, where the tracker cannot do it.
    pub(super) fn need(&self, can: bool, what: &str) -> Result<()> {
        if !can {
            bail!(
                "refused: {} cannot {what} (its adapter says so); nothing was sent",
                self.tracker.describe()
            );
        }
        Ok(())
    }

    pub(super) fn can(&self) -> Capabilities {
        self.tracker.capabilities()
    }

    /// A body read from a file or standard input, stamped and checked; with the file it came
    /// from, the text as written and the directory its placeholders are filled from.
    pub(super) fn body(&self, from: &str, is_comment: bool) -> Result<Body> {
        let shown = if from == "-" { "standard input" } else { from };
        let (text, path) = if from == "-" {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut s)
                .map_err(|e| Error(format!("standard input: {e}")))?;
            (s, None)
        } else {
            let p = PathBuf::from(from);
            (
                std::fs::read_to_string(&p).map_err(|e| io(&p, &e))?,
                Some(p),
            )
        };
        let base = path
            .as_ref()
            .and_then(|p| p.parent())
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let stamped = self.stamp_text(&text, &base, shown, is_comment)?;
        Ok(Body {
            text: stamped,
            raw: text,
            path,
            base,
        })
    }

    /// Refused where any `refuse` pattern matches: the pattern's key, the line and the column
    /// are named, never what matched nor the pattern (either may be the secret itself).
    fn refuse_check(&self, text: &str, shown: &str) -> Result<()> {
        for (name, rx) in &self.tc.refuse {
            if let Some(m) = rx.find(text) {
                let before = &text[..m.start()];
                let line = before.matches('\n').count() + 1;
                let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
                bail!(
                    "refused: {shown} matches [trackers.{}.refuse] {name} at line {line}, column {column}; nothing was sent",
                    self.tc.name
                );
            }
        }
        Ok(())
    }

    /// A short text that goes out (a title, a label's, an assignee's or a milestone's name):
    /// stamped as strictly as a body, whatever `stamp_at` says, and checked against `refuse`.
    pub(super) fn stamp_short(&self, text: &str, shown: &str) -> Result<String> {
        let mut stamper = Stamper::from_timer(Timer::new(self.config.clone())?);
        let text = match stamper.fill(text, Path::new("."), shown) {
            Ok((t, _)) => t,
            Err(errors) => bail!(
                "nothing posted; {} placeholder(s) could not be filled:\n{}",
                errors.len(),
                errors.join("\n")
            ),
        };
        one_line(&text, shown)?;
        self.refuse_check(&text, shown)?;
        Ok(text)
    }

    /// Every text a write hands the tracker, checked against `refuse` once more as it goes:
    /// whatever path it came by, nothing refused is sent.
    fn op_refused(&self, op: &Op) -> Result<()> {
        let mut texts: Vec<(&str, &str)> = vec![];
        match op {
            Op::Comment { body, .. } => texts.push(("the comment", body)),
            Op::Create {
                title,
                body,
                labels,
                assignees,
                milestone,
                ..
            } => {
                texts.push(("the title", title));
                texts.push(("the body", body));
                texts.extend(labels.iter().map(|l| ("a label", l.as_str())));
                texts.extend(assignees.iter().map(|a| ("an assignee", a.as_str())));
                texts.extend(milestone.iter().map(|m| ("the milestone", m.as_str())));
            }
            Op::Edit { change, .. } => {
                texts.extend(change.title.iter().map(|t| ("the title", t.as_str())));
                texts.extend(change.body.iter().map(|b| ("the body", b.as_str())));
                for l in change.add_labels.iter().chain(&change.remove_labels) {
                    texts.push(("a label", l));
                }
                for a in change.add_assignees.iter().chain(&change.remove_assignees) {
                    texts.push(("an assignee", a));
                }
                texts.extend(
                    change
                        .milestone
                        .iter()
                        .map(|m| ("the milestone", m.as_str())),
                );
            }
            Op::Close { reason, .. } => texts.push(("the reason", reason)),
            Op::Sub { .. } => {}
        }
        for (what, t) in texts {
            if !matches!(what, "the comment" | "the body" | "the reason") {
                one_line(t, what)?;
            }
            self.refuse_check(t, what)?;
        }
        Ok(())
    }

    /// A text filled strictly from the clock and the record, with no other check (those are
    /// `send_op`'s): an unfilled placeholder is an error naming it.
    fn fill_strict(&self, text: &str, base: &Path, shown: &str) -> Result<String> {
        let mut stamper = Stamper::from_timer(Timer::new(self.config.clone())?);
        match stamper.fill(text, base, shown) {
            Ok((t, _)) => Ok(t),
            Err(errors) => bail!(
                "nothing posted; {} placeholder(s) could not be filled:\n{}",
                errors.len(),
                errors.join("\n")
            ),
        }
    }

    /// A body stamped from the clock and the record, and checked against `refuse` and `mark`.
    fn stamp_text(&self, text: &str, base: &Path, shown: &str, is_comment: bool) -> Result<String> {
        let mut stamper = Stamper::from_timer(Timer::new(self.config.clone())?);
        let text = match stamper.fill(text, base, shown) {
            Ok((t, _)) => t,
            Err(errors) => bail!(
                "nothing posted; {} placeholder(s) could not be filled:\n{}",
                errors.len(),
                errors.join("\n")
            ),
        };
        if text.trim().is_empty() {
            bail!("nothing posted: the body is empty");
        }
        self.refuse_check(&text, shown)?;
        if is_comment && let Some(mark) = &self.tc.mark {
            let first = text.lines().next().unwrap_or("");
            if !mark.is_match(first) {
                bail!(
                    "refused: the first line of {shown} does not match [trackers.{}] mark {:?}",
                    self.tc.name,
                    mark.as_str()
                );
            }
        }
        Ok(text)
    }
}

/// A short text (a title, a label's, an assignee's or a milestone's name) is one line, for
/// every tracker: none of GitHub's holds a line break, and the files tracker keeps them in its
/// TOML, where a line of one could read as a separator.
fn one_line(text: &str, shown: &str) -> Result<()> {
    if text.contains(['\n', '\r']) {
        bail!("refused: {shown} holds a line break, and is one line; nothing was sent");
    }
    Ok(())
}

/// What came of a write.
pub(super) enum Wrote {
    Sent(Vec<String>),
    Queued {
        n: u64,
        key: String,
        what: String,
        ahead: usize,
        why: String,
        /// It may have reached the tracker: kept, not sent again without the person's word.
        maybe: bool,
    },
}

/// What a drain did.
#[derive(Default)]
pub struct Drained {
    pub sent: usize,
    /// Each queued create sent, by its local key (`pending-1`): the key the tracker gave it.
    pub renamed: BTreeMap<String, String>,
    /// Writes held because they may have been sent already.
    pub maybe: Vec<u64>,
    pub refused: Vec<String>,
    pub left: usize,
    /// Why it stopped, where the tracker could not take a write.
    pub stopped: Option<String>,
}

/// A write's outcome, said: on standard output what was done, and where it was queued, on
/// both streams that it was not sent; with `json`, one object.
pub(super) fn said(w: &Wrote, done: &str, json: bool) {
    match w {
        Wrote::Sent(keys) => {
            if json {
                println!("{}", serde_json::json!({"sent": true, "keys": keys}));
            } else {
                println!("{}: {done}", shown(keys));
            }
        }
        Wrote::Queued {
            n,
            key,
            what,
            ahead,
            why,
            maybe,
        } => {
            if *maybe {
                eprintln!(
                    "lt: MAY HAVE BEEN POSTED: {what}: {why}. It is kept as {n} and not sent again by itself: look at the tracker (`lt issue view {key} --live`); if it is not there, `lt issue pending --resend {n}`; if it is, {}.",
                    found_made(what.starts_with("create "), *n)
                );
            } else {
                eprintln!(
                    "lt: NOT SENT: {what} is queued as {n}, with {ahead} ahead of it: {why}. It is sent by the next lt that reaches the tracker, `lt issue sync` or `lt issue pending --send`; `lt issue pending` shows it."
                );
            }
            if json {
                println!(
                    "{}",
                    serde_json::json!({"sent": false, "pending": n, "key": key, "what": what, "ahead": ahead, "why": why, "may_have_been_sent": maybe})
                );
            } else {
                println!("{key}: {what} queued as {n}, not sent ({ahead} ahead)");
            }
        }
    }
}

/// A body for a write: as posted now, as written, where from.
pub(super) struct Body {
    pub(super) text: String,
    raw: String,
    path: Option<PathBuf>,
    base: PathBuf,
}

/// After a post succeeded: the file holds what was posted.
fn keep_posted(path: Option<&PathBuf>, text: &str) {
    // The person named it on the command line.
    if let Some(p) = path.inspect(|p| crate::fsutil::named(p, false))
        && let Err(why) = write_by_rename(p, text.as_bytes())
    {
        eprintln!(
            "(posted, but {} could not be rewritten: {why})",
            p.display()
        );
    }
}

/// What to run once a write held as "may have been posted" is found at the tracker: a create
/// is told which key it was made as, so the writes queued for it follow it; any other write is
/// taken out.
fn found_made(create: bool, n: u64) -> String {
    if create {
        format!(
            "`lt issue pending --made {n} KEY` with the key it was made as (the writes queued for it then go there)"
        )
    } else {
        format!("`lt issue pending --drop {n}`")
    }
}
