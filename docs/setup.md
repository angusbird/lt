# Set up a project

Part of [linear-time](../README.md)'s documentation.


At the project's root:

```sh
lt init          # writes linear-time.toml, every key commented
lt allow         # trust it (it says first what that allows)
```

`lt init` also says what to add to `.gitignore`, so that the record of runs is shared
through the repository and nothing else of `.linear-time/` is:

```gitignore
.linear-time/*
!.linear-time/runs/
.linear-time/runs/*
!.linear-time/runs/runs-*.jsonl
!.linear-time/runs/machines.json
```

Commit `linear-time.toml` (and `linear-time.shims.toml`, if you make shims). Every key it can
hold, with its default, is [configuration](configuration.md).

Then, as you need them:

1. **Name the zone**, if the system's is not the one you want every time written in:
   `[time] zone = "Europe/Lisbon"` (an IANA name).
2. **Time what you run long.** Either through `lt run` (`lt run test -- cargo test`), or
   with shims, which time a program at every call:

   ```sh
   lt shims add cargo --only build,test,clippy --kind 'cargo-{1}'
   lt shims install          # writes them, and prints the line to put on PATH
   ```

   The shims are written into a directory of yours for this checkout, never into the
   project, so the line names that directory, and **it depends on where it is run**: `lt
   shims env` prints the same line again from anywhere inside the project (and `lt shims
   path` the directory alone). In the shell the agent works in for this project:

   ```sh
   cd /path/to/project && eval "$(lt shims env)"
   ```

   Shims for every project instead (one directory, the same line wherever it runs, for your
   shell's profile):

   ```sh
   lt shims add cargo --user --only build,test,clippy --kind 'cargo-{1}'
   lt shims install --user
   eval "$(lt shims env --user)"      # or paste the line it prints
   ```

   A project's own shims put first on `PATH` win over yours for the same program.
3. **Add a tracker**, to read and write issues through the copy:

   ```toml
   [trackers.main]
   kind = "github"
   repo = "owner/name"
   ```

   then `lt allow` again (a repository to post to is one of the things that waits for it),
   and `lt issue sync`.
4. **Let heavy runs wait their turn**, where several agents share a machine: `[queue] enabled
   = true`, a class for what is heavy (`[queue.classes.heavy] kinds = ["ci"]`, `at_once = 1`),
   and a group for each agent (`LINEAR_TIME_GROUP` in its environment), whose tiers give its
   runs' priority ([the queue](queue/README.md)).
5. **Hold runs for later**, where some can wait for the night: a window
   (`[queue.windows.night] from = "00:05"`, `until`, `end_by`), then `lt queue hold` puts a run
   there, and `lt queue drain --print-unit launchd` (or `systemd`) prints the unit that starts
   each window's runs as it opens; save and load it as it says. Give each agent an asker
   (`LINEAR_TIME_ASKER`), by which it finds what came of the runs it held
   ([held runs](queue/held.md)).
6. **Tell your agent.** Paste [`AGENTS.md`](../AGENTS.md) into its standing instructions (an
   `AGENTS.md` or whatever file your agent reads), with the shims' `PATH` line if you
   made shims, and its group and asker if you gave it them.
