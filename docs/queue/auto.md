# `auto`: starting beside a full class

Part of [linear-time](../../README.md)'s documentation, under [the queue](README.md).

**`auto`.** A class with `policy = "auto"` (or `--queue=auto`) may start beside a full class
when the record says it ends sooner by starting now and slows no run already going by more
than `max_slowdown` (a quarter of that run's estimate, by default). It reads how a family of
runs slows with the machine's load: the slope of its time against the load at its start,
trusted from 8 runs that ended well, whose loads span at least 0.5 per core, and at least half
of which kept their processor time. Until then the class's plain rule decides, and the waiter
and `lt estimate --explain` say so. It never passes an earlier waiter, a load limit, a disk
need or an exclusive run. It may start a run beside a class its own `beside` does not name
(the record saying the two slow each other little), and the run is given the variables its
`beside` names for the classes it does run beside.

**In a stamp:** `{{queue start K}}` and `{{queue end K}}` say when a run of K queued now
would be expected to start and end; they fail, naming why, where that cannot be said (it
would wait on the load, on free disk, or on a run with no estimate).

**Trust.** A project's or directory's file may make its runs wait more, at once. Whatever
lets runs go sooner or ahead of others, sets a variable for a run, or moves the queue's
directory (`enabled = false`, `beside`, a higher `at_once` or `load_under`, a priority above
0, an exempt group, `queue = false` on a shim, `policy = "auto"`, a group moved to a queue of
its own) waits for `lt allow`.
