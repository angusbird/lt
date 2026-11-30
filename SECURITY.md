# Security

## Reporting a problem

Report a security problem privately, through GitHub's own form: the repository's **Security**
tab, then **Report a vulnerability**. Please do not open a public issue for one. A report is
read by the maintainer and kept private until a release mends it; you are credited in the
release's notes unless you would rather not be.

Fixes are made to the latest release alone.

## What lt trusts

`lt` is run by agents and people in projects they did not all write, so it treats a cloned
project's files as written by someone else:

- **A project's or a directory's `linear-time.toml` and `linear-time.shims.toml`** come with
  the code. What in them would run something, post something, write outside the project, or
  let a run wait less or go ahead of others is held back until you allow that file with
  `lt allow`, which records the file by its SHA-256: a change to it is held back again until
  you allow it again. Each key held back, where, and why is in
  [docs/trust.md](docs/trust.md). Everything else in such a file applies at once.
- **Where lt writes.** Every write goes through one rule: inside lt's own directories of
  yours, the project's record, the level files lt keeps, a files tracker's directory and what
  an allowed level names, and a path you name on the command line. No link is followed below
  any of these, and nothing is written in a git directory, whatever names it. So a link
  committed in a cloned repository leads no write anywhere else (`.git/hooks` above all).
- **What lt prints of a tracker** (titles, bodies, comments) shows every control character
  but newline and tab as an escape (`\x1b`), so an item cannot drive your terminal.
- **What lt keeps of a command** is redacted first: a credential given as an argument
  (`--password X`, `--token=X` and the like) and what your `[timer.log.redact]` patterns
  match never reach the record.

## What the rule does not close

A directory is checked by its path, then written into by its path: two steps, not one on a
directory held open. A program running beside `lt`, of yours or of another user, that can
already write in the project could swap a directory on the way for a link between the two
steps and so lead that one write where the link points. A cloned repository cannot: its links
are there before `lt` starts, and are refused. The last part of a path is never followed in
any case (a file is opened without following a link, and a rename replaces a link rather than
writing through it).

`gh` is the one outside program `lt` runs of its own accord, for the GitHub part alone; it is
found on your `PATH` and signed in as you, and `lt` passes it your environment.
