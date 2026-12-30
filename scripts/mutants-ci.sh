#!/usr/bin/env bash
# What .github/workflows/ci.yml needs around scripts/mutants.sh to share the mutants of
# a pull request between several jobs:
#
#     scripts/mutants-ci.sh earlier DIRECTORY
#     scripts/mutants-ci.sh keep NOW BEFORE
#     scripts/mutants-ci.sh shards LIST
#     scripts/mutants-ci.sh try BASE NOW SHARD
#     scripts/mutants-ci.sh caught-by OUTPUT
#     scripts/mutants-ci.sh report DIRECTORY LISTED UNCHANGED TRIED
#
# `earlier` downloads what the newest run of this pull request that left something left, into
# DIRECTORY. The branch BRANCH of the repository FROM is that of the pull request.
#
# `keep` chooses the mutants to try. The directory NOW has the list of all mutants in
# mutants.txt, and BEFORE is what an earlier run left in mutants-result/, if there is one. A
# mutant that was noticed then, or that did not build, is not tried again if only tests have
# changed since, and if each of the tests of then is still there. So nobody waits an hour for
# hundreds of mutants after adding a test for one. If a test is changed so that it no longer
# notices a mutant, that is not seen. `keep` writes these lists into NOW:
# - to-try.txt has the mutants to try, which are all of them if anything else has changed.
# - caught.txt and unviable.txt have the others.
# - source.txt and tests.txt say what the code and the tests are now.
#
# `shards` prints the output `shards` of a job: the numbers of the shards for the mutants
# in the file LIST, as a JSON array. It is empty if there are none.
#
# `try` tries those that `keep` chose in the lines that changed since BASE, as far as they
# belong to SHARD, such as 0/15.
#
# `caught-by` prints a line for each caught mutant, with the test that failed first and the
# mutant. OUTPUT is the directory mutants.out. A test that has nothing to do with the mutant
# has failed by chance, and the mutant may be one that no test notices.
#
# `report` prints the summary of all jobs as Markdown, and fails unless the tests passed on
# the unchanged code, every mutant was tried, and none was missed or timed out. If there are
# no mutants to try, it passes without the tests. DIRECTORY has what `keep` wrote in
# mutants-list/, and the lists that cargo-mutants wrote for each shard in
# mutants-shard-<number>/. LISTED, UNCHANGED, and TRIED are the results that GitHub gives
# the job that listed the mutants, the one that ran the tests on the unchanged code, and the
# jobs that tried the mutants, such as `success`. If the tests passed on the unchanged code,
# `report` leaves what the next run can keep in mutants-result/.
set -euo pipefail
# So that sort and comm have the same order.
export LC_ALL=C

# Each job first builds everything, so a job for one or two mutants is not worth it. GitHub
# runs at most 20 jobs of a free account at the same time, and other pull requests need
# some of them.
mutants_per_shard=5
most_shards=15

# A longer regular expression would not fit into the arguments of a command. Without what an
# earlier run found, this many mutants take about as long as all.
most_to_choose=300

# The files with nothing but tests and what they need.
test_files='(^|/)(tests/.*|tests\.rs|[^/]*_tests\.rs)$'

# Prints what is not a test, as one line that is another one if any of it changes.
source_now() {
    git -c core.quotePath=false ls-tree -r HEAD |
        awk -F '\t' -v tests="$test_files" '$2 !~ tests' | git hash-object --stdin
}

# Prints each test in the files with tests, as the file and its name.
tests_now() {
    git -c core.quotePath=false ls-files '*.rs' | { grep -E "$test_files" || true; } |
        while IFS= read -r file; do
            awk -v file="$file" '
                /^[[:space:]]*#\[((tokio::)?test|test_case)[](]/ { is_test = 1 }
                is_test && match($0, /fn [A-Za-z0-9_]+/) {
                    print file, substr($0, RSTART + 3, RLENGTH - 3)
                    is_test = 0
                }' "$file"
        done | sort
}

keep() {
    local now="$1" before="$2" list
    source_now > "$now/source.txt"
    tests_now > "$now/tests.txt"
    sort "$now/mutants.txt" > "$now/to-try.txt"
    : > "$now/caught.txt"
    : > "$now/unviable.txt"
    for list in source tests caught unviable; do
        [ -f "$before/$list.txt" ] || return 0
    done
    cmp -s "$now/source.txt" "$before/source.txt" || return 0
    [ -z "$(comm -13 "$now/tests.txt" "$before/tests.txt")" ] || return 0
    sort "$before/caught.txt" "$before/unviable.txt" | comm -23 "$now/to-try.txt" - > "$now/left.txt"
    if [ "$(wc -l < "$now/left.txt")" -le "$most_to_choose" ]; then
        for list in caught unviable; do
            sort "$before/$list.txt" | comm -12 "$now/to-try.txt" - > "$now/$list.txt"
        done
        mv "$now/left.txt" "$now/to-try.txt"
    fi
    rm -f "$now/left.txt"
}

earlier() {
    local run
    gh api --method GET "repos/$GITHUB_REPOSITORY/actions/workflows/ci.yml/runs" \
        -f event=pull_request -f branch="$BRANCH" -F per_page=10 \
        --jq '.workflow_runs[] | select(.head_repository.full_name == env.FROM) | .id' |
        while IFS= read -r run; do
            if gh run download "$run" --repo "$GITHUB_REPOSITORY" --name mutants-result --dir "$1" </dev/null; then
                echo "The run $run left something."
                break
            fi
        done
}

try() {
    local only=()
    if [ -s "$2/caught.txt" ] || [ -s "$2/unviable.txt" ]; then
        only=(--re "$(expression "$2/to-try.txt")")
    fi
    # Round robin, because the mutants that make tests wait until their time is over are often
    # next to each other, and one job would get them all.
    "$(dirname "$0")/mutants.sh" "$1" --skip-unchanged --in-place \
        --shard "$3" --sharding round-robin ${only[@]+"${only[@]}"}
}

# Prints a regular expression for the names in the file $1.
expression() {
    sed 's/[][\\.*^$+?(){}|]/\\&/g' "$1" | paste -sd '|' - | sed 's/.*/^(&)$/'
}

caught_by() {
    local log
    find "$1/log" -name '*.log' | sort | while IFS= read -r log; do
        # The colors are in the log too.
        sed $'s/\x1b\\[[0-9;]*m//g' "$log" | awk '
            /^\*\*\* / && mutant == "" { mutant = substr($0, 5) }
            /^ +(FAIL|TIMEOUT|SIG[A-Z]+|ABORT) +\[/ && test == "" {
                test = $0
                sub(/^[^\]]*\] +(\([^)]*\) +)?/, "", test)
            }
            END { if (test != "") print test "\t" mutant }'
    done
}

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
    local directory="$1" listed="$2" unchanged="$3" tried="$4" list kept=0 code=0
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
    # Without a list of these, all are to be tried.
    if [ -f "$directory/mutants-list/to-try.txt" ] && [ ! -s "$directory/mutants-list/to-try.txt" ] &&
        [ "$unchanged $tried" = "skipped skipped" ]; then
        # The tests themselves run in another job.
        unchanged=success
        tried=success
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
    sort -u "$lists/unsorted" > "$lists/tried-now"
    # cargo-mutants 27.1 also tries some mutants that `try` does not name. What it finds now
    # counts, and not what it found then.
    for list in caught unviable; do
        [ -f "$directory/mutants-list/$list.txt" ] || continue
        sort "$directory/mutants-list/$list.txt" | comm -23 - "$lists/tried-now" > "$lists/kept"
        kept=$((kept + $(wc -l < "$lists/kept")))
        cat "$lists/kept" >> "$lists/unsorted"
        sort -o "$lists/$list" "$lists/$list" "$lists/kept"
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
    if [ "$kept" -gt 0 ]; then
        printf '\n%d of them were tried in an earlier run. Only tests were added since then.\n' "$kept"
    fi
    if [ "$unchanged" = success ] && [ -f "$directory/mutants-list/source.txt" ]; then
        mkdir -p "$directory/mutants-result"
        cp "$directory/mutants-list/"{source,tests}.txt "$directory/mutants-result/"
        for list in caught unviable; do
            cp "$lists/$list" "$directory/mutants-result/$list.txt"
        done
    fi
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
    2:earlier | 3:keep | 2:shards | 4:try | 5:report) "$@" ;;
    2:caught-by) caught_by "$2" ;;
    *)
        echo "usage: scripts/mutants-ci.sh earlier DIRECTORY | keep NOW BEFORE | shards LIST | try BASE NOW SHARD | caught-by OUTPUT | report DIRECTORY LISTED UNCHANGED TRIED" >&2
        exit 64
        ;;
esac
