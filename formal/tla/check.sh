#!/usr/bin/env bash
# Checks the rules of Restart.tla in the sizes below, and that each correction is needed: without
# it, TLC has to find the fault again. Needs Java and, in TLA2TOOLS, the path of tla2tools.jar.
# See README.md.
set -euo pipefail
cd "$(dirname "$0")"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cp Restart.tla "$work"
cd "$work"

# The names $1, $1 followed by 2, and so on, $2 of them.
names() {
    seq -f "$1%g" "$2" | paste -sd ' '
}

# tlc <tasks> <groups> <runs> <crashes> <edits> <without> <line of the configuration>...
# <without> is the correction that is taken out, if any.
tlc() {
    local tasks groups name correction
    read -ra tasks <<<"$(names t "$1")"
    read -ra groups <<<"$(names g "$2")"
    {
        echo "CONSTANTS"
        for name in "${tasks[@]}" "${groups[@]}"; do echo "$name = $name"; done
        echo "Tasks = {$(IFS=,; echo "${tasks[*]}")}"
        echo "Groups = {$(IFS=,; echo "${groups[*]}")}"
        echo "MaxRuns = $3"
        echo "MaxCrashes = $4"
        echo "MaxEdits = $5"
        echo "MaxActive = 2"
        for correction in LaunchWaits KnowsStart StepsAwaitShutdown UpdateLooks; do
            if [ "$correction" = "$6" ]; then echo "$correction = FALSE"; else echo "$correction = TRUE"; fi
        done
        printf '%s\n' "${@:7}"
    } >Restart.cfg
    # A task that is closed, or has no run left, has nothing to do, which is no deadlock.
    java -XX:+UseParallelGC -cp "$TLA2TOOLS" tlc2.TLC -deadlock -nowarning -workers auto \
        -metadir "$work/states" Restart.tla >tlc.log 2>&1
}

RULES="INVARIANTS TypeOK NothingBeside NothingBesideByItself SomebodyEndsIt OnlyPassedIsPushed
NothingIsLost OnlyItsOwnIsStopped SomebodyGoesOn"

size() {
    echo "$1 task(s), $2 group IDs, $3 run(s) of each, $4 stop(s) of the daemon, $5 change(s) by a person"
}

report() {
    grep -E "distinct states found, 0 states left|^The depth" tlc.log | sed 's/^/    /'
}

holds() {
    size "$@"
    if ! tlc "$@" "" "SPECIFICATION Spec" "SYMMETRY Symmetry" "$RULES"; then
        cat tlc.log
        echo "A rule is broken in this size, or TLC failed" >&2
        exit 1
    fi
    report
}

# Without a symmetry, which TLC cannot use for what has to happen at some time.
ends() {
    echo "Each run ends: $(size "$@")"
    if ! tlc "$@" "" "SPECIFICATION FairSpec" "PROPERTY EachRunEnds"; then
        cat tlc.log
        echo "A run does not end in this size, or TLC failed" >&2
        exit 1
    fi
    report
}

# found <correction> <rule> <size>...
found() {
    if tlc "${@:3}" "$1" "SPECIFICATION Spec" "SYMMETRY Symmetry" "INVARIANT $2"; then
        echo "TLC does not find the fault that $1 corrects, so the model lost it" >&2
        exit 1
    fi
    if ! grep -q "^Error: Invariant $2 is violated" tlc.log; then
        cat tlc.log
        echo "TLC failed without $1, but not because $2 is broken" >&2
        exit 1
    fi
    echo "Without $1, $2 is broken after $(grep -c '^State ' tlc.log) states"
}

found LaunchWaits SomebodyEndsIt 1 2 1 1 0
found KnowsStart OnlyItsOwnIsStopped 1 2 1 1 0
found StepsAwaitShutdown SomebodyEndsIt 1 2 1 1 0
found UpdateLooks NothingBesideByItself 1 2 3 1 0

holds 1 2 3 1 1
holds 1 2 2 2 1
holds 2 2 1 1 0
ends 1 2 2 1 0
