# Waiting on a run: `lt await`

Part of [linear-time](../README.md)'s documentation.

`lt await` sleeps until a run ends, reaches its estimate, or starts, and says why it woke in one
line and by its exit status. Sleep on it in place of polling `lt queue` or guessing a `sleep`:

```sh
lt run ci --queue -- make ci &     # its first line ends (run 3cd55dd297c8)
lt await                           # the last run started here
lt await ci                        # the run of kind ci going or waiting here
lt await 3cd5 --until ended        # by id, only at its real end
```

It starts nothing, stops nothing and writes nothing. It reads what lt keeps already, so a run
started through `lt` by any session, shim or project of yours is found the same way.

## Naming a run

- **Its id**, or any beginning of it of 4 characters or more that begins no other run's.
  `lt run`'s first line ends `(run ID)` (its waiting line, where it waits its turn), `lt queue`
  shows `run ID` beside each run, `lt queue --json` has it as `run`, and the record and the start
  lines keep it as `id`. A run of another checkout of yours is found by its id, never by its kind.
- **A kind:** the run of that kind going or waiting its turn in this checkout, the latest begun
  where there are several. A name that is both a kind known here and the beginning of a run's
  id is never guessed at: it is refused (exit 2), naming both, and `--kind K` or `--id I` says
  which it is. A kind with none going or waiting is not found (exit 2), even where
  one ended lately: the line names that run's id, to await it by id if it is the one meant.
- **Nothing**, or `--last`: the last run started or queued from this checkout, whatever its
  state. If it has ended, `lt await` wakes at once and says so.
- **`#N`**, a run held for later ([held runs](queue/held.md)): waited on through its window in
  every mode. Held, its expected end is its window's plan's (where the runs before it have
  estimates); once its window's drain starts it, it is waited on as any run going, and its line
  names the run it started as (`ended: #7 ci (run 3cd55dd297c8) took 12 min, exit 0`). One
  cancelled, left for good or set aside will not run: 77. A run stopped while it ran (`lt queue
  cancel N --running`) is going until its attempt is over, as `lt queue retry` judges it (its
  starter's end written, or its starter and its command's group gone), then said stopped: `0`
  (`1` under `--status`). One stopped while it was being started, before its command, is
  answered at once, the same way (`stopped: #3 ci (by ana)`).
- **`--window W`**, in place of a run: `--until started` wakes when the window opens (at once
  where it is open, or one of its runs is going); `ended` when nothing of it is held or going,
  or, with 77, when the opening it was seen open in has passed its `until` with runs of it
  still held, unrun (they stay held for the next opening, and how many is said); `estimate` at its plan's end as well, where every
  run held for it has an estimate (`--past` a share of the plan's length). `--max` bounds it as
  any wait: a window that opens at night is past a 4-hour `--max` by day. A window that can
  never open (held runs turned off here, or a window of no day) is refused at once, exit 2.

**A run its class deferred** ([deferred by its class](queue/held.md#deferred-by-its-class)),
named by its id, its kind or as the last, will not run now: 77 at once, whatever `--until`
asks, its line naming the number it is held as and its window (`never ran: ci (3cd55dd297c8)
deferred to the window night as #7 (lt await #7 waits through the window)`). It waits through
the window only when named by its number. The deferral keeps the run's id for this, and once
its window has started the held run, the id follows it as `#N` does (`ended: #7 ci (run
4a70…; deferred as 3cd55dd297c8) took 12 min, exit 0`).

A run started by a shim whose `say` is `none` prints no first line: it is found by its kind or
as the last. A run of an `lt` before 1.1 is found once it has started (by its start line); while
it waits its turn its ticket keeps no id, and it is not found.

## When it wakes

`--until` chooses:

- `estimate` (the default): at the run's expected end, or as soon as it ends where that comes
  first. A run going is expected to end at its start plus the estimate it started with; a run
  still waiting its turn, when the queue expects it to start plus its estimate (read again as
  the queue moves). Still going then, it wakes saying so, with a fresh word on what is left:
  from the newest runs of its kind on this machine that ended well, those that took longer than
  it has so far, their middle less the time it has taken (`about 3 min left, by 5 of its 12 runs
  that took longer`); where none took as long, it says so and gives no number. A run with no
  estimate is waited on to its end, bounded by `--max`.
- `ended`: only at the run's real end.
- `started`: when it leaves the queue and starts (at once for a run already going; a run that
  has started and ended since is said as started, with its end).

`--max DUR` is the longest any wait lasts, whatever the mode (`[await] max`; built in 4 hours).
`--past DUR` (or a share of the estimate, `--past 20%`) is how far past the estimate `estimate`
goes on before waking (`[await] past`; built in none). A duration is a number and a unit:
`30s`, `10 min`, `2 h`.

**Several runs:** `--any` (the default) wakes at the first to end (or, in `estimate`, the first
past its estimate), naming it. `--all` wakes when each has ended, or when each still going is
past its estimate, or at `--max`, and says each. A name among several that is not found is exit
2 at once, and nothing is waited.

## What it says

One line on standard output (one a run with `--all`, or where `--max` passed):

```text
ended: ci (3cd55dd297c8) took 12 min, exit 0
still going: ci (3cd55dd297c8) 14 min in, expected 12 min; about 3 min left, by 5 of its 12 runs that took longer
the wait's maximum passed: ci (3cd55dd297c8) 4 h 00 min in, still going (expected 12 min)
never ran: ci (3cd55dd297c8) left the queue (leave)
started: ci (3cd55dd297c8) at 10:02
lost: ci (3cd55dd297c8) its lt is gone and nothing of its end was kept (started 10:02)
not found: no run "ci" going or waiting here; its last here, 3cd55dd297c8, ended 09:40 (lt await 3cd55dd297c8 to read it)
```

`--json` prints one object: `why` (`ended`, `lost`, `never ran`, `started`, `still going`,
`max`), `exit`, and `runs` (for `--window`: `window`, and how many of its runs are `going`,
`held` and `ended`), each with its `id`, `kind`, `state` (`waiting`, `going`, `ended`,
`lost`, `left`), its own `why`, `exit`, `started`, `ended`, `took` (minutes), `estimate`
(minutes) and `left` (the fresh minutes left, or null).

## Its exit

| Exit | Why it woke |
| --- | --- |
| `0` | the run ended, whatever its own exit (in the line and the JSON); or it started, under `--until started`; or it was lost; or, held, it was stopped |
| `75` | the estimate (and `--past`) passed and it is still going, or still waiting its turn |
| `124` | `--max` passed |
| `77` | it will not run: it left the queue unrun (`lt queue leave`, or `max_wait` with `then = "fail"`), its class deferred it to a window (named by its id, kind or as the last), or, held, it was cancelled, left for good or set aside; or a window's opening closed with its runs still held, unrun |
| `2` | not found, a beginning of an id that begins two runs, or words that cannot be read |

`--status` passes the run's own exit through where it ended (`lt await ci --status && deploy`),
and gives `1` for a run lost or one whose exit was not kept. The other rows are as above, so a
run's own exit of 2, 75, 77 or 124 (`make` exits 2) is then not told from `lt await`'s own
reasons: which is why it is not the default, and why the line and the JSON give the run's exit
apart.

A run is **lost** where its `lt` is gone, nothing of its end was kept and nothing of its command
still runs (an `lt` killed outright, a machine stopped). A run whose `lt` was killed while its
command's processes still run is still going, and is waited on until they end.

## How it waits, with no daemon

It checks the processes it waits on (each run's `lt`, known by its process number and when that
process started, so a number taken again by another process is not mistaken for it) every half
second, and reads what is kept again every 2 seconds for the first minute, then less often, to
every 30 seconds, and at once when one of those processes is gone. An `lt` keeps a run's end
before it exits, so an end is seen within about half a second.

What it reads: the queue's tickets (a run waiting), the start lines in your state (a run going,
and its end beside its start), and, for a run of an `lt` that kept no end there, this
checkout's record ([what is kept](kept.md)). A run of another machine is found only once its
end is in the record. A run of another checkout started by an `lt` before 1.1 keeps no end
beside its start, and that checkout's record is not read: once it ends it is said lost.
