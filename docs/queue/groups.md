# Groups, tiers and what a waiter says

Part of [linear-time](../../README.md)'s documentation, under [the queue](README.md).

**Groups and tiers.** A group is everything one agent or person runs: `lt run --group G`, a
shim's `group`, else `LINEAR_TIME_GROUP` in the environment, else `[queue] group`. A group
can be exempt (it never waits, and others see its runs only as load), or rank its runs by
tiers, the first that holds giving the priority:

```toml
[queue.groups.agents]
tiers = [{ priority = 1, when = { expected_under = "1 min" } }, { priority = 0 }]
[queue.groups.editor]
exempt = true
```

Tier conditions are `expected_under`, `expected_over`, `load_under` and `load_over`. A tier
or priority above 0 set in a project's or directory's file does nothing until you `lt
allow` that file (it lets runs go ahead of others); `lt doctor` says so (`trust.held`). Waiters go
by priority, then by arrival. So that a low tier is never starved, a waiting ticket's
priority rises by one every `age_step` (10 min): past as many steps as the highest priority
above it, plus one, nothing that came after it goes first. A group may also set its runs'
`class`, `exclusive`, `max_wait` and `then`, and have a queue of its own (`[queue.groups.G]
uses_queue = "NAME"`, with `[queues.NAME]` taking `[queue]`'s keys): its runs then wait only
on each other, while the load and free disk stay the machine's.

**Said plainly.** A run not started through `lt` (a shim or `lt run`) is seen only as load,
so shim what is heavy. Groups rank those who cooperate: an agent that sets its own
environment names its own group. If you want it firmer, set the group in a level the agent
does not write (your user's file, or a shim's definition).

**What a waiter is told,** on standard error, once when it queues, again only when what it
expects changes or a run ahead of it ends, and when it starts:

```text
$ lt run ci --queue -- true
lt: queued behind 1 (heavy): `cargo-test` since 11:28, about 6 min left
lt: expected to start about 11:34 and end about 11:35 (Europe/Lisbon), by the estimates above
lt: started 11:28 after 15 s; expected to end about 11:29
ci: now 11:28, about 1 min, ending about 11:29 Europe/Lisbon (from 1 run of `ci`)
```

(`true` stands in for a real command. The run ahead ended sooner than its estimate, so this
one started early.)

`lt queue` shows what is running and waiting in each queue, with its class, group and
priority, the machine's load per core and its free disk (`--json` too). `lt queue wait
[CLASS]` blocks until a run of that class could start, for a script that wants the gate
alone. `lt queue leave` takes out the waiting runs your shell started: those whose parent process
is the one that runs `lt queue leave`. `--group G` takes out group G's waiting runs that run as
you (never by default, even where `LINEAR_TIME_GROUP` is set: others may share a group), `--pid N` the
waiting `lt` with that process id, and `--session` every waiting run of the terminal session.
**An agent whose commands each run in a shell of their own** (most agents' shell tools) shares
no parent or session with its waiting runs: it leaves them by its group, where the group is its
own (`lt queue leave --group "$LINEAR_TIME_GROUP"`), or by `--pid` (`lt queue` shows it, or `$!` where it started the run in the
background). Each run taken out exits with status 79 and runs nothing; a run already going is
left alone, but for one left behind: a run whose `lt` was killed outright while processes of its
command still run holds its class until they end (they may hold its build's lock), and `lt queue`
names their process group; `kill -TERM -GROUP` ends them, and `lt queue leave --pid PID` lets them
run on without holding the class.
