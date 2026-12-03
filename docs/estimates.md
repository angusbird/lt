# How an estimate is made, and how far to trust it

Part of [linear-time](../README.md)'s documentation.


Every run kept records its command's words (with numbers made alike, so `sleep 5` and `sleep
9` are one call), its kind where named, its units where given (`--units 16`: files, seeds,
days), how long it took and whether it ended well, and what was known before it started: the
machine, its load, how many timed runs were going, how long since the same call last ran,
and how much the working tree had changed.

**The prefix tree** answers first and always. It keeps the newest 20 runs of every kind and
of every call, word by word (`cargo`, `cargo test`, `cargo test -p core`), and answers the
weighted median of them, the newest counting most (each run weighs nine tenths of the one
after it); its range is where the middle 80% of them fell. A call with fewer than three runs is
drawn toward its parent while it has few runs of its own, and a call never run before is
answered from its family: the family's median, with the family's spread as its range, so a new
`cargo test` filter says how wide its family has been rather than a tight band. A node with
fewer than three runs answers its moving average. There is a tree per machine, and a learned
ratio between machines, so a run on a new machine borrows from another, scaled.

Why a median and not an average: replayed run by run, a call's times often have two humps
(warm and cold builds, a filter of few tests or many), and an average follows the last run
from hump to hump where a median holds. On made-up records with structure it missed a third to
two fifths less in the middle, and on one real record a quarter less at the worst tenth; on a
record whose times drift it misses half a point more, a moving average's one case. A history of
two humps is still where a single middle is wrong by nature, a quarter of the runs or more by
the gap between them: the range then spans both humps, and the neighbours (below), which read
the build's age, are for that case. An estimate is not corrected for how the estimates before
it fell: on every made-up record that made it worse.

**The model of nearest neighbours** reads what the tree averages away: whether the build is
warm, how much changed, how loaded the machine is, how many seeds were asked for. Once the
record holds 40 runs that ended well with their end time kept (a line with no `t1`, as an
older timer's are, is read by the tree alone; `lt model status` says how many it passed over),
it groups runs into clusters and answers from the nearest earlier runs, weighing what was known
before each started. It is used for a family
of calls (a kind, or a command's first three words) only where it has shown it does better:

- **The gate.** The model is fitted on the earlier 70% of the record and replayed on the
  rest, in order, as if those runs were happening. For each family it counts how much each
  method missed by. The neighbours answer a family only if they missed at least 20% less
  than the tree (`switch_margin = 0.2`), over a family of at least 40 runs
  (`switch_min_runs`), coming nearer on more runs than chance would give (a sign test at
  `switch_confidence = 0.01`). Having switched, a family goes back to the tree only if the
  neighbours come to miss more than it (`switch_back_margin = 0.0`).
- **Why these numbers.** They were chosen by replaying made-up records with known structure
  (warm and cold builds, units, lines changed), pure noise, and drift, at 50 to 600 runs
  over sixteen seeds. At these settings the neighbours took over every structured family,
  within 50 runs in the middle and 100 at the slowest, and never a family of pure noise; no
  family switched back and forth. Loosening `switch_confidence` to 0.05 lets the slowest
  structured record switch 25 runs sooner, but then one record of noise in twelve switches
  too. Tightening it to 0.001 delays the slowest by 50 runs and gains nothing. With no margin
  and no sign test, nearly every record of noise switches. The margin and the test each stop
  what the other lets through.
- **Drift is the tree's.** Where a call slowly gets slower or faster, the neighbours miss
  more than the tree: the tree's newest runs follow the drift, a distance over features does
  not. The gate keeps the tree there.

**The ladder.** `lt estimate` and the placeholders ask, in turn: the neighbours, where the
gate lets them answer the family; else the middle of the nearest cluster, where it is the
family's own and holds 5 runs; else the tree, on this machine, then another scaled; else
nothing, which is said. `lt run` prints and records the tree's estimate, so a shim never
loads the model. `lt estimate --explain` says which rung answered and why, which runs were
the neighbours, and the range.

**A borrowed estimate** is one that does not rest on runs of what was asked, and says so
where it is shown, but for `lt config --for`, which names where it came from without the word. A kind with no run of its own is answered by its call: by that very call's
runs under other kinds (`from: call`), or, where the call has none, by the family of calls that
share its first words (`from: family`). A call asked about alone is borrowed where a family
answers it. A new kind of run can take far longer than those it borrows from: a kind given an
hour from its call's family may take four. `lt estimate` and `lt run` begin the bracket with
`borrowed:` and say whose own it is not (``(borrowed: from 40 similar calls (`cargo`), none of
`nightly`'s own)``); `--json` gives `borrowing`, null where the estimate is its own, else
`from`, `words`, `runs`, `calls` (how many calls those runs are of) and, where they are all of
one, `call`; `--explain` names the newest five runs it rests on (`rests_on` in `--json`), with
their calls, kinds, ends and lengths. The runs it rests on, counts and names are those of the
one history that answered (this machine's, usual or background, or the other machine whose
runs were scaled), never another's. A held run's ticket and a window's plan give the same
`borrowing`; the plan also keeps lt 1.1.0's `borrowed`, the words alone. `lt queue` adds `(borrowed from ...)` to a waiter's or a run's expected end. A
placeholder filled from one is filled as any other, the text being yours, and said once on
standard error. Neither the neighbours nor a cluster borrow: each answers from the asked run's
own family alone. Another machine's runs of the same kind or call, scaled, are not borrowed
either: the basis says whose they are. They answer only where this machine has no run of the
kind or of its call: a kind whose own runs are on another machine, and whose call has runs here
under other kinds, is answered from here, borrowed, and says so (`none of `fresh`'s own here:
its own are on build-box`).

**The range** (`{{estimate K | range}}`, `low` and `high` in `--json`) is where the middle
80% of such runs fell: the 10th and 90th percentiles (`[timer.model] range`). A tenth of runs
should take longer than its top.

**How far to trust it.** From one or two runs, an estimate is those runs' time and nothing
more, and the range is only as wide as they were. It is no better than the runs behind it,
and it says how many there were (`from 3 runs of test`). Do not guess how far off it is:
`lt backtest` says how far off it has actually been on your record, family by family (on
fifty runs of a made-up kind varying from 10 to 16 minutes, 14% in the middle and 41% at the
worst tenth), and `lt stats` how far each kind's recorded estimates fell from what the runs
took. A run
unlike any before (a clean build after weeks of warm ones) is estimated as the runs it most
resembles, which may be badly off; the record learns from it.

**Rebuilding the model.** It is built again after 200 new runs or 7 days, after `lt run`
or before `lt estimate`, but only where it is expected to finish within 1.5 seconds
(`rebuild_budget_ms`). Past about 13,000 runs it will not, and it waits for `lt model build`
or an idle `lt estimate`; a shim never builds it. Measured on a laptop (release build):

| Runs | Build | File | Load | Answer |
| --- | --- | --- | --- | --- |
| 1,000 | 0.21 s | 0.1 MB | 0.42 ms | 0.010 ms |
| 10,000 | 0.81 s | 0.1 MB | 0.45 ms | 0.011 ms |
| 100,000 | 2.97 s | 0.1 MB | 0.46 ms | 0.009 ms |
| 100,000, 256 clusters | 12.1 s | 1.1 MB | 1.11 ms | 0.015 ms |

The same record builds the same model on one platform; the last bits of a logarithm may
differ between systems.

**Scopes.** A subdirectory whose own `linear-time.toml` says `[timer.model] scope = true`
gets a model of its own runs alone, asked before the project's. The user's level may ask for
one too: it reads the user's own record and, once the user has allowed them, the records of
projects that say `share = "user"` (`lt model build --user`), so a project with no runs yet
can borrow from the user's others.
