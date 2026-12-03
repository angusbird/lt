# Placeholders

Part of [linear-time](../README.md)'s documentation.


`lt stamp` fills these in a text, from the clock and the record of runs. Spaces inside the
braces are optional: `{{ now }}` is `{{now}}`.

| Placeholder | Gives | Fails when |
| --- | --- | --- |
| `{{now}}`, `{{date}}`, `{{time}}` | the clock: `2031-03-04 10:00`, `2031-03-04`, `10:00` | it is given an argument |
| `{{start K}}`, `{{end K}}` | when the latest finished run of K started, ended | no finished run of K |
| `{{took K}}` | how long that run took: `42 min`, `1 h 05 min` | no finished run of K |
| `{{estimate K}}` | the estimate for K: `42 min` | no run of K, or of a call like it |
| `{{ends K}}` | now plus that estimate | as `estimate` |
| `{{due K}}` | when a run of K going now should end (its start plus its estimate) | none is going, or its process is gone |
| `{{queue start K}}` `{{queue end K}}` | when a run of K queued now would be expected to start and end, behind what runs and waits ([the queue](queue/README.md)) | no run of K to estimate by, or it would wait on something with no expected end (the load, free disk, a run with no estimate) |
| `{{queue start #N}}` `{{queue end #N}}` | when the run held for later as #N would start and end, if its window opens on time ([held runs](queue/held.md)) | it is not held (cancelled, or a later lt's), its window is no longer set, it or a run before it in its window has no estimate, the plan leaves it for the window's next opening (it would start after `until`), or held runs are turned off |
| `{{commit}}`, `{{commit REV}}` | a commit's time (`HEAD` where not given) | not a git repository, no such commit |
| `{{file PATH}}` | a file's modification time (PATH relative to the stamped file) | no such file |

**K** is a kind (as given to `lt run <kind>` or a shim's `kind`), or else a call:
`{{estimate cargo test -p core}}` is matched by the command's words, as `lt estimate --
cargo test -p core` would be. "The latest finished run" counts a run that failed: it
finished. An estimate learns only from runs that ended well. `lt stamp --background` answers
every estimate as for a run at the background's priority, from the history of such runs ([the
queue](queue/README.md)). An estimate that is borrowed, from runs of another kind or of a family
of calls ([estimates](estimates.md)), fills its placeholder as any other, and `lt stamp` says
once on standard error which placeholder it was and what the estimate rests on.

**Forms**, after a `|`:

- a moment (`now`, `start`, `end`, `ends`, `due`, `queue start`, `queue end`, `commit`,
  `file`) takes `date`, `time`, `datetime` or `iso`. With none, it is `HH:MM` when the moment is today in the project's
  zone and `YYYY-MM-DD HH:MM` otherwise, so a bare time is never a day off.
- a duration (`took`, `estimate`) takes `min`, the number of minutes alone (`42`); and
  `estimate` takes `range`: `35 to 49 min`.

`{{ends ci | iso}}` is `2031-03-04T10:42:00+00:00`; `{{estimate ci | range}}` is `35 to 49
min`.

**Rounding.** Every form of a duration rounds the same way, half away from zero: 12.5
minutes is `13 min` in words and `13` with `| min`. Under a minute, it is in seconds (`40 s`).
`lt estimate --bare` prints minutes to a tenth (`12.5`), for scripts.

**It fails loudly.** An unknown word, a missing or extra argument, an unknown form, or a
question the record cannot answer is an error naming the file, line, column and
placeholder, with the nearest known word where one is close (`{{nwo}}`: `did you mean
"now"?`). A file with any error is not written at all; a post with any error is not sent;
a command with any error is not run. `lt stamp --check FILE` fails if any placeholder is
left, and fills nothing.

**Writing braces.** `\{{now}}` writes a literal `{{now}}`. `${{ ... }}` (GitHub Actions'
expressions) is left alone. Anything else that opens `{{` followed by a word is read as a
placeholder; a brace before it is text, so `{{{now}}}` is the time between single braces.

**Stamp a file once.** Stamping a file in place turns `\{{now}}` into `{{now}}`, which is
what its readers should see; so stamping the same file a second time would fill it. A
stamped file is output: keep the unstamped text if you mean to stamp it again.

**In a command's arguments.** `lt stamp -- CMD ARGS...` fills each argument by itself and
runs the command; `lt run --stamp KIND -- CMD ARGS...` does the same for a timed run; a
shim with `stamp` set does it at every call. A filled value stays inside the one argument it
was in, and nothing passes through a shell, so a placeholder can never add, split or
reorder arguments. `--dry-run` prints the command as it would run, quoted, and runs nothing;
`--stdin` fills standard input too.

```sh
lt stamp -- git commit -m "bench rerun, started {{start bench}}, took {{took bench}}"
```

Other tools use `{{ }}` too (`gh` and `docker` templates, Helm). `lt stamp` is strict by
default: every `{{word}}` must be ours or escaped. `lt stamp --known` (on files, standard
input, a command's arguments and, with `--stdin`, its input) and a shim's `stamp = "known"`
fill ours and pass anything else through untouched; ours still fail loudly, a file's line
says how many it left (`a.md: 1 filled, 3 left as another tool's`), and `--check --known`
counts only ours as left. It can tell ours from another tool's only by the word: a template
of another tool's that says `{{date}}` is filled, and a misspelling of ours (`{{nwo}}`) is
left as another tool's. Escape it, or look first with `lt stamp --dry-run -- ...`.
