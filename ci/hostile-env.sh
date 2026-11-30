#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# The test suite under a hostile environment: everything lt reads from the environment
# set to name a decoy, as a contributor's own settings would, and the decoy checked byte for
# byte untouched afterwards. A test that starts lt or a shim without `tests/common`'s sandbox
# would read the decoy's configuration and write to its record, queue, copy or cache; a test's
# git that reads the person's GIT_* or git configuration would commit to the decoy repository or
# run its hooks. TMPDIR, where each test makes its project, is inside the decoy project: a
# test's lt that walked up past its own directory would take the decoy's file for a level.
#
#   ci/hostile-env.sh [cargo test's arguments...]
#
# Exits non-zero if the tests fail or the decoy changed.
set -eu
cd "$(dirname "$0")/.."
decoy=$(mktemp -d "${TMPDIR:-/tmp}/lt-decoy.XXXXXX")
trap 'rm -rf "$decoy"' EXIT

# cargo and rustup are found where they are before HOME is moved.
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"

# A decoy project, with a record of its own.
mkdir -p "$decoy/project/.linear-time/runs"
cat > "$decoy/project/linear-time.toml" <<'TOML'
root = true
[time]
zone = "Pacific/Chatham"
[timer]
min_seconds = 0
[queue]
enabled = true
TOML
printf '{"v":1,"kind":"decoy","minutes":1.5,"exit":0,"start":"2026-01-02T03:04:05Z","machine":"decoy"}\n' \
  > "$decoy/project/.linear-time/runs/runs-decoy-2026-01.jsonl"
printf '{"decoy":{"cores":2}}\n' > "$decoy/project/.linear-time/runs/machines.json"
# A decoy user: configuration, state (a queue, a project's copy), data (shims) and cache (a model).
for d in config/linear-time state/linear-time/queues/default state/linear-time/projects/decoy/issues/github \
         data/linear-time/shims cache/linear-time/projects/decoy home; do
  mkdir -p "$decoy/$d"
done
printf '[time]\nzone = "Asia/Kathmandu"\n[queue]\nenabled = true\n' > "$decoy/config/linear-time/config.toml"
printf '{"id":"1-2","decoy":true}\n' > "$decoy/state/linear-time/queues/default/1-2.json"
printf '{"decoy":true}\n' > "$decoy/state/linear-time/projects/decoy/issues/github/.state.json"
printf '#!/bin/sh\necho decoy\n' > "$decoy/data/linear-time/shims/cargo"
printf '{"decoy":true}\n' > "$decoy/cache/linear-time/projects/decoy/model.json"

# A decoy repository, as a hook's environment names one: a test's git that reads GIT_DIR or
# GIT_INDEX_FILE would commit to it or rewrite its index. And a decoy global configuration whose
# hooks leave a mark: a test's git that reads the person's configuration would run them.
mkdir -p "$decoy/repo" "$decoy/hooks"
(cd "$decoy/repo" && GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git init -q \
  && printf 'decoy\n' > file && GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git add file \
  && GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git -c user.name=decoy \
     -c user.email=decoy@example.invalid commit -q -m decoy)
for h in pre-commit post-commit post-checkout; do
  printf '#!/bin/sh\necho %s >> "%s/hooks/ran"\n' "$h" "$decoy" > "$decoy/hooks/$h"
  chmod +x "$decoy/hooks/$h"
done
printf '[core]\n\thooksPath = %s/hooks\n[user]\n\tname = decoy\n\temail = decoy@example.invalid\n' \
  "$decoy" > "$decoy/home/.gitconfig"

# Every test's directory under the decoy project, which is compared without it.
mkdir -p "$decoy/project/tmp"
export TMPDIR="$decoy/project/tmp"

export HOME="$decoy/home" XDG_CONFIG_HOME="$decoy/config" XDG_STATE_HOME="$decoy/state" \
  XDG_DATA_HOME="$decoy/data" XDG_CACHE_HOME="$decoy/cache"
export LINEAR_TIME_CONFIG="$decoy/project/linear-time.toml" LINEAR_TIME_ZONE="Pacific/Chatham" \
  LINEAR_TIME_SHIMS=off LINEAR_TIME_GROUP=decoy LINEAR_TIME_MACHINE=decoy LINEAR_TIME_DEPTH=0 \
  LINEAR_TIME_LOCK_WAIT=1 TZ="Pacific/Chatham" \
  GIT_DIR="$decoy/repo/.git" GIT_INDEX_FILE="$decoy/repo/.git/index" GIT_WORK_TREE="$decoy/repo"

snapshot() {
  (cd "$decoy" && find . -path ./project/tmp -prune -o -print | LC_ALL=C sort &&
    find . -path ./project/tmp -prune -o -type f -print | LC_ALL=C sort | xargs shasum -a 256)
}
before=$(snapshot)
status=0
cargo test --no-fail-fast "$@" || status=$?
after=$(snapshot)
if [ "$before" != "$after" ]; then
  echo "hostile-env: the decoy changed (a test reached the user's settings or files):" >&2
  printf '%s\n' "$before" > "$decoy.before"; printf '%s\n' "$after" > "$decoy.after"
  diff "$decoy.before" "$decoy.after" >&2 || true
  rm -f "$decoy.before" "$decoy.after"
  status=1
fi
[ "$status" = 0 ] && echo "hostile-env: tests passed, the decoy untouched"
exit "$status"
