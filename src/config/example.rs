// SPDX-License-Identifier: MIT OR Apache-2.0
//! The configuration `lt init` writes: every key, commented, most at its default.

pub const EXAMPLE: &str = r#"# linear-time's configuration. Every key is optional; delete what you do not need.
# It is laid over the user's (~/.config/linear-time/config.toml) key by key, and a
# linear-time.toml in a subdirectory is laid over this one. `lt config --origin` says where
# each key came from. What runs or posts is obeyed once you have run `lt allow` here.

# This file is the project's: the search for one stops here.
root = true

[time]
# The zone every time is written and read in (an IANA name). Not given: the system's zone.
# zone = "America/New_York"

[data]
# Where the record of runs, the issues' copy and the shims live, relative to this file.
dir = ".linear-time"

[timer]
# Programs timed at every call are shims: `lt shims add cargo`, then `lt shims install`.
# A call that names no kind and is over in fewer seconds than this is not kept.
min_seconds = 12
# A stopped run's processes (its command's group) have so many seconds to end after the
# stop, then are killed: nothing of a stopped build is left holding a lock.
# stop_grace = 5

# [timer.log]
# What is recorded of a run, for the estimates: the call's numbers and words, the machine,
# the load, runs in flight, time since the last such run, and the working tree.
# features = ["call", "machine", "load", "in_flight", "since_last", "tree"]
# tree_budget_ms = 50           # the working tree's reading is cut short past this
# argv = 40                     # words of the command kept
# build_dirs = ["target"]       # build directories whose age is a feature (none by default)
# The log's caps: past whichever is met first, the oldest months are summarised (one line
# a call, the newest few kept whole); with over = "drop" dropped; with over = "archive"
# summarised and kept whole beside, compressed, for `lt backtest --archived`.
# keep_runs = 200000
# keep_bytes = "256 MB"
# keep_for = "36 months"
# over = "summarise"
# Words matching a pattern are kept as <NAME>. Credentials (tokens, --password=...) always are.
# [timer.log.redact]
# hosts = '^[a-z0-9-]+\.internal\.example$'

# [timer.model]
# Past min_runs runs that ended well, a model of k nearest neighbours is built beside the
# prefix tree; it answers for a family of calls only where, replayed on runs it
# had not seen, it missed less than the tree. `lt model status` shows which answers where.
# use = "auto"                  # auto | neighbours | tree
# switch_margin = 0.2           # auto: it must miss this share less than the tree, beyond chance,
# switch_min_runs = 40          #   over a family of this many runs or more,
# switch_confidence = 0.01      #   winning on more runs than chance would give at this level,
# switch_back_margin = 0.0      #   and goes back only if it comes to miss more by this share
# k = 9
# clusters = "auto"             # or a number
# max_clusters = 256
# exemplars = 32                # runs kept a cluster
# max_bytes = "8 MB"
# half_life = "90 days"         # an older neighbour weighs half as much
# min_runs = 40
# rebuild_after_runs = 200      # a rebuild is due after so many new runs
# rebuild_after = "7 days"      #   or so long,
# rebuild_budget_ms = 1500      #   and is done after a run only if expected within this
# range = [0.1, 0.9]
# scope = false                 # in a subdirectory's file: a model of that subtree's runs alone
# share = "none"                # "user": your model (`lt model build --user`) reads this project's
#                               #   runs too, once you have run `lt allow` here

# [trackers.main]
# Issues and pull requests read through a copy kept current, written through to the tracker.
# kind = "github"               # github (through the `gh` tool, signed in) | files
# repo = "owner/name"           # github: the repository
# dir = "tracker"               # files: a directory of items as files, in the project
# The copy's pages written into a directory as well, to read or commit; lt never reads it
# back (none by default; from a project's file, held until `lt allow`).
# pages = "docs/issues"
# A read finding the copy older than this many minutes brings it up to date first.
# stale_minutes = 30
# A regular expression the first line of every comment must match (none by default).
# mark = '^\[agent\]: '
# [trackers.main.refuse]
# Patterns no posted body or comment may match, each by a name of its own.
# secrets = '(?i)password|token'

# [trackers.main.views]
# Saved queries for `lt issue sql --view <name>`, usable by name from other queries too.
# stale = "SELECT key, title, updated_at FROM issues WHERE state = 'open' ORDER BY updated_at LIMIT 20"

# [trackers.main.index]
# What `lt issue sql` keeps indexed beside the copy, so a query need not read every item's
# JSON. Derived, and thrown away at no loss: `lt issue index drop`.
# level = "tables"      # none | tables | tables+text (the last adds the table `terms`)
# bodies = "apart"      # apart | inline | none (none: a query naming a body reads the JSON)
# chunk = 2000          # numbers a chunk spans: a write rewrites one chunk
# text = ["title"]      # with tables+text: which of title, body and comments `terms` holds
# query_timeout = "30 s"  # a query running longer is stopped
# query_memory = "1 GB"   # DataFusion's memory for one query, at most

# [issues]
# default = "main"      # with several trackers: the one `lt issue` uses without --tracker
# [issues.requests]     # how the cache talks to every tracker; [trackers.NAME.requests]
#                       #   overrides it for one. An adapter's own limit clamps both.
# batch = 50            # items asked for in one call, where the tracker can (GitHub: 50 at most)
# at_once = 1           # calls in flight together, across every lt on this copy
# min_interval = "250 ms"   # between calls
# retry = { times = 3, first = "2 s", factor = 2.0, at_most = "1 min" }
# on_limit = "wait"     # wait | queue | fail, when the tracker says to slow down
# max_wait = "10 min"   # a call's waiting in all: for a slot, the interval, its retries
# writes = "send"       # send | queue: a write the tracker cannot take now fails, or waits
#                       #   and is sent later (by the next lt that reaches it, or
#                       #   `lt issue pending --send`); one item's writes keep their order
# stamp_at = "send"     # send | queue: when a waiting write's placeholders are filled
# pending = "applied"   # applied | marked | hidden: what reads show of writes not yet sent
#                       #   (laid over the copy and marked; listed at an item's head; nothing)
# flush = "now"         # now | "after N" | "every DURATION": when refreshes that could not
#                       #   be made are made (refreshes of one item are always one)

# [issues.archive]      # old items rolled out of the copy's files into compressed archives
#                       #   in it (every command answers as before); [trackers.NAME.archive]
#                       #   overrides it for one, key by key
# enabled = true        # checked after a sync; `lt issue archive` runs it either way
# min_items = 2000      # below this many items in the copy, no check after a sync
# closed_after = "180 days"   # closed, and not updated by the tracker for this long
# open_after = "off"    # open and not updated for this long ("off": open items stay)
# keep_labels = []      # items with any of these labels, milestones or keys never go
# keep_milestones = []
# keep_items = []
# every = "7 days"      # between checks after a sync
# group = "year"        # year | month: one archive a year (or month) of the last update
# level = 6             # deflate's 0 to 9
# search = true         # whether `lt issue search` reads archived items without --archived

# [await]
# `lt await`: the longest it sleeps on a run, and how far past the run's estimate it goes on
# before waking (a duration, or a share of the estimate).
# max = "4 h"
# past = "20%"

# [queue]
# Runs that wait their turn, so several agents on one machine do not start heavy runs at
# once. A run queues by `lt run --queue`, by a shim's `queue` key, or by a class below where
# enabled = true. A run not started through lt is seen only as the machine's load.
# enabled = false
# poll = "5 s"
# max_wait = "2 h"
# then = "run"                  # run | fail (exit 75), when max_wait has passed
# say = "changes"               # none | start | changes | "every 10 min"
# age_step = "10 min"           # a waiter's priority rises by one each step it waits
# group = "agents"              # the group of a run that names none (or LINEAR_TIME_GROUP)
# [queue.classes.heavy]
# when = { expected_over = "3 min" }
# kinds = ["ci"]
# calls = ["cargo test"]
# at_once = 1
# load_under = 1.0              # per core
# free_disk = { path = ".", at_least = "15 GB" }
# [queue.classes.light]
# when = { expected_under = "3 min" }
# at_once = 4
# beside = { heavy = { env = { CARGO_BUILD_JOBS = "2" } } }
# policy = "plain"              # plain | auto: start beside a full class when the record says
#                               #   it ends sooner and slows no run going past max_slowdown
# max_slowdown = 0.25           # with auto: a share of a running run's estimate
# background = false            # true: its runs at the background's priority, yielding to the
#                               #   rest (their history kept apart); lt run --no-background overrides
# [queue.groups.agents]
# tiers = [{ priority = 1, when = { expected_under = "1 min" } }, { priority = 0 }]
# [queue.groups.editor]
# exempt = true
"#;
