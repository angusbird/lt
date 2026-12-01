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

**What it is for is kept in the record too.** Each run line a held run makes keeps its number,
window, how long it was held and what it is for (`--for`), redacted as it is printed, as a
run's `--note` is kept. The record is meant to be committed and shared, so write in `--for`
nothing you would not share.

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
- `lt queue cancel N [--by NAME]`: taken out before it runs; it stays listed by `show`. A run
  being started (claimed, waiting its turn in the queue) or running is not cancelled: `cancel`
  says so and names the process whose stopping stops it.
- In a text `lt stamp` fills, `{{queue start #3}}` and `{{queue end #3}}` are when it would
  start and end if its window opens on time ([placeholders](../placeholders.md)). Each fails,
  naming why, where it cannot be said: the run is not held, its window is no longer set, it or
  a run before it has no estimate, the plan leaves it for the next opening, or held runs are
  turned off.

## Draining a window

`lt queue drain [--window W]` starts a window's held runs, if the window is open: in the order
they were held, `at_once` at a time, each as `lt run --queue` starts one (timed, kept in the
record, waiting its turn in the queue). Outside the window it says when the window opens and
starts nothing. It says each run as it starts and ends, exits 1 where one failed, and reads
the list again before each start, so a run held or cancelled meanwhile is seen. Nothing starts
a drain by itself yet: a person, or an agent, runs it inside the window.

A window's `at_once` is the most the drain starts together; the queue's classes still decide how
many actually run at once, so a held run may wait in the queue as any run does.

- **One drain a window.** A second drain of the same window refuses, naming the first; a drain
  of another window, or of another checkout, goes. A drain of every window passes over one
  another drain holds, and says so.
- **One starter a run.** Whoever starts a held run first claims it (`held/N/claim.json`), under
  the held runs' lock, which `cancel` takes too: a run cancelled first is never started, and
  one claimed first is not cancelled. Any other starter is refused, naming who holds it; a drain
  whose run another claimed meanwhile says it was not started there, and counts no failure.
  `lt run --held-run N` starts one held run at once, window or not (it refuses where held runs
  are turned off); its history says it was started by hand.
- **Its history says what came of it:** `running` just before its command starts, `group` (its
  process group) as it starts, `ended` with its exit; or `left` with why it did not run.
- **A run that leaves the queue unrun** (taken out by `lt queue leave`, or given up waiting
  there under `then = "fail"`) has not ended: `left`, with that reason, and still held. A drain
  of the same opening does not start it again; the next opening's does.
- **Past `until`** nothing is started, and a run whose turn in the queue comes after `until`
  leaves it unrun: `until` holds for the command however long it waited. Each run left is said,
  kept held for the next opening, and its leaving is kept once in the record (`left`, why
  `until`), by the drain that reached `until` as by one called after.
- **Its directory** is judged before anything starts, links followed, and again once it has
  been entered: one that now leads outside the checkout (a link a pull made) or is gone is never
  run there and does not stay held (`left`, why `outside` or `gone`); hold it again from where it
  should run. The run reads the checkout's configuration, never one found in its directory.
- **A start that fails** after its claim and before its command (the configuration it was held
  under unreadable, say) says why in the run's history (`left`, why `failed`); the run stays held.
- **A starter that died.** A run claimed on this host whose starter is gone is held again where
  its command never started, so the next drain runs it once. Where its command had started, it
  is left alone while the command's process group still runs, then ended as lost, once, and
  never started again: it may have run. One claimed on another host (your state on a shared
  home) is left alone, and said so; if its starter there died, `cancel` on that host clears it.
- **Its output** is kept in `held/N/log` (`lt queue log N`). A run started by hand writes its
  output where it was started; `log` says when it was started and by which process.
- **A later lt's runs** (a later version of `run.json`'s format, or an event this lt does not
  know) are never started; the drain names them. `lt queue cancel N --force` sets such a run
  aside, so it no longer counts as held.

**What a drain trusts.** Between a hold and its drain the project's files can change (a pull).
At drain time lt reads from the project what any use of it reads, its configuration and its
shims' definitions, each under the allow rule, and nothing else: the command, its directory and
its environment are what was held, from your own state. A project file that you allowed and
that has changed since is no agreement: the drain refuses, naming it, and the runs stay held
until you have read it and run `lt allow`. A drain under another `LINEAR_TIME_CONFIG` than the
runs were held under is refused too.

**A drain reads a window only from your own levels and from files you allowed.** A window only
makes runs wait, so a project's file (its own, or a directory's) may set one at once; but a
drain starts runs by it, so a window that such a file sets or changes, never allowed, starts
nothing: the drain refuses it, naming the file and `lt allow`. `hold` and `held` read it all
the same, and say that a drain will refuse it, and why.

## Where they are kept

In your own state for the checkout, never in the project ([what lt keeps](../kept.md)):
`held/N/run.json`, what the run is, written once; `held/N/events.jsonl`, one line each time
its state changes; `held/N/claim.json`, who started it, and `held/N/claims/`, the claims of
starts that did not reach the command; `held/N/log`, its output as a drain kept it; and
`held/config.json`, the configuration they were held under. A held run of
another checkout, or of another clone of the same repository, is never seen.

`[queue.held] enabled = false` turns holding off: `hold`, `held`, `drain` and `lt run
--held-run` refuse, and no stamp says when a run would start. `show` and `cancel` still work, so what is held can be cleared. A
project's file that turns it back on where yours turned it off waits for `lt allow`, as does
one that changes a window your own file set; a window of its own applies at once, but a drain
starts nothing by it until the file is allowed.

**A later lt's runs are left alone.** A held run written by a later lt in a later version of `run.json`'s format, or one
whose history holds an event this lt does not know (a later lt's `started`), is listed by
`held` and shown by `show`, and never planned, cancelled or stamped by this one. A directory
with no `run.json` (its writer stopped half way) is named by `held` and passed over.
`lt state remove` asks for `--force` where a state holds runs not yet started, and says how
many.
