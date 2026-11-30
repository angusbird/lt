#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Fails unless the tree may be released as TAG: the tag is `v` and `Cargo.toml`'s version, no
# placeholder the release fills (the repository's address, the tag, the date: the three words
# in `words` below) is left anywhere in the tree, and CHANGELOG.md's entry for the version is
# headed `## [X.Y.Z] - DATE` with DATE the tag's own date. Run by the release workflow before
# anything is built.
#
#   ci/release-ready.sh TAG     prints each fault; exits 1 if there is any
#
# A release tag is annotated (`git tag -a`, or `-s` signed): its date is the tagger's, in the
# zone the tag was made in. A lightweight tag has no date of its own (git would give its
# commit's, which may be days before), and is refused. The release workflow fetches the tags
# whole (`fetch-depth: 0`), so an annotated tag is read as itself.
#
# Plain sh, git and grep, so it runs in CI's image and on macOS with nothing built.
set -eu
cd "$(dirname "$0")/.."
[ $# -eq 1 ] || { echo "usage: ci/release-ready.sh TAG" >&2; exit 2; }
tag=$1
faults=0
fault() {
    echo "ci/release-ready.sh: $*" >&2
    faults=$((faults + 1))
}

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
[ "$tag" = "v$version" ] || fault "the tag is $tag, and Cargo.toml's version is $version"

# The words are written split, so this file is not one that holds them.
words='REPOSITORY''_URL|RELEASE''_TAG|RELEASE''_DATE'
left=$(git grep -n -I -E "$words" -- . || true)
if [ -n "$left" ]; then
    fault "a word the release fills is still in the tree:"
    echo "$left" >&2
fi

date=$(git for-each-ref --format='%(taggerdate:short)' "refs/tags/$tag")
if ! git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
    fault "no tag $tag in this clone"
elif [ "$(git cat-file -t "refs/tags/$tag")" != tag ]; then
    fault "$tag is a lightweight tag, which has no date of its own: take it away here and from GitHub (an administrator alone may delete a release tag there), then make it again annotated and push it: git tag -d $tag; git push origin :refs/tags/$tag; git tag -a $tag -m 'linear-time $version'; git push origin $tag"
elif ! grep -qxF "## [$version] - $date" CHANGELOG.md; then
    fault "CHANGELOG.md has no line '## [$version] - $date' (the tag's date)"
fi

[ "$faults" -eq 0 ] || exit 1
echo "ci/release-ready.sh: $tag may be released"
