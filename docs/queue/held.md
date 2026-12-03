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

**Notes** (`--notes FILE`) are a document of your own for whoever starts or reads the run later:
the file is copied whole into the held run (`notes.md`, readable by you alone; UTF-8 text, at
most 256 KiB), and cannot be changed after: cancel and hold again. A retry keeps them. `lt queue
notes N` prints them whole; `lt queue show N` says only that they are kept and their length in
lines. Both compare them with their SHA-256: notes changed since they were held are still
printed, and said to have changed; notes gone are said gone. They are **never redacted**, unlike what the run is for: they are shown
only to someone who asks for that run's notes. What goes out of them is their SHA-256
(`notes_sha` on the run's lines in the record, and in `show --json`), never their text.

A project may ask for notes, and for their shape, under `[queue.held]`
([configuration](../configuration.md)): `notes = "required"` (or `"none"`, which refuses
`--notes`), `notes_headings` (headings the notes must hold, each as a line `# TEXT` or `## TEXT`
with text under it), and `notes_template` (a file inside the project that `lt queue notes
--template` prints; read as notes are, at most 256 KiB of UTF-8). A line inside a fenced code
block is no heading, in the notes or the template. A hold refuses, naming what is missing: a heading asked for and absent, one
with nothing under it, or a section of the template left as the template has it. lt reads no
meaning into the text beyond that. A project's file not yet allowed may ask for notes where your
own levels ask nothing; where it would change what they ask, it waits for `lt allow`
([trust](../trust.md)).

## Deferred by its class

A class may hold its runs for a window by itself: `defer = "night"` under
`[queue.classes.NAME]` ([configuration](../configuration.md)) names a window that is set. A run
of that class started outside the window, by `lt run` or a shim, is not run: it is held for the
window as `lt queue hold` would hold it, and lt says so in one line on standard error (whatever
`--quiet` or the shim's `say` says), with its number and when the window opens:

```text
lt: not run now: the class heavy defers it to the window night, which opens 2031-03-05 00:05 UTC (in 14 h 05 min); held as #4 (`lt queue show 4`; `lt run --now` runs it at once)
```

It exits **77**, never 0: nothing ran, and a script or a tool must not read success. Not 75
either: the run is not to be tried again by its caller (it would be deferred again), it will be
started by the window's drain; a harness should take it as skipped. Inside the
window it runs at once, through the queue, as any run of its class. `lt run --now` runs it at
once whatever the class says, and a shim defined with `defer = false` (`lt shims add NAME
--no-defer`) never defers its calls. `lt config --for -- CMD` says, under its class, whether
`defer` would hold it now, and why not where it would not.

A run is deferred only where it is classed: where it waits its turn in the queue (the queue on,
or `--queue`), never inside a timed run (a run nested in another is never classed), and never as
a held run's own start: the command a drain or `lt run --held-run N` starts, and whatever it
runs through a shim, runs. With `[queue.held] enabled = false`, `defer` is not applied, and that
is said once.

**Only where every file that applies is allowed.** A run is deferred only where every
linear-time file that applies to it (the project's `linear-time.toml` and the shims file beside
it, and each directory's between) is allowed, or there is none. Otherwise `defer` is not
applied: the run goes now, with one line naming the file and `lt allow`, and `lt config --for`
says the same. A file not allowed could otherwise move a run of yours into your deferring class
in many ways (a shim's kind or queue, timing turned on, the queue turned on, a pattern that
redacts a kind, the zone the window is read in, the record an estimate reads), and a run moved
from now to a window starts there unattended. Allowing a project trusts its record too: the runs it
commits to `.linear-time/runs/`, later ones included, are what estimates are made from, so runs
it commits after you allowed it can move one of yours into a class that defers by expected
length (`when`), with no new `lt allow`.

The held run keeps what a hold keeps (its directory, `PATH`, the variables `[queue.held] env`
names, the configuration), with its group, its `--units` and `--note`, and the class it named
(`--queue=CLASS`, its shim's or its group's), in which it starts later as it would have now; its
other queue flags are not kept, as a hold's are not. What it is for is `--for TEXT` on `lt run`,
else `deferred: the class NAME`; `lt queue show N` says it was deferred, by which class and from
`lt run` or which shim. It holds no notes, and `[queue.held] notes = "required"` does not refuse
it. A run with no kind is held with none (`no kind` where lt names one) and is estimated and kept
by its command, as it would have been. Where the hold fails (outside the project, a
variable that is not text, or runs still held under another `LINEAR_TIME_CONFIG`, which the
configuration's record refuses), the command is neither run nor held: it exits 2, naming
`--now`. It is planned, shown, cancelled, drained and retried as any held run.

## The plan

`lt queue held` prints each window's plan: its held runs in the order they were held, `at_once`
at a time, each with its estimate and when it would start and end if the window opens on time
(from now, where it is open already). Where the queue has classes, each line ends with the
class its start would wait in, found as a drain's start finds it: the class it named (a run its
class deferred), else the first whose `kinds`, `calls` or `when` match it (with the estimate its
start will have), else `default`; or why it would not wait (its group exempt, say). Its group is
the run's own, else the configuration's `[queue] group`, never your `LINEAR_TIME_GROUP`, which
its start does not have. `--json` gives each row's `class` and `class_why`, only where the queue
has classes. A plan read under another configuration than the runs were held under says so:
their starts read that one. Under them, the whole, and warnings:

- a run that would start after `until` (it would be left for the next opening);
- the runs ending after `end_by`, at their estimates or only at the slow end of their ranges;
- a run with no estimate (no run of its kind, or of a call like it): the times after it are a
  floor;
- a run whose estimate would rest on **one other call alone** (its call's family holds runs of
  a single call, not its own): it is not planned by, and the run has no estimate, its line saying
  which call (``no estimate: the only runs like it are of one other call, `wrap --raw` (1
  run)``). A wrapper's quick run would otherwise lend its seconds to a step of hours. Its very
  call's runs under other kinds are taken, since the same command is the best evidence short of
  the kind's own; a family of one call is another command that shares a first word;
- a run whose estimate is **borrowed** ([estimates](../estimates.md)), from its call's runs
  under other kinds or from a family of calls, not from runs of its own kind. Its line says so
  (``borrowed: from 40 similar calls (`cargo`), none of `nightly`'s own``), and the warning
  counts it, since a new kind of run can take far longer than those it borrows from;
- a run that names a class (one its class deferred) that is no longer set: it would queue as a
  class of its own, one at a time;
- a run that would wait in the class `default` while the queue has other classes (none of them
  named `default`): no class's
  `kinds`, `calls` or `when` matches it, so it takes no class's limits and waits by the queue's
  order alone ([the queue](README.md)), not with others of its sort. Add its kind or
  call to a class where it should wait with others of its sort;
- two windows that overlap and both hold runs: **each window is planned on its own,** as if it
  had the machine alone, so the times of each are as if the other were not there.

Each run is estimated as its start will estimate it, by its kind and its command, and from
the background's runs where the class it would wait in runs it at the background's priority
(`background = true`), so the plan's figure is the one its start keeps and `mine` and
`summary` compare with (marked `(borrowed)` there where it was). The plan is
made from the estimates alone. A held run is started through the queue when its
turn comes, as `lt run --queue` starts one, so it may also wait there on what else is running
then; no plan made now can see that.

## One held run

- `lt queue show N` (`3` or `#3`): what it runs and where, what for, who asked, and each change
  of its state with its time and who made it. `--json` for all of it.
- `lt queue cancel N [--by NAME]`: taken out before its command starts; it stays listed by
  `show`. A run being started (claimed by a drain or `lt run --held-run`, its starter waiting
  its turn in the queue) is cancelled too: its starter is taken out of the queue at once and
  leaves without starting the command (it exits 79, as a run taken out of the queue does), and
  `cancel` says once it has left. A run whose command has started is not cancelled: `cancel`
  says so and names `cancel N --running`.
- `lt queue cancel N --running [--by NAME]` on a run being started: its attempt is stopped
  before its command, `stopped` with who asked, and its starter taken out of the queue; nothing
  ran, so nothing is signalled. It is over as any stopped run is: `retry` holds it again (and
  counts toward `max_retries`), once its starter has left (`retry` refuses while it lives:
  the attempt is still stopping), `mine --unseen` shows it, and its hook runs with `stopped`
  and no exit. A starter never starts an attempt that was stopped, or a run that was
  cancelled, while it waited, whatever came after.
- **Upgrade lt with no drain going.** A starter of an lt before 1.1.1 does not read a cancel or
  a stop of a run being started: taken out of the queue, it writes its own `left`, which that lt
  reads as held again. So `cancel` and `cancel --running` wait for the starter to leave (ten
  seconds and one look of the queue's `poll` at most), read the history again, and write their
  line again after such a `left`, so the last word any version reads is theirs; `--running`
  then runs the hook, which that starter does not. Where that starter's turn had come and it
  started the command, `cancel` says so and exits 1, naming `cancel N --running`, and its
  `cancelled` is history: the run is read as running, by every lt. `cancel N --running` stops
  it as it stops a running run.
- `lt queue cancel N --running [--by NAME]`: a held run that is going stopped, as a stop of
  `lt run` stops one. Its starter is sent TERM and passes it on: to the command's own process
  group where the run has one (a drain's run, or one started by hand in the background), or to
  the command alone (one started by hand in a terminal's foreground); once the command has
  ended, the starter sweeps what is left of its group (TERM, then KILL after `[timer]
  stop_grace`). Where the starter has not exited `stop_grace` and ten seconds later, or is gone
  while the group still runs, `cancel` stops the group itself (TERM, then KILL), but only a
  group provably the run's: the one its current attempt recorded, there, its leader started
  when it was recorded. Then it looks, and says the run stopped only where neither its starter
  nor that group still runs; else it says what still runs and exits 1, and `lt doctor` names
  what is left. Its history keeps `stopped` with who asked, which the `ended` its starter
  writes after does not undo; a drain says it was stopped, and counts it no failure. A run
  started on another host is not stopped from this one.
- **What each command does, by the run's state.** "Starting" is claimed, its starter waiting
  its turn in the queue or about to, its command not begun. A run claimed on another host is
  never cancelled or stopped from this one: each refuses, naming the host.

  | | held | starting | running |
  | --- | --- | --- | --- |
  | `lt queue cancel N` | cancelled: it will not run | out of the queue, cancelled: it will not run | refused, naming `--running` |
  | `lt queue cancel N --running` | refused, naming `cancel N` | out of the queue, its attempt stopped before its command | stopped: its command's group signalled |
  | `lt queue leave` (its starter's ticket) | nothing to take out | out of the queue, still held: the next opening starts it | not taken out: its turn has come |

  A run whose starter died after its claim, before its command, is shown as held (the next drain
  holds it again); `cancel N` takes it out, and `cancel N --running` stops its attempt as one
  being started, running its hook, since no starter is left to.

- `lt queue retry N [--by NAME]`: a run that ended (or was stopped) held again for its window's
  next drain, its claim set aside and kept (`held/N/claims/K.json`), `retried` in its history.
  At most `[queue.held] max_retries` times (1 unless set, 0 to 10; a larger value from a file
  not allowed waits for `lt allow`); past it, it is refused and nothing is written. It is
  refused, writing nothing, while the last attempt is not over: its starter, or the group its
  command ran in, still runs (a stop still going), or its claim is another host's and that
  host's starter has not written its end. A run ended on another machine is retried on its
  `ended` alone, and `retry` says so: whether processes it started still live there cannot be
  seen from here. Retrying is holding again, checked as `hold` is:
  refused where its window is no longer set, where held runs are turned off, or under another
  configuration than the runs still held were held under; a window a file not allowed sets is
  said. A run that left for good (its directory gone, or leading outside) is not retried: hold
  it again from where it should run.
- **Each start is an attempt,** numbered from 1: its claim, and every line its starter or a
  `cancel --running` writes (`running`, `group`, `ended`, `left`, `stopped`), carry the number
  (`attempt`), and `retried` the number it closes. A run's state is read from its latest
  attempt: a line of an earlier one that lands late (a stopped starter's `ended` after a retry)
  is history, and never ends the attempt that is going; so is a `stopped` written after its own
  attempt's `ended` (the run ended by itself as it was being stopped, and `cancel` says so).
  An attempt stopped before its command has its `stopped` and no `running`; a run cancelled
  while it was being started has its `cancelled` alone: neither is followed by a `left`.
- `lt queue held --remove-half N`: a half-written run's directory (no `run.json`, older than an
  hour, as `lt doctor` names it) removed by its full path; a whole run, or a younger one, is
  refused.
- `lt doctor`'s `held.windows` says which runs are held for a window (`lt queue drain` inside
  it starts them), when a window passed with runs held and no drain, which runs are half
  written, and which left for good in the last day (after that, `lt queue show` alone); its
  `data.runs` names a run that ended while processes of its command still run (reported, never
  killed).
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
the list again before each start, so a run held or cancelled meanwhile is seen. A person, or
an agent, may run it inside the window; `lt queue drain --wait` runs it for them.

**`lt queue drain --wait`** goes on waiting, one a user (its lock, `drain-wait.lock`, in your
state; a second refuses), and starts each checkout's drain as its window opens: one waiter for
every project. It reads no configuration itself, wherever it is started: neither the
checkout's it is started in nor a file of yours. At each look it asks each checkout
with runs held, by a short `lt queue drain` started in its root under the configuration its
runs were held under, all side by side within 30 seconds (one that says more than 256 KiB is
stopped); where a window is open with runs to start, it starts
`lt queue drain --window W` there, and goes on. One drain a window a checkout an opening, and
another in the same opening only for a run held (or retried) after the last one started. It
sleeps to the next opening, never more than five minutes, and reads everything again on waking,
so a run held, a window added and a checkout new to your state are all seen (a second waiter
ends at once, as a success, naming the first; one started with `--stand-by`, as the printed unit
starts it, instead stands by, asleep, and takes over when the first ends, so a waiter you
started by hand and then ended leaves the unit's going; one whose own `lt` is upgraded or moved under it says so and
ends with a failure, so its unit starts the new one), and a laptop shut
over an opening wakes into it (or past it: nothing is started, and the next opening drains).
What it cannot drain it says once, and goes on: a checkout gone, not mounted or set aside, one
whose configuration no longer reads or whose reader does not answer, one changed since it was
allowed, a window a file not allowed sets. It prints a line as each drain starts; the drains
print theirs. Its children are reaped as they end. Its log, where a login item sends it
(`drain-wait.log` in your state), is cut to its last 256 KiB in place once past 1 MiB. Where
the runs were held with `LINEAR_TIME_CONFIG` naming a file, that file is read in place of the
project's and every directory's, as at any use (your own file still applies): the checkout's
windows are that file's and yours.

**`lt queue drain --print-unit launchd|systemd`** prints a unit that keeps `--wait --stand-by`
going for you (reading no configuration either): launchd's agent (`RunAtLoad`; `KeepAlive` on a failure) or systemd's user service
(`Restart=on-failure`),
running this `lt` by its full path, its words and its drains' appended to `drain-wait.log`. It
carries `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `XDG_DATA_HOME` where they are set, so the waiter
reads the same state, and never `LINEAR_TIME_CONFIG` (each checkout is read under the
configuration its runs were held under); a comment in it says so. Stopping or restarting it stops
no drain or held run that is going: each drain is started in a session of its own, and the unit
says so (launchd's `AbandonProcessGroup`, systemd's `KillMode=process`); `lt queue cancel N
--running` stops one. On Linux, logging out ends them all, as it ends every process of yours,
unless lingering is enabled. It installs nothing: standard error says what it left out, where to save it, and the command that loads it (on Linux,
`loginctl enable-linger` for runs while you are logged out; on macOS, full disk access where a
checkout or your state is on a protected volume). `lt doctor` warns where runs are held and
no waiter is going (a unit installed and not loaded runs none), never taking the waiter's lock.

A window's `at_once` is the most the drain starts together; the queue's classes still decide how
many actually run at once, so a held run may wait in the queue as any run does.

**`keep_awake = true`** in a window keeps the machine from sleeping when idle while one of its
held runs goes (from its command's start to its end, whoever started it, at a terminal or not; a
closed lid still sleeps): on macOS `caffeinate -i -w PID`, on Linux `systemd-inhibit
--what=idle --mode=block` around a shell that waits while that pid lives. Each is found as lt
finds a program of its own: on `PATH`, past lt's shims, and never by a relative entry. The pid
is the run's starter, which lives as long as the run goes, so the keeper ends by itself however
the run ends, a stop or a kill included (on Linux within a second or two). The run's log says
which keeper holds it; or that it is not kept awake and why: another platform, the program not
on `PATH`, or a keeper that refused at once (`systemd-inhibit` commonly does outside an active
session, as for a unit's waiter while you are logged out). What the keeper says goes to
`keeper.log` in the run's directory. A keeper started at a terminal shares the run's
foreground group, so it ends with the terminal's hangup (or a Ctrl-C), as the run does. The run
goes on either way, and `lt doctor` warns of such a window: it runs the keeper around `true`
(a few seconds at most), which answers for its own session; a run started with nobody logged
in may still be refused. It starts a program, so a
project's file not allowed sets it for nothing until `lt allow` ([trust](../trust.md)).

- **One drain a window.** A second drain of the same window refuses, naming the first; a drain
  of another window, or of another checkout, goes. A drain of every window passes over one
  another drain holds, and says so.
- **One starter a run.** Whoever starts a held run first claims it (`held/N/claim.json`), under
  the held runs' lock, which `cancel` takes too: a run cancelled first is never started, and
  one claimed first is taken out as it waits its turn, until its command starts ([what each
  command does](#one-held-run)). Any other starter is refused, naming who holds it; a drain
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
- **Its output** is kept in `held/N/log`, each attempt's after the last (a drain's run: one
  started by hand writes its output where it was started, and `log` says when it was started
  and by which process). `lt queue log N` prints the last attempt's, and says which it is where
  there are more; `--attempt K` prints one attempt's, and `--all` each, headed by its number
  and when it was claimed. Each attempt's claim keeps where its output begins (`log_from`), so
  an attempt's lines begin at its claim: what its starter said before (a refusal to claim, a
  configuration key held back) ends the attempt before. "Attempt 2 of 3" counts the run's
  attempts; one started by hand keeps no output here, and `log` says so where it is the latest.
  An attempt kept before lt 1.1.1 has no `log_from`: a log kept wholly before is printed whole,
  which `log` says, and one kept partly before shows its older lines first under `--all`.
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

## Handing over

A held run is often asked for by one person (or agent) and seen through by another, hours
apart. Four commands carry what passes between them, so an asker who was not told, or was not
running, finds its results when it next looks:

- `lt queue report N FILE [--by NAME]`: the watcher's account of a run that is over (ended,
  stopped, left for good or cancelled), kept whole with it (`report.md`, readable by you alone;
  UTF-8 text, at most 256 KiB). One a run: a later report replaces it whole, a later attempt's
  too (the earlier text is gone; its mark and SHA-256 stay), and `report` says what it replaced. It is refused for
  a run still held or going. `lt queue report N` prints it whole, never redacted, as `notes N`
  prints notes; `show` says only its length, who reported and of which attempt. A report
  changed by hand since is still printed, and said to have changed.
- `lt queue mine [--unseen] [--asker NAME]`: the runs an asker asked for, each with how it
  stands (held, running, ended with its exit and how long it took against the estimate it
  started with, stopped and by whom, left and why, cancelled), and the first three lines of text
  of its report, redacted as what a run is for is: blank lines, headings, rules and a code
  fence's own lines are passed over (any other line inside a fence is text), so a report that opens
  with headings shows what it says; one with no line of text shows its first lines as they are. `--unseen`: only those that are over and not yet
  acknowledged.
- `lt queue ack N [--by NAME]`: marks a run that is over as read. A retry makes it unseen again
  once its new attempt is over; a second `ack` writes nothing.
- `lt queue summary [--window W] [--on DATE]`: one opening's account: each run started in it
  (one line a start: a run retried and started again in the same opening has two), with who
  asked, what for, when it started and ended, how long against its estimate, its exit or who
  stopped it, and whether it was reported; what was left unrun and why; what was taken out as it
  waited its turn (claimed in that opening, and cancelled or stopped while that claim waited,
  before its command), and by whom; and what is still held.
  By default the latest opening whose `until` has passed; `--on` the one that opens on that date,
  in the project's zone. A run started by hand outside its window is in no opening's account.

`--json` gives `mine` and `summary` whole. All four read the held runs' own files and nothing
else, compose nothing those files do not hold, and work with held runs turned off, as `show`
and `cancel` do.

**A hook, for a project that can tell someone:** `[queue.held] on_end = ["PROGRAM", "ARG", ...]`
runs once after each attempt of a held run ends, by whatever writes that end: its starter (it
ended, or was stopped), a drain that finds its starter gone (lost), a start that finds its
directory gone or leading outside (left), or a `cancel --running` that stopped it with its
starter gone. Not for a run left unrun and still held (past `until`, say): nothing is over for
its asker. In its arguments `{id}` is the run's number, `{asker}` who asked (empty where none),
`{exit}` its exit (empty where none: lost, left, or stopped with no starter), `{state}` one of
`ended`, `stopped`, `lost` and `left`, and `{report}` the path of a report kept from an earlier
attempt, if any (this attempt's is written after it ends, so it is never this one's);
each is filled anywhere in an argument as text, never split or read again, and `{{` and `}}` are
a literal brace. Its program is fixed (no placeholder). No argument may begin with `-` from a
value (an asker given as `-rf`, say), so its program never reads one as an option: an asker may
not begin with `-`, and where an argument would, the hook is not run, and that is said. Never
put a placeholder inside a shell's string (`["sh", "-c", "notify {asker}"]`): the shell splits
and reads it, and an asker's words become its code. Give each value as an argument of its own,
and read it there: `["sh", "-c", "notify \"$1\"", "sh", "{asker}"]`.

It runs in the checkout's root with the environment the held run got and `LINEAR_TIME_DEPTH=1`,
in a session of its own, its input empty, and is waited for a minute at most. Once it has exited,
or its minute has passed, its process group is stopped as a run's is (TERM, then KILL after
`[timer] stop_grace`), and what it left going is said: a hook is no place to start what should
outlast it; hold a run for that (`lt queue hold`). A drain's next run waits for it. What it says goes to `hook.log` in the run's directory; its exit is kept on a mark, said
where it failed or was stopped (by the drain, for a run it started), and `show` says it. Nothing
it does changes the run's state or any exit. A hook is started with `LINEAR_TIME_HOOK` set to its
run's number, and a held run's end written where that is set (a held run started from inside a
hook) runs no hook, which its mark and `show` say; a drain inside a timed run (`lt run nightly --
lt queue drain`) runs its hooks. A starter killed while it waits for its hook leaves the hook
going with no limit, in its own session, and nothing records its group: stop it by hand. It runs a program, so a project's file not allowed sets it
for nothing until `lt allow`, and that is said ([trust](../trust.md)); your own applies to every
checkout's held runs.

**Who asks** is said by `--asker NAME`, else by `LINEAR_TIME_ASKER`: `hold` keeps it where
`--asker` is not given, a run its class defers keeps it as its asker, and `mine` needs one or
the other: lt does not guess it from the group or the login. An agent that hands runs over sets
`LINEAR_TIME_ASKER` once and runs `lt queue mine --unseen` at the start of each session.

**Marks, not events.** A report and an acknowledgement are kept beside the run
(`marks.jsonl`: each with its time, who, and the attempt it is of, numbered by what came of
it, so a retry cancelled before it started is an attempt of its own; a report's with its
SHA-256), never in its history, so the run's state is read from its events alone, and an lt
that does not know a mark reads the run as it is. The estimate a start was made with is kept on
its `running` line; a run started by an earlier lt has none, and `mine` says so.

## Where they are kept

In your own state for the checkout, never in the project ([what lt keeps](../kept.md)):
`held/N/run.json`, what the run is, written once; `held/N/events.jsonl`, one line each time
its state changes; `held/N/claim.json`, who started it, and `held/N/claims/`, each attempt's claim,
set aside once that attempt is over; `held/N/log`, its output as a drain kept it;
its notes, its report and its marks, `notes.md`, `report.md` and `marks.jsonl` in its
directory, and what its hook and its keeper said, `hook.log` and `keeper.log`; and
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
