#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# The checks a change must pass: what CI runs, in its Linux image and on macOS, and what a
# contributor runs before a pull request. One script, so the three cannot drift apart.
#
#   ci/check.sh                 the usual steps: fmt, config-docs, clippy and test on each
#                               of the four builds, doc, and the tests under a hostile
#                               environment
#   ci/check.sh STEP...         those steps alone, in that order
#
# Steps: fmt; config-docs (every key of the configuration on docs/configuration.md, and no
# other: ci/config-docs.sh); clippy-BUILD and test-BUILD for BUILD default, github, issues and
# none (`clippy` and `test` are all four); doc; hostile-env; props (every property with PROPTEST_CASES cases,
# 1000 unless it is set); deny (`cargo deny check`); msrv (the oldest Rust `Cargo.toml` names
# builds lt, in each of the four builds); package (`cargo publish --dry-run`). The last three need the network.
#
# Each step is timed by `lt run STEP` where linear-time's `lt` is installed, so its estimate
# grows with use and the long steps wait their turn in the queue (`linear-time.toml`); the
# record is each contributor's own, and ignored by git. In CI, or with LT_CHECK_BARE=1, or
# where no such `lt` is on the PATH, each step runs bare. The installed `lt`, never the tree's
# own build: a tree that is broken must not stop its own checks.
#
# Exits at the first step that fails, with its status.
set -eu
cd "$(dirname "$0")/.."

features() {
    case $1 in
    default) echo "" ;;
    github) echo "--no-default-features --features github" ;;
    issues) echo "--no-default-features --features issues" ;;
    none) echo "--no-default-features" ;;
    *) echo "ci/check.sh: no build named $1 (default, github, issues, none)" >&2; exit 2 ;;
    esac
}

# Whether the `lt` on the PATH is linear-time's (another crate installs a program of that name).
timed=no
if [ -z "${CI:-}" ] && [ -z "${LT_CHECK_BARE:-}" ] && command -v lt >/dev/null 2>&1 \
    && lt --version 2>/dev/null | grep -q '(features:'; then
    timed=yes
else
    echo "ci/check.sh: each step runs bare (no linear-time lt on the PATH, or CI, or LT_CHECK_BARE)"
fi

# One step, by its kind: timed where it can be, else bare. A configuration named in the
# environment for another project is not this one's.
run() {
    kind=$1
    shift
    echo "== $kind: $*"
    if [ "$timed" = yes ]; then
        env -u LINEAR_TIME_CONFIG lt run "$kind" -- "$@"
    else
        "$@"
    fi
}

step() {
    case $1 in
    fmt) run fmt cargo fmt --check ;;
    config-docs) run config-docs ci/config-docs.sh ;;
    clippy) for b in default github issues none; do step "clippy-$b"; done ;;
    test) for b in default github issues none; do step "test-$b"; done ;;
    clippy-*)
        # shellcheck disable=SC2046 # the features are words
        run "$1" cargo clippy --locked --all-targets $(features "${1#clippy-}") -- -D warnings ;;
    test-*)
        # shellcheck disable=SC2046
        run "$1" cargo test --locked --no-fail-fast $(features "${1#test-}") ;;
    doc) run doc env RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps ;;
    hostile-env) run hostile-env ci/hostile-env.sh --locked ;;
    props) run props env PROPTEST_CASES="${PROPTEST_CASES:-1000}" cargo test --locked --no-fail-fast ;;
    deny) run deny cargo deny check ;;
    msrv)
        msrv=$(sed -n 's/^rust-version = "\(.*\)"$/\1/p' Cargo.toml)
        for b in default github issues none; do
            # shellcheck disable=SC2046 # the build's flags, as words
            run "msrv-$b" cargo "+$msrv" check --locked $(features "$b")
        done ;;
    package) run package cargo publish --dry-run --locked ;;
    *) echo "ci/check.sh: no step named $1" >&2; exit 2 ;;
    esac
}

if [ $# -eq 0 ]; then
    set -- fmt config-docs clippy test doc hostile-env
fi
for s in "$@"; do
    step "$s"
done
echo "ci/check.sh: passed: $*"
