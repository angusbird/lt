# linear-time

[![CI](https://github.com/birdbree/lt/actions/workflows/ci.yml/badge.svg)](https://github.com/birdbree/lt/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/linear-time.svg)](https://crates.io/crates/linear-time)

Time from the clock, estimates from the record, and issues from a copy kept current: one
command, `lt`, for agents (and people) working on a project.

An agent has a loose hold on linear time. It types a time from memory and is twenty minutes
out. It says a build takes ten minutes when it takes fifty. It reads an issue that changed an
hour ago. `lt` takes each of these out of its hands:

- **The clock is read, never typed.** `lt now` gives the time in the project's zone, and
  `lt stamp` fills placeholders such as `{{now}}` in a text before it is posted or kept.
- **An estimate comes from a record.** `lt run` times a command and keeps how long it took;
  `lt estimate` answers from what such runs took before, and says how sure it is. Shims time
  the programs you name at every call, with nothing typed.
- **Issues are read from a copy kept current** by the same tool that writes them.
  `lt issue view 12` costs no call to the tracker while the copy is fresh; `lt issue
  comment` posts, stamps the text on the way out, and refreshes the copy of what it wrote.

The timer and the stamps work without any tracker. The tracker part works with GitHub
(through the `gh` program) or with a directory of plain files.

- [Install](#install)
- [A short start](#a-short-start)
- [The commands](#the-commands)
- [Where to read more](#where-to-read-more)
- [Contributing](#contributing)
- [Licence](#licence)

## Install

You need Rust 1.95 or newer ([rustup](https://rustup.rs)). From a clone, rustup uses the
version pinned in `rust-toolchain.toml`, fetching it the first time. For the GitHub
part you also need [`gh`](https://cli.github.com), signed in (`gh auth login`). macOS and
Linux are supported; Windows is not.

```sh
cargo install linear-time
# or the newest from the repository:
cargo install --git https://github.com/birdbree/lt
# or, from a clone:
cargo install --path .
```

This installs two programs that are the same: `lt`, and `linear-time` for a machine where
`lt` is already taken. `lt --version` lists which of the features `issues`, `github` and
`sql` it was built with. The repository is named
for the command; the crate is `linear-time`, since `lt` on crates.io is another crate (a
client of an issue tracker), and if you have that one installed you have an `lt` already. Each
release's page also has the two programs built for Linux and macOS.

**Smaller builds.** By default everything is built: the features `issues` (the issues' copy,
with the files tracker), `github`, `sql` and `held` (runs held for later, and a class's
`defer`). The `sql` feature brings the SQL engine (DataFusion, for `lt issue sql`) and is most
of a full build's time and size. To install without it:

```sh
# the timer, stamps, held runs and the issues' copy, with GitHub
cargo install linear-time --no-default-features --features github,held
# the timer, stamps, held runs and the issues' copy, with the files tracker alone
cargo install linear-time --no-default-features --features issues,held
# the timer and stamps alone
cargo install linear-time --no-default-features
```

A command whose feature was left out says so in one line, naming the feature to build with.

Shell completions: `lt completions zsh` (or `bash`, `fish`, `elvish`, `powershell`) prints
them; put the output where your shell reads completions.

## A short start

At the project's root:

```sh
lt init          # writes linear-time.toml, every key commented
lt allow         # trust it (it says first what that allows)
lt run test -- cargo test      # timed, and kept
lt estimate test               # how long the next will take
```

The whole set-up (the zone, the shims, a tracker, what to commit and what to tell your
agent) is [Set up a project](https://github.com/birdbree/lt/blob/v1.1.0/docs/setup.md).

## The commands

`lt help <command>` (or `lt <command> --help`) says everything about each. One example each:

| Command | Example | What it does |
| --- | --- | --- |
| `now` | `lt now time` | The time now in the project's zone: `date`, `time`, `datetime` (the default) or `iso`. |
| `run` | `lt run test -- cargo test` | Says how long it should take, runs the command, keeps how long it took. Its exit status is the command's. `--queue` waits its turn; see [the queue](https://github.com/birdbree/lt/blob/v1.1.0/docs/queue/README.md). |
| `queue` | `lt queue` | What is running and waiting in each queue; `wait` blocks until a class could start, `leave` takes your tickets out. Runs held for later ([held runs](https://github.com/birdbree/lt/blob/v1.1.0/docs/queue/held.md)): `hold` keeps a run for a window, `held` shows what is held with its plan, `drain` starts a window's runs; `show`, `cancel`, `retry`, `notes` and `log` one held run; `report`, `mine`, `ack` and `summary` hand its results over. |
| `await` | `lt await ci` | Sleeps until a run ends, reaches its estimate (`--until`), or starts, and says why it woke, in a line and by its exit; see [waiting on a run](https://github.com/birdbree/lt/blob/v1.1.0/docs/await.md). |
| `estimate` | `lt estimate test` | How long a run of `test` will take, and when it would end if started now. `-- <command>` estimates a call by its words; `--explain` says how the answer was made; `--json` and `--bare` are for scripts. |
| `stats` | `lt stats` | Each kind's runs: how many, the median time, the shortest and longest, how far the estimates were off. |
| `add` | `lt add deploy 42` | Keeps a run that was not timed (42 minutes, ending now). |
| `backtest` | `lt backtest` | How far the estimates would have been off on the runs already kept. |
| `rebuild` | `lt rebuild` | Rebuilds the estimates' prefix tree (see [estimates](https://github.com/birdbree/lt/blob/v1.1.0/docs/estimates.md)) from every run kept. |
| `model` | `lt model status` | The second way of estimating, from the nearest earlier runs: `build`, `status`, `drop`. |
| `log` | `lt log status` | The record's size against its caps; `compact` brings it under them; `close-gone` closes runs whose `lt` died before their end was kept. |
| `stamp` | `lt stamp notes.md` | Fills the placeholders in files, or `-` from standard input to output, or in a command's arguments (`lt stamp -- git commit -m "at {{now}}"`). |
| `issue` | `lt issue view 12` | Issues and pull requests from the copy; see [issues](https://github.com/birdbree/lt/blob/v1.1.0/docs/issues/README.md). |
| `shims` | `lt shims list` | Programs timed at every call; see [shims](https://github.com/birdbree/lt/blob/v1.1.0/docs/shims.md). |
| `init` | `lt init` | Writes `linear-time.toml` here. |
| `state` | `lt state list` | Your own state for each checkout (its copies, shims, runs in flight and held runs), kept outside the project: `path`, `list`, `adopt` one left by a checkout moved, `remove`. |
| `config` | `lt config --origin` | The configuration in force, and where each key came from; `lt config files` lists the files it was read from; `lt config --for -- CMD` says what would govern that command (see [`lt config --for`](https://github.com/birdbree/lt/blob/v1.1.0/docs/config-for.md)). |
| `doctor` | `lt doctor` | Looks at everything `lt` depends on and says what is wrong and how to mend it; see [`lt doctor`](https://github.com/birdbree/lt/blob/v1.1.0/docs/doctor.md). |
| `allow` | `lt allow` | Trusts a project's or a directory's `linear-time.toml` in full; see [trust](https://github.com/birdbree/lt/blob/v1.1.0/docs/trust.md). |
| `deny` | `lt deny` | Stops trusting a file allowed before. |
| `completions` | `lt completions zsh` | Shell completions. |

What a run prints, and the estimate before it:

```text
$ lt run test -- cargo test
test: now 14:02, about 6 min, ending about 14:08 Europe/Lisbon (from 23 runs of `test`)
...
test: took 5 min (expected 6 min), exit 0, ended 14:07 Europe/Lisbon
```

A call that names no kind and ends in under `[timer] min_seconds` (12 by default) is not
kept, so `ls` and `git status` through a shim leave no trace. A named kind is always kept.

## Where to read more

| Subject | Where |
| --- | --- |
| Set up a project: the zone, shims, a tracker, `.gitignore`, your agent | [setup](https://github.com/birdbree/lt/blob/v1.1.0/docs/setup.md) |
| Waiting on a run: `lt await` | [await](https://github.com/birdbree/lt/blob/v1.1.0/docs/await.md) |
| Every placeholder, its forms and how it fails | [placeholders](https://github.com/birdbree/lt/blob/v1.1.0/docs/placeholders.md) |
| How an estimate is made, and how far to trust it | [estimates](https://github.com/birdbree/lt/blob/v1.1.0/docs/estimates.md) |
| Shims: programs timed at every call | [shims](https://github.com/birdbree/lt/blob/v1.1.0/docs/shims.md) |
| Runs held for later: windows, the plan, drains, handing results over | [held runs](https://github.com/birdbree/lt/blob/v1.1.0/docs/queue/held.md) |
| Runs that wait their turn: classes, groups and tiers, `auto` | [the queue](https://github.com/birdbree/lt/blob/v1.1.0/docs/queue/README.md) |
| Issues and pull requests: the copy, the tracker, writes that wait, the archive, SQL | [issues](https://github.com/birdbree/lt/blob/v1.1.0/docs/issues/README.md) |
| What would govern a command: `lt config --for` | [config --for](https://github.com/birdbree/lt/blob/v1.1.0/docs/config-for.md) |
| When something is wrong: `lt doctor` | [doctor](https://github.com/birdbree/lt/blob/v1.1.0/docs/doctor.md) |
| The configuration: its files, how a value is written, and every key | [configuration](https://github.com/birdbree/lt/blob/v1.1.0/docs/configuration.md) |
| How the configuration's files are laid over one another | [levels](https://github.com/birdbree/lt/blob/v1.1.0/docs/levels.md) |
| What a project's file may do before you allow it | [trust](https://github.com/birdbree/lt/blob/v1.1.0/docs/trust.md) |
| What is kept, and where | [what is kept](https://github.com/birdbree/lt/blob/v1.1.0/docs/kept.md) |
| Environment variables and exit statuses | [environment](https://github.com/birdbree/lt/blob/v1.1.0/docs/environment.md) |

## Contributing

See [CONTRIBUTING.md](https://github.com/birdbree/lt/blob/v1.1.0/CONTRIBUTING.md): the checks
(`ci/check.sh`, the same as CI's), what they hold to, how the source is laid out, and the
repository's rules. A security problem goes privately, as
[SECURITY.md](https://github.com/birdbree/lt/blob/v1.1.0/SECURITY.md) says. Changes are in
[CHANGELOG.md](https://github.com/birdbree/lt/blob/v1.1.0/CHANGELOG.md).

## Licence

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/birdbree/lt/blob/v1.1.0/LICENSE-APACHE) or
  <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](https://github.com/birdbree/lt/blob/v1.1.0/LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed
as above, without any additional terms or conditions.
