# Trust

Part of [linear-time](../README.md)'s documentation.


A project's or directory's file comes with the code you cloned, so what in it would run or
post something, write outside the project, or let runs wait less, go ahead of others or out
of the queue waits until you have said yes to it with `lt allow`. Each key is held by what
it does: what the file says is compared with what is in force without it (the farther
levels' value, else the key it falls back to, else what is built in), so a file may make
runs wait longer, or ask a tracker less, at once. Below, `{queue}` is `[queue]` or any
`[queues.NAME]`, `{requests}` is `[issues.requests]` or any `[trackers.NAME.requests]`, and
a key in no row applies at once:

<!-- The table of what waits: written from src/levels/trust.rs, held to it by a test. -->
| File | Key | Held back where | Because it |
| --- | --- | --- | --- |
| config | `data.dir` | it leads outside the project | keeps the record outside the project |
| config | `await.max` | it is larger than a farther level's, else the built-in | lets `lt await` sleep longer than a farther level does |
| config | `await.past` | it goes on past the estimate at all | lets `lt await` sleep past a run's estimate |
| config | `timer.log.redact.NAME` | it changes what a farther level set | changes a pattern a farther level set to keep words out of the record |
| config | `timer.log.keep_bytes` | it is larger than a farther level's, else the built-in | keeps a larger record than a farther level does, and reads a larger archive of it |
| config | `timer.model.share` | always | puts this project's command lines beside others' in the user's model |
| config | `timer.model.rebuild_budget_ms` | it is larger than a farther level's, else the built-in | spends more of a run's time building the model than a farther level does |
| config | `timer.model.max_bytes` | it is larger than a farther level's, else the built-in | keeps a larger model in the user's cache than a farther level does |
| config | `issues.default` | it changes what a farther level set | changes which tracker a farther level made the default |
| config | `{requests}.batch` | it is larger than a farther level's, else `issues.requests.batch`, else the built-in | asks the tracker for more at a time than a farther level does |
| config | `{requests}.at_once` | it is larger than a farther level's, else `issues.requests.at_once`, else the built-in | asks the tracker for more at a time than a farther level does |
| config | `{requests}.retry.times` | it is larger than a farther level's, else `issues.requests.retry.times`, else the built-in | asks the tracker again more often than a farther level does |
| config | `{requests}.min_interval` | it is smaller than a farther level's, else `issues.requests.min_interval`, else the built-in | asks the tracker more often than a farther level does |
| config | `{requests}.retry.first` | it is smaller than a farther level's, else `issues.requests.retry.first`, else the built-in | asks the tracker again sooner than a farther level does |
| config | `{requests}.retry.factor` | it is smaller than a farther level's, else `issues.requests.retry.factor`, else the built-in | asks the tracker again sooner than a farther level does |
| config | `{requests}.retry.at_most` | it is smaller than a farther level's, else `issues.requests.retry.at_most`, else the built-in | asks the tracker again sooner than a farther level does |
| config | `trackers.NAME.repo` | always | names where things are posted |
| config | `trackers.NAME.pages` | always | writes the copy's pages (README.md, open.md, closed.md, labels.md, milestones.md and one a item) into a directory |
| config | `trackers.NAME.dir` | it leads outside the project | keeps a tracker's items outside the project |
| config | `trackers.NAME.dir` | it changes what a farther level set, of a `trackers.NAME` a farther level sets | moves where a farther level's tracker keeps its items |
| config | `trackers.NAME.kind` | it changes what a farther level set, of a `trackers.NAME` a farther level sets | makes a farther level's tracker another kind |
| config | `trackers.NAME.read_only` | it is `false` | lets a tracker a farther level keeps read-only be written to |
| config | `trackers.NAME.stale_minutes` | it is smaller than a farther level's, else the built-in | reads the tracker more often than a farther level does |
| config | `trackers.NAME.mark` | it changes what a farther level set | changes a mark a farther level set |
| config | `trackers.NAME.refuse.NAME` | it changes what a farther level set | changes a pattern a farther level set |
| config | `{queue}.enabled` | it is `false` | lets runs go without waiting |
| config | `{queue}.dir` | always | moves where runs queue |
| config | `{queue}.max_wait` | it is smaller than a farther level's, else the built-in | lets a waiting run go sooner than a farther level does |
| config | `{queue}.then` | it is `"run"` | lets a run that has waited its longest go where a farther level fails it |
| config | `{queue}.age_step` | it is smaller than a farther level's, else the built-in | lets a waiting run overtake others sooner than a farther level does |
| config | `queue.windows.NAME.from` | it changes what a farther level set, of a `queue.windows.NAME` a farther level sets | changes when a farther level's window starts held runs, or how many at once |
| config | `queue.windows.NAME.until` | it changes what a farther level set, of a `queue.windows.NAME` a farther level sets | changes when a farther level's window starts held runs, or how many at once |
| config | `queue.windows.NAME.end_by` | it changes what a farther level set, of a `queue.windows.NAME` a farther level sets | changes when a farther level's window starts held runs, or how many at once |
| config | `queue.windows.NAME.days` | it changes what a farther level set, of a `queue.windows.NAME` a farther level sets | changes when a farther level's window starts held runs, or how many at once |
| config | `queue.windows.NAME.at_once` | it changes what a farther level set, of a `queue.windows.NAME` a farther level sets | changes when a farther level's window starts held runs, or how many at once |
| config | `queue.windows.NAME.keep_awake` | always | starts a program that keeps the machine awake while a held run goes |
| config | `queue.held.enabled` | it is `true` | turns held runs back on where a farther level turned them off |
| config | `queue.held.env` | always | writes the values of the variables it names to disk with each run held |
| config | `queue.held.on_end` | always | runs a program after each held run's end |
| config | `queue.held.max_retries` | it is larger than a farther level's, else the built-in | lets an ended run be held again more times than a farther level does |
| config | `queue.held.notes` | it changes what a farther level set | changes what a farther level asks of a held run's notes |
| config | `queue.held.notes_headings` | it changes what a farther level set | changes what a farther level asks of a held run's notes |
| config | `queue.held.notes_template` | it leads outside the project | names a template for notes outside the project |
| config | `queue.group` | it changes what a farther level set, of a `queue.groups` a farther level sets | puts runs in another group than a farther level does |
| config | `{queue}.classes.NAME.KEY` | always | sets a class of the queue: which runs wait together, and how many go at once |
| config | `queue.groups.NAME.exempt` | it is `true` | lets a group's runs never wait |
| config | `queue.groups.NAME.uses_queue` | always | moves a group out of the queue others wait in |
| config | `queue.groups.NAME.class` | it is `"auto"` | lets a group's runs start beside others where the record says it pays |
| config | `queue.groups.NAME.class` | it changes what a farther level set, of a `queue.groups.NAME` a farther level sets | puts a farther level's group's runs in another class |
| config | `queue.groups.NAME.tiers` | a tier's priority is above 0 | ranks a group's runs above the default |
| config | `queue.groups.NAME.exclusive` | it is `false` | lets a group's runs go beside others where a farther level runs them alone |
| config | `queue.groups.NAME.max_wait` | it is smaller than a farther level's, else `queue.max_wait`, else the built-in | lets a waiting run go sooner than a farther level does |
| config | `queue.groups.NAME.then` | it is `"run"` | lets a run that has waited its longest go where a farther level fails it |
| shims | `shims.NAME.runs` | always | runs a program the file names |
| shims | `shims.NAME.real` | always | names the program run in place of the one called |
| shims | `shims.NAME.stamp` | always | fills placeholders in a call's arguments before it runs |
| shims | `shims.NAME.queue` | it is anything but `true` | takes its runs out of the queue, or into a class of its choosing |
| shims | `shims.NAME.exclusive` | it is `false` | lets its runs go beside others where a farther level runs them alone |
| shims | `shims.NAME.priority` | it is larger than a farther level's, else the built-in | ranks its runs above a farther level's |
| shims | `shims.NAME.max_wait` | it is smaller than a farther level's, else the built-in | lets a waiting run go sooner than a farther level does |
| shims | `shims.NAME.then` | it is `"run"` | lets a run that has waited its longest go where a farther level fails it |
| shims | `shims.NAME.enabled` | it is `false`, of a `shims.NAME` a farther level sets | times fewer of a farther level's shim's calls, which then do not wait |
| shims | `shims.NAME.background` | it is `false`, of a `shims.NAME` a farther level sets | gives a shim's runs the usual priority where a farther level puts them in the background |
| shims | `shims.NAME.defer` | it is `false`, of a `shims.NAME` a farther level sets | runs its calls now where a farther level's class defers them to a window |
| shims | `shims.NAME.tty_only` | it is `true`, of a `shims.NAME` a farther level sets | times fewer of a farther level's shim's calls, which then do not wait |
| shims | `shims.NAME.only` | it changes what a farther level set, of a `shims.NAME` a farther level sets | times fewer of a farther level's shim's calls, which then do not wait |
| shims | `shims.NAME.skip` | it changes what a farther level set, of a `shims.NAME` a farther level sets | times fewer of a farther level's shim's calls, which then do not wait |
| shims | `shims.NAME.nested` | it is `"pass"`, of a `shims.NAME` a farther level sets | times fewer of a farther level's shim's calls, which then do not wait |
| shims | `shims.NAME.group` | it changes what a farther level set, of a `shims.NAME` a farther level sets | puts a farther level's shim's runs in another group |
| shims | `shims.NAME.kind` | it changes what a farther level set, of a `shims.NAME` a farther level sets | gives a farther level's shim's runs another kind, by which a class may make them wait or defer them |
| shims | `groups.NAME.enabled` | it is `false` | switches off every shim of the group, whichever level defines it |

**A window, for a drain.** A `queue.windows.NAME` that no farther level sets applies at once,
since a window only makes runs wait. A drain of held runs starts them by it, so a drain reads a
window only from your own levels and from project files (the project's own, or a
directory's) you have allowed: a window that a file never allowed sets or changes starts
nothing by a drain, which refuses it, naming the file and `lt allow`; and a drain refuses to
run under a file you allowed that has changed since ([held runs](queue/held.md)).

**A run deferred to a window.** A class's `defer` holds a run of yours for a window in place of
running it, so no run is deferred while any linear-time file that applies to it (the project's,
a directory's, with the shims file beside each) is not allowed, or has changed since: the run
goes now, naming the file. Allowing a project trusts its record too, which `lt allow` does not
read: runs the project commits to its record later, after you allowed it, can move one of yours
into a class that defers by expected length (`when`), and nothing asks you again
([deferred by its class](queue/held.md#deferred-by-its-class)).

**What is held back is still read.** A key's shape is no matter of trust: every key of a file
is checked as the file is read, held back or not, so a malformed value is refused by every
command at once, naming its file and key, never first on the day the file is allowed. And `lt
allow` reads the configuration as allowing would leave it before it asks: where any command
would then refuse it (a value malformed, a class's `defer` naming no window, `[issues] default`
naming no tracker, a shims file that does not read, a notes template that is a link leading out
of the project), it says why, beginning `not allowed:`, and allows nothing; a file a key names
that is not there yet is said in a line, and allowed. So no file `lt allow` accepts is refused
by a later command for what it says, or for where its paths lead when it was allowed: what is on
disk may change after, and the command that reads it then says so.

"Outside the project" is asked of the file
system, links followed: a data directory or a files tracker's `dir` that is a link leading
out of the project waits for `lt allow` like any other. Until then those are held back, and
`lt config files` and the commands that need them say so.

**Where `lt` writes.** One rule, kept in one place in the code. Inside a project `lt` writes
only the record, in its data directory (`.linear-time/runs/`, or under what `[data] dir`
names), in the level files
it keeps (`linear-time.toml` and `linear-time.shims.toml`), in a files tracker's directory,
and in what an allowed level names (a data directory or a queue's directory elsewhere);
outside it, only in your own directories of `lt`'s (under `~/.config`, `~/.local/state`,
`~/.local/share` and `~/.cache`, or the `XDG_*` ones) and in a path you name on the command
line. It never writes in a git directory (`.git/`, or the one a `.git` file or `GIT_DIR`
names), whatever names it, but for one case: a file you name to `lt stamp` (a `commit-msg`
hook's `lt stamp "$1"`, the message in `.git/`), never in its `hooks` nor git's own `config`. It follows no link below where it keeps its files, even one that
stays inside the project (a data directory elsewhere is named in `[data] dir`, not linked),
never writes through a link at the last component (a record's file, a lock, a page), and
writes nothing into a lock file. So a link committed in a cloned repository leads no write
anywhere else: the command says what it refused, and `lt doctor` names a link in the
record. What this does not stop: a directory is checked, then written into, by its path, so
another program already able to write in the project could swap a directory on the way for a
link between the two and lead that one write elsewhere. A cloned repository cannot do this;
its links are there before `lt` starts. What only restricts (`refuse` patterns, a
`mark`) applies at once, from any level. `lt allow` prints exactly what it would allow and
proceeds only at a terminal or with `--yes`; it remembers each file by the SHA-256 of it and of
its shims file, so a change of one byte that comes with a pull asks again. `lt deny` takes it back.

**`lt allow` protects a person from surprise, not from an agent with a shell.** An agent
that can run `lt allow --yes`, or edit your user's configuration, can allow anything. It
stops a cloned repository from quietly posting to a tracker or wrapping your programs; it
is not a sandbox.
