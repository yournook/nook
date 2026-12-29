#!/usr/bin/env bash
# What .github/workflows/ci.yml needs around scripts/mutants.sh to share the mutants of
# a pull request between several jobs:
#
#     scripts/mutants-ci.sh shards LIST
#     scripts/mutants-ci.sh report DIRECTORY LISTED UNCHANGED TRIED
#
# `shards` prints the output `shards` of a job: the numbers of the shards for the mutants
# in the file LIST, as a JSON array. It is empty if there are none.
#
# `report` prints the summary of all jobs as Markdown, and fails unless the tests passed on
# the unchanged code, every mutant was tried, and none was missed or timed out. If there are
# no mutants, it passes without the tests. DIRECTORY has the list of all mutants in
# mutants-list/mutants.txt, and the lists that cargo-mutants wrote for each shard in
# mutants-shard-<number>/. LISTED, UNCHANGED, and TRIED are the results that GitHub gives
# the job that listed the mutants, the one that ran the tests on the unchanged code, and the
# jobs that tried the mutants, such as `success`.
set -euo pipefail
# So that sort and comm have the same order.
export LC_ALL=C

# Each job first builds everything, so a job for one or two mutants is not worth it. GitHub
# runs at most 20 jobs of a free account at the same time, and other pull requests need
# some of them.
mutants_per_shard=5
most_shards=15

shards() {
    local mutants count shard list=""
    mutants="$(wc -l < "$1")"
    count=$(((mutants + mutants_per_shard - 1) / mutants_per_shard))
    if [ "$count" -gt "$most_shards" ]; then
        count=$most_shards
    fi
    for ((shard = 0; shard < count; shard++)); do
        list="$list${list:+,}$shard"
    done
    echo "shards=[$list]"
}

# Prints the mutants in the file $2 under the heading $1, and fails if there are any.
none_in() {
    [ -s "$2" ] || return 0
    printf '\n### %s\n\n' "$1"
    sed 's/.*/- `&`/' "$2"
    return 1
}

report() {
    local directory="$1" listed="$2" unchanged="$3" tried="$4" list code=0
    local all="$directory/mutants-list/mutants.txt"
    echo "## Mutants"
    echo
    if [ "$listed" != success ] || [ ! -f "$all" ]; then
        echo "The mutants could not be listed. The job for that ended with \`$listed\`."
        return 1
    fi
    if [ ! -s "$all" ]; then
        echo "The change has no mutants."
        return 0
    fi
    if [ "$unchanged" != success ]; then
        echo "The tests did not pass on the unchanged code, so a caught mutant proves nothing. The job for that ended with \`$unchanged\`."
        echo
        code=1
    fi

    # Not local, because the trap runs after this function.
    lists="$(mktemp -d)"
    trap 'rm -rf "$lists"' EXIT
    for list in caught missed timeout unviable; do
        find "$directory" -path "*/mutants-shard-*/$list.txt" -exec cat {} + | sort > "$lists/$list"
        cat "$lists/$list" >> "$lists/unsorted"
    done
    sort "$lists/unsorted" > "$lists/tried"
    sort "$all" > "$lists/all"
    comm -23 "$lists/all" "$lists/tried" > "$lists/not-tried"
    # Also a mutant that two shards tried.
    comm -13 "$lists/all" "$lists/tried" > "$lists/unexpected"

    echo "| Mutants | Caught | Missed | Timed out | Unviable | Not tried |"
    echo "| --- | --- | --- | --- | --- | --- |"
    for list in all caught missed timeout unviable not-tried; do
        printf '| %d ' "$(wc -l < "$lists/$list")"
    done
    echo "|"
    none_in "Missed: no test notices these changes" "$lists/missed" || code=1
    none_in "Timed out: the build or the tests did not end in time" "$lists/timeout" || code=1
    none_in "Not tried" "$lists/not-tried" || code=1
    none_in "Tried more than once, or not in the list" "$lists/unexpected" || code=1
    if [ "$tried" != success ]; then
        printf '\nThe jobs that try the mutants ended with `%s`.\n' "$tried"
        code=1
    fi
    return "$code"
}

case "$#:${1:-}" in
    2:shards | 5:report) "$@" ;;
    *)
        echo "usage: scripts/mutants-ci.sh shards LIST | report DIRECTORY LISTED UNCHANGED TRIED" >&2
        exit 64
        ;;
esac
