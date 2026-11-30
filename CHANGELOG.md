# Changelog

Every change a user of `lt` would notice, newest first. The form is
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/)'s, and the versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html): the commands, their output meant
for scripts (`--json`, `--bare`), the configuration's keys, the placeholders and the files lt
keeps are what a version number promises.

## [Unreleased]

## [1.0.0] - RELEASE_DATE

The first release.

- **The clock:** `lt now`, in the project's zone (the system's unless the configuration names
  one), read from the system's zone files.
- **The stamps:** `lt stamp` fills placeholders in files, standard input or a command's
  arguments, from the clock (`{{now}}`, `{{date}}`, `{{time}}`), the record of runs
  (`{{start K}}`, `{{end K}}`, `{{took K}}`), the estimates (`{{estimate K}}`, `{{ends K}}`,
  `{{due K}}`), the queue (`{{queue start K}}`, `{{queue end K}}`), a commit's or a file's
  time; an unknown placeholder, or one the record cannot answer, is an error naming it.
- **The timer:** `lt run` times a command and keeps the run as one JSON line, appended
  without a lock by any number of writers; `lt add`, `lt stats`, `lt backtest`, `lt rebuild`,
  and `lt log` for the record's caps, its archive and runs whose `lt` died.
- **The estimates:** a prefix tree of the commands' words, each node answering the weighted
  median of its newest runs, per machine, with a learned ratio between machines; and a model
  of nearest neighbours where it is better (`lt model`). `lt estimate --explain` says how an
  answer was made.
- **The queue:** `lt run --queue` waits its turn by class, group and tier; `auto` fits a
  class's slowdown to the machine's load; runs at the background's priority; `lt queue`.
- **Shims:** programs timed at every call, defined at the user's, the project's or a
  directory's level (`lt shims`).
- **Issues and pull requests through a copy kept current** (`lt issue`): reads from the copy,
  refreshed when stale; writes stamped, checked and sent once, or kept in an outbox and sent
  later; GitHub (through `gh`) or a directory of plain files as the tracker; an archive of old
  items; `lt issue sql` over the copy.
- **Configuration in levels** (the user's, the project's, a directory's, the environment), a
  project's file held back where it would run, post or write outside the project until
  `lt allow`; `lt config` and `lt config --for` say what is in force and why; `lt doctor`
  says what is wrong and how to mend it.

[Unreleased]: https://github.com/birdbree/lt/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/birdbree/lt/releases/tag/v1.0.0
