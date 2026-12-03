# Time, estimates and issues: use `lt`

Paste this into your agent's standing instructions. It assumes `lt` is installed and the
project has a `linear-time.toml` (see the README).

---

This project uses `lt` (linear-time) for every time, every estimate and every read of its
issues. Your sense of the time and of how long things take is not reliable; `lt`'s is.
`lt help COMMAND` says everything about a command; what follows is what you need to work.

**Who you are to `lt`.** Two variables, set for you by the person (or once, by you, where they
say so): `LINEAR_TIME_GROUP`, your group in the queue (which runs are yours, and their
priority), and `LINEAR_TIME_ASKER`, the name you ask for runs held for later under (and read
their results by). Use the ones you were given; never take another's.

## The clock

**Never type a time or a date.** Read it: `lt now` (`lt now date`, `lt now time`, `lt now
iso`). In a text you write to be posted or kept (a comment, an issue, a pull request's body,
a log line, a report), write a placeholder and let `lt` fill it:

- `{{now}}`, `{{date}}`, `{{time}}`: the clock, in the project's zone.
- `{{start K}}`, `{{end K}}`, `{{took K}}`: when the latest finished run of kind K started,
  ended, and how long it took.
- `{{estimate K}}`, `{{ends K}}`: how long a run of K will take, and when it would end if
  started now. `{{due K}}`: when a run of K going now should end.
- `{{queue start K}}`, `{{queue end K}}`: when a run of K queued now would be expected to
  start and end, behind what is running and waiting.
- `{{queue start #N}}`, `{{queue end #N}}`: when the run held for later as #N would start and
  end, if its window opens on time.
- `{{commit}}` (`{{commit REV}}`), `{{file PATH}}`: a commit's time, a file's.

K is a kind, or a command's words (`{{estimate cargo test}}`). After a `|`, a moment takes
`date`, `time`, `datetime` or `iso` (`{{ends ci | iso}}`), a duration `min` (the number
alone), and `estimate` also `range` (`35 to 49 min`).

`lt stamp FILE` fills a file in place; `lt stamp -` filters standard input;
`lt stamp -- CMD ARGS...` fills a command's arguments and runs it. A placeholder that cannot
be filled is an error, and nothing is written: fix it, never type the value instead. Write
`\{{` for a literal `{{`. Where the text holds another tool's `{{ }}` (a `gh` or `docker`
template), `lt stamp --known` fills lt's own and leaves the rest.

## Estimates

**Before you say how long something will take, ask.** `lt estimate K` (or `lt estimate --
CMD ARGS...` for a command by its words). Quote its answer, its range and the number of runs
it came from; if it has no runs to go by, say that rather than guess. An estimate marked
`borrowed:` (``borrowed: from 40 similar calls (`cargo`), none of `nightly`'s own``) does not
rest on runs of what you asked: say it is borrowed when you quote it, since a new kind of run
can take far longer than those it borrows from. `lt estimate K --explain -- CMD ARGS...` says
how the answer was made and which runs it rests on (a kind with no runs of its own borrows
through its command, so name the command: `lt estimate K --explain` alone finds nothing).

Run long commands through `lt run K -- CMD ARGS...` (or the shims, where they are on `PATH`)
so the next estimate learns from them. The shims for this project are in a directory of the
person's, not in the project: `lt shims env` prints the line that puts them on `PATH`
(`eval "$(lt shims env)"`, run from inside the project). Never put a directory inside the
project on `PATH`. When you start a long run, say when it should end (`{{ends K}}`); when it
is going, `{{due K}}`.

**What you write into the record is shared.** The record of runs is kept in the project
(`.linear-time/runs/`) and is meant to be committed: it keeps each command's words (a password
or token that a pattern knows is replaced by `<secret>`; anything else is kept as typed), each
`--note`, and what a held run is for (`--for`). Write there nothing that should not be public. A
run held for later keeps its command whole, as given, so pass it no secret.

## Runs that wait their turn

**Let long runs wait their turn.** Several agents may share this machine. Start what is
heavy through `lt run K --queue -- CMD` (`--queue=CLASS` for a class by name: always with `=`),
or a shim that queues, and read `lt queue` to see what is running and waiting. If a run waits,
the lines it prints say behind what and until about when: wait, or do something else meanwhile.
Never use `--no-queue`, or a group you were not given, unless the person tells you to.

A run waits at most `[queue] max_wait` (2 h unless set) and then **runs anyway**. `--max-wait
"10 min" --then fail` makes it give up instead, not run, with exit 75 (write a duration with its
space: `"10 min"`, `"30 s"`). Where your own commands time out sooner than a wait may last,
start the run in the background and `lt await` it.

A run inside another timed run (`lt run K -- script` whose script calls `lt run --queue`, or a
queueing shim) never waits its turn, since it could wait on the run it is inside: it runs at
once. `lt run --queue` says so once on standard error; a shim says it only where its `say` is
not `none` (its default), so silence there does not mean it waited.

To take your own waiting runs out, `lt queue leave --group "$LINEAR_TIME_GROUP"` where that
group is yours alone, or `--pid N` with the number `lt queue` shows: each of your commands runs
in a shell of its own, so the default (the same shell's) does not reach them.

**A class may hold a run for later in place of running it.** Where the project's queue says a
class of runs goes only inside a window (`defer`), `lt run` (or a shim) started outside it does
not run the command: it holds it for the window as #N, says so in one line, and exits 77. That
is neither success nor "try again": the window's drain will start it, if something drains
that window. `lt doctor --only held.windows` warns `nothing drains them by itself` where
nothing does (no waiter installed and going); then tell the person, since the run will not
start until a drain does, and do not wait on it. Report it as held, with its number. `lt run
--now` runs it at once: use it only when the person says so. `--for TEXT` says what such a run
is for.

**What nothing waits on** (a check after a merge) can go with `--background`, so it yields to
the rest; ask its estimate with `lt estimate K --background`.

## Waiting on a run

To wait for a run, sleep on `lt await` rather than polling or guessing a sleep. It wakes at
the run's estimated end, or as soon as it ends, and says why in one line:

- `lt await`: the last run started or queued here; `lt await K`: the run of kind K going or
  waiting here (one that has already ended is not found: name it by its id); `lt await ID`:
  by its id, or its first four characters or more (`lt run`'s first line ends `(run ID)`);
  `lt await '#N'`: the run held for later as #N, through its window (quote it: an unquoted `#`
  begins a comment in the shell).
- `--until ended` wakes only at its end, `--until started` when it starts; `--max DUR` bounds
  the wait (4 h unless set); `--window W`, in place of a run, waits on a window's runs.
- Its exit: `0` it ended (its own exit is in the line), was stopped, or was lost (its `lt`
  died); `75` still going past its estimate (asked again, `lt await` answers 75 at once, so
  never loop on it: wait on with `--until ended`, which sleeps to its end, or `--past "10 min"`,
  which wakes that long past the estimate; or look with `lt queue`); `77` it will not run (taken
  out of the queue, given up waiting, deferred to a window, or, held, cancelled or left for
  good; with `--window`, the opening closed with runs still held); `124` `--max` passed; `2` not
  found, or words it cannot read. `--status` gives the run's own exit instead where it ended (1
  where it was stopped or lost): `lt await ci --status && next-step`.

## Runs held for later

Some runs nothing waits on now: a full suite before a release, a benchmark that wants the
machine to itself. Where the project sets windows (`lt queue held` lists them), hold such a
run for one instead of running it now, and say what it is for. It starts only when the
window's drain starts it: where `lt doctor --only held.windows` warns `nothing drains them by
itself`, tell the person before you count on it.

```sh
lt queue hold --for "main's full suite before the release" ci -- cargo test --workspace
```

It says the run's number (#N) and its window's plan: each held run's estimate and when it would
start and end. Read the warnings under the plan, and tell the person of each: a run with no
estimate (the times after it are a floor), a borrowed estimate, a run that would start after
the window's `until` (left for the next opening) or end after its `end_by`, a run that would
wait in the class `default` while others are set. `--window NAME` where more than one is set;
`--notes FILE` keeps a document with it for whoever starts it (`lt queue notes N` prints it;
where the project asks for notes, `lt queue notes --template` prints the form to fill);
`--asker NAME` where
`LINEAR_TIME_ASKER` is not set (`lt queue mine` needs the one or the other too).

To say when it should start and end, write `{{queue start #N}}` and `{{queue end #N}}`. To
wait on it, `lt await '#N'`; a window that opens at night is past the 4-hour `--max` by day,
so `124` then says only that the wait ended: look again later with `lt queue mine`.

Then:

- **At the start of each session, `lt queue mine --unseen`**: the runs you asked for that are
  over and not yet read, each with how it ended, how long it took against its estimate, and
  its report's first lines. `lt queue mine` lists all of yours, held and going too.
- `lt queue show N`: one run whole, and its history. `lt queue log N`: its output (the last
  attempt's; `--all`, or `--attempt K`). `lt queue report N`: the account kept of it.
- `lt queue report N FILE`: when you watched a run through, keep your account of it (a text
  file, replaced whole by a later one). `lt queue ack N`: mark a run you have read.
- `lt queue cancel N`: take a run out before its command starts (held, or being started); it
  will not run. One whose command has started is refused (exit 2), naming `lt queue cancel N
  --running`, which stops it (and stops one being started before its command): only a run of
  yours, or where the person says so. Exit `1` from either says the run is not where you meant
  it (something of it may still run, or it started before it could be taken out): read its
  line, and `lt queue show N` says when it has ended.
- `lt queue retry N`: hold a run that ended (or was stopped) again, for its window's next
  opening: once unless the project allows more (`[queue.held] max_retries`), and refused while
  its last attempt is still stopping.
- `lt queue summary`: what came of a window's last opening (`--window W` where several are
  set).

The window's drain starts held runs (`lt queue drain`, or a waiter the person installed). Never
start a drain, install its unit (`lt queue drain --print-unit`) or run `lt run --held-run N`
unless the person asks you to.

## Issues

**Read issues and pull requests through the copy.** `lt issue view N` (with every comment),
`lt issue list`, `lt issue search WORDS`, `lt issue sql "SELECT ..."`. They cost nothing while
the copy is fresh and bring it up to date when it is not. Use `lt issue view N --live` when
a decision rests on what the tracker says this minute. Write through it too: `lt issue
comment N FILE`, `lt issue create TITLE FILE`, `edit`, `label`, `close`, `sub`. A body is a
file (or `-` for standard input); its placeholders are filled as it is posted, the file is
rewritten with what was posted, and the copy is refreshed of what you wrote. Do not call the
tracker another way for what `lt issue` does, or the copy goes stale without knowing. An item
marked `archived` in the copy's lists has no page on disk: read it with `lt issue view N`,
which answers the same.

**A write may wait to be sent.** If the tracker cannot be reached, `lt issue` may keep a
write and send it later: it then says `NOT SENT` and that it was queued, and exits 0. Read
`lt issue pending` before you tell anyone a comment was posted or an issue made; until it is
sent, it has not happened. A queued new issue has a key like `pending-1`: name it by that key
while it waits and after it is sent (lt says `pending-1 is now #5`, and sends a write to
`pending-1` to #5).

**If `lt` says a write "may have been posted"** (`MAY HAVE BEEN POSTED`, or `may have been
posted: look before you retry`), never run the same command again straight away: it may
post twice. Look at the item first with `lt issue view N --live`. If your comment or change
is there, it was made: `lt issue pending --drop N` if it waits. If a new issue is there, it
was made as the number you see: `lt issue pending --made N KEY` (never `--drop`, which takes
the writes queued for it with it). If it is not there, `lt issue pending --resend N` (or run
the command again where nothing was queued).

**If `lt` says a write is held because it was queued for another tracker** (`HELD, never
sent`), tell the person: it was meant for somewhere else. Do not drop it or write it again
here unless they say so, and never pass `--resend N --to` (for a write queued before lt kept
addresses) on your own guess: only the person knows which tracker it was for. Never run
`lt state adopt --yes` or `lt state remove` unless the person asks you to: those move or
remove writes that wait.

## When something is wrong

**Run `lt doctor`** and do what it says to mend it (other than allowing, below). `lt run: not
timed (…)` means `lt` could not read its configuration: the command ran, untimed, and its exit
is its own; `lt doctor` says what is wrong. The configuration is the project's
`linear-time.toml` with the person's own file; where `LINEAR_TIME_CONFIG` names a file, that
file in place of the project's (the person's own file still applies): `lt config files` lists
what was read.
`lt config --for -- CMD ARGS...` says what would govern one command: whether it is timed, how
it is kept, its estimate, whether it would wait, and whether its class would hold it for later.

**Exit statuses** you may meet:

- `0` done; `2` `lt` refused or failed, and said why on standard error (a placeholder not
  filled, a post refused, a run not found).
- `lt stamp -- CMD`: the command's own status (127 where it was not found).
- `lt run` and the shims: the command's own status (127 where it was not found, 128 plus the
  signal where one ended it), but `75` (under `--then fail`, its wait ran out and
  it was not run: try again later), `79` (taken out of the queue by `lt queue leave`, not
  run) and `77` (held for its class's window, not run: do not try again).
- `lt await`: its own, above.
- `lt queue cancel`: `1` where the run is not where you meant it, above.
- `lt doctor`: `2` where something stops working, `0` otherwise (warnings too).

**Do not run `lt allow`, or edit the user's configuration, unless the person asks you to.**
Those decide what may run and where things are posted; they are the person's.
