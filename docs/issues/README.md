# Issues and pull requests

Part of [linear-time](../../README.md)'s documentation.

In this part, beside this page (the copy, reading and writing, trust, posting, the lock):

- [How `lt` talks to the tracker](tracker.md)
- [Writes that wait](writes.md)
- [What reads show of writes not yet sent](pending.md)
- [Old items, archived](archive.md)
- [SQL over the copy](sql.md)


`lt issue` keeps a copy of a tracker's issues and pull requests, one file each, and reads
from it. Reading costs no call to the tracker while the copy is fresh; a read that finds it
older than `stale_minutes` (30 by default) brings it up to date first. Every write goes to
the tracker once, then refreshes the copy of what it wrote.

```sh
lt issue sync                         # bring the copy up to date (the first makes it)
lt issue view 12                      # an issue with every comment; --live reads the tracker
lt issue list --label bug             # open ones, a line each (--closed, --all)
lt issue search timeout --in body     # those holding every word, with the lines that matched
lt issue comment 12 note.md           # post a comment, its placeholders filled (or - for stdin)
lt issue create "Title" body.md --label bug
lt issue edit 12 --title "New title"
lt issue label 12 +bug -triage
lt issue close 12 "not planned"
lt issue sub 12 15                    # 15 becomes a sub-issue of 12
lt issue refresh 12 15                # refresh these by hand
lt issue pending                      # writes and refreshes waiting to be sent, in order
```

The copy is plain markdown, linked between items, so an agent can also open and search the
files directly: `<number>.md` in the directory `lt issue path` prints (in your own state for
this checkout, never the project), with `open.md`, `closed.md`, `labels.md`, `milestones.md`
and `README.md` as indexes.

**Control characters.** Anyone who can comment can put characters in a title or a comment
that a terminal obeys (setting its title, clearing the screen, hiding text, writing to the
clipboard). `view`, `list`, `search`, `sql` and `lt`'s error messages show each control
character but newline and tab as an escape you can read (`\x1b`, or `\u{9b}`; JSON output
uses JSON's own `\u009b`, the same data), and so do the pages on disk. The bidirectional
controls, which make text read other than it is (`U+202E` reverses what follows), are shown
the same way. The JSON files beside the pages (`items/`, `raw/`) keep the text as the tracker
sent it, so only the pages and the commands' output are safe to print: read the copy with
`lt issue view` and `search`, or `grep` the pages, never the JSON.

**Times** on the pages are in the project's zone with their offset (`2031-03-04 10:00
+00:00`), like every other time `lt` writes, and `list --since DAY` means a day in that zone.
`lt issue view` renders the page as it prints it, so it is always in the zone in force;
`--utc` shows the times as the tracker stored them. The files on disk follow the zone in
force at the last update: change the zone and the next update renders every page again,
with nothing fetched. What is kept as data (the JSON beside the pages, and SQL's tables)
stays in UTC.

**Posting.** A comment's or body's placeholders are filled as it is posted, so a comment
can say "about {{estimate ci}}, ending {{ends ci}}" and be right; the file is rewritten
with what was posted only once the post succeeded, so a post that failed and is tried again
is stamped afresh. A tracker may set:

```toml
[trackers.main]
mark = '^\[agent\]: '               # every comment's first line must match this
[trackers.main.refuse]
secrets = '(?i)password|token'      # nothing posted may match any of these
```

A title, a label's, an assignee's and a milestone's name are stamped as strictly as a body
(an unfilled placeholder is an error), and they, a body, a comment and a close's reason are
all checked against `refuse`, once as the command is given and again as the write is sent.
A refusal names the pattern's key and the line and column where it matched, never the text
that matched (it may be the secret itself). `create` refuses a title an open issue already has. There is no `merge`: merging is a
decision, made with `gh pr merge` or on the site, then `lt issue refresh N`.

**The lock.** One update of a copy at a time, under an advisory lock that the system
releases when its holder exits or dies, so a crashed process never keeps it. A refresh that
cannot be made now (the lock held past a minute, the tracker failing) is queued and made at
the next sync. Several agents can read and write at once.

**Trackers.** `kind = "github"` reads and writes through `gh`, which must be installed and
signed in. `kind = "files"` keeps items as markdown files with TOML front matter in a
directory of the project (`dir = "tracker"`), which a team can keep in the repository; with
`read_only = true` it is a mirror. An item's file is its TOML between two `+++` lines, its
body, then each comment after a `+++ comment` line and its own TOML. A line of a body or a
comment that begins with `+++` (after any backslashes) is written with one more `\` before it
and read back without it, so no text can pass for a comment or end its item's TOML; write it
that way when you edit a file by hand. Who wrote a comment or an item is the tracker's
`author` key, and by default your system login (`$USER`): it is written into the item's file,
so where the team commits the tracker, set `author` to the name you want shown. A file that no
longer parses after a hand edit does
not stop the others: every command that meets it names it and its error and passes it over,
the copy keeps that item as it last read it, and `lt doctor` points at it until it is mended.
Several trackers may be named; `[issues] default` says
which `lt issue` uses, and `--tracker NAME` chooses another. An adapter that is a separate
program, so a tracker can be added without a change to `lt`, is planned (the protocol is
written in `src/issues/tracker.rs`), not yet supported.
