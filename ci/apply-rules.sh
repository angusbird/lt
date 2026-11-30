#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# The repository's rules, as `.github/rulesets/*.json` and `.github/environments/*.json` write
# them, put in force on GitHub: each ruleset made, or replaced where one of its name stands;
# each environment made or replaced, its required reviewers the code owners, and the refs it
# may be deployed from set to release tags alone. Run by a maintainer, with `gh` signed in as
# an administrator of the repository.
#
#   ci/apply-rules.sh [OWNER/REPO]            (default: the repository of the checkout's remote)
#   ci/apply-rules.sh --dry-run [OWNER/REPO]  prints each call it would make and its body, and
#                                             makes none, not even a read (default: Cargo.toml's
#                                             repository)
#
# `main.json`: the default branch changes by pull request alone, with the `ci` check passed on
# the branch brought up to date, the code owner's approval (one), every conversation resolved,
# a linear history (a pull request merged by squash alone), no force push and no deletion.
# `tags.json`: a release tag `v*` is made, moved or deleted by none but an administrator. An
# administrator may pass by either (to mend a CI that is itself broken); no one else may.
#
# `environments/crates-io.json`: the environment the release workflow's publish job runs in.
# A job that names an environment no one made makes it on its first run, with no protection
# rule and no secret (GitHub's documentation), so it is made here before any tag: its required
# reviewers are the users `.github/CODEOWNERS` names for `*` (one of them approves each
# publish; at most six), a reviewer may approve a run they started (`prevent_self_review`
# false: the maintainer who pushes the tag is the one who approves it), and it may be used from
# tags matching `v*` alone (a deployment policy of type tag; any other policy is taken off).
# The crates.io token is a secret of this environment, never of the repository: a job reads an
# environment's secret only once the environment's reviewers have approved it, and a
# repository secret is read by any workflow on any branch a writer pushes. The script refuses
# to end quietly while a repository secret of that name stands. On a private repository
# required reviewers need a paid plan; a public one has them on every plan.
set -eu
cd "$(dirname "$0")/.."
dry=no
if [ "${1:-}" = "--dry-run" ]; then
    dry=yes
    shift
fi
if [ $dry = yes ]; then
    repo=${1:-$(sed -n 's#^repository = "https://github.com/\(.*\)"$#\1#p' Cargo.toml)}
else
    repo=${1:-$(gh repo view --json nameWithOwner --jq .nameWithOwner)}
fi
tags='v*'
secret=CARGO_REGISTRY_TOKEN

# What was done, or in a dry run what would be.
say() {
    if [ $dry = yes ]; then echo "dry run, not done: $*"; else echo "$*"; fi
}
# `call METHOD PATH [BODY_FILE]`: the call made, or in a dry run printed with its body. A read
# in a dry run prints what it would read and gives nothing back.
call() {
    if [ $dry = yes ]; then
        echo "would call: gh api --method $1 repos/$repo/$2" >&2
        if [ $# -gt 2 ]; then sed 's/^/    /' "$3" >&2; fi
        return 0
    fi
    if [ $# -gt 2 ]; then
        gh api --method "$1" "repos/$repo/$2" --input "$3"
    else
        gh api --method "$1" "repos/$repo/$2"
    fi
}
# `read_ids PATH JQ`: a read of a list, every page of it (GitHub gives 30 a page); nothing in a
# dry run.
read_ids() {
    if [ $dry = yes ]; then
        echo "would read: gh api --paginate repos/$repo/$1 --jq '$2'" >&2
        return 0
    fi
    gh api --paginate "repos/$repo/$1" --jq "$2"
}

for file in .github/rulesets/*.json; do
    name=$(sed -n 's/^  "name": "\(.*\)",$/\1/p' "$file")
    id=$(read_ids rulesets ".[] | select(.name == \"$name\") | .id")
    if [ -n "$id" ]; then
        call PUT "rulesets/$id" "$file" >/dev/null
        say "$repo: ruleset \"$name\" replaced ($file)"
    else
        call POST rulesets "$file" >/dev/null
        say "$repo: ruleset \"$name\" made ($file)"
    fi
done

# The code owners of `*`, as reviewers: `{"type": "User", "id": N}` each.
owners=$(sed -n 's/^\*[[:space:]]\{1,\}//p' .github/CODEOWNERS | tr ' \t' '\n\n' | sed -n 's/^@//p')
[ -n "$owners" ] || { echo "ci/apply-rules.sh: .github/CODEOWNERS names no owner of *" >&2; exit 1; }
command -v jq >/dev/null || { echo "ci/apply-rules.sh: jq is needed (it puts the reviewers into the environment's body)" >&2; exit 1; }
reviewers='[]'
for login in $owners; do
    case $login in
        */*) echo "ci/apply-rules.sh: $login is a team; name its members in CODEOWNERS" >&2; exit 1 ;;
    esac
    if [ $dry = yes ]; then
        id="<the id of @$login>"
        echo "would read: gh api users/$login --jq .id" >&2
    else
        id=$(gh api "users/$login" --jq .id)
    fi
    reviewers=$(printf '%s' "$reviewers" |
        jq -c --arg id "$id" '. + [{ type: "User", id: (try ($id | tonumber) catch $id) }]')
done
body=$(mktemp)
trap 'rm -f "$body"' EXIT
for file in .github/environments/*.json; do
    env=$(basename "$file" .json)
    # By a JSON reader, whatever the file's layout, and checked: an environment made with no
    # reviewer would let any tag's run publish.
    jq --argjson r "$reviewers" '.reviewers = $r' "$file" > "$body"
    want=$(jq '.reviewers | length' "$body")
    [ "$want" -gt 0 ] || { echo "ci/apply-rules.sh: $file's body holds no reviewer: nothing sent" >&2; exit 1; }
    call PUT "environments/$env" "$body" >/dev/null
    # Read back: what GitHub keeps, not what was sent.
    if [ $dry = yes ]; then
        echo "would read: gh api repos/$repo/environments/$env --jq '<its required reviewers, counted>'" >&2
    else
        got=$(gh api "repos/$repo/environments/$env" \
            --jq '[.protection_rules[]? | select(.type == "required_reviewers") | .reviewers[]?] | length')
        if [ "${got:-0}" -lt "$want" ]; then
            echo "ci/apply-rules.sh: the environment \"$env\" has ${got:-no} required reviewer(s) after it was made, not $want: a publish would wait on no one (a private repository on a free plan has no required reviewers)" >&2
            exit 1
        fi
    fi
    say "$repo: environment \"$env\" made or replaced, reviewed by $(echo $owners | sed 's/\([^ ]*\)/@\1/g') ($file)"
    have=$(read_ids "environments/$env/deployment-branch-policies" \
        '.branch_policies[] | "\(.id) \(.type) \(.name)"')
    echo "$have" | while read -r id type name; do
        [ -n "$id" ] || continue
        if [ "$type" = tag ] && [ "$name" = "$tags" ]; then continue; fi
        call DELETE "environments/$env/deployment-branch-policies/$id" >/dev/null
        say "$repo: environment \"$env\": the policy $type $name taken off"
    done
    if ! echo "$have" | awk -v t="$tags" '$2 == "tag" && $3 == t { f = 1 } END { exit !f }'; then
        printf '{ "name": "%s", "type": "tag" }\n' "$tags" > "$body"
        call POST "environments/$env/deployment-branch-policies" "$body" >/dev/null
    fi
    say "$repo: environment \"$env\" may be used from tags $tags alone"
done

if [ $dry = yes ]; then
    echo "would read: gh api --paginate repos/$repo/actions/secrets --jq '.secrets[].name'" >&2
    echo "dry run: nothing was sent and nothing read"
    exit 0
fi
if gh api --paginate "repos/$repo/actions/secrets" --jq '.secrets[].name' | grep -qxF "$secret"; then
    echo "ci/apply-rules.sh: $secret is a repository secret, which any workflow on any branch reads:" >&2
    echo "  remove it (gh secret delete $secret --repo $repo) and set it on the environment:" >&2
    echo "  gh secret set $secret --env crates-io --repo $repo" >&2
    exit 1
fi
echo "$repo: no repository secret $secret (it belongs to the environment crates-io alone)"
