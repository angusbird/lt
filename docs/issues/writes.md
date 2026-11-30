# Writes that wait

Part of [linear-time](../../README.md)'s documentation, under [issues and pull requests](README.md).


With `writes = "queue"`, a write the tracker cannot take now (the network away, a failure
that may pass, or, with `on_limit = "queue"`, a word to slow down) is not lost: it waits in
`outbox.json` in the copy's directory and is sent by the next command that reaches that
tracker (`lt issue sync`, a `refresh`, a `view --live`, another write, or `lt issue pending
--send`). It is said at once, and plainly, that it has not happened:

```text
$ lt issue comment 1 note.md
lt: NOT SENT: comment on #1 is queued as 1, with 0 ahead of it: ~/app/tracker: the tracker's directory is not there (a drive not mounted?). It is sent by the next lt that reaches the tracker, `lt issue sync` or `lt issue pending --send`; `lt issue pending` shows it.
1: comment on #1 queued as 1, not sent (0 ahead)
$ lt issue pending
writes waiting to be sent, in order (Europe/Lisbon):
    1  comment on #1, queued 11:28 (1 s ago)
```

The command exits 0, since the write is kept; with `lt issue --json` its answer is `{"sent":
false, "pending": 1, ...}`. **Read `lt issue pending` before telling anyone it was posted:**
it lists each waiting write in order, with its age, how often it was tried and its last
failure (`--send` sends them now, `--drop N` takes one out, `--made N KEY` says a create was
made as KEY). `--drop` and `--made` wait while another lt is sending (up to
`LINEAR_TIME_LOCK_WAIT`), so a write is never taken out while it is being sent; still sending
after that, they change nothing and say to try again.

- **Order is kept for each item:** its writes go in the order they were made, and a later
  one waits, though the tracker can be reached, while an earlier one waits.
- **A queued `create` has no number yet.** It takes a local key, `pending-1`, which later
  writes may name; when it is sent, its duplicate-title check is made again and those writes
  go to the real number. The store remembers which number each sent create took (the newest
  200), so a write that names `pending-1` after it was sent, by any command or any agent,
  goes to that number, and `lt issue view pending-1` shows the item it became.
- **`stamp_at = "send"`** (the default) fills a waiting write's placeholders when it is sent,
  so `{{now}}` is the time it was posted; a placeholder that cannot be filled then keeps it
  waiting with that error. `"queue"` fills them when it is queued.
- **A write the tracker refuses when it is sent** is dropped and said once (with a `create`,
  every write to the item it would have made).
- Refreshes waiting for one item are one refresh.
- **A write that may have been posted** is kept, marked, and never sent again by itself:

  ```text
  lt: MAY HAVE BEEN POSTED: comment on #1: ... (gh issue comment: may have been posted: look before you retry). It is kept as 1 and not sent again by itself: look at the tracker (`lt issue view 1 --live`); if it is not there, `lt issue pending --resend 1`; if it is, `lt issue pending --drop 1`.
  ```

  Look first: `lt issue view N --live`. If it is there, `lt issue pending --drop N`, or for a
  `create`, `lt issue pending --made N KEY` with the key it was made as: it is then kept as
  sent, and the writes queued for its local key go to KEY (`--drop` would take them with it).
  If it is not there, `lt issue pending --resend N`. Later writes to the same item wait behind
  it.
- What is sent leaves the store at once, so a sender killed between two writes sends nothing
  twice; and each write is marked in the store before it is sent, so a sender killed while
  the tracker has it (before its answer came) leaves it held as one that may have been
  posted, never sent again by itself.
