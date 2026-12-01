# Changelog

Every change a user of `lt` would notice, newest first. The form is
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/)'s, and the versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html): the commands, their output meant
for scripts (`--json`, `--bare`), the configuration's keys, the placeholders and the files lt
keeps are what a version number promises.

## [Unreleased]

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
  the one configuration they were held under; a later lt's held runs are left alone.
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
  `then = "fail"`) keeps a `left` line in the record; a held run's lines keep its number,
  window, how long it was held and what it is for.
- **An older `lt` refuses a configuration that uses these keys.** lt 1.0 reads its
  configuration strictly, so at every command it stops, naming the file and the line, with:

  ```text
  unknown field `windows`, expected one of `enabled`, `poll`, `max_wait`, `then`, `say`, `dir`, `age_step`, `group`, `classes`, `groups`
  ```

  (or ``unknown field `held` `` with the same list). Its cause is a `[queue.windows.NAME]` or
  `[queue.held]` table that 1.0 does not know. Upgrade, or put the windows in your own file
  (`~/.config/linear-time/config.toml`) until everyone who reads the project's file has 1.1.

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
  file), or put the classes in your own file (`~/.config/linear-time/config.toml`). A class's
  keys are checked in each file as it is read, held back or not, so a file with a broken class
  is refused before it is allowed.

### Fixed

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

[Unreleased]: https://github.com/birdbree/lt/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/birdbree/lt/releases/tag/v1.0.0
