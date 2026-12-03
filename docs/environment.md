# Environment variables and exit statuses

Part of [linear-time](../README.md)'s documentation.

The variables `lt` reads, what git's own variables do to it, how a run is stopped, and what
each exit status means.

| Variable | What it does |
| --- | --- |
| `LINEAR_TIME_ZONE` | the zone, over every file |
| `LINEAR_TIME_CONFIG` | one configuration file, read in place of the project's and every directory's (your own file still applies) |
| `LINEAR_TIME_SHIMS=off` | every shim steps aside |
| `LINEAR_TIME_MACHINE` | the name the record keeps this machine under |
| `LINEAR_TIME_GROUP` | the [group](queue/README.md) of every run started from here that names none |
| `LINEAR_TIME_ASKER` | who asks, where `--asker` is not given: kept by `lt queue hold` and by a run its class defers, and read by `lt queue mine` ([held runs](queue/held.md)) |
| `LINEAR_TIME_HOOK` | set by lt for a held run's `on_end` hook: the run's number; a held run's end written where it is set runs no hook. Never set it by hand |
| `LINEAR_TIME_DEPTH` | set by a timed run for what it starts (a nested run never queues, since it could wait on the run it is inside; one asked to, by `--queue` or its shim, says so on standard error once inside that run); never set it by hand |
| `LINEAR_TIME_LOCK_WAIT` | seconds to wait for the copy's lock, and for another lt's sending of waiting writes before `lt issue pending --drop` or `--made` (60) |
| `LINEAR_TIME_FAKE_NOW` | an ISO time the clock stands still at, for tests and nothing else (a time set there is a time typed): while it is set nothing is sent to a tracker (a write is refused, one that waits keeps waiting) and `lt run` says its record is written with that time |

Exit statuses: `0` done; `2` refused or failed (`lt`'s own error, said on standard error,
such as a placeholder not filled, a post refused, or `lt model build` with too few runs to
build from); for `lt run`, `lt stamp -- CMD` and the shims, the command's own status (127
where it was not found, 128 plus the signal where one ended it); `75` for a run that waited
its turn as long as `max_wait` allows with `then = "fail"`, and was not run (try again later:
it is `EX_TEMPFAIL` of `sysexits.h`); `79` for a run taken out of the queue while it waited
(`lt queue leave`), and not run (`lt`'s own, outside `sysexits.h`'s range); `77` for a run its
class deferred to a window, held for it and not run (`defer`; never to be tried again by its
caller, the window's drain starts it: [held runs](queue/held.md#deferred-by-its-class)). `lt
queue cancel` exits `1` where a run being started was started by an earlier lt before it could
be taken out, and `cancel --running` where something of the run may still be running;
`lt queue drain` exits `1` where a run it started failed, and `drain --wait` where its own
program was replaced under it ([held runs](queue/held.md)). `lt await` has
its own: `0` the run ended (or, with `--status`, the run's own exit), `75` still going past its
estimate, `124` its `--max` passed, `77` the run will not run, `2` not found
([waiting on a run](await.md#its-exit)).

**git's variables.** `lt` asks git about the directory it is run in: a `GIT_DIR`,
`GIT_WORK_TREE` or `GIT_INDEX_FILE` set by a hook or by hand does not redirect it. Its own git
reads (a run's commit and working tree, the checkout's identity, `{{commit}}`) run without
git's repository-local variables, the ones `git rev-parse --local-env-vars` lists, `-c`'s among
them. Your git configuration and credentials (`HOME`, `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_SYSTEM`,
`GIT_CONFIG_NOSYSTEM`, `GIT_SSH_COMMAND`, `GIT_ASKPASS`) and `GIT_CEILING_DIRECTORIES` are
used as they are. A command `lt run` or a shim starts keeps its whole environment. `lt doctor`
says which of these are set (`data.git_env`).

**Stopping a run.** A signal that stops `lt run` (SIGTERM, SIGINT, SIGHUP: a timeout's, a
session's kill, ^C) is passed to the command. Where `lt` is not the terminal's foreground job
(an agent's shell, CI, a script), the command has a process group of its own and the signal
goes to the whole group, so a script's cargo and cargo's rustc stop with it; once the command
has ended, whatever is left of its group gets SIGTERM and, after `[timer] stop_grace` seconds
(5), SIGKILL, so nothing of a stopped build is left holding a lock. At a terminal's foreground
the command stays in `lt`'s group, so ^C and ^Z reach it as they reach `lt`, and an editor it
opens has the terminal. Two things this cannot reach: an `lt` killed outright (SIGKILL)
forwards nothing, and `lt doctor` then names the group its command was given and how to stop
it (`kill -TERM -GROUP`); a queued run's ticket then holds its class while that group has a
process left, since what is left may hold what the class guards, and `lt queue` says how to end
them or let them run without holding it (`lt queue leave --pid PID`); and a process that makes a session of its own (`setsid`, a daemon)
has left the group and is not swept.
A write that was queued, not sent, exits `0` and says so. `lt doctor` exits `2` for what stops something working
and `0` otherwise, warnings and all (`1` for warnings with `--strict`).
