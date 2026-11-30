# SQL over the copy

Part of [linear-time](../../README.md)'s documentation, under [issues and pull requests](README.md).


```sh
lt issue sql "SELECT number, title FROM issues WHERE state = 'open' AND array_has(labels, 'bug') ORDER BY updated_at"
lt issue sql --schema                 # every table and column, its type and what it is
lt issue sql --view stale             # a query saved in [trackers.NAME.views]
lt issue sql -f query.sql --format json
```

Tables: `issues`, `comments`, `labels`, `assignees`, `links`, and with `level =
"tables+text"`, `terms`. Every answer starts by saying when the copy was last brought up to
date. Times are timestamps in UTC; to read one in your zone:

```sql
SELECT number, updated_at AT TIME ZONE 'America/New_York' AS updated FROM issues
```

**It only reads.** `SELECT`, `EXPLAIN` and `SHOW` are allowed; anything else (`CREATE`,
`INSERT`, `COPY`, `SET` ...) is refused before it runs and names itself. DataFusion is built
with no object stores and no network, so no query can read or write a file or address of its
own. Bodies and comments are text other people wrote: they are data in a column, never run
or stamped.

**The index.** A query reads an index kept beside the copy (Arrow's file format, in chunks
of 2,000 numbers, bodies in files of their own so a query naming no body never reads one),
not every item's JSON. It is derived and may be thrown away at no loss: `lt issue index
status`, `rebuild`, `drop`. Before every answer it checks each item's JSON against what the
index was built from (by size and time, and by a hash where only the time moved) and builds
again what does not match, so a stale index costs time, never a wrong row. A hand edit that
keeps both a file's size and its time is not seen: `lt issue index rebuild` after one.

Measured with made-up copies (release build, warm cache; medians of five):

| Items | JSON | Query from the JSON | From the index | Index size |
| --- | --- | --- | --- | --- |
| 1,000 | 6 MB | 50 ms | 16 ms | – |
| 10,000 | 57 MB | 400 ms | 41-45 ms | 41 MB |
| 100,000 | 575 MB | 11-13 s | 0.33-0.55 s | 412 MB |

At 100,000 items, even `SELECT 1` takes about 0.4 s: checking the index against the JSON is
the floor, not the scan. Parquet was measured too and not taken: slower below 100,000 items
(23 and 61 ms against 16 and 41), level at 100,000, files 10% smaller, and a larger
binary.

`[trackers.NAME.index] level = "tables+text"` adds the table `terms` (`key`, `number`,
`field`, `term`: each word of two letters or more in the fields named by `text`), a third
larger and half again as long to build. A plain `LIKE '%word%'` still reads every body; join
`terms` instead (`DISTINCT`, since a word may be in several fields of one item):

```sql
SELECT DISTINCT i.number, i.title FROM issues i JOIN terms t ON t.key = i.key WHERE t.term = 'timeout'
```

A query that runs longer than `query_timeout` (30 s by default) is stopped and the command
fails saying so, and DataFusion holds at most `query_memory` (1 GB by default) for one query;
both are keys of `[trackers.NAME.index]`. So a mistyped query never ties up the machine.
