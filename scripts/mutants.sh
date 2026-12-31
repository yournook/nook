#!/usr/bin/env bash
# Checks with cargo-mutants that the tests notice wrong code in the lines that changed
# since this branch left BASE:
#
#     scripts/mutants.sh BASE [ARGUMENT ...]
#     scripts/mutants.sh BASE --skip-unchanged [ARGUMENT ...]
#     scripts/mutants.sh BASE --only-unchanged [--partition PART]
#
# The arguments go to `cargo mutants`. On your own machine, run
# `scripts/mutants.sh main --jobs 2`. Changes that are not committed count too, but a
# new file only after `git add`. The results are in mutants.out.
#
# A test that fails on the unchanged code seems to catch every mutant. So `cargo mutants`
# first runs the tests of the packages with mutants on the unchanged code. In CI, several
# jobs share the mutants, and two more do that for all of them, see
# .github/workflows/ci.yml:
# - --only-unchanged runs the tests on the unchanged code as they run for a mutant, those
#   of all packages, and tries no mutant.
# - --skip-unchanged only builds the unchanged code and then tries the mutants. Its result
#   counts only if --only-unchanged passed for the same code.
#
# Needs https://mutants.rs and https://nexte.st, and lsof on macOS.
#
# Each mutant is tried with the tests of all ten packages that have some, because tests in nook-cli
# cover much of nook-core. So a mutant is missed only if none of them notices it.
#
# There is no earlier pass with only the tests of the crate of the mutant. It would save
# building the other crates for the mutants that it catches, but on your own machine it
# needs a run of its own on the unchanged code, and in CI, --shard would choose other
# mutants for a second pass over what is left.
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

if [ $# -eq 0 ]; then
    echo "usage: scripts/mutants.sh BASE [ARGUMENT ...], such as scripts/mutants.sh main --jobs 2" >&2
    exit 64
fi
base="$1"
shift
unchanged=""
case "${1:-}" in
    --only-unchanged | --skip-unchanged)
        unchanged="$1"
        shift
        ;;
esac
partition=()
if [ "$unchanged" = --only-unchanged ] && [ $# -gt 0 ]; then
    if [ $# -ne 2 ] || [ "$1" != --partition ]; then
        echo "usage: scripts/mutants.sh BASE --only-unchanged [--partition PART], without other arguments" >&2
        exit 64
    fi
    partition=("$@")
    set --
fi

run=""

# The processes that have $run/alive open.
holders() {
    if [ -d /proc/self/fd ]; then
        find /proc/[0-9]*/fd -lname "$run/alive" 2>/dev/null | cut -d / -f 3 | sort -u
    else
        /usr/sbin/lsof -t -- "$run/alive" 2>/dev/null
    fi || true
}

finish() {
    local pids
    trap '' HUP INT TERM
    [ -n "$run" ] || return 0
    # This script itself does not count as a process of the run.
    exec 9>&-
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
        rm -rf "$run" || echo "mutants.sh could not delete $run" >&2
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

cd "$(git rev-parse --show-toplevel)"
diff="$run/diff"
# The options undo what the Git configuration of a developer can change. Without -l0, Git no longer
# looks for moved files if there are many, and all that is in them would count as changed.
git diff --no-ext-diff --no-color --src-prefix=a/ --dst-prefix=b/ --find-renames -l0 \
    --merge-base "$base" > "$diff"

# The order in which the tests start. It does not change which tests run: all of
# them run if none fails. First the unit tests in the file of the mutant and those of
# the module around it, for which $run/cargo below replaces `none()`. Then the tests that
# the diff adds, then the unit tests and the other tests in the files that it changes,
# because they are the most likely to catch a mutant. Then the slowest tests, because a
# run that starts them last waits for them alone.
added="$(sed -nE 's/^\+[[:space:]]*(async )?fn ([A-Za-z0-9_]+)\(.*/\2/p' "$diff" | sort -u | paste -sd '|' -)"
changed="$(sed -nE 's#^\+\+\+ b/crates/[^/]+/(src|tests)/([A-Za-z0-9_/]+)\.rs$#\2#p' "$diff" |
    sed 's#/mod$##; s#/#::#g' | sort -u | paste -sd '|' -)"
slow='thirty_two_threads_create_and_clean_worktrees_without_a_failure|no_sequence_of_actions_and_outcomes_passes_a_task_in_another_way'
config="$run/nextest.toml"
# A single test fails after 5 minutes. Without this limit, a mutant that makes a test
# run forever takes five times as long as all tests together. The limit has to be far
# above what any test needs, because a test that reaches it on the unchanged code
# fails the run. The slowest tests take about a minute on a busy machine. No wait in
# a test is longer than 60 s, so a test that waits in vain still fails by itself and
# says why.
cat > "$config" <<EOF
[profile.default]
slow-timeout = { period = "60s", terminate-after = 5 }

[[profile.default.overrides]]
filter = 'none()'
priority = 100

[[profile.default.overrides]]
filter = 'test(/(^|::)($added)\$/)'
priority = 90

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

# A mutant can make a test fill the memory, such as a loop that never ends and collects
# something. Linux then stops other processes too, or GitHub the whole machine. With a
# limit, only that test fails. It is for the tests alone, because the compiler needs more.
# macOS does not have such a limit, so in_run looks at the memory instead.
if [ "$(uname)" = Linux ]; then
    cat > "$run/limited" <<'END'
#!/bin/sh
# Only the soft limit, so that a test can raise it for `node`, which reserves more than this.
ulimit -S -v 4194304
exec "$@"
END
    chmod +x "$run/limited"
    machine="$(uname -m | tr '[:lower:]' '[:upper:]')"
    export "CARGO_TARGET_${machine}_UNKNOWN_LINUX_GNU_RUNNER=$run/limited"

    # Linux does not compile these files, so no test there can notice a mutant in them. The
    # tests on macOS do, and a run on macOS tries them. crates/nook-core/tests/repository_config.rs
    # checks that each one is only for other systems. Name whole files and nothing else.
    set -- \
        --exclude crates/nook-core/src/system/delete/macos.rs \
        --exclude crates/nook-core/src/system/left/macos.rs \
        --exclude crates/nook-core/src/system/room/macos.rs \
        --exclude crates/nook-test-support/src/locked.rs \
        "$@"
fi

# These mutants take every process of the user for one of the group that a test stops. So they
# end this run, and on your own machine everything that you have open. They were tried by hand in
# a container (#580). Name only mutants that do this, and never one that is just hard to catch.
set -- \
    --exclude-re 'replace ProcessGroup::(has|reaches) -> bool with true' \
    --exclude-re 'replace == with != in ProcessGroup::(has|reaches)' \
    "$@"

# What only words or draws something for a person. A wrong word there does no harm that a person
# does not see, and golden files check it. All other code is tried, also a new file, so name a file
# here only if it decides about no task, no process, no file, and no request.
shown=(
    'crates/nook-fakes/**'
    'crates/nook-presets/**'
    'crates/nook-test-support/**'
    'crates/nook-tui/**'
    'crates/nook-cli/src/group.rs'
    'crates/nook-cli/src/status.rs'
    'crates/nook-cli/src/status/**'
    'crates/nook-cli/src/task/**'
    'crates/nook-core/src/records/activity.rs'
    'crates/nook-core/src/records/status.rs'
    'crates/nook-core/src/records/timeline.rs'
    'crates/nook-core/src/records/timeline/**'
    'crates/nook-core/src/run/usage.rs'
    'crates/nook-core/src/run/usage/**'
    'crates/nook-protocol/src/activity.rs'
    'crates/nook-protocol/src/status.rs'
    'crates/nook-protocol/src/timeline.rs'
    'crates/nook-protocol/src/usage.rs'
)
for file in "${shown[@]}"; do
    set -- --exclude "$file" "$@"
done

# Kinds of mutants that were missed again and again and never showed a fault (54,106 tried for the
# pull requests of Phase 4): another text, no text, and another sum. The code around a limit has a
# test at the limit instead, because `<` and `<=` are still tried.
set -- \
    --exclude-re 'with (String::new\(\)|"xyzzy"\.into\(\)|""|"xyzzy")' \
    --exclude-re 'impl (fmt::)?(Display|Debug) for' \
    --exclude-re 'replace [-+*/%]=? with ' \
    --exclude-re 'delete field ' \
    "$@"

# Nothing reads debug info here, and linking is faster without it.
export CARGO_PROFILE_DEV_DEBUG=0
# The actions that set up Rust in CI turn this off, which suits a single build. Here,
# each mutant is one more build, with one function changed.
export CARGO_INCREMENTAL=1
# With --jobs, cargo-mutants builds each job in its own copy of the tree, with a target
# directory in it. One named here is shared by the jobs instead, which then rebuild each
# other's crates.
unset CARGO_TARGET_DIR CARGO_BUILD_TARGET_DIR

# How the tests run, for a mutant and on the unchanged code:
# - --config-file ignores a .config/nextest.toml, which decides which tests run and when
#   they fail.
# - --max-fail stops every test at the first failure, which is enough to catch a mutant.
packages=(nook-agent nook-cli nook-client nook-core nook-presets nook-protocol nook-shell
    nook-test-reader nook-test-support nook-tui)
config_file="--config-file=$config"
max_fail=--max-fail=1:immediate

# The time in seconds that the tests of one mutant get. A mutant that no test catches runs
# all tests to the end. On a busy machine, that takes much longer than on the unchanged
# code, and then a missed mutant would count as timed out.
# - With the tests on the unchanged code, `cargo mutants` takes five times as long as they
#   took, but at least 15 minutes. That is above the 5 minutes after which nextest stops a
#   single test that hangs.
# - Without them, it has no time to compare with, ignores --minimum-test-timeout, and would
#   take 5 minutes. In CI, the tests on the unchanged code took up to 11 minutes, so 30
#   minutes are far above that.
# The build has no limit in both cases.
if [ "$unchanged" = --skip-unchanged ]; then
    set -- --baseline=skip --timeout 1800 "$@"
else
    set -- --minimum-test-timeout 900 "$@"
fi

# Runs a command as a part of this run, and returns its exit code.
#
# It runs in the background, because bash handles a signal only after a command in
# the foreground has ended. Bash ignores SIGINT and SIGQUIT in the background, and the
# tests would inherit that. It does not with `set -m`, which gives the command a process group of its
# own. A Ctrl-C then reaches only this script, which ends the run.
in_run() {
    local code=0 command
    exec 9> "$run/alive"
    set -m
    "$@" < /dev/null &
    command=$!
    set +m
    exec 9>&-
    if [ "$(uname)" = Darwin ]; then
        spare_memory "$command" > /dev/null 2>&1 &
    fi
    wait "$command" || code=$?
    return "$code"
}

# Kills every process below the process $1 that has more than 2 GB of memory, which are half as
# much as on Linux because macOS compresses the rest and then does not count it. A mutant once
# took 74 GB, and macOS restarted. The compiler and the linker may take more.
spare_memory() {
    while sleep 1 && kill -0 "$1"; do
        ps -axo pid=,ppid=,rss=,comm= | awk -v top="$1" -v most="${NOOK_TEST_MEMORY:-2097152}" '
            { parent[$1] = $2 }
            $3 > most && !/\/(rustc|ld|clang)$/ { large[$1] }
            END {
                for (pid in large) {
                    for (above = pid; above > 1 && above != top; above = parent[above]);
                    if (above == top) print pid
                }
            }' | xargs kill -KILL
    done
}

# The same command with which `cargo mutants` builds and runs the tests for a mutant.
nextest() {
    in_run cargo nextest run "${packages[@]/#/--package=}" "$config_file" "$@"
}

case "$unchanged" in
    --only-unchanged)
        nextest "$max_fail" ${partition[@]+"${partition[@]}"}
        exit
        ;;
    --skip-unchanged)
        # A mutant that does not build counts as unviable, which is no fault. So if the
        # unchanged code does not build here, no mutant may be tried.
        nextest --no-run
        ;;
esac
# The `cargo` that cargo-mutants calls for each mutant. It finds the changed file by the comment
# that cargo-mutants leaves there, and writes a configuration of its own, because --jobs tries
# several mutants at the same time. If it finds none, only the order is another one.
# `cargo mutants` would name the real one instead, so cargo-mutants starts without it.
cat > "$run/cargo" <<END
#!/usr/bin/env bash
unset CARGO
own="\$(grep -rlF --include='*.rs' '~ changed by cargo-mutants ~' crates |
    sed -nE 's#^crates/([^/]+)/src/(.+)\.rs\$#\1 \2#p' | sed 's#/mod\$##; s#/#::#g' |
    sed -nE '1s#(.+) ((.+::)?.+)#package(\1) and test(/^(\2|\3tests)::/)#p')"
sed "s#none()#\${own:-none()}#" '$config' > "$config.\$\$"
exec cargo "\${@/%nextest.toml/nextest.toml.\$\$}"
END
chmod +x "$run/cargo"
# --no-config ignores a .cargo/mutants.toml, with which an agent could leave out its own code.
CARGO="$run/cargo" in_run cargo-mutants mutants --no-config \
    --test-tool nextest --cargo-arg="$config_file" --cargo-test-arg="$max_fail" \
    --in-diff "$diff" --test-package "$(IFS=, && echo "${packages[*]}")" \
    "$@"
