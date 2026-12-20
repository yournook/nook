#!/usr/bin/env bash
# Checks with cargo-mutants that the tests notice wrong code in the lines that
# the diff $NOOK_DIFF changes. Writes its results to $NOOK_CHECK_DIR. Extra
# arguments go to `cargo mutants`.
#
# Needs https://mutants.rs and https://nexte.st, and lsof on macOS.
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
    # seconds after it asked it to stop.
    set -m
    clean_up </dev/null >/dev/null 2>&1 &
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

# - --no-config ignores a .cargo/mutants.toml, with which an agent could leave
#   out its own code, and --config-file ignores a .config/nextest.toml, which
#   decides which tests run and when they fail.
# - --max-fail stops every test at the first failure, which is enough to catch a
#   mutant.
# - --minimum-test-timeout leaves time for the tests that fail only after they
#   waited for 60 s.
# - --test-package adds the tests of the other packages, because tests in
#   nook-cli cover much of nook-core.
#
# It runs in the background, because bash handles a signal only after a command in
# the foreground has ended. Bash ignores SIGINT and SIGQUIT in the background, and the
# tests would inherit that, so perl sets them back to the default.
exec 9> "$run/alive"
perl -e '$SIG{INT} = $SIG{QUIT} = "DEFAULT"; exec @ARGV or die "cargo: $!\n"' \
    cargo mutants --no-config --jobs 2 \
    --test-tool nextest --cargo-arg=--config-file="$config" \
    --cargo-test-arg=--max-fail=1:immediate --minimum-test-timeout 120 \
    --test-package nook-cli,nook-client,nook-core,nook-tui \
    --in-diff "$NOOK_DIFF" --output "$NOOK_CHECK_DIR" "$@" &
exec 9>&-
code=0
wait $! || code=$?
exit "$code"
