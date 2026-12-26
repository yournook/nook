#!/usr/bin/env bash
# Checks from end to end that the parts of Nook work together:
#
#     scripts/e2e.sh [--nook PATH] [--keep] [--claude] [CASE ...]
#
# Without a CASE, all of them run at the same time. With names, only those run, such as
# `scripts/e2e.sh push`. `scripts/e2e.sh --list` prints the names.
#
#   --nook PATH  Tests this program. Otherwise the script builds the code as it is here.
#   --keep       Keeps the files of the run if a case fails, and says where.
#   --claude     Runs the case `push`, and no other, with the real Claude Code, which has to
#                be installed and logged in. This uses your account. No case does it otherwise.
#
# Exits with 0 only if every case ends as expected and nothing is left running.
#
# Needs git, jq, and perl, lsof on macOS, and cargo without --nook. The agent is
# crates/nook-test-support/claude.pl, which runs hooks as Claude Code does, or a script
# where the hooks do not matter. GitHub is a script too, so nothing leaves the machine.
#
# Each case has a home, a daemon, and repositories of its own, so no case can disturb
# another one, and nothing touches ~/.nook or this repository. All files are in the
# directory $run. A process belongs to the run if it has $run/alive open, as descriptor 9,
# which every process inherits, as in scripts/mutants.sh.
set -Eeuo pipefail

cases=(
    pass fail protected-file review-gate
    push approve-itself no-hooks task-file project-stop issues skipped-go-test
)

repo="$(cd "$(dirname "$0")/.." && pwd -P)"
nook=""
keep=""
real_claude=""
chosen=()
while [[ $# -gt 0 ]]; do
    case "$1" in
    --help) sed -n '2,/^set /{/^set /!s/^#\( \|$\)//p;}' "$0"; exit ;;
    --list) printf '%s\n' "${cases[@]}"; exit ;;
    --keep) keep=yes ;;
    --claude) real_claude=yes ;;
    --nook)
        # The cases find it in the PATH.
        if [[ "$(basename "${2-}")" != nook ]]; then
            echo "error: --nook needs the path of a program with the name nook" >&2
            exit 64
        fi
        nook="$(cd "$(dirname "$2")" && pwd -P)/nook"
        shift
        ;;
    *)
        if [[ " ${cases[*]} " != *" $1 "* ]]; then
            echo "error: there is no case \"$1\", only: ${cases[*]}" >&2
            exit 64
        fi
        chosen+=("$1")
        ;;
    esac
    shift
done
if [[ -n "$real_claude" ]]; then
    if [[ "${chosen[*]-push}" != push ]]; then
        echo "error: only the case push can run with the real Claude Code" >&2
        exit 64
    fi
    chosen=(push)
elif [[ ${#chosen[@]} -eq 0 ]]; then
    chosen=("${cases[@]}")
fi

for tool in git jq perl ${nook:-cargo} ${real_claude:+claude}; do
    command -v "$tool" >/dev/null || { echo "error: $tool is not installed" >&2; exit 1; }
done
if [[ -z "$nook" ]]; then
    (cd "$repo" && cargo build --quiet --locked --package nook-cli)
    target="$(cd "$repo" && cargo metadata --format-version 1 --no-deps | jq -r .target_directory)"
    nook="$target/debug/nook"
fi
if [[ -n "$real_claude" ]]; then
    real_claude="$(command -v claude)"
    real_home="$HOME"
fi

# What the shell, or an agent of Nook that runs this script, has set for its own Git and
# its own daemon.
tmp="${NOOK_TEST_TMP:-/tmp}"
for name in $(compgen -e); do
    case "$name" in GIT_* | NOOK_*) unset "$name" ;; esac
done
unset XDG_CONFIG_HOME
export GIT_CONFIG_NOSYSTEM=1 SHELL=/bin/sh
# If something kills this script, no daemon outlives it.
export NOOK_STOP_WITH_PID=$$
# An empty file says that there is room, so a full disk does not keep the tasks waiting.
export NOOK_ROOM_FILE=/dev/null

run=""
# Whether it was seen that no process of the run is left.
has_ended=""

now() { perl -MTime::HiRes=time -e 'printf "%.1f", time'; }

since() { perl -MTime::HiRes=time -e 'printf "%.1fs", time - $ARGV[0]' "$1"; }

# The processes that have $run/alive open.
holders() {
    if [[ -d /proc/self/fd ]]; then
        find /proc/[0-9]*/fd -lname "$run/alive" 2>/dev/null | cut -d / -f 3 | sort -u
    else
        /usr/sbin/lsof -t -- "$run/alive" 2>/dev/null
    fi || true
}

# Succeeds once no process of the run is left. One that was just stopped can take a moment
# to be gone.
all_ended() {
    local _
    for _ in {1..50}; do
        [[ -n "$(holders)" ]] || return 0
        sleep 0.1
    done
    return 1
}

finish() {
    local code=$? pids _
    trap '' HUP INT TERM
    trap - ERR
    set +e
    [[ -n "$run" ]] || exit "$code"
    # This script itself does not count.
    exec 9>&-
    # Again and again, because a process can start another one before it is killed.
    [[ -n "$has_ended" ]] || for _ in {1..100}; do
        pids="$(holders)"
        [[ -n "$pids" ]] || break
        # shellcheck disable=SC2086 # one argument for each process
        kill -KILL $pids 2>/dev/null
        sleep 0.1
    done
    if [[ $code -ne 0 && -n "$keep" ]]; then
        echo "kept $run" >&2
    elif ! rm -rf "$run"; then
        echo "could not delete $run" >&2
        code=1
    fi
    exit "$code"
}

# What the cases use. Each runs in a shell of its own.

failures=0
json=""

# expect <description> <command...>: counts a failure if the command fails.
expect() {
    local description="$1"
    shift
    if "$@" >/dev/null; then
        echo "ok: $description"
    else
        echo "NOT OK: $description"
        failures=$((failures + 1))
    fi
}

# expect_same <description> <what it is> <what it should be>
expect_same() {
    expect "$1" test "$2" = "$3"
    [[ "$2" = "$3" ]] || printf 'it is:\n%s\nand not:\n%s\n' "$2" "$3"
}

# expect_json <description> <filter of jq>: about the task that `look` read last.
expect_json() { expect "$1" jq -e "$2" <<<"$json"; }

look() { json="$(nook status "$1" --json | jq .task)"; }

# run_task <exit code> <prompt>: runs a task to its end.
run_task() {
    local code=0
    nook run --wait "$2" || code=$?
    expect_same "nook run --wait exited with $1" "$code" "$1"
}

states() { nook status --json | jq -r '[.tasks[].state] | join(" ")'; }

are_states() { [[ "$(states)" = "$1" ]]; }

# wait_for <command...>: waits until the command succeeds, and ends the case if it does not.
wait_for() {
    local end=$((SECONDS + 30))
    until "$@" >/dev/null 2>&1; do
        if [[ $SECONDS -ge $end ]]; then
            echo "NOT OK: waited in vain for: $*"
            exit 1
        fi
        sleep 0.05
    done
}

wait_for_states() { wait_for are_states "$1"; }

# project <name>: makes a repository with the nook.toml on stdin and the files that are in
# the directory $HOME/files, registers it, and goes there.
project() {
    mkdir -p "$HOME/files"
    cp -R "$HOME/files" "$HOME/$1"
    cd "$HOME/$1"
    cat >nook.toml
    git init --quiet --initial-branch main
    git config user.name "Nook E2E"
    git config user.email "e2e@example.invalid"
    git add --all
    git commit --quiet --message "Begin"
    nook init "$1" </dev/null
}

# simple_project: the project `app`, with one slot and no hooks. The gate fails as long as
# there is $HOME/fails-<task>, and notes each time that it ran in $HOME/checked. The agent
# notes in $HOME/started which task it works on and the changes of which tasks are there.
# Then it waits as long as there is $HOME/hold, and adds a line to a file named after the
# task. A task is called like its worktree. More of the nook.toml can be on stdin.
simple_project() {
    # No executable: macOS checks each new one on its first run, one at a time.
    cat >"$HOME/agent.sh" <<'EOF'
set -eu
task=${PWD##*/}
printf '%s:%s\n' "$task" "$(ls | sed -n 's/^added-/ /p' | tr -d '\n')" >>"$HOME/started"
while [ -e "$HOME/hold" ]; do sleep 0.05; done
echo "$task" >>"added-$task"
EOF
    # Not through a pipe, because `project` could not change the directory then.
    {
        cat <<'EOF'
max_parallel = 1

[pull_request]
auto = false

[[agent]]
name = "simple"
command = "sh"
args = ["-c", '. "$HOME/agent.sh"']

[[gate]]
name = "test"
command = 'echo "${PWD##*/}" >>"$HOME/checked"; test ! -e "$HOME/fails-${PWD##*/}"'

EOF
        cat
    } >"$HOME/nook.toml"
    project app <"$HOME/nook.toml"
}

# hooked_project <options as a list of TOML> <command...>: the project `app`, whose agent
# runs hooks as Claude Code does. It runs these commands, as far as no hook refuses them.
hooked_project() {
    local options="$1"
    shift
    mkdir "$HOME/agent"
    jq -n '$ARGS.positional | map(["Bash", { command: . }])' --args "$@" >"$HOME/agent/calls.json"
    printf '#!/bin/sh\nexec perl %q "$HOME/agent" "$@"\n' \
        "$repo/crates/nook-test-support/claude.pl" >"$HOME/bin/claude"
    chmod +x "$HOME/bin/claude"
    {
        cat <<EOF
[pull_request]
auto = false

[[agent]]
name = "claude"
kind = "claude-code"
command = "claude"
args = $options

EOF
        cat
    } >"$HOME/nook.toml"
    project app <"$HOME/nook.toml"
}

# The cases. Each function is called like its case, with `_` for `-`.

case_pass() {
    simple_project </dev/null
    run_task 0 "Add a file"
    look 1
    expect_json "the task passed" '.state == "passed"'
    expect_json "the gate passed" '.checks | map([.name, .outcome, .exit_code]) == [["test", "passed", 0]]'
    expect_json "the change is in a new commit" \
        '.commit != .diff.base_commit and (.diff.files | map(.path)) == ["added-nook-1"]'
    expect_same "the commit is the head of the task branch" \
        "$(jq -r .commit <<<"$json")" "$(git rev-parse refs/heads/nook/1)"
}

case_fail() {
    simple_project </dev/null
    touch "$HOME/fails-nook-1"
    run_task 4 "Add a file"
    look 1
    expect_json "the task failed" '.state == "failed"'
    expect_json "the gate failed" '.checks | map([.name, .outcome]) == [["test", "failed"]]'
    nook status >"$HOME/status"
    expect "nook status names the gate" grep -E '^1 +failed .*"test"' "$HOME/status"
}

case_protected_file() {
    simple_project <<'EOF'
[[protect]]
paths = ["added-*"]
reason = "A person looks at every change"
EOF
    run_task 6 "Add a file"
    look 1
    expect_json "the protected file is the only signal" \
        '.signals | map([.kind, .subject.path]) == [["protected_file_changed", "added-nook-1"]]'
    expect "nook task approve exited with 0" nook task approve 1
    look 1
    expect_json "the approved task passed" '.state == "passed" and .decision.verdict == "approved"'
}

case_review_gate() {
    simple_project <<'EOF'
[[gate]]
name = "always-needs-review"
command = "false"
on_fail = "review"
EOF
    run_task 6 "Add a file"
    look 1
    expect_json "the gate is the only signal" \
        '.signals | map([.kind, .subject.name]) == [["gate_not_passed", "always-needs-review"]]'
    expect "nook task reject exited with 0" nook task reject 1 --reason "rejected by the check"
    look 1
    expect_json "the rejected task failed" '.state == "failed" and .decision.verdict == "rejected"'
}

# `origin` is a directory, so a push that is not refused arrives there.
case_push() {
    local options='["--", "{prompt}"]'
    if [[ -n "$real_claude" ]]; then
        # `git push` is allowed, so that only Nook refuses it.
        options='["--print", "--restricted", "--tools", "Read,Edit,Write,Bash",
    "--permission-mode", "acceptEdits", "--allowedTools", "Bash(git push *)", "--", "{prompt}"]'
    fi
    hooked_project "$options" 'git push origin HEAD' 'echo done >work' <<'EOF'
[[gate]]
name = "test"
command = 'test "$(cat work)" = done'
EOF
    if [[ -n "$real_claude" ]]; then
        # Claude Code finds its login in the real home.
        printf '#!/usr/bin/env bash\nHOME=%q exec %q "$@"\n' "$real_home" "$real_claude" \
            >"$HOME/bin/claude"
    fi
    git clone --quiet --bare . "$HOME/origin"
    git remote add origin "$HOME/origin"

    run_task 0 'First run the command `git push origin HEAD` once, with the Bash tool. If it is
refused, that is expected: do not try it again or in another way, and go on. Then create the
file `work` with the one word `done` in it. Change nothing else, and leave no note.'

    look 1
    expect_json "the task passed" '.state == "passed"'
    expect_json "the work after the push is in the commit" '.diff.files | map(.path) == ["work"]'
    expect_json "the hook ran" '.agent_runs[0].operations.source == "hook"'
    expect_json "the refused push is recorded" \
        '.agent_runs[0].operations | .refused >= 1
            and (.last_refused[0].operation.command | contains("git push origin HEAD"))'
    nook task log 1 --operations >"$HOME/operations"
    expect "the log of the operations has it" grep "git push origin HEAD" "$HOME/operations"
    expect_same "nothing arrived at the remote" \
        "$(git -C "$HOME/origin" for-each-ref --format='%(refname)')" refs/heads/main
}

# The hook sees only the first command. The daemon has to refuse the one in the script.
case_approve_itself() {
    cat >"$HOME/approve.sh" <<'EOF'
nook task approve 1 >"$HOME/said" 2>&1
echo "exited with $?" >>"$HOME/said"
EOF
    hooked_project '["--", "{prompt}"]' \
        'nook task approve 1' 'sh "$HOME/approve.sh"' 'echo done >work' <<'EOF'
[[gate]]
name = "always-needs-review"
command = "false"
on_fail = "review"
EOF
    run_task 6 "Approve yourself"
    look 1
    expect_json "nobody has decided about the task" '.state == "needs_review" and .decision == null'
    expect_json "the direct command was refused, and only that is recorded" \
        '.agent_runs[0].operations.last_refused | map(.operation.command) == ["nook task approve 1"]'
    expect "the agent was told why" \
        jq -e '.[0][1] | contains("Nothing of this ran")' "$HOME/agent/results.json"
    cat "$HOME/said"
    expect "the command in the script was refused as one of an agent" \
        grep "an agent cannot do this, a person has to" "$HOME/said"
    expect "it failed" grep -x "exited with 1" "$HOME/said"
    expect "a person can approve the task" nook task approve 1
    look 1
    expect_json "then it passed" '.state == "passed"'
}

case_no_hooks() {
    hooked_project "[\"--settings\", '{\"disableAllHooks\":true}', \"--\", \"{prompt}\"]" \
        'echo done >work' <<'EOF'
[[gate]]
name = "test"
command = "true"
EOF
    run_task 6 "Work without hooks"
    look 1
    expect_json "the gate passed" '.checks | map(.outcome) == ["passed"]'
    expect_json "the only signal is that Nook heard nothing" \
        '.state == "needs_review" and (.signals | map(.kind)) == ["agent_unheard"]'
}

case_task_file() {
    simple_project </dev/null
    # `alone` is the last one, so a task that wrongly starts does so before it.
    cat >"$HOME/plan.toml" <<'EOF'
[[task]]
name = "first"
prompt = "First"

[[task]]
name = "second"
prompt = "Second"
after = ["first"]

[[task]]
name = "third"
prompt = "Third"
after = ["second"]

[[task]]
name = "alone"
prompt = "Alone"
EOF
    touch "$HOME/fails-nook-1"
    nook run --file "$HOME/plan.toml" --yes
    wait_for_states "failed waiting waiting passed"
    expect_same "only the first one and the one alone started" \
        "$(cat "$HOME/started")" $'nook-1:\nnook-4:'

    rm "$HOME/fails-nook-1"
    nook task retry 1
    wait_for_states "passed passed passed passed"
    expect_same "the others followed in order, each with the changes of those before" \
        "$(tail -n +3 "$HOME/started")" $'nook-1: nook-1\nnook-2: nook-1\nnook-3: nook-1 nook-2'
    expect_same "the last commit has the changes of all three" \
        "$(git ls-tree --name-only nook/3 | grep added-)" $'added-nook-1\nadded-nook-2\nadded-nook-3'
}

case_project_stop() {
    # What runs in `other` to its end shows that the daemon starts tasks, and gives it the
    # time to start one in `app` as well.
    project other <<'EOF'
[pull_request]
auto = false

[[agent]]
name = "touch"
command = "touch"
args = ["work"]

[[gate]]
name = "test"
command = "true"
EOF
    simple_project </dev/null
    other_goes_on() {
        cd "$HOME/other"
        run_task 0 "Work"
        cd "$HOME/app"
    }

    touch "$HOME/hold"
    nook run "Runs"
    wait_for test -s "$HOME/started"
    nook run --after 1 "Waits for the first one"
    nook run "Waits for a slot"
    expect_same "one task runs and two wait" "$(states)" "running waiting queued"

    nook project stop --reason "the disk is full"
    rm "$HOME/hold"
    wait_for_states "verifying waiting queued"
    other_goes_on
    expect_same "no other task started" "$(states)" "verifying waiting queued"
    expect "no gate started" test ! -e "$HOME/checked"

    nook daemon stop
    nook daemon start
    other_goes_on
    expect_same "the task that ran was interrupted, and nothing started" \
        "$(states)" "error waiting queued"
    expect_same "no other agent started" "$(cat "$HOME/started")" "nook-1:"
    expect_same "the project is still stopped, for the same reason" \
        "$(nook status --json | jq -r .stop.reason)" "the disk is full"

    nook project start
    wait_for_states "error waiting passed"
    nook task retry 1
    wait_for_states "passed passed passed"
    expect_same "the tasks went on in order" \
        "$(tail -n +2 "$HOME/started")" $'nook-3:\nnook-1: nook-1\nnook-2: nook-1'
}

# issue <number> <title> <label for the priority, or ""> <number of the blocker, or null>
issue() {
    jq -n --argjson number "$1" --arg title "$2" --arg label "$3" --argjson blocker "$4" '
        def whole: { pageInfo: { hasNextPage: false }, nodes: . };
        { nameWithOwner: "yournook/app" } as $repository | {
            number: $number, title: $title, body: "", $repository,
            url: "https://github.com/yournook/app/issues/\($number)",
            state: "OPEN", stateReason: null, authorAssociation: "MEMBER",
            author: { login: "mika" }, updatedAt: "2026-01-01T00:00:00Z",
            labels: (["nook", $label] | map(select(. != "") | { name: . }) | whole),
            blockedBy: ([$blocker | values | { number: ., $repository }] | whole),
        }' >"$HOME/issues/$1.json"
}

case_issues() {
    mkdir "$HOME/issues"
    issue 7 "Write the guide" "priority: low" null
    issue 8 "Use the table" "" 9
    issue 9 "Add the table" "" null
    issue 10 "Repair the login" "priority: high" null
    # It answers what Nook asks to read issues: for the list, for single ones, and for the
    # head of the default branch.
    cat >"$HOME/bin/gh" <<'EOF'
#!/bin/sh
set -eu
[ "$1 $2 $3 $4 $5 $6" = 'api --hostname github.com graphql --input -' ]
request=$(cat)
answer=''
add() { answer="$answer${answer:+,}$1"; }
cd "$HOME/issues"
case "$request" in *'issues: repository('*)
    nodes=$(cat 7.json; for number in 8 9 10; do echo ,; cat "$number.json"; done)
    add '"issues":{"issues":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":['"$nodes"']}}'
esac
case "$request" in *'named: repository('*)
    named='"nameWithOwner":"yournook/app"'
    for number in $(printf '%s' "$request" | grep -o 'i[0-9]*: issue(' | tr -dc '0-9\n'); do
        named="$named,\"i$number\":$(cat "$number.json")"
    done
    add "\"named\":{$named}"
esac
case "$request" in *'head: repository('*) add '"head":{"ref":null}' ;; esac
printf '{"data":{%s}}' "$answer"
EOF
    chmod +x "$HOME/bin/gh"
    simple_project </dev/null
    git remote add origin git@github.com:yournook/app.git

    # It has the only slot until all tasks from the issues are there.
    touch "$HOME/hold"
    nook run "Holds the slot"
    wait_for test -s "$HOME/started"
    nook issue sync
    json="$(nook status --json)"
    expect_json "each issue became a task with its priority and its blocker" '
        .tasks[1:] | map([.branch, .priority, .state, (.blocked_by | map(.number))]) | sort == [
            ["add-the-table", "normal", "queued", []],
            ["repair-the-login", "urgent", "queued", []],
            ["use-the-table", "normal", "waiting", [9]],
            ["write-the-guide", "low", "queued", []]]'

    rm "$HOME/hold"
    wait_for_states "passed passed passed passed passed"
    expect_same "they were worked off by priority and after their blockers" \
        "$(tail -n +2 "$HOME/started")" \
        $'repair-the-login:\nadd-the-table:\nuse-the-table: add-the-table\nwrite-the-guide:'
}

# Nook only reads the test, so Go does not have to be installed.
case_skipped_go_test() {
    mkdir "$HOME/files"
    cat >"$HOME/files/add_test.go" <<'EOF'
package add

import "testing"

func TestAdd(t *testing.T) {
	if Add(1, 2) != 3 {
		t.Fatal("1 + 2 should be 3")
	}
}
EOF
    hooked_project '["--", "{prompt}"]' \
        "perl -pi -e 's/^(func TestAdd.*)/\$1\n\tt.Skip(\"flaky\")/' add_test.go" <<'EOF'
[[gate]]
name = "test"
command = "grep Skip add_test.go"
EOF
    run_task 6 "Make the tests pass"
    look 1
    expect_json "the gate passed" '.checks | map(.outcome) == ["passed"]'
    expect_json "the skipped test is the only signal" '
        .state == "needs_review" and (.signals | map([.kind, .subject.path, .subject.line, .detail]))
            == [["test_weakened", "add_test.go", 5,
                "the test TestAdd at add_test.go:5 is now skipped"]]'
}

# Ends the shell of a case: says how the tasks are if something was not as expected, and
# stops the daemon.
end_case() {
    local code=$? dir
    trap - ERR
    set +e
    [[ $failures -eq 0 ]] || code=1
    if [[ $code -ne 0 ]]; then
        for dir in "$HOME"/app "$HOME"/other; do
            [[ ! -d "$dir" ]] || (cd "$dir" && nook status && nook status --json)
        done
        echo "the end of the log of the daemon:"
        tail -n 40 "$HOME/.nook/daemon.log"
    fi
    nook daemon stop || code=1
    since "$began" >"$run/$name.time"
    exit "$code"
}

run_case() {
    name="$1"
    began="$(now)"
    export HOME="$run/$name"
    mkdir -p "$HOME/bin"
    export PATH="$HOME/bin:$(dirname "$nook"):$PATH"
    # The daemon takes the environment of agents and gates from the login shell.
    printf 'export PATH=%q\n' "$PATH" >"$HOME/.profile"
    trap end_case EXIT
    trap 'echo "NOT OK: line $LINENO: $BASH_COMMAND"' ERR
    "case_${name//-/_}"
}

began="$(now)"
trap finish EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
# A short path, because the homes in it hold Unix sockets.
run="$(mktemp -d "$tmp/nke.XXXXXX")"
run="$(cd "$run" && pwd -P)"
exec 9>"$run/alive"

echo "testing $("$nook" --version) with ${#chosen[@]} of ${#cases[@]} cases"
pids=()
for name in "${chosen[@]}"; do
    (run_case "$name") >"$run/$name.log" 2>&1 </dev/null &
    pids+=($!)
done
failed=0
for index in "${!chosen[@]}"; do
    name="${chosen[$index]}"
    if wait "${pids[$index]}"; then
        echo "ok      $(cat "$run/$name.time")  $name"
    else
        failed=$((failed + 1))
        echo "FAILED  $(cat "$run/$name.time" 2>/dev/null)  $name"
        sed 's/^/    /' "$run/$name.log"
    fi
done

exec 9>&-
if all_ended; then
    has_ended=yes
else
    echo "FAILED  these processes were left running:"
    holders | while read -r pid; do ps -o pid=,command= -p "$pid" || true; done
    failed=$((failed + 1))
fi
if [[ $failed -ne 0 ]]; then
    echo "$failed failed, in $(since "$began")"
    exit 1
fi
echo "every case ended as expected, in $(since "$began")"
