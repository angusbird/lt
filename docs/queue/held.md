# Runs held for later

Part of [linear-time](../../README.md)'s documentation, beside [the queue](README.md).

Some runs nothing waits on: a full suite before a release, a build from nothing, a benchmark
that wants the machine to itself. `lt queue hold` hands such a run over to be started later,
inside a window: with what it is for and who asked, so whoever reads it later knows why it
was made. Since lt 1.1.

```toml
[queue.windows.night]
from = "00:05"      # in the project's zone
until = "08:30"     # nothing is started after this
end_by = "09:00"    # when it should all be done: the plan warns where it would not be
```

```sh
lt queue hold --for "main's full suite before the release" --asker ana ci -- cargo test --workspace
```

```text
held #3 for the window night: ci
the window night: opens 2031-03-05 00:05, starts nothing after 2031-03-05 08:30, should be done by 2031-03-05 09:00
  #1 bench for "the benchmarks": about 1 h 00 min (55 min to 1 h 10 min, from 8 runs of `bench`); 2031-03-05 00:05 to 2031-03-05 01:05
  #3 ci for "main's full suite before the release", asked by ana: about 42 min (35 to 49 min, from 12 runs of `ci`); 2031-03-05 01:05 to 2031-03-05 01:47
  all of it: 2031-03-05 00:05 to about 2031-03-05 01:47 (2031-03-05 02:09 at the slow end)
```

A held run is kept with the working directory it was held from (inside the project), its
kind, its command, the group it is in (`LINEAR_TIME_GROUP`, or `[queue] group`) and when it
was held. Where only one window is set, `--window` may be left out. Its number is said first,
before the plan is made, so a failure after it leaves no doubt that it is held.

**What it runs with.** Whatever starts it later has an environment of its own, so a held run
keeps what it needs from the moment it was held: `PATH` (run with this checkout's shims first),
`LINEAR_TIME_CONFIG` where it was set, its group, and each variable `[queue.held] env` names,
as it was or as unset. Those values are written to disk as they are, readable by you alone:
name no variable that holds a secret. `lt queue show` lists them by name, never by value, and
`--json` the same (each `kept` or `unset`). Of lt's own variables a held run keeps
`LINEAR_TIME_CONFIG` and `LINEAR_TIME_GROUP` and no other, and they are not named in `env`:
it is timed on the machine, and its times written in the zone, of whatever starts it.
Naming `XDG_CONFIG_HOME` or `XDG_STATE_HOME` makes the run's own `lt` (its shims) read
another configuration, or keep its state elsewhere.

A project's file that names `env` waits for `lt allow`, as every key that writes to disk
does ([trust](../trust.md)); until then `lt queue hold` says, each time, that nothing it names
was kept. The names themselves are checked wherever the file is read, allowed or not.

**One configuration a checkout.** The windows that start a checkout's held runs are those of
the configuration they were held under (`LINEAR_TIME_CONFIG`'s value, or none), recorded
beside them when the first is held, as an absolute path (so `linear-time.toml` and the full path
to it agree). A hold under another is refused, naming both, while any
run is still held there. A hold checks this and makes its run under one lock, so of two holds
at once under two configurations exactly one is taken.

**Its command is kept as it was given,** words like a token on the command line included, in a
file readable by you alone: it must be whole to be run. So pass no secret in the command
either (an argument the shell expanded from one, `-H "token: $T"`, is kept as expanded). What lt prints of it (`show`, `held`,
`--json`), and of what it is for and who asked, is redacted as the record of runs is
(`[timer.log.redact]`).

## The plan

`lt queue held` prints each window's plan: its held runs in the order they were held, `at_once`
at a time, each with its estimate and when it would start and end if the window opens on time
(from now, where it is open already). Under them, the whole, and warnings:

- a run that would start after `until` (it would be left for the next opening);
- the runs ending after `end_by`, at their estimates or only at the slow end of their ranges;
- a run with no estimate (no run of its kind, or of a call like it): the times after it are a
  floor;
- a run whose estimate is drawn from **a wider family**, not from runs of its own kind. Its
  line says so (``from the wider family `cargo`, not this kind's own``), and the warning counts
  it, since a new kind of run can take far longer than its family;
- two windows that overlap and both hold runs: **each window is planned on its own,** as if it
  had the machine alone, so the times of each are as if the other were not there.

The plan is made from the estimates alone. A held run is started through the queue when its
turn comes, as `lt run --queue` starts one, so it may also wait there on what else is running
then; no plan made now can see that.

## One held run

- `lt queue show N` (`3` or `#3`): what it runs and where, what for, who asked, and each change
  of its state with its time and who made it. `--json` for all of it.
- `lt queue cancel N [--by NAME]`: taken out before it runs; it stays listed by `show`.
- In a text `lt stamp` fills, `{{queue start #3}}` and `{{queue end #3}}` are when it would
  start and end if its window opens on time ([placeholders](../placeholders.md)). Each fails,
  naming why, where it cannot be said: the run is not held, its window is no longer set, it or
  a run before it has no estimate, the plan leaves it for the next opening, or held runs are
  turned off.

## Where they are kept

In your own state for the checkout, never in the project ([what lt keeps](../kept.md)):
`held/N/run.json`, what the run is, written once; and `held/N/events.jsonl`, one line each time
its state changes; and `held/config.json`, the configuration they were held under. A held run of
another checkout, or of another clone of the same repository, is never seen.

`[queue.held] enabled = false` turns holding off: `hold` and `held` refuse, and no stamp says
when a run would start. `show` and `cancel` still work, so what is held can be cleared. A
project's file that turns it back on where yours turned it off waits for `lt allow`, as does
one that changes a window your own file set; a window of its own applies at once.

**A later lt's runs are left alone.** A held run written by a later lt in a later version of `run.json`'s format, or one
whose history holds an event this lt does not know (a later lt's `started`), is listed by
`held` and shown by `show`, and never planned, cancelled or stamped by this one. A directory
with no `run.json` (its writer stopped half way) is named by `held` and passed over.
`lt state remove` asks for `--force` where a state holds runs not yet started, and says how
many.
