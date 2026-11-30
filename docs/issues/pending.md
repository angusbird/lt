# What reads show of writes not yet sent

Part of [linear-time](../../README.md)'s documentation, under [issues and pull requests](README.md).


`[requests] pending` (or `lt issue --pending MODE` for one call):

- `applied` (the default): `view`, `list`, `search` and SQL show the copy with the waiting
  writes laid over it, each marked as not yet sent: a note at the item's head and beside the
  change, and a `pending` column in SQL's `issues` and `comments` tables. A waiting `create`
  is listed under its local key, `open (not yet sent)`.
- `marked`: the copy as the tracker last gave it, with the waiting writes listed at the head.
- `hidden`: the copy alone; `lt issue pending` is the only place they show.

The overlay is made as each read is made, and nothing of it is written to the copy. **The
pages on disk never show it:** an agent that greps the files sees the tracker's state. When a
write is sent, the tracker's answer replaces it; when one is refused or dropped, it is gone
from the next read.
