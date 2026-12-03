# Shims

Part of [linear-time](../README.md)'s documentation.


A shim is a file named as a program (`cargo`), in a directory put first on `PATH`, that runs
the real program through the timer. Definitions live in `linear-time.shims.toml` beside the
configuration, written by `lt shims`; commit it with the project.

```sh
lt shims add cargo --only build,test,clippy --skip --version --kind 'cargo-{1}' --say both
lt shims add ci --kind ci -- make -j4 ci      # a new name for a longer command
lt shims install                              # writes the files; prints the PATH line
lt shims status                               # what is wrong, if anything
```

- `--only` times only those first arguments; `--skip` steps aside where an argument matches
  (exactly, or `/regex/`).
- `--kind` names what a call is kept as: `{0}` is the program's name, `{1}` to `{9}` its
  arguments, joined by `-` (`cargo-{1}` makes `cargo test` the kind `cargo-test`).
- `--say` is what the shim prints on standard error: `none` (the default, since some tools
  read their child's error output), `estimate` before, `took` after, or `both`.
- `--style script` (the default) is a link to a small shell script you can read; `--style
  link` is a link to `lt` itself, which starts no shell.
- `--tty-only` steps aside when standard output is not a terminal; `--nested pass` steps
  aside inside a timed run already.
- `--background` runs its calls at the background's priority, `--no-background` at the usual
  one, whatever their queue's class says (`background` in the file; see [the
  queue](queue/README.md)).
- `--queue[=CLASS]`, `--no-queue`, `--exclusive`, `--max-wait`, `--then` and `--priority` say
  how its runs wait their turn: see [Runs that wait their turn](queue/README.md).
- `--no-defer` (`defer = false`) runs its calls at once where their class defers them to a
  window ([deferred by its class](queue/held.md#deferred-by-its-class)); since lt 1.1, and lt 1.0
  refuses a shims file that holds it ([read by lt 1.0](configuration.md#read-by-lt-10)).
- `--group`, then `lt shims disable --group NAME` and `enable`, switch several at once; the
  switch is read at each call, so no install is needed. `LINEAR_TIME_SHIMS=off` turns every
  shim off for one shell.
- `lt shims export` and `import` move definitions between projects. Ready-made sets for Rust,
  Node, Python and make are in [`examples/shims/`](../examples/shims) in this repository (not
  installed by `cargo install`): a start, to be edited.
  `lt shims import examples/shims/rust.toml --group rust`.
- Beside these: `--min-seconds` (a call naming no kind and shorter is not kept), `--disabled`
  (defined switched off), `--from FILE` (definitions from a file `lt shims export` wrote), and
  the level a definition is written at (`--user` for every project, `--project`, the default
  inside one, or `--at DIR`). `lt shims remove` takes definitions out, `lt shims groups` lists
  each group and whether it is on, and `lt shims uninstall` removes every file lt wrote in the
  shims' directory. `lt shims add --help` and the others say the rest.

A shim never stands in its program's way. Called outside any project, it runs the real
program silently. If `lt` fails before the program starts, or is gone, the program runs
untimed (a script shim says so in one line). The real program is the next of its name on
`PATH` that is not a shim, or `--real PATH`.

Keep nothing of your own in a shims' directory: since it comes first on `PATH`, a program
there runs in place of any other of its name. `lt` never writes over or removes a file it did
not write, and `lt doctor` (`shims.installed`) and `lt shims status` name every such program.
