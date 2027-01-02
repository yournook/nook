#!/usr/bin/env bash
# Downloads TLC and runs check.sh, but only if the model or the code that it is about differs
# between the commit $1 and HEAD. For the job "TLA+" of .github/workflows/ci.yml, on Linux.
set -euo pipefail
cd "$(dirname "$0")/../.."

core=crates/nook-core/src
code=(
    "$core/records/store.rs"
    "$core/records/store/kept.rs"
    "$core/records/task/history.rs"
    "$core/records/task/history/left_out.rs"
    "$core/records/task_left/remove.rs"
    "$core/repository/task_git/ignored.rs"
    "$core/repository/task_git/uncommitted.rs"
    "$core/run/agent.rs"
    "$core/run/check.rs"
    "$core/run/commit.rs"
    "$core/run/git_step.rs"
    "$core/run/recovery"
    "$core/run/recovery.rs"
    "$core/run/step.rs"
    "$core/run/task_run.rs"
    "$core/run/task_run/move_branch.rs"
    "$core/run/worktree.rs"
    "$core/run/worktree/away.rs"
    "$core/run/worktree/clean.rs"
    "$core/run/worktree/drop_task.rs"
    "$core/run/worktree/late.rs"
    "$core/run/worktree/teardown.rs"
    "$core/service/daemon.rs"
    "$core/service/scheduler.rs"
    "$core/service/scheduler/check_again.rs"
    "$core/service/scheduler/clean.rs"
    "$core/service/scheduler/close.rs"
    "$core/service/scheduler/follow.rs"
    "$core/service/scheduler/interrupt.rs"
    "$core/service/scheduler/look_again.rs"
    "$core/service/scheduler/next_start.rs"
    "$core/service/scheduler/push.rs"
    "$core/service/scheduler/room.rs"
    "$core/service/scheduler/run_again.rs"
    "$core/service/scheduler/share.rs"
    "$core/service/scheduler/update.rs"
    "$core/system/launch.rs"
    "$core/system/left"
    "$core/system/left.rs"
    "$core/system/supervisor.rs"
)
# Otherwise a file that was moved would not be looked at anymore.
for path in "${code[@]}"; do
    if [ ! -e "$path" ]; then
        echo "$path is gone, so formal/tla/ci.sh has to name what took its place" >&2
        exit 1
    fi
done

# Each also fails if there is no such commit, for example after a force push. Then the model is
# checked too.
if git diff --quiet "$1" HEAD -- "${code[@]}" ':!*/tests.rs' ':!*/tests/*'; then
    if git diff --quiet "$1" HEAD -- formal/tla; then
        echo "Neither formal/tla/ nor the code that it is about changed, so there is nothing to check"
        exit 0
    fi
else
    echo "The code changed that Restart.tla is about. TLC does not read it, so compare the two."
fi

tools="$(mktemp -d)"
export TLA2TOOLS="$tools/tla2tools.jar"
curl -sSfL -o "$TLA2TOOLS" "https://github.com/tlaplus/tlaplus/releases/download/v1.7.4/tla2tools.jar"
echo "936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88  $TLA2TOOLS" | sha256sum --check --quiet

bash formal/tla/check.sh
