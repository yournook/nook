#!/usr/bin/env bash
# Runs the tests that are new since this branch left BASE several times, 3 times if TIMES is missing:
#
#     scripts/new-tests.sh BASE [TIMES]
#
# A test that fails now and then fails for somebody else later. Changes that are not committed count
# too, but a new file only after `git add`. A test that was only moved is not new.
#
# Needs https://nexte.st.
set -euo pipefail

if [ $# -lt 1 ] || [ $# -gt 2 ]; then
    echo "usage: scripts/new-tests.sh BASE [TIMES], such as scripts/new-tests.sh main 3" >&2
    exit 64
fi
times="${2:-3}"
cd "$(git rev-parse --show-toplevel)"
start="$(git merge-base "$1" HEAD)"

# A function is a test if `#[test]` or `#[tokio::test]` is before it, also if only one of the two lines changed.
names="$(git diff --no-ext-diff --no-color --no-renames -U3 "$start" -- 'crates/*.rs' | awk '
    /^(---|\+\+\+) / { if ($2 != "/dev/null") { split($2, path, "/"); crate = path[3] } ; next }
    /^@@/ { before = after = 0; next }
    { sign = substr($0, 1, 1); line = substr($0, 2) }
    line ~ /^ *#\[(tokio::)?test[](]/ { if (sign != "+") before = 1; if (sign != "-") after = 1; next }
    match(line, /^ *(async )?fn [a-z0-9_]+/) {
        name = substr(line, 1, RLENGTH); sub(/^ *(async )?fn /, "", name)
        if (sign == "-" && before) old[name] = 1
        if (sign == "+" && after) new[crate " " name] = 1
        if (sign != "+") before = 0
        if (sign != "-") after = 0
    }
    END { for (test in new) { split(test, part, " "); if (!(part[2] in old)) print test } }' | sort)"
if [ -z "$names" ]; then
    echo "no test is new since $1"
    exit 0
fi

echo "runs $(wc -l <<<"$names" | tr -d ' ') new tests $times times"
filter="$(awk '
    { names[$1] = names[$1] (names[$1] ? "|" : "") $2 }
    END { for (crate in names) { printf "%s(package(=%s) & test(/(^|::)(%s)$/))", more, crate, names[crate]; more = " | " } }' <<<"$names")"
exec cargo nextest run --workspace --locked --no-fail-fast --stress-count "$times" \
    --status-level fail --final-status-level fail -E "$filter"
