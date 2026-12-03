# Configuration: levels and trust

Part of [linear-time](../README.md)'s documentation.


What each file is, how a value is written, and every key, with its default, are
[configuration](configuration.md); this page is how the files combine. Every key is optional.
`lt init` writes every one, commented: most with its default, and a few (the zone, a tracker,
a queue's classes and groups, a redaction) with an example to change; `lt config` prints what
is in force, and `lt config --origin` where each key came from.

## Levels

Configuration is read from several files, each laid over the ones before it, key by key:

1. what is built in;
2. the user's: `$XDG_CONFIG_HOME/linear-time/config.toml`, or
   `~/.config/linear-time/config.toml` (on macOS too);
3. the project's: the `linear-time.toml` that says `root = true` (as `lt init` writes),
   found by walking up from the working directory, or the topmost one found before the
   repository's top or your home directory;
4. a directory's: every `linear-time.toml` between the project's and the working directory,
   the nearer over the farther;
5. the environment: `LINEAR_TIME_ZONE`.

A key at a nearer level replaces the same key farther out; a table is merged key by key; a
list is replaced whole. A relative path is read from the directory of the file that set it.
Every key has one type: a file that gives a key another type (a table where a number
belongs) is an error, found before any file is combined with another. `LINEAR_TIME_CONFIG=FILE`
names one file to read in place of the project's and every directory's; your own still applies.

The search for a project stops at a repository's top (a directory holding `.git`): a
repository nested in another, a submodule or a checkout inside a larger project, finds no
project above its own top, whatever `linear-time.toml` stands there. To put it under the outer
project, name the outer file with `LINEAR_TIME_CONFIG=OUTER/linear-time.toml` (in the shell's
or the agent's environment), or put what both share in your user's file. Where no project is
found and a `linear-time.toml` saying `root = true` stands above the repository's top, `lt config
files` and `lt doctor` say where it is; it is never read for a key.
