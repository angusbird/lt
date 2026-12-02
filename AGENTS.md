# Time, estimates and issues: use `lt`

Paste this into your agent's standing instructions. It assumes `lt` is installed and the
project has a `linear-time.toml` (see the README).

---

This project uses `lt` (linear-time) for every time, every estimate and every read of its
issues. Your sense of the time and of how long things take is not reliable; `lt`'s is.

**Never type a time or a date.** Read it: `lt now` (`lt now date`, `lt now time`, `lt now
iso`). In a text you write to be posted or kept (a comment, an issue, a pull request's body,
a log line, a report), write a placeholder and let `lt` fill it:

- `{{now}}`, `{{date}}`, `{{time}}`: the clock, in the project's zone.
- `{{start K}}`, `{{end K}}`, `{{took K}}`: when the latest run of kind K started, ended, and
  how long it took.
- `{{estimate K}}`, `{{ends K}}`: how long a run of K will take, and when it would end if
  started now. `{{due K}}`: when a run of K going now should end.
- `{{queue start K}}`, `{{queue end K}}`: when a run of K queued now would be expected to
  start and end, behind what is running and waiting.
- `{{commit}}`, `{{file PATH}}`: a commit's time, a file's.

`lt stamp FILE` fills a file in place; `lt stamp -` filters standard input;
`lt stamp -- CMD ARGS...` fills a command's arguments and runs it. A placeholder that cannot
be filled is an error, and nothing is written: fix it, never type the value instead. Write
`\{{` for a literal `{{`. Where the text holds another tool's `{{ }}` (a `gh` or `docker`
template), `lt stamp --known` fills lt's own and leaves the rest.

**Before you say how long something will take, ask.** `lt estimate K` (or `lt estimate --
CMD ARGS...` for a command by its words). Quote its answer, its range and the number of runs
it came from; if it has no runs to go by, say that rather than guess. Run long commands
through `lt run K -- CMD ARGS...` (or the shims, where they are on `PATH`) so the next
estimate learns from them. The shims for this project are in a directory of the person's,
not in the project: `lt shims env` prints the line that puts them on `PATH`
(`eval "$(lt shims env)"`, run from inside the project). Never put a directory inside the
project on `PATH`. When you start a long run, say when it should end (`{{ends K}}`); when it
is going, `{{due K}}`.

**Let long runs wait their turn.** Several agents may share this machine. Start what is
heavy through `lt run K --queue -- CMD` (or a shim that queues), and read `lt queue` to see
what is running and waiting. If a run waits, the lines it prints say behind what and until
about when: wait, or do something else meanwhile. Never use `--no-queue`, or a group you were
not given, unless the person tells you to. A run that gives up after its wait exits with
status 75: try it again later. One that exits with 79 was taken out of the queue by `lt
queue leave` (yours or someone else's) and did not run. To take your own waiting runs out,
`lt queue leave --group "$LINEAR_TIME_GROUP"` where that group is yours alone, or `--pid N` with the
number `lt queue` shows: each of your commands runs in a shell of its own, so the default (the
same shell's) does not reach them. To wait for a run you started, sleep on `lt await` (the last run started here), `lt await K`
or `lt await ID` (the id ends `lt run`'s first line) rather than polling or guessing a sleep:
it wakes at the run's estimated end, or as soon as it ends; exit 0 it ended (the run's own
exit is in its line), 75 still going past its estimate, 77 it left the queue unrun. What
nothing waits on (a check after a merge) can go with
`--background`, so it yields to the rest; ask its estimate with `lt estimate K --background`.

**Read issues and pull requests through the copy.** `lt issue view N` (with every comment),
`lt issue list`, `lt issue search WORDS`, `lt issue sql "SELECT ..."`. They cost nothing while
the copy is fresh and bring it up to date when it is not. Use `lt issue view N --live` when
a decision rests on what the tracker says this minute. Write through it too: `lt issue
comment N FILE`, `create`, `edit`, `label`, `close`, `sub`. A body's placeholders are filled
as it is posted, and the copy is refreshed of what you wrote. Do not call the tracker
another way for what `lt issue` does, or the copy goes stale without knowing. An item marked
`archived` in the copy's lists has no page on disk: read it with `lt issue view N`, which
answers the same.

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

**When something does not work as expected, run `lt doctor`** and do what it says to mend
it (other than allowing, below). `lt config --for -- CMD ARGS...` says what would govern one
command: whether it is timed, how it is kept, its estimate and whether it would wait.

**Do not run `lt allow`, or edit the user's configuration, unless the person asks you to.**
Those decide what may run and where things are posted; they are the person's.
