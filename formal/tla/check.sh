#!/usr/bin/env bash
# Checks the rules of Restart.tla in the sizes below, and that TLC finds each fault of README.md: it
# has to find it again without the correction. Needs Java and, in TLA2TOOLS, the path of tla2tools.jar.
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

# A process can survive SIGKILL, and the base branch is merged, only if sticks is TRUE: that is
# checked in a smaller size.
sticks=FALSE

# Other programs, and the queue, are left out of the size with two tasks, which would take longer than
# all the rest with them. There, each task can get the IDs of the other one.
others=TRUE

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
        echo "Sticks = $sticks"
        echo "Merges = $sticks"
        echo "Others = $others"
        for correction in LaunchWaits KnowsStart StepsAwaitShutdown UpdateLooks CloseLooks WaitsIfTaken \
            KeepsChanges LooksBeforeMove ForgetsReplaced QueueLooks; do
            if [ "$correction" = "$6" ]; then echo "$correction = FALSE"; else echo "$correction = TRUE"; fi
        done
        printf '%s\n' "${@:7}"
    } >Restart.cfg
    # A task that is closed, or has no run left, has nothing to do, which is no deadlock.
    java -XX:+UseParallelGC -cp "$TLA2TOOLS" tlc2.TLC -deadlock -nowarning -workers auto \
        -metadir "$work/states" Restart.tla >tlc.log 2>&1
}

RULES="INVARIANTS TypeOK NothingBeside NothingBesideByItself SomebodyEndsIt OnlyPassedIsPushed
NothingIsLost SomebodyCanClose OnlyItsOwnIsStopped SomebodyGoesOn"

size() {
    echo "$1 task(s), $2 group IDs, $3 run(s) of each, $4 stop(s) of the daemon, $5 change(s) by a person"
}

report() {
    grep -E "^[0-9]+ states generated|^The depth" tlc.log | sed 's/^/    /'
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
    echo "Each run and each stop ends: $(size "$@")"
    if ! tlc "$@" "" "SPECIFICATION FairSpec" "PROPERTIES EachRunEnds EachStopEnds"; then
        cat tlc.log
        echo "A run or a stop does not end in this size, or TLC failed" >&2
        exit 1
    fi
    report
}

# found <correction> <rule> <size>...
found() {
    local rule=("SPECIFICATION Spec" "SYMMETRY Symmetry" "INVARIANT $2") says="Invariant $2 is violated"
    if [ "$2" = EachStopEnds ]; then
        rule=("SPECIFICATION FairSpec" "PROPERTY $2") says="Temporal properties were violated"
    fi
    if tlc "${@:3}" "$1" "${rule[@]}"; then
        echo "TLC does not find the fault without $1, so the model lost it" >&2
        exit 1
    fi
    if ! grep -q "^Error: $says" tlc.log; then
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
found CloseLooks NothingBesideByItself 1 2 2 1 0
found KeepsChanges NothingIsLost 1 1 1 1 1
found LooksBeforeMove NothingIsLost 1 1 1 1 1
found ForgetsReplaced SomebodyCanClose 1 1 1 1 0
found QueueLooks NothingBesideByItself 1 2 2 1 0

holds 1 2 3 1 1
holds 1 2 2 2 1
others=FALSE
holds 2 2 1 1 0
others=TRUE
ends 1 2 2 1 0

sticks=TRUE
echo "With the merge of the base branch, and a process that survives SIGKILL:"
found WaitsIfTaken EachStopEnds 1 2 1 1 0
holds 1 2 2 1 0
ends 1 2 1 1 0
