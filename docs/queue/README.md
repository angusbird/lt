# Runs that wait their turn

Part of [linear-time](../../README.md)'s documentation.

In this part, beside this page (asking for a turn, what the record keeps, a shim's turn):

- [Groups, tiers and what a waiter says](groups.md)
- [`auto`: starting beside a full class](auto.md)
- [Runs held for later, and their windows](held.md)


Several agents on one machine start builds and test runs without knowing of each other. Two
heavy runs at once take longer than one after the other, tests that keep time fail under
load, and a disk fills. `lt` already knows what is running (every timed run writes a line as
it starts) and how long each should take, so it can do the looking and the waiting a person
would. There is no daemon: each run that waits holds a small ticket file in a queue
directory in your state (`~/.local/state/linear-time/queue/`), looks every few seconds, and
starts when its turn comes. A waiter holds nothing while it waits, and a ticket whose process
is gone is passed over, so nothing dead can hold the queue.

**Asking for it.** On one run, with a flag; or with nothing typed, by rule:

```sh
lt run ci --queue -- make ci           # wait in whatever class matches
lt run ci --queue=heavy -- make ci     # wait in the class heavy
lt run ci --no-queue -- make ci        # never wait, whatever the rules say
```

```toml
[queue]
enabled = true                  # runs are classed and waited by the classes below

[queue.classes.heavy]
kinds = ["ci"]                  # by kind,
calls = ["cargo test"]          # by the call's first words,
when = { expected_over = "3 min" }   # or by how long it is expected to take
at_once = 1                     # so many of the class at a time
load_under = 1.0                # wait while the machine's load is 1.0 per core or more
free_disk = { path = ".", at_least = "15 GB" }

[queue.classes.light]
when = { expected_under = "3 min" }
at_once = 4
beside = { heavy = { env = { CARGO_BUILD_JOBS = "2" } } }   # may run beside a heavy one, with this set
```

A run's class is the first (in order of the classes' names) whose `kinds` or `calls` match,
else the first whose `when` holds for its estimate; a run with no estimate yet is of the
class `unknown` if you define one, else not queued, so its first run is kept and the next
has an estimate. A run asked to queue (`--queue`) that no class matches waits in a class
`default` of its own, with no limits but the queue's order. A class with
`beside` runs only beside the classes it names; one without runs beside anything. No run
overtakes an earlier waiter it may not run beside, so light runs never starve a heavy one.

**Whose classes.** Classes set in your own file apply at once. Classes set in a project's
file (the project's own or a directory's) apply only once you have allowed it (`lt allow`):
until then each of their keys is held back, `lt config` and `lt doctor` say so, `lt queue` says
it in one line, and the first run that queues says it once on standard error for each file and
content (not with `--quiet`, nor from a shim whose `say` is `none`), naming the file. A class
of yours whose `beside` names such a class runs as before, that entry passed over meanwhile. A
class says which runs wait together and how many go at once, so a file you have not read sets
none ([what waits for `lt allow`](../trust.md)).

**At the background's priority.** A class's `background = true` (or a shim's, or `lt run
--background`; `--no-background` over either) starts its runs in the platform's low class, so
they yield to whatever a person or a session is doing: macOS's background class (lowest
priority, throttled disk and network, as `taskpolicy -b` sets), or nice 19 with idle disk I/O
on Linux (as `nice -n 19 ionice -c 3`). What the command starts inherits it; `lt` itself does
not change. Such a run takes longer, so its history is its own: the record marks it
(`"background": true`), its estimate is from the background runs of its call (from the usual
ones where there are none, scaled where both have been run, and `--explain` says which), and
`lt stats` shows them apart. The load it makes (its call's processor time over the machine's
cores, from the record) is not held against a usual run's `load_under`, which it yields to, and
`lt queue` says how much of the load is taken as theirs. Lowering a priority grants nothing: a
shim's `background` from a file not yet allowed applies at once (a class's waits with the rest
of its class, as every class of such a file does); nothing in `lt` raises a priority. `lt doctor` says whether
this platform can.

The other keys of `[queue]`: `poll` (5 s), `max_wait` (2 h), `then` (`run`, or `fail`: when
`max_wait` has passed, run anyway, or give up with exit status 75, which means "try again
later"; a run its class defers to a window exits 77, [held for it](held.md#deferred-by-its-class)), `say` (`none`, `start`, `changes`, `every 10 min`: what a waiter tells you on
standard error) and `age_step` ([Groups, tiers and what a waiter says](groups.md)).

**What the record keeps of it.** A run that queued keeps, on its line in the record and on its
start line, the class it ran in (`class`), its group and tier where it had them (`group`,
`tier`), and the minutes it waited for its turn (`wait_minutes`), a run that went at once
`0`. One that ran at `max_wait` with `then = "run"` keeps its class and its wait too. A run
that never queued keeps none of them.

**On a shim.** Each flag of `lt run` that says how it waits (`--queue`, `--no-queue`,
`--exclusive`, `--max-wait`, `--then`) is also a flag of `lt shims add`, and a key of the
shim's definition: `queue` (a class's name, `true` for whatever matches, `false` never, or
`"auto"`), `exclusive`, `max_wait`, `then`; with `--priority` (`priority`), a shim's alone.
Whether it runs at the background's priority, and whether its class may hold it for later, are
`--background` and `--no-defer` ([shims](../shims.md)). One shim or several at once:

```sh
lt shims add cargo --only build,test --queue=heavy --max-wait "1 h"
lt shims add npm pytest --queue --group agents      # several, the same flags
lt shims add git --no-queue                          # never waits
```

`lt shims status` shows each shim's queueing and the file it was set in. With `only` and `skip`, a shim can queue `cargo test` and let `cargo --version`
through. A flag beats the shim's key, which beats its group's, which beats a class's match.
