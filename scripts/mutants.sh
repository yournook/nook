#!/usr/bin/env bash
# Checks with cargo-mutants that the tests notice wrong code in the lines that
# the diff $NOOK_DIFF changes. Writes its results to $NOOK_CHECK_DIR.
#
# Needs https://mutants.rs and https://nexte.st, and lsof on macOS.
#
# Most of the time goes into building, so there are two passes:
# 1. Each mutant is tried with the tests of its own crate only. Then the crates that
#    depend on it do not have to be built.
# 2. The mutants that the first pass did not catch are tried with the tests of all
#    nine packages, because tests in nook-cli cover much of nook-core. Only this pass
#    decides that a mutant was missed.
# Each pass first runs its tests on the unchanged code. Otherwise, tests that fail for
# another reason would count as catching every mutant.
#
# Extra arguments go to `cargo mutants`. Then there is only the second pass, with every
# mutant, because an argument such as --shard would choose other mutants in each pass.
#
# A run that Nook stopped at its limit can go on with more time. The next run gets the
# files of the stopped one in $NOOK_STOPPED_CHECK_DIR, and goes on in the pass in which
# it stopped, with --iterate: it skips the mutants that were caught and tries the others
# again. A missed mutant stays missed in the result. The pass leaves out the run of its
# tests on the unchanged code only if that run passed in the stopped run, and then gives
# cargo-mutants the test timeout of the stopped run. A run with extra arguments always
# starts from the beginning. The files in $NOOK_CHECK_DIR that the next run reads:
# - pass: the pass that runs, `first` or `second`.
# - first-pass.log and second-pass.log: what cargo-mutants printed in each pass.
# - first-pass.timeout and second-pass.timeout: the test timeout of a pass that left
#   out the run on the unchanged code.
# - first-pass.caught, first-pass.unviable, first-pass.left, first-pass.timed-out: what
#   the first pass found once it ended. `left` are the mutants that the second pass
#   tries, also those that timed out.
# - first-pass.earlier-caught and so on: what stopped runs found in a pass before this
#   run went on with it.
#
# A caught mutant kills the tests that still run, and a killed test cleans up
# nothing. So this script stops every process that is left of its run, also when it
# is stopped itself, and deletes the temporary files of the run. Other runs on this
# machine go on:
# - All temporary files of a run are in the directory $run: the homes of the tests
#   (NOOK_TEST_TMP) and the copies of the source code (TMPDIR).
# - A process belongs to the run if it has the file $run/alive open, as descriptor 9.
#   Every process inherits that from `cargo mutants`, also in a process group or a
#   session of its own.
set -euo pipefail

run=""

# The processes that have $run/alive open.
holders() {
    if [ -d /proc/self/fd ]; then
        find /proc/[0-9]*/fd -lname "$run/alive" 2>/dev/null | cut -d / -f 3 | sort -u
    else
        /usr/sbin/lsof -t -- "$run/alive" 2>/dev/null
    fi || true
}

clean_up() {
    local pids
    # Again and again, because a process can start another one before it is killed.
    for _ in {1..100}; do
        pids="$(holders)"
        [ -n "$pids" ] || break
        # shellcheck disable=SC2086 # one argument for each process
        kill -KILL $pids 2>/dev/null || true
        sleep 0.1
    done
    if ! rm -rf "$run" 2>/dev/null; then
        # Some tests take away the permissions of a directory.
        find "$run" -type d -exec chmod u+rwx {} \; 2>/dev/null || true
        rm -rf "$run" || true
    fi
}

finish() {
    trap '' HUP INT TERM
    [ -n "$run" ] || return 0
    # This script itself does not count as a process of the run.
    exec 9>&-
    # In a process group of its own, because Nook kills the group of a gate some
    # seconds after it asked it to stop. Bash and its child both create that group, and the
    # one that comes second can print that it was not permitted, which changes nothing.
    set -m
    { clean_up </dev/null >/dev/null 2>&1 & } 2>/dev/null
    set +m
    wait $! || true
    if [ -e "$run" ]; then
        echo "mutants.sh could not delete $run" >&2
    fi
}

trap finish EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
# A short path, because the homes in it hold Unix sockets. NOOK_TEST_TMP is set
# already if a test runs this script.
run="$(mktemp -d "${NOOK_TEST_TMP:-/tmp}/nkm.XXXXXX")"
run="$(cd "$run" && pwd -P)"
export NOOK_TEST_TMP="$run" TMPDIR="$run"

# The order in which the tests start. It does not change which tests run: all of
# them run if none fails. First the tests that the diff adds, then the unit tests
# and the other tests in the files that it changes, because they are the most
# likely to catch a mutant. Then the slowest tests, because a run that starts them
# last waits for them alone.
added="$(sed -nE 's/^\+[[:space:]]*(async )?fn ([A-Za-z0-9_]+)\(.*/\2/p' "$NOOK_DIFF" | sort -u | paste -sd '|' -)"
changed="$(sed -nE 's#^\+\+\+ b/crates/[^/]+/(src|tests)/([A-Za-z0-9_/]+)\.rs$#\2#p' "$NOOK_DIFF" |
    sed 's#/mod$##; s#/#::#g' | sort -u | paste -sd '|' -)"
slow='thirty_two_threads_create_and_clean_worktrees_without_a_failure|no_sequence_of_actions_and_outcomes_passes_a_task_in_another_way'
config="$NOOK_CHECK_DIR/nextest.toml"
# A single test fails after 5 minutes. Without this limit, a mutant that makes a test
# run forever takes five times as long as all tests together. The limit has to be far
# above what any test needs, because a test that reaches it on the unchanged code
# fails the gate. The slowest tests take about a minute on a busy machine. No wait in
# a test is longer than 60 s, so a test that waits in vain still fails by itself and
# says why.
cat > "$config" <<EOF
[profile.default]
slow-timeout = { period = "60s", terminate-after = 5 }

[[profile.default.overrides]]
filter = 'test(/(^|::)($added)\$/)'
priority = 100

[[profile.default.overrides]]
filter = 'not kind(test) and test(/^($changed)::/)'
priority = 75

[[profile.default.overrides]]
filter = 'test(/^($changed)::/)'
priority = 50

[[profile.default.overrides]]
filter = 'test(/::($slow)\$/)'
priority = 25
EOF

# Nothing reads debug info here, and linking is faster without it.
export CARGO_PROFILE_DEV_DEBUG=0
# cargo-mutants builds each job in its own copy of the tree, with a target directory
# in it. One named here is shared by both jobs instead, which then rebuild each other's
# crates: the first pass took 13 minutes instead of 5.
unset CARGO_TARGET_DIR CARGO_BUILD_TARGET_DIR

# - --no-config ignores a .cargo/mutants.toml, with which an agent could leave
#   out its own code, and --config-file ignores a .config/nextest.toml, which
#   decides which tests run and when they fail.
# - --max-fail stops every test at the first failure, which is enough to catch a
#   mutant.
#
# It runs in the background, because bash handles a signal only after a command in
# the foreground has ended. Bash ignores SIGINT and SIGQUIT in the background, and the
# tests would inherit that, so perl sets them back to the default.
mutants=(
    perl -e '$SIG{INT} = $SIG{QUIT} = "DEFAULT"; exec @ARGV or die "cargo: $!\n"'
    cargo mutants --no-config --jobs 2
    --test-tool nextest --cargo-arg=--config-file="$config"
    --cargo-test-arg=--max-fail=1:immediate
    --in-diff "$NOOK_DIFF" --output "$NOOK_CHECK_DIR"
)
# The least time in seconds that the tests of one mutant get in each pass.
# cargo-mutants gives them five times as long as its run on the unchanged code took, if
# that is more.
# - The first pass leaves time for the tests that fail only after they waited for 60 s.
# - In the second pass, a mutant that no test catches runs all tests to the end. That
#   takes much longer than on the unchanged code, which is tested alone, because another
#   mutant and the tasks of Nook run at the same time. More than 129 s was common, and
#   then a missed mutant counted as timed out. 15 minutes are far above that, and above
#   the 5 minutes after which nextest stops a single test that hangs.
first_minimum=120
second_minimum=900
results="$NOOK_CHECK_DIR/mutants.out"
files="$NOOK_CHECK_DIR"

# The mutants in the given lists of the results in the directory $1. None if the pass
# that wrote them found nothing to try, because then it left the results of the first
# pass where they were.
names_in() {
    local directory="$1" list
    shift
    [ ! -e "$directory/first-pass" ] || return 0
    for list in "$@"; do
        cat "$directory/$list.txt" 2>/dev/null || true
    done
}

# The mutants in the given lists of the pass that just ran.
names() {
    names_in "$results" "$@"
}

# What stopped runs found in the list $2 of the pass $1 before this run went on with it.
earlier() {
    cat "$files/$1-pass.earlier-$2" 2>/dev/null || true
}

# How many lines of the file $1 start with $2.
count() {
    grep -c "^$2" "$1" || true
}

# Prints the file $1 while it grows, up to the line $2.
show() {
    local line="" part
    while :; do
        while IFS= read -r part; do
            line="$line$part"
            [ "$line" != "$2" ] || return 0
            printf '%s\n' "$line"
            line=""
        done
        # The end of what was written so far, maybe in the middle of a line.
        line="$line$part"
        sleep 0.1
    done < "$1"
}

# The run that Nook stopped at its limit, and the pass that it was in, if this run goes
# on from there.
stopped="${NOOK_STOPPED_CHECK_DIR:-}"
from=""
if [ $# -eq 0 ] && [ -n "$stopped" ] && [ -d "$stopped/mutants.out" ]; then
    from="$(cat "$stopped/pass" 2>/dev/null || true)"
fi
case "$from" in
    first) ;;
    # Without what the first pass left, the second could not check what it tried.
    second) [ -e "$stopped/first-pass.left" ] || from="" ;;
    *) from="" ;;
esac

# The test timeout of the pass $1 in the stopped run, if its tests passed on the
# unchanged code: the one that it was given, or else five times as long as those tests
# took and at least the minimum $2, as cargo-mutants sets it. It fails otherwise.
stopped_timeout() {
    local seconds minimum="$2"
    if [ -s "$stopped/$1-pass.timeout" ]; then
        cat "$stopped/$1-pass.timeout"
        return 0
    fi
    seconds="$(sed -nE 's/^[[:space:]]*ok[[:space:]]+Unmutated baseline in .* ([0-9]+(\.[0-9]+)?)s test.*/\1/p' \
        "$stopped/$1-pass.log" 2>/dev/null | head -n 1)"
    [ -n "$seconds" ] || return 1
    awk -v seconds="$seconds" -v minimum="$minimum" 'BEGIN {
        timeout = seconds * 5
        if (timeout > int(timeout)) timeout = int(timeout) + 1
        if (timeout < minimum) timeout = minimum
        print timeout
    }'
}

# Adds the mutants in the files $2... to the list $1 of the results, so that --iterate
# skips them.
add_to() {
    local list="$1"
    shift
    [ -d "$results" ] || return 0
    { cat "$results/$list.txt" "$@" 2>/dev/null || true; } | sort -u > "$run/$list"
    mv "$run/$list" "$results/$list.txt"
}

# Takes the results of the stopped run for the pass $1, and what the runs before it
# found in that pass, so that the next run that goes on also gets them.
go_on() {
    local list
    cp -R "$stopped/mutants.out" "$results"
    for list in caught unviable missed; do
        {
            cat "$stopped/$1-pass.earlier-$list" 2>/dev/null || true
            names_in "$stopped/mutants.out" "$list"
        } | sort -u > "$files/$1-pass.earlier-$list"
    done
    echo "Going on in the $1 pass from where the run in $stopped stopped"
}

second=("$@")
if [ $# -eq 0 ]; then
    second=(--iterate)
    # --iterate skips what these caught, also if they are from another change.
    rm -rf "$results" "$results.old"
    first=()
    case "$from" in
        first)
            go_on first
            # The first pass had not ended, so its results are not those of the second.
            rm -f "$results/first-pass"
            add_to caught "$files/first-pass.earlier-caught"
            add_to unviable "$files/first-pass.earlier-unviable"
            first=(--iterate)
            if timeout="$(stopped_timeout first "$first_minimum")"; then
                first+=(--baseline skip --timeout "$timeout")
                echo "$timeout" > "$files/first-pass.timeout"
            fi
            ;;
        second)
            for kept in caught unviable left timed-out log; do
                cp "$stopped/first-pass.$kept" "$files/first-pass.$kept" 2>/dev/null || true
            done
            go_on second
            add_to caught "$files/first-pass.caught" "$files/second-pass.earlier-caught"
            add_to unviable "$files/first-pass.unviable" "$files/second-pass.earlier-unviable"
            if timeout="$(stopped_timeout second "$second_minimum")"; then
                second+=(--baseline skip --timeout "$timeout")
                echo "$timeout" > "$files/second-pass.timeout"
            fi
            ;;
    esac
fi

if [ $# -eq 0 ] && [ "$from" != second ]; then
    echo first > "$files/pass"
    # Only crates whose own tests are part of the second pass. The tests of another
    # crate could catch a mutant that the second pass would miss. nook-client is left
    # out because it has almost no tests of its own.
    own=(nook-agent nook-cli nook-core nook-presets nook-shell nook-test-reader nook-test-support nook-tui)
    log="$files/first-pass.log"
    echo "First pass: the mutants in ${own[*]}, with the tests of their own crate. Its output is in $log"
    exec 9> "$run/alive"
    "${mutants[@]}" --minimum-test-timeout "$first_minimum" "${own[@]/#/--package=}" ${first[@]+"${first[@]}"} > "$log" 2>&1 &
    exec 9>&-
    code=0
    wait $! || code=$?
    case "$code" in
        0 | 2 | 3) ;; # all caught, some missed, some timed out
        *)
            cat "$log"
            exit "$code"
            ;;
    esac

    { names caught; earlier first caught; } | sort -u > "$files/first-pass.caught"
    { names unviable; earlier first unviable; } | sort -u > "$files/first-pass.unviable"
    names missed timeout | sort -u > "$files/first-pass.left"
    names timeout | sort -u > "$files/first-pass.timed-out"
    for package in "${own[@]}"; do
        echo "$package: its own tests caught $(count "$files/first-pass.caught" "crates/$package/") mutants and left $(count "$files/first-pass.left" "crates/$package/")"
    done
    if [ -d "$results" ]; then
        touch "$results/first-pass"
    fi
    echo "Second pass: the mutants that are left, with the tests of all nine packages"
fi

[ $# -ne 0 ] || echo second > "$files/pass"
# Into a file, which tells a run that goes on whether the tests passed on the unchanged
# code, and shown from there. Not through a pipe, because a process that a killed test
# leaves would keep it open.
log="$files/second-pass.log"
end="mutants.sh: the end of $log"
: > "$log"
exec 9> "$run/alive"
"${mutants[@]}" --minimum-test-timeout "$second_minimum" \
    --test-package nook-agent,nook-cli,nook-client,nook-core,nook-presets,nook-shell,nook-test-reader,nook-test-support,nook-tui "${second[@]}" >> "$log" 2>&1 &
cargo=$!
show "$log" "$end" &
shown=$!
exec 9>&-
code=0
wait "$cargo" || code=$?
echo "$end" >> "$log"
wait "$shown" || true

if [ $# -eq 0 ]; then
    case "$code" in
        0 | 2 | 3) ;;
        *) exit "$code" ;;
    esac
    {
        cat "$files/first-pass.caught" 2>/dev/null || true
        earlier second caught
        names caught
    } | sort -u > "$run/caught"
    {
        cat "$files/first-pass.unviable" 2>/dev/null || true
        earlier second unviable
        names unviable
    } | sort -u > "$run/unviable"
    # A mutant that a stopped run missed counts as missed, also if it was caught now.
    { earlier second missed; names missed; } | sort -u > "$run/missed"
    comm -23 "$run/caught" "$run/missed" > "$run/only-caught"
    mv "$run/only-caught" "$run/caught"
    if [ -s "$run/missed" ] && [ "$code" -eq 0 ]; then
        code=2
    fi
    names timeout | sort -u > "$run/timeout"
    sort -u "$run/caught" "$run/unviable" "$run/missed" "$run/timeout" > "$run/tried"
    # cargo-mutants chose the mutants of the second pass, so check that it left none out.
    comm -23 "$files/first-pass.left" "$run/tried" > "$run/skipped"
    if [ -s "$run/skipped" ]; then
        echo "mutants.sh: the second pass did not try these mutants:" >&2
        cat "$run/skipped" >&2
        exit 1
    fi
    echo "Both passes: $(count "$run/tried" "") mutants, $(count "$run/caught" "") caught," \
        "$(count "$run/missed" "") missed, $(count "$run/timeout" "") timed out," \
        "$(count "$run/unviable" "") unviable"
    echo "Timed out: $(count "$files/first-pass.timed-out" "") in the first pass," \
        "$(count "$run/timeout" "") in the second"
    while read -r mutant; do
        echo "missed: $mutant"
    done < "$run/missed"
fi
exit "$code"
