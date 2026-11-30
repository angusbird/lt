# How `lt` talks to the tracker

Part of [linear-time](../../README.md)'s documentation, under [issues and pull requests](README.md).


Every call to a tracker is paced and, where it fails for a reason that may pass, tried
again. The baseline is `[issues.requests]`; a tracker's own `[trackers.NAME.requests]`
overrides it key by key:

```toml
[issues.requests]
batch = 50                # items asked for in one call, where the tracker can
at_once = 1               # calls in flight together
min_interval = "250 ms"   # between calls, kept across processes
retry = { times = 3, first = "2 s", factor = 2.0, at_most = "1 min" }
on_limit = "wait"         # wait | queue | fail, when the tracker says to slow down
max_wait = "10 min"       # the longest any one call is held up, all told
writes = "send"           # send | queue: a write the tracker cannot take now fails, or waits
stamp_at = "send"         # send | queue: when a waiting write's placeholders are filled
flush = "now"             # now | "after N" | "every 10 min": when waiting refreshes go
pending = "applied"       # applied | marked | hidden: what reads show of waiting writes
```

Each adapter says what it can take at most, and a setting past that is clamped: GitHub's
batch at 50 and 4 calls at once, the files adapter's at 1 and 1. `lt config` says which
setting was clamped and to what. The pace is kept with no daemon: a lock file a slot, and
the last call's time in the copy's directory, so separate `lt` processes keep it together.

**What kind of failure it was** is each adapter's to say. For GitHub, `gh`'s error text is
read: a rate limit or abuse detection is a word to slow down; the host not found, the
connection refused or no network failed **before anything was sent**; a server error (5xx), a
timeout, a reset or a lost answer **may have reached GitHub**; anything else (not found,
refused, permission) is lasting and never retried or queued. For the files adapter, its
directory gone while the copy knows its items (a drive not mounted) failed before anything
was written.

A read is tried again after any failure that may pass. **A write (a comment, a new issue, an
edit, a label, a close) is tried again only where nothing was sent**, or the tracker asked
for fewer calls: GitHub can make a comment and then answer 502, and sending it again would
post it twice. Where a write may have been made, `lt` says so, `may have been posted: look
before you retry`, and either fails (`writes = "send"`) or keeps it marked (`writes =
"queue"`). A new issue whose answer was lost is first looked for by its title.

**Trust:** a project's or directory's file may slow the cache at once; asking for more at a
time or more often than a farther level does (a larger `batch`, `at_once` or `retry.times`,
a shorter `min_interval`) waits for `lt allow`.
