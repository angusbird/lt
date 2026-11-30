# When something is wrong: `lt doctor`

Part of [linear-time](../README.md)'s documentation.


`lt doctor` looks at everything `lt` depends on from where it is run and says, one line a
check, what was looked at and whether it is well; where it is not, what is wrong, why it
matters, and the command or edit that mends it. It changes nothing.

```text
$ lt doctor
ok    config.levels: 1 level(s): project at ~/app/linear-time.toml
ok    config.parse: 1 file(s) read, each well formed
...
ok    time.zone: Europe/Lisbon (project: ~/app/linear-time.toml:4)
...
warn  shims.path: make: no shim of that name on PATH (lt shims install; lt shims env)
      why: the calls it names are not timed as the definition says
      mend: lt shims install, and evaluate what `lt shims env` prints, which puts the shims first on PATH (then `hash -r`, or a new shell)
...
ok    tracker.waiting: nothing is waiting to be sent
ok    build.version: lt 1.0.0, with issues, github, sql
0 problems, 1 warning.  `lt doctor --explain ID` says more about one; `--all` adds the slower checks.
```

It looks at the configuration (each level read by itself, so the first fault does not hide
the rest), trust (what is held back, and what changed since you allowed it), time (the zone,
the system's zone files, a clock stood still), the data and the record (written to, every line
whole, under its caps, runs that died), the shims (on `PATH` and ahead of their programs, each
finding its real program and running this `lt`), the queue (its directory, its tickets, rules
that can never be met, free disk), each tracker (its program, the copy's age, writes and
refreshes waiting, settings clamped) and this build.

- Exit status: 2 for something that stops `lt` working, else 0, warnings and all: a warning
  is advice, and a script asking whether `lt` works is not failed by it. `--strict` makes a
  warning end 1, for a script that wants every warning to fail.
- `--all` adds the slower checks and asks the tracker (`gh auth status`); `--offline` never
  does.
- `--only ID...` and `--skip ID...` take an id (`shims.path`) or an area (`shims`, `trust`,
  `tracker`).
- `--explain` lists every check; `--explain ID` says what one looks at and every way it can
  fail, with the mend for each, and runs nothing.
- `--json` is an array of objects (`id`, `status`, `what`, `why`, `fix`, `file`, `line`) for an
  agent to act on.
