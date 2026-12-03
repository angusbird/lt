# Configuration

Part of [linear-time](../README.md)'s documentation.

`lt` works with no configuration at all: every key has a default, and a project with no file
is timed, stamped and estimated in the system's zone. A configuration says what differs: the
zone a project's times are written in, where its record is kept, how its runs wait their turn,
which trackers its issues come from, and how far a file you cloned may act before you have
read it. This page says what the files are, how a value is written, how to see what is in
force, and every key there is. How the files are laid over one another is
[levels](levels.md); what a cloned file may do before `lt allow` is [trust](trust.md).

## The files

| File | Where | Written by | Committed | What it is for |
| --- | --- | --- | --- | --- |
| The project's `linear-time.toml` | the project's root; it says `root = true` | `lt init`, then you | yes | what everyone working on the project shares: the zone, the record's place, the queue's classes, the trackers |
| A directory's `linear-time.toml` | any directory below the project's root | you | yes | what differs for runs started below it: a crate's own model (`[timer.model] scope = true`), a class for its slow tests |
| The user's `config.toml` | `$XDG_CONFIG_HOME/linear-time/config.toml`, else `~/.config/linear-time/config.toml` (on macOS too) | you | never: it is yours | what holds in every project of yours: your zone, how hard to press a tracker, the queue's classes every project's runs share on this machine |
| `linear-time.shims.toml` | beside each of the three above | `lt shims` | the project's and a directory's, yes | which programs are timed at every call, and how ([shims](shims.md)) |
| The trust store | `$XDG_STATE_HOME/linear-time/trust.json`, else `~/.local/state/linear-time/trust.json` | `lt allow`, `lt deny` | never | which files you have allowed, each by its SHA-256 ([trust](trust.md)) |

Two variables stand over the files: `LINEAR_TIME_ZONE` names the zone over every file, and
`LINEAR_TIME_CONFIG=FILE` names one configuration file to read in place of the project's and
every directory's (your own file still applies, under it) ([environment](environment.md)).

A file is TOML. Every key is optional, and a key or table `lt` does not know is an error that
names its file and line, and the known key nearest to it: a misspelt key is never ignored.
Every value is checked for its shape wherever its file is read, by every command and whether
or not the file is allowed: a word of its set, a number in its range, a duration, size, time of
day or pattern that reads as one, a name or a path of the right form. What only the files
together can say (a name another key must match, a window's `from` and `until` as one, a
tracker's `kind` with its `repo` or `dir`) is judged once they are laid together, and by `lt
allow` as they would stand once it allowed them ([trust](trust.md)).

## Writing values

- **A duration** is a number and a unit: `"250 ms"`, `"5 s"`, `"10 min"`, `"2 h"`, `"7 days"`,
  `"2 weeks"`, `"36 months"`, `"1 year"` (a month is 30.44 days). A bare number where a
  duration goes is in the unit its key's name says (`min_seconds`, `tree_budget_ms`).
- **A size** is a number of bytes, or a number and a unit: `"8 MB"`, `"256 MB"`, `"15 GB"`
  (`KB`, `MB` and `GB` are of 1024).
- **A path** is read from the directory of the file that sets it, and `~/` is your home. A
  path in a project's or a directory's file that leads outside the project waits for `lt
  allow` ([trust](trust.md)).
- **A pattern** is a regular expression in Rust's `regex` syntax. Write it in single quotes,
  TOML's literal string, so a backslash is a backslash: `'^\[agent\]: '`.
- **A name** (of a tracker, a queue, a class, a group, a pattern) is lower-case letters,
  digits, `_` and `-`.

## Seeing what is in force

| Command | What it says |
| --- | --- |
| `lt config` | every key in force here, with the levels laid |
| `lt config --origin` | the same, with the file and line each key came from |
| `lt config files` | which files are read from here, in order, and which are allowed |
| `lt config --for -- CMD ARGS...` | what would govern that command if it ran here now: its shim, kind, estimate, queue, class and what trust holds back ([config --for](config-for.md)) |
| `lt doctor` | what is wrong with the configuration, and how to mend it ([doctor](doctor.md)) |
| `lt init` | writes a `linear-time.toml` here with every key, commented, most at its default |

## Every key

This list is held to the code: CI and the release fail where a key the configuration reads
is not here, or one here is read by nothing (`ci/config-docs.sh`). Below, a table's name is
written as it is in the file: `[timer.log]` holds `keep_runs`, written
`timer.log.keep_runs` elsewhere (in `lt config --origin` and [trust](trust.md)). `NAME` is a
name of your choosing. Many keys, set in a project's or a directory's file, wait for `lt allow`
where they would run or post something, write outside the project, or let a run wait less or
go ahead of others: [trust](trust.md) has the one table of which, when, and why.

### The top level

| Key | Default | What it does |
| --- | --- | --- |
| `root` | `false` | `true` makes this file the project's: the search for the project stops here |

### `[time]`

| Key | Default | What it does |
| --- | --- | --- |
| `zone` | the system's zone | the zone every time is written and read in, an IANA name (`"America/New_York"`, `"Europe/Lisbon"`, `"UTC"`) |

### `[data]`

| Key | Default | What it does |
| --- | --- | --- |
| `dir` | `".linear-time"` | the data directory: the record of runs lives in its `runs/` |

What is kept in it, and what of it to commit, is [what is kept](kept.md).

### `[await]`

| Key | Default | What it does |
| --- | --- | --- |
| `max` | `"4 h"` | the longest `lt await` sleeps on a run, whatever it waits for (`--max`); a longer one from a project's file waits for `lt allow` |
| `past` | none | how far past a run's estimate `lt await` goes on before waking: a duration or a share of the estimate (`"20%"`) (`--past`); from a project's file, any waits for `lt allow` |

See [waiting on a run](await.md). Since lt 1.1; lt 1.0 refuses a file that holds the table
([read by lt 1.0](#read-by-lt-10)).

### `[timer]`

| Key | Default | What it does |
| --- | --- | --- |
| `min_seconds` | `12` | a call that names no kind and ends sooner is not kept (so `git status` through a shim leaves no trace); a named kind is always kept |
| `stop_grace` | `5` | seconds a stopped run's processes have to end, after which they are killed |
| `history` | `5000` | how many of the newest runs an estimate reads from the record |

### `[timer.log]`: what is recorded of a run

| Key | Default | What it does |
| --- | --- | --- |
| `features` | `["call", "machine", "load", "in_flight", "since_last", "tree"]` | what is kept of a run for the estimates: the call's numbers and words, the machine, its load, the runs in flight, the time since the last such run, the working tree's state |
| `tree_budget_ms` | `50` | the working tree's reading is cut short past this |
| `argv` | `40` | words of a command kept |
| `build_dirs` | `[]` | build directories whose age is kept (a fresh `target/` builds slower) |
| `keep_runs` | `200000` | the record's cap in runs |
| `keep_bytes` | `"256 MB"` | its cap in bytes |
| `keep_for` | `"36 months"` | its cap in age |
| `over` | `"summarise"` | past a cap, the oldest months are `"summarise"`d (one line per call, the newest few kept whole), `"drop"`ped, or summarised and kept whole in an `"archive"` beside, compressed, for `lt backtest --archived` |

### `[timer.log.redact]`

| Key | Default | What it does |
| --- | --- | --- |
| `NAME` | none | a pattern: a word of a command that matches is kept as `<NAME>`. Credentials (`--password X`, `--token=X` and the like) always are |

### `[timer.model]`: the model beside the prefix tree

How an estimate is made, and how the model takes over from the tree where it does better, is
[estimates](estimates.md).

| Key | Default | What it does |
| --- | --- | --- |
| `use` | `"auto"` | `"auto"`: the model answers a family of calls only where, replayed on runs it had not seen, it missed less than the tree; `"neighbours"`: always; `"tree"`: never |
| `switch_margin` | `0.2` | with `auto`, the share it must miss less by than the tree, beyond chance |
| `switch_min_runs` | `40` | over a family of at least this many runs |
| `switch_confidence` | `0.01` | winning on more runs than chance would give, at this level |
| `switch_back_margin` | `0.0` | it goes back to the tree only if it comes to miss more by this share |
| `k` | `9` | neighbours an answer weighs |
| `clusters` | `"auto"` | how many clusters the runs are split into, or a number |
| `max_clusters` | `256` | at most |
| `exemplars` | `32` | runs kept a cluster |
| `max_bytes` | `"8 MB"` | the model's size at most |
| `half_life` | `"90 days"` | a neighbour this much older weighs half as much |
| `min_runs` | `40` | runs that ended well before a model is built |
| `rebuild_after_runs` | `200` | a rebuild is due after this many new runs |
| `rebuild_after` | `"7 days"` | or after this long |
| `rebuild_budget_ms` | `1500` | a due rebuild is done after a run only if it is expected within this |
| `range` | `[0.1, 0.9]` | the percentiles an estimate's range runs between (the 10th and the 90th by default) |
| `scope` | `false` | in a directory's file: a model of that subtree's runs alone |
| `share` | `"none"` | `"user"`: your own model (`lt model build --user`) reads this project's runs too |

### `[trackers.NAME]`: a tracker the issues come from

Each `[trackers.NAME]` is one tracker, and its copy. How the copy is read, written and kept
current is [issues](issues/README.md); the two kinds are [the tracker](issues/tracker.md).

| Key | Default | What it does |
| --- | --- | --- |
| `kind` | none | `"github"` (through the `gh` program, signed in) or `"files"` (a directory of items as files) |
| `repo` | none | for `github`: the repository, `"owner/name"` |
| `dir` | none | for `files`: the directory of items, in the project |
| `author` | your login (`$USER`) | for `files`: the name written as an item's or a comment's author |
| `read_only` | `false` | `true`: the copy is a mirror, and every write is refused |
| `pages` | none | a directory the copy's pages are written into as well, to read or commit; never read back |
| `stale_minutes` | `30` | a read that finds the copy older than this brings it up to date first |
| `mark` | none | a pattern the first line of every comment must match |

Its tables:

| Table | Keys |
| --- | --- |
| `[trackers.NAME.refuse]` | `NAME = 'pattern'`: no posted body or comment may match it |
| `[trackers.NAME.views]` | `NAME = "SELECT ..."`: a saved query, for `lt issue sql --view NAME` and by name from other queries ([SQL](issues/sql.md)) |
| `[trackers.NAME.index]` | what `lt issue sql` keeps indexed: below |
| `[trackers.NAME.requests]` | `[issues.requests]`'s keys, for this tracker alone |
| `[trackers.NAME.archive]` | `[issues.archive]`'s keys, for this tracker alone |

### `[trackers.NAME.index]`

| Key | Default | What it does |
| --- | --- | --- |
| `level` | `"tables"` | `"none"`, `"tables"`, or `"tables+text"` (which adds the table `terms`) |
| `bodies` | `"apart"` | `"apart"`, `"inline"`, or `"none"` (a query naming a body then reads the items' JSON) |
| `chunk` | `2000` | item numbers a chunk spans: a write rewrites one chunk |
| `text` | `["title"]` | with `tables+text`, which of `title`, `body` and `comments` `terms` holds |
| `query_timeout` | `"30 s"` | a query running longer is stopped |
| `query_memory` | `"1 GB"` | the SQL engine's memory for one query, at most |

### `[issues]`

| Key | Default | What it does |
| --- | --- | --- |
| `default` | the one tracker, if there is one | with several, the tracker `lt issue` uses without `--tracker` |

### `[issues.requests]`: how the copy talks to every tracker

`[trackers.NAME.requests]` overrides any of these for one tracker; an adapter's own limit
clamps both (GitHub's batch is 50 at most). Writes that wait are [writes](issues/writes.md).

| Key | Default | What it does |
| --- | --- | --- |
| `batch` | `50` | items asked for in one call, where the tracker can |
| `at_once` | `1` | calls in flight together, across every `lt` on this copy |
| `min_interval` | `"250 ms"` | between calls |
| `retry` | `{ times = 3, first = "2 s", factor = 2.0, at_most = "1 min" }` | a failed call is tried again `times` times, first after `first`, each wait `factor` times the last, none longer than `at_most` |
| `on_limit` | `"wait"` | when the tracker says to slow down: `"wait"`, `"queue"` (writes wait in the outbox) or `"fail"` |
| `max_wait` | `"10 min"` | a call's waiting in all: for a slot, the interval and its retries |
| `writes` | `"send"` | `"send"`: a write the tracker cannot take now fails; `"queue"`: it waits, and is sent later (by the next `lt` that reaches it, or `lt issue pending --send`), one item's writes in their order |
| `stamp_at` | `"send"` | when a waiting write's placeholders are filled: as it is `"send"` or as it is `"queue"`d |
| `pending` | `"applied"` | what reads show of writes not yet sent: `"applied"` (laid over the copy and marked), `"marked"` (listed at an item's head) or `"hidden"` |
| `flush` | `"now"` | when refreshes that could not be made are made: `"now"`, `"after N"` of them, or `"every DURATION"` |

### `[issues.archive]`: old items rolled out of the copy

Old items move into compressed archives in the copy, and every command answers as before
([the archive](issues/archive.md)). `[trackers.NAME.archive]` overrides any key for one tracker.

| Key | Default | What it does |
| --- | --- | --- |
| `enabled` | `true` | the check runs after a sync; `lt issue archive` runs it either way |
| `min_items` | `2000` | below this many items in the copy, no check after a sync |
| `closed_after` | `"180 days"` | a closed item not updated for this long goes |
| `open_after` | `"off"` | an open item not updated for this long goes (`"off"`: open items stay) |
| `keep_labels` | `[]` | items with any of these labels never go |
| `keep_milestones` | `[]` | nor with any of these milestones |
| `keep_items` | `[]` | nor these items, by key |
| `every` | `"7 days"` | between checks after a sync |
| `group` | `"year"` | one archive a `"year"` or a `"month"` of the last update |
| `level` | `6` | the compression's level, 0 to 9 |
| `search` | `true` | whether `lt issue search` reads archived items without `--archived` |

### `[queue]`: runs that wait their turn

So that several agents on one machine do not start heavy runs at once. A run queues by `lt run
--queue`, by a shim's `queue` key, or by a class below where `enabled = true`; a run not
started through `lt` is seen only as the machine's load. Classes, groups and tiers are [the
queue](queue/README.md) and [groups](queue/groups.md).

| Key | Default | What it does |
| --- | --- | --- |
| `enabled` | `false` | `true`: a run whose kind or call matches a class queues without `--queue` |
| `poll` | `"5 s"` | how often a waiting run looks again |
| `max_wait` | `"2 h"` | the longest a run waits |
| `then` | `"run"` | past `max_wait`: `"run"` anyway, or `"fail"` (exit 75) |
| `say` | `"changes"` | what a waiting run says: `"none"`, `"start"`, `"changes"`, or `"every DURATION"` |
| `dir` | your state's `queue/` | the queue's directory: every `lt` that names the same one waits in one queue |
| `age_step` | `"10 min"` | a waiting run's priority rises by one each step it waits |
| `group` | none | the group of a run that names none (`LINEAR_TIME_GROUP` stands over it) |

### `[queue.classes.NAME]`

A class is a kind of run and how many of it may run at once. A class is counted by its name
across every project of yours on the machine.

| Key | Default | What it does |
| --- | --- | --- |
| `when` | none | `{ expected_over = DURATION }` or `{ expected_under = DURATION }`: runs whose estimate says so are of this class |
| `kinds` | `[]` | runs of these kinds are |
| `calls` | `[]` | runs whose command begins with one of these are (`"cargo test"`) |
| `at_once` | any number | runs of the class at once |
| `load_under` | none | a run starts only while the machine's load per core is under this |
| `free_disk` | none | `{ path = ".", at_least = "15 GB" }`: a run starts only while that much is free there |
| `beside` | none | `{ OTHER = { env = { VAR = "value" } } }`: a run of this class starts beside one of class `OTHER` only with these variables set (`CARGO_BUILD_JOBS = "2"`); with no `beside`, it starts beside any |
| `max_wait` | `[queue]`'s | the longest a run of this class waits |
| `then` | `[queue]`'s | past it, `"run"` or `"fail"` |
| `policy` | `"plain"` | `"auto"`: a run starts beside a full class where the record says it ends sooner and slows no running run past `max_slowdown` ([auto](queue/auto.md)) |
| `max_slowdown` | `0.25` | with `auto`, a share of a running run's estimate |
| `background` | `false` | `true`: its runs go at the background's priority, yielding to the rest, their history kept apart; `lt run --no-background` overrides it |
| `defer` | none | `"WINDOW"`, a window that is set: a run of the class started outside it is held for it in place of running, and exits 77; inside it, it runs as any run. `lt run --now` and a shim's `defer = false` run it at once ([deferred by its class](queue/held.md#deferred-by-its-class)). `[queue]`'s classes alone. A deferred run holds no notes, whatever `[queue.held] notes` says. Since lt 1.1; lt 1.0 refuses a file that holds it ([read by lt 1.0](#read-by-lt-10)) |

### `[queue.groups.NAME]`

A group is who a run is for: an agent, an editor, a person at a terminal.

| Key | Default | What it does |
| --- | --- | --- |
| `exempt` | `false` | `true`: its runs never wait, and others see them only as load |
| `tiers` | `[]` | `[{ priority = 1, when = { expected_under = "1 min" } }, { priority = 0 }]`: a run takes the priority of the first tier whose `when` holds (`expected_under`, `expected_over`, `load_under`, `load_over`) |
| `class` | none | the class its runs ask for, as `--queue=CLASS` would; `"auto"`: whatever class matches, decided by `auto` |
| `exclusive` | none | `true`: its runs run alone; `false`: beside others |
| `max_wait` | `[queue]`'s | the longest its runs wait |
| `then` | `[queue]`'s | past it, `"run"` or `"fail"` |
| `uses_queue` | none | `"NAME"`: its runs wait only in the queue `[queues.NAME]` describes |

### `[queue.windows.NAME]`: when runs held for later start

A window is the hours in which runs held for later (`lt queue hold`, [held runs](queue/held.md))
are started, in the project's zone. `until` and `end_by` are each the first such time after
`from`, so a window may cross midnight; it belongs to the day it opens on. Since lt 1.1.

| Key | Default | What it does |
| --- | --- | --- |
| `from` | (needed) | `"00:05"`: when it opens |
| `until` | (needed) | `"08:30"`: no held run is started after this |
| `end_by` | `until` | `"09:00"`: when its runs should all have ended; the plan warns where they would not |
| `days` | every day | `["mon", "tue", "wed", "thu", "fri", "sat", "sun"]`: the days it opens on |
| `at_once` | `1` | how many of its held runs go at once, at most 64 |
| `keep_awake` | `false` | keeps the machine from sleeping when idle while one of its held runs goes (a closed lid still sleeps): `caffeinate` on macOS, `systemd-inhibit` on Linux, found on `PATH` past lt's shims; waits for `lt allow` where a project's file sets it |

### `[queue.held]`: runs held for later

| Key | Default | What it does |
| --- | --- | --- |
| `enabled` | `true` | `false`: no run is held, `lt queue hold` and `held` say so, and no stamp says when one would start; `show` and `cancel` still work |
| `env` | `[]` | `["CARGO_TARGET_DIR"]`: variables a held run keeps as they were when it was held (unset where they were unset), whatever the environment that later starts it has. Refused here: `PATH` (kept by lt itself, as held, the shims first) and lt's own `LINEAR_TIME_*` (of which a held run keeps `LINEAR_TIME_CONFIG` and `LINEAR_TIME_GROUP`, and no other) |
| `max_retries` | `1` | how many times `lt queue retry N` may hold an ended (or stopped) run again, from 0 to 10; a larger value than a farther level's from a file not allowed waits for `lt allow` |
| `notes` | `"optional"` | whether `lt queue hold` takes `--notes FILE`: `"none"` (refused if given), `"optional"`, `"required"`; from a file not allowed, it waits for `lt allow` where it changes a farther level's. A run held by its class's `defer` holds none, and is not refused for it |
| `notes_headings` | `[]` | headings a hold's notes must hold (`# TEXT` or `## TEXT`), each with text under it; waits for `lt allow` as `notes` does |
| `notes_template` | none | a file inside the project, relative to its root, printed by `lt queue notes --template`; a section of it left unchanged in a hold's notes is refused |
| `on_end` | none | `["PROGRAM", "ARG", ...]`: a program run after each held run's attempt ends (ended, stopped, lost, or left for good), with `{id}`, `{asker}`, `{exit}`, `{state}` and `{report}` filled in its arguments; words, never a shell; it waits for `lt allow` from a project's file ([handing over](queue/held.md#handing-over)) |

What `env` names is written to disk as it is, in a file readable by you alone; so name no
variable that holds a secret.

lt 1.0 refuses a file that holds `[queue.windows.NAME]` or `[queue.held]`: see [read by lt
1.0](#read-by-lt-10).

### `[queues.NAME]`

A queue of its own, for a group that names it with `uses_queue`: it takes every key of
`[queue]` and its classes. Groups, windows and held runs are `[queue]`'s alone.

## Read by lt 1.0

lt reads its configuration strictly: a key it does not know is an error, never passed over. So
lt 1.0 refuses a file that holds any key added in 1.1, whole, at every command (exit 2), naming
the file and the line:

- `[queue.windows.NAME]` or `[queue.held]`:

  ```text
  lt now: /path/to/linear-time.toml: TOML parse error at line 1, column 8
    |
  1 | [queue.windows.night]
    |        ^^^^^^^
  unknown field `windows`, expected one of `enabled`, `poll`, `max_wait`, `then`, `say`, `dir`, `age_step`, `group`, `classes`, `groups`
  ```

  (or ``unknown field `held` `` with the same list);
- `[await]`: ``unknown field `await`, expected one of `root`, `time`, `data`, `timer`,
  `issues`, `trackers`, `queue`, `queues` ``;
- a class's `defer` (`[queue.classes.NAME] defer`): ``unknown field `defer`, expected one of
  `when`, `kinds`, `calls`, `at_once`, `load_under`, `free_disk`, `beside`, `max_wait`, `then`,
  `policy`, `max_slowdown`, `background` ``. A project's class may name a window your own file
  sets: the project's file is refused all the same.

A shim's `defer = false` (`lt shims add --no-defer`) is refused by lt 1.0 in its shims file
alone: `lt shims` fails on that file (``unknown field `defer`, expected one of `group`, `runs`,
...``), `lt doctor` fails `config.parse`, and the shims that file defines run untimed; other
commands go on.

Where a project's files are read by people who may still have 1.0, put these keys in your own
files (`~/.config/linear-time/config.toml`, and your own shims) until they have upgraded.
