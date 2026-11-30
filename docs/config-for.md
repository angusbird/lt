# What would govern a command: `lt config --for`

Part of [linear-time](../README.md)'s documentation.


`lt config --for -- CMD ARGS...` runs nothing and changes nothing but the record's two caches,
which a run would make too (the machine's description, and the model where a rebuild is due).
Where the configuration cannot be read it says so, as `lt run` would ("would run untimed,
because ..."). It says what would happen
to that command if it were run here now: how it is reached (the shim that stands before it
on `PATH`, the files its definition comes from, whether this call is timed or let through
and why, the real program), what it would be kept as (its call, family and kind, and whether
a call this short is kept), its estimate, where it would queue and why (the class and the
rule that matched, the group and where it came from, the tier, the limits, the classes it may
run beside and the variables each gives it (its class's `beside`, whether or not one of them
runs now), and whether it would start now or wait, behind what, and with which of those
variables), what it says, and what trust holds back.
`--origin` adds the file and line each setting came from; `--json` gives the same as one
object; `--at DIR` asks as from another directory.

```text
$ lt config --for -- cargo test
command     cargo test
from        ~/app, now 11:28
zone        Europe/Lisbon
reached by  the shim cargo at ~/.local/state/linear-time/projects/app-4f1c9e2a07b3d685/shims/cargo (a script), defined in ~/app/linear-time.shims.toml
            group = "agents"
            kind = "cargo-{1}"
            only = ["build", "test"]
timed       yes
program     ~/app/bin/cargo
kept as     `cargo test`, of the family `cargo test`
kind        cargo-test (the shim's kind = "cargo-{1}")
record      ~/app/.linear-time/runs, always: it names a kind
estimate    6 min (6 min to 7 min, over 3 runs; tree: runs of `cargo-test`), ending about 11:34 if started now: what the run says, keeps and queues by
queue       waits its turn in the default queue (~/.local/state/linear-time/queue)
class       heavy: its calls hold "cargo test", which the call begins with
group       agents (the shim's group); tier 2 (otherwise), priority 0
limits      1 of its class at once; waits at most 2 h 00 min, then runs
beside      runs beside any class, given nothing
now         it would start at once
says        nothing (say = "none"): the program's own output alone
```

Its answers are the ones a real run acts on, not worked out again beside them, so what it
says is what the run then does (a test holds it to that). Only the machine's load is read at
that moment, so a run a moment later may meet another. `lt config --for -- lt run --queue=heavy
-- make ci` says what `lt run` would make of that command.
