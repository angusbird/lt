# Old items, archived

Part of [linear-time](../../README.md)'s documentation, under [issues and pull requests](README.md).


On a large tracker most of the copy is closed items nobody opens. After a sync, once every
`every` (7 days), where the copy holds more than `min_items` (2,000), `lt` rolls each item
closed and not updated by the tracker for `closed_after` (180 days) into a compressed archive
in the copy, `archive/<year>.zip`, and removes its loose files. **Every reading command answers
as before**: `lt issue view`, `list`, `search` and `sql` read an archived item from the
archive, with no call to the tracker. What changes is on disk: an archived item has no page
there, and the copy's lists (`open.md`, `closed.md`, ...) name it with the command that shows
it, ``#12 (archived: `lt issue view 12`)``, in place of a link.

```sh
lt issue archive --dry-run            # what would go now, into which archive, and the bytes freed
lt issue archive                      # do it now, whatever min_items and every say
lt issue unarchive 12 40              # write items loose again
lt issue status                       # the copy: its age, items loose and archived, the last check
```

An archived item the tracker changes comes back loose at the sync that fetches it, and a write
through `lt` to one brings it back first. An upgrade of `lt` that derives the copy's items
differently brings every archived item back loose, and the next check archives them again;
`lt issue status` says when that happened. The archive is a cache like the rest of the copy:
deleting it loses nothing a `lt issue sync --full` does not bring back. For a `files` tracker
only the copy is archived, never the tracker's own files.

```toml
[issues.archive]          # every tracker; [trackers.NAME.archive] overrides it key by key
closed_after = "180 days"
open_after = "off"        # open items stay unless you give a length
keep_labels = ["pinned"]  # also keep_milestones, keep_items
group = "year"            # or "month", for very large trackers
search = true             # false: search leaves archived items out, saying how many; --archived reads them
```
