# Changelog

Every change a user of `lt` would notice, newest first. The form is
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/)'s, and the versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html): the commands, their output meant
for scripts (`--json`, `--bare`), the configuration's keys, the placeholders and the files lt
keeps are what a version number promises.

## [Unreleased]

## [1.1.1] - 2026-12-03

### What 1.1.1 changes for a script that reads 1.1.0's output

- **`lt queue log N` prints the last attempt's output alone**, and, where there are more, a
  line on standard error saying which attempt it is; `--all` prints every attempt's, each
  headed by a line of its own (`--- attempt K, claimed …`), where 1.1.0 printed every attempt's
  together, unheaded.
- **Borrowed estimates are marked.** The text of `lt estimate` and `lt run` begins its bracket
  with `borrowed:` where the estimate is borrowed; `lt queue` adds `(borrowed from …)`, `lt queue
  mine` and `summary` `(borrowed)`, a window's plan a `borrowed: …` line; `lt stamp` writes one
  line on standard error for such a placeholder (what it fills is unchanged). `--json` gains
  `borrowing` (null where the estimate is its own) in `lt estimate`, a plan's rows, `mine`'s and
  `summary`'s runs and a ticket; `basis` says "runs of the call `…` under other kinds" where it
  said "runs of the same call"; `--explain --json` gains `explain.rests_on`. A plan's rows keep
  1.1.0's `borrowed` (the words, a string) and gain `refused`.
- **A held run's plan may now have no estimate where 1.1.0 gave one:** a run whose estimate
  would rest on one other call alone, whose line says why (`no estimate: the only runs like it
  are of one other call, …`). `{{queue start #N}}` and `{{queue end #N}}` for it, and for the
  runs after it in its window, fail (exit 2) where they gave a time. A run whose class runs it
  at the background's priority is planned from the background's runs, so its figure may differ.
- **New words.** A plan's line ends `; in the class C` where the queue has classes (`--json`:
  `class`, `class_why`), and warns of a run in `default`; `lt queue mine` shows a report's first
  lines of text, not its headings (`report.lines` the same); `lt queue summary` lists what was
  taken out as it waited (`taken_out` in `--json`); `lt await '#N'` answers `stopped: #N …` at
  once for a run stopped before its command; a nested `lt run --queue`, or a nested queueing
  shim whose `say` is not `none`, writes one line on standard error.
- **`lt queue cancel N` on a run being started** cancels it (exit 0) where 1.1.0 refused it;
  it exits 1 where an earlier lt's starter started the command first. `lt queue cancel N
  --running` exits 0 where 1.1.0 exited 1 ("may still be running") because the group's only
  process left was its exited, unreaped leader.
- Kept files: a held run's claim gains `version` and `log_from`; its `running` history line
  keeps `estimated` and `borrowing`; the checkout's state gains `nested-said`. lt 1.1.0 reads
  each as before.

### Changed

- A run asked to queue (`lt run --queue`, or a shim's `queue`) inside another timed run, which
  never waits its turn there, says so on standard error (a shim only where its `say` is not
  `none`), once inside that run, where it was silent. It runs as before.
- `lt queue mine` shows a report's first three lines of text, passing over blank lines,
  headings, rules and code fences' own lines, where it showed its first three lines whatever
  they were: a report that opened with headings showed headings only. `--json`'s
  `report.lines` holds the same lines.
- A window's plan (`lt queue held`, `lt queue hold`) says, where the queue has classes, the
  class each held run would wait in when its turn comes (`class` and `class_why` in `--json`),
  and warns of a run that no class names: it would wait in the class `default`, under no class's
  limits. `docs/queue/held.md` says so.
- **`lt queue log N` prints less by default:** a held run's last attempt's output, where it
  printed every attempt's together (the waiting lines of attempts that left the queue unrun
  among them), and says which attempt it is where there are more. `--attempt K` prints one
  attempt's, `--all` each, headed by its number. Each claim a drain makes keeps where its
  attempt's output begins (`log_from`); a log kept by lt 1.1.0 is printed whole, as before, and
  that is said. A script that read the whole log reads it with `--all`, which heads each attempt
  with a line of its own.
- An estimate that does not rest on runs of what was asked is **borrowed**, and says so
  where it is shown (but for `lt config --for`, which names where it came from). A kind with
  no run of its own answered by its call's runs under other kinds, or by a family of calls,
  and a call answered by a family:
  - `lt estimate` and `lt run` begin the bracket with `borrowed:` and say whose own it is not;
    `--json` gains `borrowing` (null where the estimate is its own), and a call answered by its
    own runs under other kinds says so in `basis`, where it said "runs of the same call";
    `--explain` names the newest five runs it rests on (`rests_on` in `--json`), all of the
    history that answered.
  - `lt queue` adds `(borrowed from ...)` to the expected end; a ticket keeps `borrowing`.
  - `lt queue mine` and `lt queue summary` add `(borrowed)` after the figure a run was compared
    with; `--json` gives its `borrowing`.
  - `lt stamp` fills such a placeholder as before and says it once on standard error.
  - A window's plan marks it, and counts it in its warning. Its `--json` keeps `borrowed`
    as lt 1.1.0 gave it, the words borrowed from (now for a call's runs under other kinds too),
    and adds `borrowing`, the object the rest give.
- A window's plan estimates each held run as its start does, by its kind and its command (it
  used the kind alone where there was one), so the plan, the start and `lt queue mine` give
  one figure. **A held run whose estimate would rest on one other call alone** (its call's
  family holds runs of a single call) has none in the plan, which says why; its start keeps
  none either. So `{{queue start #N}}` and `{{queue end #N}}` for it, and for the runs after it
  in its window, now fail where they gave a time. A held run whose class runs it at the
  background's priority is planned from the background's runs, as it starts.
- The documentation says what the tool does. `AGENTS.md`, the text to give an agent, is
  written again to stand alone: runs held for later, a class's `defer` and its exit 77, `lt
  await` with `#N`, borrowed estimates, and every exit status an agent can meet. The help says
  more and nothing it does changes: `lt run`'s gives its exit statuses, `lt await`'s names `#N`
  and gives 77's every reason, `lt stamp`'s lists `{{queue start #N}}` and `{{queue end #N}}`,
  and `lt queue`'s names held runs, `cancel --running`, and where `--json` changes nothing.

### Fixed

- `lt queue cancel N` takes out a held run that is being started (claimed by a drain or
  `lt run --held-run`, its starter waiting its turn in the queue): its starter leaves the queue
  at once without starting the command, and the run is cancelled. `lt queue cancel N --running`
  stops such a run's attempt before its command, as a stop of a running one does (`retry`
  holds it again, once that starter has left). Both refused it before, and only
  `lt queue leave` took it out. A starter of lt 1.1.0 does not read such a cancel: upgrade with
  no drain going (`docs/queue/held.md` says what `cancel` does if one is).
  `docs/queue/held.md` says what each command does to a run in each state.
- A held run's claim (`held/N/claim.json`) keeps the version of the lt that made it
  (`version`), so a later lt can tell an earlier one's starter; a claim without it is read as
  before.
- A command's process group whose only process left is its leader, exited and not yet reaped
  (a zombie), is no longer taken for still running: `lt queue cancel N --running` said such a
  run "may still be running" and exited 1, and `retry`, `lt doctor` and a drain's look at a run
  whose starter is gone read it as going, until its parent reaped it.

## [1.1.0] - 2026-12-02

### What 1.1 refuses or holds back that 1.0 let pass

Read this before upgrading, and before sharing a configuration with someone on 1.0.

- **A project's queue classes wait for `lt allow`.** 1.0 applied a class from a project's file
  you had not allowed wherever your own levels set no class; 1.1 classes no run by it until you
  allow the file, and says so (in `lt queue`, and on standard error at the first run that
  queues meanwhile). Keep them with `lt allow`, or put the classes in your own file. See
  Changed.
- **Four kinds of malformed value are refused when the file is read.** 1.0 judged them only once
  they applied, so it ran with a file holding one, and refused it the day it applied. 1.1 refuses
  the file at once, at every command that reads it, and `lt allow` refuses it too:
  - a key held back from a file not yet allowed (a tracker's `repo`, `kind`, `mark` or `refuse`,
    `retry.factor` below 1, a `[timer.log.redact]` pattern, `[timer.model] share`):
    `lt now: /path/to/linear-time.toml: [timer.model] share is "none" or "user", not "lots"`;
  - any key of a tracker whose `repo` or `dir` is held back (1.0 dropped such a tracker
    unread): `... [trackers.main] kind is "github" or "files", not "nonesuch"`;
  - a key under `[issues.requests]` or `[issues.archive]` with no tracker set:
    `... [issues]: [requests] min_interval = "soon": a number and a unit ("250 ms", "2 s",
    "1 min")`;
  - a shim's `max_wait` (1.0 said it only when that shim was called), by `lt shims` and
    `lt allow`: `lt allow: not allowed: /path/to/linear-time.shims.toml: the shim
    cargo: max_wait = "soon": a number and a unit ("30 min")`.

  See Changed.

What lt 1.0 does on meeting 1.1's files, where you go back to it or share a project with someone
who has not upgraded:

- **A configuration that uses 1.1's keys is refused whole by 1.0**, at every command (exit 2),
  naming the file and the line, for `[queue.windows.NAME]` or `[queue.held]`:

  ```text
  unknown field `windows`, expected one of `enabled`, `poll`, `max_wait`, `then`, `say`, `dir`, `age_step`, `group`, `classes`, `groups`
  ```

  (or ``unknown field `held` `` with the same list); for `[await]`:

  ```text
  unknown field `await`, expected one of `root`, `time`, `data`, `timer`, `issues`, `trackers`, `queue`, `queues`
  ```

  and for a class's `defer` (a project's class may name a window your own file sets: the
  project's file is refused all the same):

  ```text
  unknown field `defer`, expected one of `when`, `kinds`, `calls`, `at_once`, `load_under`, `free_disk`, `beside`, `max_wait`, `then`, `policy`, `max_slowdown`, `background`
  ```

  Upgrade, or put these keys in your own file (`~/.config/linear-time/config.toml`) until
  everyone who reads the project's file has 1.1. See docs/configuration.md, "Read by lt 1.0".
- **A shim's `defer = false`** (`lt shims add --no-defer`) is refused by 1.0 in its shims file
  alone: every `lt shims` command fails on that file (``unknown field `defer`, expected one of
  `group`, `runs`, ...``), `lt doctor` fails `config.parse`, and the shims that file defines run
  untimed. Other commands go on.
- **A unit from `lt queue drain --print-unit`** runs lt by its full path. Where that path holds
  1.0, it exits 2 at once (``unrecognized subcommand 'drain'``), and launchd or systemd starts
  it again about every 10 seconds, adding the line to `drain-wait.log`, which 1.0 never cuts.
  Remove the unit before going back to 1.0. On macOS:

  ```sh
  launchctl bootout gui/$(id -u)/linear-time.drain-wait
  rm ~/Library/LaunchAgents/linear-time.drain-wait.plist
  ```

  On Linux:

  ```sh
  systemctl --user disable --now linear-time-drain-wait.service
  rm ~/.config/systemd/user/linear-time-drain-wait.service
  ```

- **What 1.1 keeps in your state and the record, 1.0 reads without fault and passes over in
  silence:** the new fields on the record's lines and on the queue's tickets, the `end` line kept
  for every run (read as its own: it closes the run's start), the `left` lines, and `held/`.
  1.0 never starts a held run and never names one (`lt queue`, `lt doctor` and `lt state list`
  say nothing of them), and its `lt state remove` removes a state holding held runs without
  1.1's refusal. A 1.1 `lt` finds them as it left them.

### Added

- **Runs held for later** (the `held` feature, on by default): `[queue.windows.NAME]` sets the
  hours in which held runs start (`from`, `until`, `end_by`, `days`, `at_once`); `lt queue hold
  --for TEXT [--window W] [--asker NAME] KIND -- CMD` holds a run and prints its number and the
  window's plan; `lt queue held` prints each window's plan (each run's estimate, when it would
  start and end, and warnings where the window will not fit them, where a run has no estimate,
  where an estimate is drawn from a wider family, not the kind's own, and where two windows
  that both hold runs overlap); `lt queue show N` and `lt queue cancel N`;
  `{{queue start #N}}` and `{{queue end #N}}` in the stamps; `[queue.held] enabled = false`
  turns holding off; `[queue.held] env` names the variables a held run keeps as they were when
  it was held, beside the three it always keeps: `PATH`, `LINEAR_TIME_CONFIG` and the group.
  Held runs are kept in your state for the checkout (`held/N/`), readable by you alone, under
  the one configuration they were held under; a later lt's held runs are left alone. `lt state
  list` counts each state's held runs, `lt state adopt` and `lt doctor`'s check of a state left
  behind count them too, and `lt state remove` refuses a state holding runs never started
  without `--force`.
- **Draining a window by hand:** `lt queue drain [--window W]` starts the window's held runs in
  their order, `at_once` at a time, each through the queue as `lt run --queue` starts one,
  their output kept for `lt queue log N`; one drain a window and one starter a run (a claim,
  which `cancel` sees); a run whose starter died before its command is held again, and one
  whose command had started is ended as lost; `until` holds for the command, at its turn in
  the queue, and a run left is kept for the next opening, as is one that leaves the queue
  unrun; a run whose directory now leads outside the checkout, or is gone, is never run. A
  drain reads a window only from your own levels and from files you allowed, and refuses where
  a project file allowed has changed since. `lt queue cancel N --force` sets aside a later
  lt's run. A run that leaves the queue without running (`lt queue leave`, or `max_wait` with
  `then = "fail"`) keeps a `left` line in the start lines; a held run's line in the record keeps
  its number, window, how long it was held and what it is for.
- **After a held run:** `lt queue retry N [--by NAME]` holds a run that ended (or was stopped)
  again for its window's next drain, at most `[queue.held] max_retries` times (1 unless set, 0
  to 10; from a file not allowed, a value larger than a farther level's waits for `lt allow`),
  checked as a hold is, and refused while its last start is not over; `lt queue cancel N
  --running [--by NAME]` stops a
  held run that is going as a stop of `lt run` stops one, signals no process group but the one
  its current start recorded, says it stopped only once nothing of it runs, and keeps who
  stopped it; `lt queue held --remove-half N` removes a half-written run's directory. Each
  start of a held run is numbered, and a late line of an earlier start never changes the state
  of the one going. `lt doctor` says which runs are held for a window, when a window passed
  with runs held and no drain, and which runs are half written or left for good. `lt doctor`
  also says when any run, held or not, that ended in the last day left processes of its command
  running (reported, never killed).
- **Drains started by themselves:** `lt queue drain --wait` goes on waiting, one a user, and
  starts each checkout's drain as its window opens, whatever is held meanwhile. It asks each
  checkout with runs held by a short reader in its root, under the configuration its runs were
  held under, all side by side within one time limit (a reader that says too much is stopped),
  says once what it cannot drain and goes on, sleeps to
  the next opening (five minutes at most), reaps its children and keeps its log bounded.
  It reads no configuration itself, wherever it is started.
  `lt queue drain --print-unit launchd|systemd` prints a unit that keeps it going (it installs
  nothing; its waiter, `--stand-by`, waits where one started by hand is going and takes over
  when that one ends), and `lt doctor` warns where runs are held and nothing is set to drain them.
- **Held runs kept awake:** `[queue.windows.NAME] keep_awake = true` keeps the machine from
  sleeping when idle while one of the window's held runs goes (a closed lid still sleeps), by
  `caffeinate` on macOS and `systemd-inhibit` on Linux, found past lt's shims; the keeper watches
  the run's starter and ends by itself with it. A run says whether it is kept awake, and why
  not. It waits for `lt allow` where a project's file sets it, and `lt doctor` warns where no
  keeper is to be had or it is refused.
- **Notes with a held run:** `lt queue hold --notes FILE` keeps the file whole with the run
  (UTF-8, at most 256 KiB, readable by you alone, never changed after), `lt queue notes N`
  prints them (`lt queue notes --template` the project's template), `lt queue show N` says
  they are kept, and the record keeps only their SHA-256 (`notes_sha`). `[queue.held] notes`,
  `notes_headings` and `notes_template` let a project ask
  for notes and their shape; a hold that does not meet them is refused, naming what is missing.
- **Runs deferred by their class:** `[queue.classes.NAME] defer = "WINDOW"` holds a run of the
  class started outside that window (by `lt run` or a shim) for it, in place of running it: it
  exits 77 and says so on standard error with its number and when the window opens. Inside the
  window it runs as any run. `lt run --now` runs it at once, `lt run --for TEXT` says what it is
  for, and a shim's `defer = false` (`--no-defer`) never defers its calls. A held run's own start
  and a run nested in another are never deferred. The held run keeps its `--units`, `--note` and
  the class it named; a run with no kind is held with none. `lt config --for` says whether
  `defer` would hold a run now. A run is deferred only where every linear-time file that
  applies to it is allowed (or there is none); otherwise it goes now, naming the file.
- **Handing a held run over:** `lt queue report N FILE [--by NAME]` keeps a watcher's account
  of a run that is over (whole, readable by you alone, one a run; `lt queue report N` prints
  it), `lt queue mine [--unseen] [--asker NAME]` lists the runs an asker asked for and how each
  stands (its exit, how long it took against its estimate, its report's first lines), `lt queue
  ack N` marks one read until a retry of it is over, and `lt queue summary [--window W] [--on
  DATE]` gives one opening's account: each run started in it, what was left and why, and what
  is still held. Who asks is `--asker`, else `LINEAR_TIME_ASKER`, which `hold` and a deferral
  keep too; an asker may not begin with `-`. A held run's start keeps the estimate it was made
  with on its `running` line.
- **A hook at a held run's end:** `[queue.held] on_end = ["PROGRAM", "ARG", ...]` runs once
  after each attempt of a held run ends (ended, stopped, lost, or left for good), with `{id}`,
  `{asker}`, `{exit}`, `{state}` and `{report}` filled in its arguments as text, never through a
  shell and never as an argument that begins with `-`; in the checkout's root, at most a minute,
  its words in `hook.log` and its exit said by `show`. It changes nothing of the run, waits for
  `lt allow` from a project's file, and is never run for a run started from a hook.
- **Waiting on a run:** `lt await [RUN...]` sleeps until a run ends, reaches its estimate (the
  default, waking as soon as the run ends where that comes first) or starts (`--until ended`,
  `estimate`, `started`), and says why it woke in one line (`--json` for an object) and by its
  exit: 0 ended (`--status`: the run's own exit), 75 still going past its estimate (with a fresh
  estimate of what is left and what it rests on), 124 `--max` passed, 77 it left the queue
  unrun, 2 not found. A run is named by its id (a unique beginning will do; another checkout's
  run of yours by its id alone), by a kind going or waiting here, or by nothing (the last run
  started here); `--any` (the default) and `--all` for several. `[await] max` (built in 4 h)
  and `[await] past` (a duration or a share of the estimate) set the defaults of `--max` and
  `--past`; a longer `max`, or any `past`, from a project's file waits for `lt allow`. It reads
  what lt keeps and writes nothing; it needs no daemon. **Held runs:** `lt await #N` waits on
  a run held for later through its window, in every mode (its plan's end, its start, its end);
  `lt await --window W` waits for a window's opening (`--until started`), its runs' end
  (`ended`) or its plan's end (`estimate`); a run its class deferred, named by its id, kind or as
  the last, is 77 at once, its line naming the number it is held as (the deferral keeps the
  run's id, `deferred.run`). See docs/await.md.
- **A run's id, where a caller can read it:** `lt run`'s first line (its waiting line, where
  it waits its turn) now ends `(run ID)`, `lt queue` shows `run ID` beside each run, and its
  ticket keeps `run` and `root` (the checkout's real path), in `lt queue --json` too. The start
  lines keep an `end` line for every run (with its `exit` and `t1`), and a `left` line keeps the
  run's `id`.

### Changed

- **A project's classes wait for `lt allow`.** A class of the queue set in a project's file
  (`[queue.classes.NAME]`, `[queues.NAME.classes.NAME]`, the project's own file or a
  directory's) that you have not allowed now classes no run until you allow the file, whatever
  your own levels set. 1.0 applied such a class at once where your own levels set no class, and
  held back only its keys that changed or competed with a class of yours where they set one: so
  a cloned file could put every run of a kind in a class of its own with any `at_once`. Each of
  its keys is said on lt's held-back lines (`lt config`, `lt config --for`, `lt allow`) and by
  `lt doctor`; `lt queue` says in one line that they wait, naming the file; and the first run that
  queues while they are held back says so on standard error, once for each file and content
  (not with `--quiet`, nor from a shim whose `say` is `none`). A class of your own whose
  `beside` names a class such a file defines runs as before, that entry passed over and said
  with the rest; a `--queue=NAME` naming such a class says it waits for `lt allow`. A class's
  `background` waits with the rest of its class; a shim's own `background` and `lt run
  --background` are unchanged. To keep a project's classes: `lt allow` (after reading the
  file), or put the classes in your own file (`~/.config/linear-time/config.toml`).
- **Every key is checked as its file is read, and `lt allow` accepts no file a later command
  refuses.** A value's shape (a word of its set, a number in its range, a duration, size, time
  of day or pattern, a name's or a path's form) is checked in each file wherever it is read,
  whether or not the key waits for `lt allow`; and `lt allow` reads the configuration as allowing
  would leave it, refusing (`not allowed: ...`, nothing allowed) where any command would then
  refuse it for what the file says (a name one key gives another included) or for where a path
  it names leads at that moment (a notes template that is a link out of the project); a path
  not there yet is said in a line, and allowed. What is on disk may change after, and the
  command that reads it says so then. 1.0 judged some values only once they applied, so a file
  1.0 ran with may now be refused at once: the four kinds, with what lt says, are under "What 1.1
  refuses or holds back that 1.0 let pass" above. `lt allow` no longer allows a shims file that
  does not read.

### Fixed

- `[timer.log] tree_budget_ms` held as it says: a git command that ended past the budget was
  still read where lt saw it had ended before it looked at the clock, so a budget of 0 could
  keep `dirty` and `changed_lines`. The budget is now asked first, and a budget of 0 starts no
  git for the tree at all.
- A process that had exited, and whose parent had not yet reaped it, was taken for one still
  running wherever lt asks whether a process lives (a run in flight, a waiter in the queue, a
  held run's starter, the leader of a run's process group) until its parent reaped it, which a
  shell does only at its next prompt. It is now taken for ended, on Linux and macOS alike.
- `docs/configuration.md` said a `[queues.NAME]` table takes `[queue]`'s groups too; it never
  did (lt refuses groups there and always has). The page now says that groups, windows and
  held runs are `[queue]`'s alone.

## [1.0.0] - 2026-11-30

The first release.

- **The clock:** `lt now`, in the project's zone (the system's unless the configuration names
  one), read from the system's zone files.
- **The stamps:** `lt stamp` fills placeholders in files, standard input or a command's
  arguments, from the clock (`{{now}}`, `{{date}}`, `{{time}}`), the record of runs
  (`{{start K}}`, `{{end K}}`, `{{took K}}`), the estimates (`{{estimate K}}`, `{{ends K}}`,
  `{{due K}}`), the queue (`{{queue start K}}`, `{{queue end K}}`), a commit's or a file's
  time; an unknown placeholder, or one the record cannot answer, is an error naming it.
- **The timer:** `lt run` times a command and keeps the run as one JSON line, appended
  without a lock by any number of writers; `lt add`, `lt stats`, `lt backtest`, `lt rebuild`,
  and `lt log` for the record's caps, its archive and runs whose `lt` died.
- **The estimates:** a prefix tree of the commands' words, each node answering the weighted
  median of its newest runs, per machine, with a learned ratio between machines; and a model
  of nearest neighbours where it is better (`lt model`). `lt estimate --explain` says how an
  answer was made.
- **The queue:** `lt run --queue` waits its turn by class, group and tier; `auto` fits a
  class's slowdown to the machine's load; runs at the background's priority; `lt queue`.
- **Shims:** programs timed at every call, defined at the user's, the project's or a
  directory's level (`lt shims`).
- **Issues and pull requests through a copy kept current** (`lt issue`): reads from the copy,
  refreshed when stale; writes stamped, checked and sent once, or kept in an outbox and sent
  later; GitHub (through `gh`) or a directory of plain files as the tracker; an archive of old
  items; `lt issue sql` over the copy.
- **Configuration in levels** (the user's, the project's, a directory's, the environment), a
  project's file held back where it would run, post or write outside the project until
  `lt allow`; `lt config` and `lt config --for` say what is in force and why; `lt doctor`
  says what is wrong and how to mend it.

[Unreleased]: https://github.com/birdbree/lt/compare/v1.1.1...HEAD
[1.1.1]: https://github.com/birdbree/lt/releases/tag/v1.1.1
[1.1.0]: https://github.com/birdbree/lt/releases/tag/v1.1.0
[1.0.0]: https://github.com/birdbree/lt/releases/tag/v1.0.0
