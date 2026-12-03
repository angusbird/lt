# What is kept, and where

Part of [linear-time](../README.md)'s documentation.


**Nothing that `lt` runs, sends, or shows as what a tracker said is kept where a repository
can put it.** The project holds only the record; the rest is yours, in your own directories,
one per checkout, named by the project's real root (`<name>-<hash>`, the hash of its real path: two
clones are two, a root reached through a link is the same one).

In the project, under `[data] dir` (`.linear-time/` by default, beside `linear-time.toml`):

| Path | What | Commit it? |
| --- | --- | --- |
| `runs/runs-<machine>-<YYYY-MM>.jsonl` | the record of runs, one JSON line per run; a held run's line also keeps its number (`held`), its `window`, how long it was held (`held_minutes`) and what it is for (`for`, redacted as it is printed; since 1.1), as a run's `--note` is kept | yes, to share history between machines and clones: so write in `--for` and `--note` nothing you would not share |
| `runs/machines.json` | what each machine name stands for | yes |
| `runs/archive/` | months kept whole under `over = "archive"` | no |

**The record is whatever the repository holds, and is meant to be.** A record you cloned holds runs
made on other machines, by other people, and whatever its committers chose to put in it. Its
runs move your estimates (`lt estimate`, `{{estimate K}}` and `{{ends K}}` in what you post),
`{{start K}}`, `{{end K}}` and `{{took K}}`, and the queue's expected starts. They do nothing
else: no command runs, posts, or shows something as a tracker's because of them. Where you do not
trust a repository's history, `[data] dir` names another directory for your record (it waits
for `lt allow` where it leads out of the project), or remove the clone's months before your
own runs build on them. The model made from the record (`model.json`) is kept in your cache,
never in the project, and is made again whenever one of the record's files changes size or
modification time; a file changed with neither changing leaves the model as it was until the
next rebuild, which `lt rebuild` forces.

In your state, `~/.local/state/linear-time/projects/<name>-<hash>/` (or under
`$XDG_STATE_HOME`), with `project.json` naming the root it is for:

| Path | What |
| --- | --- |
| `issues/<tracker>/` | the copy (`lt issue path`): `raw/` (what the tracker returned), `items/` (the same as one shape for every tracker), the pages, the index, `archive/` (old items, compressed), the writes waiting to be sent, when you last brought it up to date |
| `shims/` | the installed shims, the directory put on `PATH` (`lt shims path`) |
| `runs/starts-<machine>-<YYYY-MM>.jsonl` | a line as each run starts, for `{{due}}` and runs in flight; an `end` line as each ends, with its `exit` and `t1` (since 1.1; `lt await` reads it); and a `left` line for a run that leaves without running (since 1.1), with its id (since 1.1), kind, class, group, how long it waited, and `why`, one of: `leave` (`lt queue leave` took it out), `gave-up` (`max_wait` passed with `then = "fail"`), `until` (a held run its window's `until` passed; it stays held for the next opening), `outside` (a held run whose directory now leads out of the checkout), `gone` (a held run whose directory is gone or is no directory) and `failed` (a held run whose start failed after its claim, before its command; it stays held); `leave`, `gave-up`, `until` and `failed` keep a held run held, `outside` and `gone` end it; a held run's line names its number and window |
| `held/<N>/` | a run held for later ([held runs](queue/held.md)): `run.json`, what it runs and why, written once (a run its class deferred keeps there the id it had, `deferred.run`, which `lt await ID` reads; since 1.1); `events.jsonl`, a line each time its state changes (`held`, `cancelled`, `running` just before its command starts, `group` with its command's process group, `ended` with its exit, `left` with its `why` as in the start lines', `set-aside`, `stopped` with who stopped it, `retried` with who asked; since 1.1), each line a start or its stop writes carrying the start's number (`attempt`, from 1) and `retried` the number it closes (a run's state is its latest attempt's: a line of an earlier attempt, and a `stopped` written after its own attempt's `ended`, are history); `claims/K.json`, each attempt's claim, set aside once that attempt is over or has left the queue, K its attempt; `notes.md`, the notes it was held with (`--notes`, readable by you alone, never changed). `run.json` keeps the command as it was given (a token on its command line included) and the values of the variables `[queue.held] env` names, readable by you alone; what lt prints of it is redacted |
| `held/<N>/report.md`, `held/<N>/marks.jsonl` | the latest report of a held run that is over (`lt queue report N FILE`; whole, readable by you alone, replaced by a later one), and its marks, one line each (`reported` with the report's SHA-256, `acknowledged`; each with its time, who and the attempt it is of), which never change its state (since 1.1) |
| `held/<N>/hook.log` | what `[queue.held] on_end` said each time it ran for the run, each run headed by its time and attempt (cut to its last 256 KiB once past 1 MiB); its exit is on a `hook` line of `marks.jsonl` (since 1.1) |
| `held/<N>/keeper.log` | what the keeper of a `keep_awake` window said while it held the run (begun again at each start; its last 4 KiB said where it refused) (since 1.1) |
| `held/<N>/claim.json`, `held/<N>/claims/`, `held/<N>/log` | who started a held run (its process, host, time and attempt, where its output begins in `log`, and the version of the lt that made it, both since 1.1.1; made once, so one starter alone starts it), the claims set aside (each attempt's, once it is over or has left the queue), and its output as the drain kept it, each attempt's after the last (since 1.1) |
| `held/removing/<N>/` | a half-written run's directory taken aside by `lt queue held --remove-half` between its two steps (taken out of the runs' place, looked at again for a `run.json`, then removed): there for a moment, and put back where a `run.json` appeared meanwhile. One left behind (the command stopped between its steps) is no run, and `lt doctor` names it: look at it; where it holds a `run.json`, move it back to `held/<N>/`, else remove it (since 1.1) |
| `held/drain/<window>.lock`, `.pid` | a drain's lock on its window, and the process holding it (since 1.1) |
| `held/config.json` | the configuration the checkout's held runs were held under (`LINEAR_TIME_CONFIG`'s value as an absolute path, made from the working directory of the hold, or none), written when one is held and none is still held; a hold under another is refused (since 1.1) |
| `nested-said` | the last 16 runs whose nested runs asked to queue were told they do not wait (each by its process group and when its leader started, one a line), so it is said once inside each run, several going at once included (since 1.1.1) |
| `classes-said` | the classes of project files not yet allowed that a run last said it was classed without (each file and its SHA-256, hashed together), so that line is said once for each file and content (since 1.1) |

Beside the projects, in `~/.local/state/linear-time/` (or under `$XDG_STATE_HOME`): `queue/`,
the default queue's tickets, one a run waiting or going through it (a queue's `dir` names
another; [the queue](queue/README.md)); `drain-wait.lock`, the lock of `lt queue drain --wait`, one a user, and `drain-wait.pid`, the
waiter holding it (its pid and start, which `lt doctor` reads without taking the lock); and `drain-wait.log`, where a
login item running it sends its words and its drains', cut in place to its last 256 KiB once
past 1 MiB (since 1.1).

In your cache, `~/.cache/linear-time/projects/<name>-<hash>/`: `model.json` and
`neighbours*.bin`, the tree and the model, made again from the record.

**The pages in the project, if you want them** (to read in an editor, or to commit):
`pages = "docs/issues"` in a tracker's table writes the copy's pages there too, after each
update. **Give it a directory of its own**: lt writes `README.md`, `open.md`, `closed.md`,
`labels.md`, `milestones.md` and a page for each item there. From a project's file it waits
for `lt allow`, as anything that writes into a directory does. A directory that already holds
files is refused at the first export until you give it to lt with `lt issue pages --claim`.
Each page begins with a line saying it is lt's copy and when it was written. lt writes over,
or removes, only a file that is byte for byte what it wrote there (it keeps the hash of each
beside the copy): a file of yours, or one of its pages you changed, is left as you left it,
named once, and that page is not exported; `lt issue pages` and `lt doctor` list them. **lt
never reads that directory as the tracker's**: what a repository commits there is never shown
(`lt issue view`, `list`, `search` and `sql` read the copy in your state), and a link there is
never followed.

`lt state path` prints this checkout's directory, and `lt state list` every one you have:
where its checkout is (here, gone, not mounted now, or replaced), how many writes wait in it,
and which repository it is. **The state is checked against its checkout at every use.** Its
`project.json` keeps the repository's identity (its oldest root commit, `git:<commit>`; a
project with no git, `name:<its directory's name>`) and a mark of the checkout (its `.git`'s
inode and birth time), so a repository removed and another made at the same path (a clone
into a path just used) is found: the old state is set aside, beside the others as
`<dir>-other-1`, said once with what it holds, and the new checkout starts with its own.
Nothing in a set-aside state is ever sent or shown here. A shallow clone's oldest commit is
where its history was cut, so it is another identity than a full clone of the same
repository: two states, as two clones always are.

**Every copy and every waiting write records the tracker it is for** (`github
https://github.com/owner/name`, or a files tracker's directory). A write queued for another
tracker than the one configured now (you changed `repo`, or the write came with a state from
elsewhere) is held and never sent there: `lt issue pending` shows it as HELD, and `lt issue
pending --drop N` removes it; make it again if it is still wanted. A write queued by an `lt`
from before it kept addresses has none: it is held too, shown with what can be told (the
tracker's name it was queued under, where it was queued from), and sent only once you say
which tracker it was for, where that is the one configured now: `lt issue pending --resend N
--to 'github https://github.com/owner/name'` (the address as `lt issue pending` shows it).
A copy made of another tracker is made again from this one before anything is read from it.

**A checkout moved or renamed** has a new real path, so a new directory. Where the old one
holds writes waiting, the first `lt` there says so once; `lt state adopt DIR` shows what it
holds (the writes, by tracker, and the copies) and `lt state adopt --yes DIR` takes it
(renamed to the new key, its record rewritten). Adopt refuses the state of another
repository, and one whose checkout is still there; it refuses too where this checkout has a
state of its own already (`lt state remove` it first, if nothing in it is wanted). A state
with nothing waiting is not news at a run: a workflow that makes a worktree for each task and
removes it leaves one each time, which `lt doctor` counts and `lt state remove DIR` removes
(`--force` where writes wait in it, or its checkout is still here). A root on a drive not
mounted now is not gone, and is never offered to another checkout.

**A project from before this layout** (with `.linear-time/issues/` or `.linear-time/shims/`)
is told once, and `lt doctor` names it: those directories are no longer read, a store of
writes left waiting in one is never sent (look at it, and make again what is still wanted),
and the shims are installed again with `lt shims install`, the old directory taken off
`PATH`. Nothing in them is carried over: what a repository could have put there is never
trusted.

**The record keeps the words of each command** you run through `lt` (up to 40, `argv` under
`[timer.log]`), and the record is meant to be committed: anyone who can read the repository
reads them. Credentials are replaced by `<secret>` (flags and variables named for a
password, token, key or secret; a URL's password; `-u user:password`; `mysql -pSECRET`;
`sshpass -p`; a header whose name says key, token, secret or authorization; and the shapes
of the common services' keys), the project's root is written `…` and your home `~`, and
`[timer.log.redact]` names patterns of your own. What no pattern knows is kept as typed.
`argv = 0` keeps none of these words; the run's signature (`sig`: the command's first 120
characters, redacted the same way, with numbers, hashes and paths written short), which the
estimates group runs by, is kept whatever `argv` says.

One file per machine per month, each line appended in a single write, without a lock: two
agents timing runs at once cannot tear a line or lose one, and copies merged from several machines never
meet in one file. **The record's caps** (`[timer.log] keep_runs`, `keep_bytes`,
`keep_for`) are checked after a run is kept. Past one, the oldest months are summarised: one
line per call, with its count and spread, and its newest three runs kept whole, so the
estimates lose nothing they used. Summarising is the one case in which a log file is
rewritten (by rename, under a lock; never the present month or the one before). With `over
= "drop"` the oldest months go instead. With `over = "archive"` each is summarised as above
and also kept whole, gzipped, in `runs/archive/<machine>-<month>.jsonl.gz` (`zcat` reads it),
for `lt backtest --archived` and `lt rebuild --archived`, which read it in place of the
month's summary; nothing else reads it, and it counts toward no cap. The model `lt rebuild
--archived` makes is that command's answer alone: it is not kept, and no estimate rests on it. Not the default: the
summaries keep what an estimate uses, and a compressed file merges badly in git (the
`.gitignore` block of [Set up a project](setup.md) leaves `runs/archive/` out). `lt log status` shows where the record
stands.

A run's start is kept apart from the record (in your state, per checkout) until its end is.
An `lt` killed outright, a machine stopped, or an older `lt` (whose short calls were never
closed) leaves starts with no end, which `lt doctor` counts by kind. `lt log close-gone` closes
those begun here more than a day ago (`--older DAYS`) whose `lt` is gone and whose command left
nothing running, by an end line beside them; it never closes one of another machine, one whose
`lt` is there, or one whose command's processes still run, and says each it left and why.
`--dry-run` says what it would close. `lt doctor` also warns of a run going three times its
estimate and a quarter of an hour past it, and `lt queue` says how far past its expected end a
run is.

Words of a command can be kept out of the record: credentials (`--password X`, `--token=X`
and the like) always are, and `[timer.log.redact]` names patterns of your own.

Outside the project: the user's level ([levels](levels.md)), the trust store at
`$XDG_STATE_HOME/linear-time/trust.json` (`~/.local/state/...`), and the user's shims and
model under `$XDG_DATA_HOME/linear-time/` (`~/.local/share/...`).
