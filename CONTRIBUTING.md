# Contributing to linear-time

Thank you for helping. An issue or a pull request is welcome; for a change of any size, an
issue first saves work on both sides. Everyone here is held to the
[code of conduct](CODE_OF_CONDUCT.md). A security problem goes privately, as
[SECURITY.md](SECURITY.md) says, never in a public issue.

## The checks

Every pull request passes one script, `ci/check.sh`, which is what CI runs too:

```sh
ci/check.sh                     # fmt, the configuration's page, clippy and the tests on each
                                # of the four builds, doc, and the tests under a hostile
                                # environment
ci/check.sh clippy-none test-none   # chosen steps; the script's head lists them all
```

The four builds are `""` (everything), `--no-default-features --features github`,
`--no-default-features --features issues` and `--no-default-features`; each step is plain
cargo (`cargo fmt --check`, `cargo clippy --all-targets $FEATURES -- -D warnings`, `cargo test
--no-fail-fast $FEATURES`), so any of them can be run alone. `--no-fail-fast`: without it,
`cargo test` stops at the first test binary that fails, and the rest of that build's tests are
never run.

The same checks in CI's Linux image, from the checkout:

```sh
docker build -t lt-ci -f ci/Dockerfile .
docker run --rm -v "$PWD:/work" -w /work --user "$(id -u):$(id -g)" lt-ci ci/check.sh
```

Where linear-time's own `lt` is installed, `ci/check.sh` times each step with it (`lt run
STEP`) and its long steps wait their turn beside your other heavy runs (the repository's
`linear-time.toml`). The record it keeps is yours, in `.linear-time/`, which git ignores; no
run of anyone's is ever committed. Without an installed `lt`, the steps run bare.

CI also reads the commits a pull request brings for credentials, with
[gitleaks](https://github.com/gitleaks/gitleaks) and its own rules (`gitleaks git
--log-opts=main..HEAD .` does the same here). A find that is no credential (a test's made-up
token) is allowed by its fingerprint in `.gitleaksignore`, one line each, with the reason above
it.

On macOS a debug build may print `ld: __eh_frame section too large ... compact unwind` for
each binary. It is the linker's note on a large debug binary, not an error and not a lint;
nothing needs doing about it.

## What the checks hold to

- **Lints.** Clippy runs its `pedantic` group too; each lint turned off is named in
  `Cargo.toml` with its reason, and an `allow` in the code carries its reason beside it.
- **No network in the tests.** `gh` is stood in for by a fake (the `gh` test binary itself,
  called through a link of that name), and the clock by `LINEAR_TIME_TEST_NOW` (read, like the
  tests' traces and stand-in load, by a debug build alone: an installed `lt` answers to none
  of them).
- **Property tests** (proptest) run a bounded number of cases; `PROPTEST_CASES=1000 cargo
  test` (or `ci/check.sh props`) runs more. A case that fails is kept by its seed in
  `proptest-regressions/` (a file beside the test's own path: `tests/issues.rs`'s in
  `proptest-regressions/tests/issues.txt`), and the failure prints the seed and the file.
  Commit the file with the mend: every later `cargo test` runs its cases first.
- **A new test is seen failing first,** on the code before the change, and failing again with
  the change undone: a test that passes either way tests nothing.
- **Every write goes through `fsutil`,** where the one rule of where lt writes is kept (its
  module's doc says the rule). `tests/guard.rs` reads the source and fails on a write made
  anywhere else, unless the line above says why (`// write: ...`). A path is made from a name
  read back only through `name::Name`.
- **A test that starts lt** starts it through `tests/common`'s sandbox, which gives it an
  environment of its own; `ci/hostile-env.sh` runs the tests with every variable lt reads set
  to name a decoy, and fails if the decoy changed.
- **Every file a comment or a document names is in the repository** (`tests/references.rs`).
- **A comment gives its reason in words,** never as the code of a finding kept somewhere a
  reader cannot see (`tests/guard.rs` refuses such a code, a capital letter and one or two
  digits, and a review's addendum or lettered finding; what it lets by is listed there with
  its reason).
- **Every key of the configuration is on `docs/configuration.md`,** under its table with its
  default and what it does, and the page names no key the code does not read
  (`ci/config-docs.sh`, which reads the keys from the shapes in `src/config/file.rs`). A new
  key goes onto the page in the same pull request; the release workflow refuses a tag
  otherwise.
- **Each source file opens with its licence's SPDX line** (`MIT OR Apache-2.0`).

## How the source is laid out

`src/lib.rs` lists the modules in the order that teaches the project: the clock and the
stamps, the timer and its record with waiting on a run (`awaiting`), runs held for later
(`held`) with the queue and the shims, the issues, the configuration, then the command line
and the plumbing. A module with parts is a directory with its `mod.rs`
(never `x.rs` beside `x/`), each part one subject; each module's `lt doctor` checks are beside
it, as its `doctor.rs` or a module of its file. The crate is the `lt` binary's: its library is
there for the binary and its tests, and is no interface of its own. A program that calls it
does not get the binary's rule of where it writes unless it calls `fsutil::guard_writes` and
`fsutil::set_places` first.

## The repository's rules

`main` changes by pull request alone (`.github/rulesets/main.json`, put in force by
`ci/apply-rules.sh`): the `ci` check passed on the branch brought up to date with `main`, one
approval from the code owner (`.github/CODEOWNERS`), every conversation resolved, and a
linear history (a pull request is merged by squashing it into one commit, the one way the
repository allows); no force push to `main` and no deletion of it. A release tag `v*` is
made, moved or deleted by an administrator alone. An administrator may pass by the rules, to
mend a CI that is itself broken; no one else may.

The crate is published from the release workflow's last job, in the environment `crates-io`
(`.github/environments/crates-io.json`, made by `ci/apply-rules.sh` before the first tag: a
job naming an environment no one made would make it with no protection at all). Each publish
waits for a code owner's approval, and the environment may be used from `v*` tags alone. Its
crates.io token is a secret of that environment (`gh secret set CARGO_REGISTRY_TOKEN --env
crates-io`), never a repository secret, which any workflow a writer pushes on any branch could
read; `ci/apply-rules.sh` fails while a repository secret of that name stands. The token is
made on crates.io scoped to this crate alone, to `publish-new` and `publish-update`, with an
expiry. `ci/apply-rules.sh --dry-run` prints every call it would make and sends none.

A change a user would notice goes into `CHANGELOG.md`'s Unreleased section in the same pull
request. At a release the version is raised in `Cargo.toml`, the README's links into the
repository with it (`tests/docs.rs` fails while they name another tag), and the Unreleased
entry becomes `## [X.Y.Z] - DATE`; the release workflow refuses a tag `vX.Y.Z` that is not the
version, that is not annotated (the tag is made with `git tag -a`, or `-s` to sign it, so it
carries its own date), while a placeholder the release fills is left in the tree, or while
DATE is not the tag's date (`ci/release-ready.sh`). A lightweight tag already pushed is
deleted on GitHub as well as here before the annotated one is pushed: the refusal gives the
four commands.

## Licence

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed
as in the README, without any additional terms or conditions.
