#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Fails if a key of the configuration is not in `docs/configuration.md`, or if the page names
# a key the configuration does not read. Run by `ci/check.sh config-docs`, by CI, and by the
# release workflow before anything is built.
#
#   ci/config-docs.sh            prints each key missing or stale; exits 1 if there is any
#   ci/config-docs.sh --list     prints every key of the configuration, as the page writes it
#
# The keys are read from the code: the TOML shapes the configuration file is read into
# (`src/config/file.rs`, each `struct ...T` and its fields, `#[serde(rename)]` heeded), walked
# from the file's root (`FileT`). A map of names (`BTreeMap<String, ...>`) is a table whose
# keys are the person's, written `NAME`; a list of tables (`Vec<...T>`) is walked as one table.
# On the page, a key is a row (`| \`key\` | ...`) under its table's heading (`### \`[table]\``,
# or `### The top level`); a table of named keys is a row `| \`[table]\` | \`NAME = ...`. A key
# whose table the page describes in one row (`retry = { times = ..., first = ... }`) is named
# when that row names each of its further parts. Three tables take another's keys, as the page
# says: `[trackers.NAME.requests]` `[issues.requests]`'s, `[trackers.NAME.archive]`
# `[issues.archive]`'s, and `[queues.NAME]` `[queue]`'s but its groups, windows and held runs,
# which are `[queue]`'s alone (the configuration refuses them under `[queues.NAME]`; any such
# key the shapes still name is matched to `[queue]`'s row here, so it is never unlisted).
#
# Plain sh and awk (any POSIX awk: mawk, BSD's, GNU's), so it runs in CI's image and on macOS
# with nothing built.
set -eu
cd "$(dirname "$0")/.."
shapes=src/config/file.rs
page=docs/configuration.md
list=no
[ "${1:-}" = "--list" ] && list=yes

awk -v list="$list" -v shapes="$shapes" -v page="$page" '
function strip(t) {
    gsub(/std::collections::/, "", t)
    while (t ~ /^(Option|Box)</) { sub(/^(Option|Box)</, "", t); sub(/>$/, "", t) }
    return t
}
# Every key below a shape, at `path`, into keys[].
function walk(shape, path,    n, i, f, name, t, key) {
    n = nfields[shape]
    for (i = 1; i <= n; i++) {
        f = field[shape, i]
        name = substr(f, 1, index(f, " ") - 1)
        t = strip(substr(f, index(f, " ") + 1))
        key = (path == "" ? name : path "." name)
        if (t ~ /^BTreeMap<String, */) {
            sub(/^BTreeMap<String, */, "", t); sub(/>$/, "", t); t = strip(t)
            key = key ".NAME"
        }
        if (t ~ /^Vec</) { sub(/^Vec</, "", t); sub(/>$/, "", t); t = strip(t) }
        if (t in nfields) walk(t, key)
        else keys[key] = 1
    }
}
# A key as the page writes it: a table that takes another'"'"'s keys, written as that one.
function alias(k) {
    if (k ~ /^trackers\.NAME\.requests\./) sub(/^trackers\.NAME\.requests\./, "issues.requests.", k)
    else if (k ~ /^trackers\.NAME\.archive\./) sub(/^trackers\.NAME\.archive\./, "issues.archive.", k)
    else if (k ~ /^queues\.NAME\./) sub(/^queues\.NAME\./, "queue.", k)
    return k
}
# Whether `word` stands in `text` as a word of its own.
function has_word(text, word,    i, before, after, rest) {
    rest = text
    while ((i = index(rest, word)) > 0) {
        before = (i == 1 ? "" : substr(rest, i - 1, 1))
        after = substr(rest, i + length(word), 1)
        if (before !~ /[a-z0-9_]/ && after !~ /[a-z0-9_]/) return 1
        rest = substr(rest, i + length(word))
    }
    return 0
}
# Whether the page names `k`: as a row, or in the row of a table that holds it.
function named(k,    p, rest, n, parts, i) {
    if (k in row) return 1
    p = k
    while (p ~ /\./) {
        sub(/\.[^.]*$/, "", p)
        if (p in row) {
            rest = substr(k, length(p) + 2)
            n = split(rest, parts, ".")
            for (i = 1; i <= n; i++)
                if (parts[i] != "NAME" && !has_word(row[p], parts[i])) return 0
            return 1
        }
    }
    return 0
}
FILENAME == shapes {
    if ($0 ~ /^(pub(\([a-z]+\))? )?struct [A-Za-z0-9_]+T \{/) {
        s = $0; sub(/^(pub(\([a-z]+\))? )?struct /, "", s); sub(/ .*/, "", s)
        shape = s; nfields[shape] = 0; rename = ""; skip = 0; next
    }
    if (shape != "" && $0 ~ /^}/) { shape = ""; next }
    if (shape == "") next
    if ($0 ~ /^    #\[serde\(/) {
        if ($0 ~ /rename = "/) { r = $0; sub(/.*rename = "/, "", r); sub(/".*/, "", r); rename = r }
        if ($0 ~ /skip/) skip = 1
        next
    }
    if ($0 ~ /^    (pub(\([a-z]+\))? )?[a-z_][a-z0-9_]*: /) {
        f = $0; sub(/^    (pub(\([a-z]+\))? )?/, "", f)
        name = substr(f, 1, index(f, ":") - 1)
        t = substr(f, index(f, ":") + 2); sub(/,[ \t]*(\/\/.*)?$/, "", t)
        if (rename != "") name = rename
        if (!skip) field[shape, ++nfields[shape]] = name " " t
        rename = ""; skip = 0
    }
    next
}
FILENAME == page {
    if ($0 ~ /^### `\[[A-Za-z0-9_.]+\]`/) {
        table = $0; sub(/^### `\[/, "", table); sub(/\]`.*/, "", table); intable = 1; next
    }
    if ($0 ~ /^### The top level/) { table = ""; intable = 1; next }
    if ($0 ~ /^##/) { intable = 0; next }
    if ($0 ~ /^[|] `\[[A-Za-z0-9_.]+\]` [|] `NAME = /) {
        t = $0; sub(/^[|] `\[/, "", t); sub(/\]`.*/, "", t); row[t ".NAME"] = $0; next
    }
    if (intable && $0 ~ /^[|] `[A-Za-z0-9_]+` [|]/) {
        k = $0; sub(/^[|] `/, "", k); sub(/`.*/, "", k)
        row[(table == "" ? k : table "." k)] = $0
    }
    next
}
END {
    if (!("FileT" in nfields)) { print "ci/config-docs.sh: no `struct FileT` in " shapes; exit 2 }
    walk("FileT", "")
    for (k in keys) shown[alias(k)] = 1
    if (list == "yes") { for (k in shown) print k; exit 0 }
    bad = 0
    for (k in shown) if (!named(k)) { print "not in " page ": " k; bad = 1 }
    # A row is stale where no key of the configuration is it or lies below it.
    for (r in row) {
        found = 0
        for (k in shown) if (k == r || index(k, r ".") == 1) { found = 1; break }
        if (!found) { print "in " page " but read by no code: " r; bad = 1 }
    }
    if (bad) {
        print "ci/config-docs.sh: " page " and the configuration (" shapes ") differ: name each key on the page, under its table, with its default and what it does"
        exit 1
    }
    n = 0; for (k in shown) n++
    print "ci/config-docs.sh: every key of the configuration (" n ") is in " page
}
' "$shapes" "$page"
