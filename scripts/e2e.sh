#!/usr/bin/env bash
# Checks from end to end that the parts of Nook work together:
#
#     scripts/e2e.sh [--nook PATH] [--sshd PATH] [--all] [--keep] [--claude] [CASE ...]
#
# Without a CASE, all of them run at the same time. With names, only those run, such as
# `scripts/e2e.sh push`. `scripts/e2e.sh --list` prints the names.
#
#   --nook PATH  Tests this program. Otherwise the script builds the code as it is here.
#   --sshd PATH  The server of OpenSSH for the case `ssh`, otherwise /usr/sbin/sshd.
#   --all        Fails if a case is left out, because this machine lacks what it needs.
#   --keep       Keeps the files of the run if a case fails, and says where.
#   --claude     Runs the case `push`, and no other, with the real Claude Code, which has to
#                be installed and logged in. This uses your account. No case does it otherwise.
#
# Exits with 0 only if every case ends as expected and nothing is left running. A case that is
# left out is named as such, and not among those that ended as expected.
#
# Needs git, jq, and perl, lsof on macOS, and cargo without --nook. The cases of the lead also need
# script, and the case `ssh` that, ssh, ssh-keygen, and sshd. The agent is
# crates/nook-test-support/claude.pl, which runs hooks as Claude Code does, or lead.pl beside it for
# a lead, or a script where the hooks do not matter. GitHub is a script too, mostly
# crates/nook-test-support/src/gh.sh, so nothing leaves the machine.
#
# Each case has a home, a daemon, and repositories of its own, so no case can disturb
# another one, and nothing touches ~/.nook or this repository. All files are in the
# directory $run. A process belongs to the run if it has $run/alive open, as descriptor 9,
# which every process inherits, as in scripts/mutants.sh.
set -Eeuo pipefail

cases=(
    pass fail protected-file review-gate
    push approve-itself no-hooks task-file project-stop issues skipped-go-test
    auto-retry same-gate retries-stopped limit prompt daemon-killed daemon-killed-again
    closed-pull-request issue-state plan-again removal space ssh groups
    lead lead-group lead-plan lead-killed lead-by-itself by-hand by-hand-killed
    conflict taken-in conflict-killed ui-settings
)

repo="$(cd "$(dirname "$0")/.." && pwd -P)"
nook=""
sshd=/usr/sbin/sshd
need_all=""
keep=""
real_claude=""
chosen=()
while [[ $# -gt 0 ]]; do
    case "$1" in
    --help) sed -n '2,/^set /{/^set /!s/^#\( \|$\)//p;}' "$0"; exit ;;
    --list) printf '%s\n' "${cases[@]}"; exit ;;
    --all) need_all=yes ;;
    --keep) keep=yes ;;
    --sshd)
        # sshd refuses to start with a path that is not absolute.
        if [[ "${2-}" != /* ]]; then
            echo "error: --sshd needs an absolute path" >&2
            exit 64
        fi
        sshd="$2"
        shift
        ;;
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
# The terminal UI would ask GitHub for a newer version.
export NOOK_NO_UPDATE_CHECK=1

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

# is_task <id> <filter of jq>: whether the filter holds for the task. For `wait_for`, after which
# `expect_json` is about this task.
is_task() { look "$1" && jq -e "$2" <<<"$json"; }

# worktree_of <id>
worktree_of() { nook status "$1" --json | jq -r .task.worktree; }

# has_lines <number> <file>
has_lines() { [[ -e "$2" && "$(wc -l <"$2")" -eq "$1" ]]; }

# is_gone <pid>: also if the process has exited and nobody has reaped it, which can stay so in a
# container.
is_gone() { ! kill -0 "$1" || [[ "$(ps -o stat= -p "$1")" = *Z* ]]; }

# remembers <filter of jq>: about what the fake Claude Code was told in its last conversation.
remembers() { jq -e "$1" "$HOME/agent/remembered.json"; }

# How often each line is on stdin.
counted() { sort | uniq -c | sed 's/^ *//'; }

# write_whole <file>: gives stdin this name once it is whole, because Nook or the fake GitHub can
# read it at any moment.
write_whole() {
    cat >"$1.part"
    mv "$1.part" "$1"
}

# Kills the daemon, as a crash does, and waits until it is gone.
kill_daemon() {
    local pid
    pid="$(cat "$HOME/.nook/daemon.lock")"
    kill -KILL "$pid"
    wait_for is_gone "$pid"
}

# leave_out <why>: ends the case, which this machine cannot run.
leave_out() {
    echo "$1" >"$run/$name.left-out"
    exit 0
}

# wait_for <command...>: waits until the command succeeds, and ends the case if it does not. The
# limit is long, because many cases run at once, also on a slow computer, and only a mistake reaches it.
wait_for() {
    local end=$((SECONDS + 120))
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

# simple_project [slots]: the project `app`, with one slot or as many as given, and no hooks. The
# gate notes each time that it ran in $HOME/checked, and its process in $HOME/gate-<task>. It
# waits as long as there is $HOME/hold-gate-<task>, and fails if there is $HOME/fails-<task>. The
# agent notes in
# $HOME/started which task it works on and the changes of which tasks are there, and its process
# in $HOME/pid-<task>. Then it waits as long as there is $HOME/hold or $HOME/hold-<task>, and adds
# a line to a file named after the task. A task is called like its worktree. More of the nook.toml
# can be on stdin.
simple_project() {
    simple_work
    # Not through a pipe, because `project` could not change the directory then.
    {
        echo "max_parallel = ${1:-1}"
        cat <<'EOF'

[pull_request]
auto = false

[[agent]]
name = "simple"
command = "sh"
args = ["-c", '. "$HOME/agent.sh"']

[[gate]]
name = "test"
command = '. "$HOME/gate.sh"'

EOF
        cat
    } >"$HOME/nook.toml"
    project app <"$HOME/nook.toml"
}

# simple_work: writes what the agent and the gate of `simple_project` do.
simple_work() {
    # No executable: macOS checks each new one on its first run, one at a time.
    cat >"$HOME/agent.sh" <<'EOF'
set -eu
task=${PWD##*/}
echo $$ >"$HOME/pid-$task"
printf '%s:%s\n' "$task" "$(ls | sed -n 's/^added-/ /p' | tr -d '\n')" >>"$HOME/started"
while [ -e "$HOME/hold" ] || [ -e "$HOME/hold-$task" ]; do sleep 0.05; done
echo "$task" >>"added-$task"
EOF
    cat >"$HOME/gate.sh" <<'EOF'
task=${PWD##*/}
echo $$ >"$HOME/gate-$task"
echo "$task" >>"$HOME/checked"
while [ -e "$HOME/hold-gate-$task" ]; do sleep 0.05; done
test ! -e "$HOME/fails-$task"
EOF
}

# fake_claude <command...>: a Claude Code that runs hooks, and these commands as far as no hook
# refuses them.
fake_claude() {
    mkdir "$HOME/agent"
    jq -n '$ARGS.positional | map(["Bash", { command: . }])' --args "$@" >"$HOME/agent/calls.json"
    printf '#!/bin/sh\nexec perl %q "$HOME/agent" "$@"\n' \
        "$repo/crates/nook-test-support/claude.pl" >"$HOME/bin/claude"
    chmod +x "$HOME/bin/claude"
}

# hooked_project <options as a list of TOML> <command...>: the project `app`, whose agent is
# `fake_claude` with these commands.
hooked_project() {
    local options="$1"
    shift
    fake_claude "$@"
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

# open_screen <command...>: runs it in a terminal that `script` makes, one at a time. What is written
# to descriptor 8 are the keys, so a daemon that starts meanwhile must not get that.
open_screen() {
    screen_file="$HOME/screen"
    # Nobody may take what an earlier command has drawn for that of this one.
    rm -f "$HOME/keys" "$screen_file"
    mkfifo "$HOME/keys"
    printf '%q ' exec "$@" >"$HOME/in-screen"
    cat >"$HOME/screen.sh" <<'EOF'
export TERM=xterm-256color
stty rows 40 cols 140
# The command, which gets the process of this shell, ends with the script, also if something kills
# that.
{
    while kill -0 $$ && kill -0 "$NOOK_STOP_WITH_PID"; do sleep 1; done
    kill $$
} </dev/null >/dev/null 2>&1 &
. "$HOME/in-screen"
EOF
    # The `script` of macOS takes its input from a pipe, but not from one with a name.
    if [[ "$(uname)" = Darwin ]]; then
        cat "$HOME/keys" | script -q /dev/null sh "$HOME/screen.sh" >"$screen_file" &
    else
        cat "$HOME/keys" | script -q -e -c "sh '$HOME/screen.sh'" /dev/null >"$screen_file" &
    fi
    screen=$!
    exec 8>"$HOME/keys"
}

# shows <text>: whether it was drawn in the terminal. What moves the cursor counts as a space.
shows() {
    perl -0777 -pe 's/\e\[[0-9;?<>=]*[ -\/]*[@-~]|\e\][^\a\e]*(?:\a|\e\\)|\e./ /gs; s/\s+/ /g' \
        "$screen_file" | grep -F -- "$1"
}

# close_screen [exit code]: waits until the program in the terminal has ended, with 0 if nothing else
# is said.
close_screen() {
    local code=0
    wait_for is_gone "$screen"
    exec 8>&-
    wait "$screen" || code=$?
    # Another process can get its number.
    screen=""
    expect_same "the program in the terminal exited with ${1-0}" "$code" "${1-0}"
}

needs_terminal() { command -v script >/dev/null || leave_out "there is no script"; }

# talking_project <true or false>: the project `app`, with a lead, and an agent and a gate that work as
# in `simple_project`. The argument says whether a pull request opens by itself.
talking_project() {
    simple_work
    fake_claude '. "$HOME/agent.sh"'
    claude_for_each
    cat >"$HOME/nook.toml" <<EOF
[pull_request]
auto = $1

[[agent]]
name = "claude"
kind = "claude-code"
command = "claude"
args = ["--", "{prompt}"]
interactive_args = ["--", "{prompt}"]

[[gate]]
name = "test"
command = '. "\$HOME/gate.sh"'
EOF
    project app <"$HOME/nook.toml"
}

# claude_for_each: from now on, the fake Claude Code keeps what it knows of each task in a directory
# of its own, $HOME/agent-<task>, so that several can run at once. As a lead, it is another fake.
claude_for_each() {
    local program
    {
        printf '#!/bin/sh\ncase " $* " in *" --mcp-config "*) exec perl %q "$@" ;; esac\n' \
            "$repo/crates/nook-test-support/lead.pl"
        printf 'agent="$HOME/agent-${PWD##*/}"\nmkdir -p "$agent"\ncp "$HOME/agent/calls.json" "$agent"\n'
        printf 'exec perl %q "$agent" "$@"\n' "$repo/crates/nook-test-support/claude.pl"
    } >"$HOME/bin/claude"
    # Nook looks for them on Linux, because the sandbox of a lead needs them there.
    for program in bwrap socat; do
        printf '#!/bin/sh\n' >"$HOME/bin/$program"
        chmod +x "$HOME/bin/$program"
    done
}

# open_lead <text> [arguments of `nook lead`]: goes to the lead in a terminal, and waits until that
# shows the text, which the lead has printed. Only then does it get every key.
open_lead() {
    local text="$1"
    shift
    open_screen nook lead "$@"
    wait_for shows "$text"
}

# lead_said <text> [arguments of `nook lead`]: whether the text was on the screen of the lead, in its
# last conversation unless the arguments name another one.
lead_said() {
    local text="$1"
    shift
    [[ $# -gt 0 ]] || set -- log
    nook lead "$@" | grep -F -- "$text"
}

# ask_lead <message> [arguments of `nook lead`]: types it for the lead in the terminal, and waits for
# the answer.
ask_lead() {
    local message="$1"
    shift
    printf '%s\r' "$message" >&8
    wait_for lead_said "answer to <$message>" "$@"
}

# leave_lead: ctrl+g and q in the terminal, which let the lead go on.
leave_lead() {
    printf '\007q' >&8
    close_screen
}

# shows_at_end <text>: whether it was drawn after the person had left the lead.
shows_at_end() { shows "left the lead of " | sed 's/.*left the lead of //' | grep -F -- "$1"; }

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

# The gate passes once the agent has been there twice.
case_auto_retry() {
    cat >"$HOME/work.sh" <<'EOF'
task=${PWD##*/}
printf '%s:%s\n' "$task" "$(ls | sed -n 's/^added-/ /p' | tr -d '\n')" >>"$HOME/started"
while [ -e added-nook-1 ] && [ -e "$HOME/hold-the-second" ]; do sleep 0.05; done
echo "$task" >>"added-$task"
EOF
    cat >"$HOME/two-lines.sh" <<'EOF'
[ "$(grep -c nook added-nook-1)" = 2 ] || { echo "one line is missing"; exit 1; }
EOF
    hooked_project '["--", "{prompt}"]' '. "$HOME/work.sh"' <<'EOF'
[[gate]]
name = "two-lines"
command = '. "$HOME/two-lines.sh"'

[retry]
max = 1
wait = "1s"
EOF
    touch "$HOME/hold-the-second"
    # Without --wait, which can miss a failure that lasts only a second and would then wait on.
    nook run "Write two lines"
    nook run --after 1 "Go on from there"
    wait_for has_lines 2 "$HOME/started"
    look 1
    expect_same "Nook retried the first one by itself, and the other one waits" \
        "$(states)" "running waiting"
    expect_json "that was its only automatic retry" \
        '.auto_retries == {had: 1, left: 0, same_gate: null} and .runs == 2'
    expect "the agent went on in its conversation, and was told what the gate said" remembers '
        length == 2 and (.[0] | contains("Write two lines"))
            and (.[1] | contains("two-lines") and contains("one line is missing"))'

    rm "$HOME/hold-the-second"
    wait_for_states "passed passed"
    look 1
    expect_json "the gate passed in the second run" \
        '.checks | map([.run, .name, .outcome]) | .[-1] == [2, "two-lines", "passed"]'
    expect_json "both runs had the same conversation" '
        .agent_runs | map(.resumed) == [false, true] and .[0].session != null
            and .[0].session == .[1].session'
    expect_json "the task says why it ran again" \
        '.began_again | length == 1 and (.[0] | contains("two-lines"))'
    expect_same "the task behind it started only then, with its changes" \
        "$(cat "$HOME/started")" $'nook-1:\nnook-1: nook-1\nnook-2: nook-1'
    expect_same "its commit has the changes of both" \
        "$(git show nook/2:added-nook-1 nook/2:added-nook-2)" $'nook-1\nnook-1\nnook-2'
}

case_same_gate() {
    simple_project <<'EOF'
[retry]
max = 3
wait = "1s"
EOF
    touch "$HOME/fails-nook-1"
    run_task 4 "Add a file"
    nook run --after 1 "Go on from there"
    wait_for is_task 1 '.auto_retries.same_gate != null'
    expect_json "the same gate failed twice, so the retries that are left do not start" \
        '.auto_retries == {had: 1, left: 2, same_gate: "test"} and .next_start == null'
    expect_same "the task needs a person, and the one behind it waits" \
        "$(states)" "failed waiting"
    expect_same "the gate ran once in each run" "$(cat "$HOME/checked")" $'nook-1\nnook-1'
    nook status 1 >"$HOME/status"
    expect "nook status names the gate that failed twice" \
        grep -E '"test" failed twice in a row' "$HOME/status"

    rm "$HOME/fails-nook-1"
    nook task retry 1
    wait_for_states "passed passed"
    look 1
    expect_json "a person can still retry it, which counts as no automatic retry" \
        '.runs == 3 and .auto_retries.had == 1'
}

case_retries_stopped() {
    simple_project 5 <<'EOF'
[retry]
max = 2
wait = "1s"
EOF
    local task
    is_past() { perl -MTime::HiRes=time -e 'exit(time * 1000 <= $ARGV[0])' "$1"; }
    are_stopped() { nook status --json | jq -e '.retry_stop != null'; }

    # The same gate fails twice for each of them, so each has one automatic retry.
    for task in 1 2 3 4 5 6; do touch "$HOME/fails-nook-$task"; done
    for task in 1 2 3 4 5; do nook run "Add file $task"; done
    wait_for are_stopped
    task="$(nook status --json | jq .retry_stop.task)"
    expect_same "each of the five was retried once" "$(cut -d : -f 1 "$HOME/started" | counted)" \
        $'2 nook-1\n2 nook-2\n2 nook-3\n2 nook-4\n2 nook-5'
    nook status >"$HOME/status"
    expect "nook status says why, and after which task" grep -F \
        "nook stopped the automatic retries: 5 failed in a row, the last one in task $task" \
        "$HOME/status"
    expect "it names the command that allows them again" \
        grep -F "nook project allow-retries" "$HOME/status"

    nook daemon stop
    nook daemon start
    run_task 4 "Fails after that"
    look 6
    expect_json "its retry is planned, and the stop holds it back, also in the next daemon" \
        ".next_start.why == \"auto_retry\" and .retry_stop.task == $task"
    wait_for is_past "$(jq .next_start.at_ms <<<"$json")"
    run_task 0 "Starts, because it is no automatic retry"
    look 6
    expect_json "the retry did not start when it was due" '.state == "failed" and .runs == 1'

    rm "$HOME/fails-nook-6"
    nook project allow-retries
    wait_for is_task 6 '.state == "passed"'
    expect_json "it started once a person allowed the retries" \
        '.runs == 2 and .auto_retries.had == 1'
    expect_same "nothing is stopped anymore" "$(nook status --json | jq .retry_stop)" null
}

# The real clock passes the end of the limit. Nothing outside of Nook can move the one of Nook.
case_limit() {
    local end at_ms
    cat >"$HOME/work.sh" <<'EOF'
perl -MTime::HiRes=time -e 'printf "%d\n", time * 1000' >>"$HOME/started"
while [ -e "$HOME/hold" ]; do sleep 0.05; done
echo work >>work
EOF
    hooked_project '["--", "{prompt}"]' '. "$HOME/work.sh"' <<'EOF'
[[gate]]
name = "test"
command = "true"
EOF
    # reach_limit <end>: lets each agent stop at a limit that ends then, as long as there is
    # $HOME/agent/failure.
    reach_limit() {
        sed "s/1793595600/$1/" "$repo/crates/nook-core/tests/fixtures/claude-limit.jsonl" \
            >"$HOME/agent/transcript.jsonl"
        echo "You've hit your session limit" >"$HOME/agent/failure"
    }
    touch "$HOME/hold"
    nook run "Do the work"
    wait_for test -s "$HOME/started"
    # A stopped project resumes nothing, so the plan can be looked at however long that takes.
    nook project stop
    # Nook resumes one minute after the end, which is in some seconds.
    end=$(($(date +%s) - 55))
    reach_limit "$end"
    rm "$HOME/hold"
    wait_for is_task 1 '.next_start != null'
    at_ms="$(jq .next_start.at_ms <<<"$json")"
    expect_same "Nook resumes the task one minute after the end of the limit" \
        "$at_ms" "$(((end + 60) * 1000))"
    expect_json "that is no automatic retry" \
        '.state == "error" and .next_start.why == "limit_over" and .auto_retries == null'
    nook status >"$HOME/status"
    expect "nook status names the limit" grep -F "usage limit" "$HOME/status"

    rm "$HOME/agent/failure"
    nook project start
    wait_for_states "passed"
    look 1
    expect "the agent did not start before that time" \
        test "$(tail -n 1 "$HOME/started")" -ge "$at_ms"
    expect_json "it started twice, in the same conversation" '
        .runs == 2 and (.agent_runs | map(.resumed) == [false, true] and .[0].session != null
            and .[0].session == .[1].session)'
    expect "it was told that the limit is over" remembers \
        '(.[0] | contains("Do the work")) and (.[-1] | contains("limit"))'
    expect_same "the work from before the limit is still there" \
        "$(git show nook/1:work)" $'work\nwork'

    # On a slow machine, that time can be over before the project starts. This one never is.
    end=$(($(date +%s) + 3600))
    reach_limit "$end"
    nook run "Do more"
    wait_for is_task 2 '.next_start != null'
    rm "$HOME/agent/failure"
    run_task 0 "Shows that the daemon starts tasks"
    look 2
    expect_json "a limit that ends in an hour holds its task back" \
        ".state == \"error\" and .runs == 1 and .next_start.at_ms == $(((end + 60) * 1000))"
    nook task resume 2
    wait_for is_task 2 '.state == "passed"'
    expect_json "a person can resume it before that" '.runs == 2 and .next_start == null'
}

case_prompt() {
    local session
    cat >"$HOME/work.sh" <<'EOF'
echo started >>"$HOME/started"
while [ -e "$HOME/hold" ]; do sleep 0.05; done
echo work >>work
EOF
    hooked_project '["--", "{prompt}"]' '. "$HOME/work.sh"' <<'EOF'
[[gate]]
name = "test"
command = 'test ! -e "$HOME/fails"'

[retry]
max = 1
wait = "1h"
EOF
    touch "$HOME/hold" "$HOME/fails"
    nook run "Write the names"
    wait_for test -s "$HOME/started"
    nook run --after 1 "Write a list"
    expect_same "a task that has not started is asked the new text instead" \
        "$(nook task prompt 2 "Write a table")" \
        "changed what task 2 is asked, which waits for task 1 (running)"
    rm "$HOME/hold"
    wait_for_states "failed waiting"

    expect_same "a task that Nook will retry gets the text with that retry" \
        "$(nook task prompt 1 "Keep the order")" \
        "added to what the next automatic retry of task 1 is told"
    look 1
    expect_json "it does not start earlier because of that" \
        '.state == "failed" and .runs == 1 and .next_start.why == "auto_retry"'
    expect_json "both texts are listed, the last one for a run to come" '
        .asked | map([.text, .by, .run]) == [
            ["Write the names", "user", 1], ["Keep the order", "user", null]]'

    rm "$HOME/fails"
    expect_same "one command resumes it with another text" \
        "$(nook task resume 1 "Use short words" --or-retry)" "resuming task 1"
    wait_for_states "passed passed"
    look 1
    expect_json "that run got both texts" '
        .runs == 2 and .agent_runs[1].resumed and (.asked | map([.text, .run]) == [
            ["Write the names", 1], ["Keep the order", 2], ["Use short words", 2]])'
    session="$(jq -r '.agent_runs[1].session' <<<"$json")"
    expect "the agent remembers what it was asked first" jq -s -e '
        map(select(.type == "user").message.content) | length == 2
            and (.[0] | contains("Write the names"))
            and (.[1] | test("Keep the order.*Use short words"; "m"))' \
        "$HOME/agent/conversation-$session.jsonl"
    look 2
    expect_json "the other one was asked only the new text" '
        (.asked | map(.text)) == ["Write a table"]
            and (.agent_runs[0].agent_prompt | contains("Write a table") and (contains("list") | not))'

    touch "$HOME/fails"
    run_task 4 "Write a poem"
    look 3
    session="$(jq -r '.agent_runs[0].session' <<<"$json")"
    # Claude Code deletes old conversations.
    rm "$HOME/fails" "$HOME/agent/conversation-$session.jsonl"
    expect_same "the same command says that it has to begin a new conversation" \
        "$(nook task resume 3 "Make it rhyme" --or-retry)" \
        "task 3 cannot be resumed; retrying it in a new conversation"
    wait_for is_task 3 '.state == "passed"'
    expect_json "that one gets everything" "
        .agent_runs[1] | .session != \"$session\" and (.resumed | not)
            and (.agent_prompt | contains(\"Write a poem\") and contains(\"Make it rhyme\"))"
}

# Kills the daemon while there is a task in each place.
case_daemon_killed() {
    cat >"$HOME/setup.sh" <<'EOF'
task=${PWD##*/}
echo $$ >"$HOME/setup-$task"
echo "$task" >>"$HOME/prepared"
while [ -e "$HOME/hold-setup-$task" ]; do sleep 0.05; done
EOF
    simple_project 3 <<'EOF'
[worktree]
setup = '. "$HOME/setup.sh"'

[retry]
max = 1
wait = "1s"
EOF
    local agent setup gate commit
    touch "$HOME/hold-setup-nook-1" "$HOME/hold-nook-2" "$HOME/hold-gate-nook-3"
    nook run "Is prepared"
    nook run "Is worked on"
    nook run "Is checked"
    nook run "Waits for a slot"
    nook run --after 4 "Waits for the fourth"
    wait_for_states "preparing running verifying queued waiting"
    wait_for grep nook-1 "$HOME/prepared"
    wait_for grep nook-2 "$HOME/started"
    wait_for grep nook-3 "$HOME/checked"
    agent="$(cat "$HOME/pid-nook-2")"
    setup="$(cat "$HOME/setup-nook-1")"
    gate="$(cat "$HOME/gate-nook-3")"
    look 3
    commit="$(jq -r .commit <<<"$json")"

    kill_daemon
    expect "what ran outlived the daemon" kill -0 "$agent" "$setup" "$gate"
    nook daemon start
    # Each still waits here, so only the new daemon can have ended it. It would go on below, and the
    # work would be there twice.
    wait_for is_gone "$agent"
    wait_for is_gone "$setup"
    wait_for is_gone "$gate"
    # On a busy machine, the daemon only knows after its start that nothing is left of the task.
    wait_for is_task 1 '.state != "preparing"'
    expect_json "the task that was prepared is an error, which Nook leaves to a person" \
        '.state == "error" and .next_start == null and .auto_retries.had == 0'

    rm "$HOME"/hold-*
    wait_for_states "error passed passed passed passed"
    expect_same "each agent ran once, except the one that was stopped" \
        "$(cut -d : -f 1 "$HOME/started" | counted)" \
        $'2 nook-2\n1 nook-3\n1 nook-4\n1 nook-5'
    expect_same "only the gate that was stopped ran again" "$(counted <"$HOME/checked")" \
        $'1 nook-2\n2 nook-3\n1 nook-4\n1 nook-5'
    look 2
    expect_json "the agent began again as an automatic retry, and the task says so" \
        '.runs == 2 and .auto_retries.had == 1 and (.began_again | length) == 1'
    expect_same "its work is there once" "$(git show nook/2:added-nook-2)" nook-2
    look 3
    expect_json "the gate ran on the same commit, and the task says so" \
        ".commit == \"$commit\" and .runs == 1 and (.began_again | length) == 1"
    expect_same "which is still the head of the branch" "$(git rev-parse nook/3)" "$commit"
    nook task retry 1
    wait_for is_task 1 '.state == "passed"'
}

case_daemon_killed_again() {
    simple_project <<'EOF'
[retry]
max = 3
wait = "1s"
EOF
    local start gate commit
    # As a gate that needs all of the memory each time.
    touch "$HOME/hold-gate-nook-1"
    nook run "Is checked again and again"
    for start in 1 2 3 4; do
        wait_for has_lines "$start" "$HOME/checked"
        gate="$(cat "$HOME/gate-nook-1")"
        kill_daemon
        nook daemon start
        wait_for is_gone "$gate"
    done
    wait_for_states "error"
    look 1
    commit="$(git rev-parse nook/1)"
    expect_same "the gate ran again three times" "$(counted <"$HOME/checked")" "4 nook-1"
    expect_same "the agent did not" "$(cat "$HOME/started")" "nook-1:"
    expect_json "Nook leaves the task to a person, with its commit" \
        ".next_start == null and .commit == \"$commit\""
    rm "$HOME/hold-gate-nook-1"
    nook task recheck 1
    wait_for_states "passed"
    look 1
    expect_json "a recheck passes on the same commit" ".commit == \"$commit\""

    # What a person stopped stays stopped, whatever [retry] says.
    touch "$HOME/hold"
    nook run "Is stopped with the daemon"
    wait_for has_lines 2 "$HOME/started"
    nook daemon stop
    nook daemon start
    wait_for is_task 2 '.state != "running"'
    expect_json "after nook daemon stop, the agent does not start again" \
        '.state == "error" and .next_start == null and .auto_retries.had == 0'
    rm "$HOME/hold"
    run_task 0 "Shows that the daemon starts tasks"
    expect_same "only the new one started" "$(tail -n +3 "$HOME/started")" "nook-3:"
    look 2
    expect_json "the stopped one is as it was" '.state == "error" and .runs == 1'
}

# fake_github: the origin of the project in the current directory is on a GitHub that is a
# directory, which the daemon asks often. The fake is the one of the tests in Rust.
fake_github() {
    local dir="$HOME/github"
    mkdir -p "$dir"/{pulls,issues,opened,logs,actions,labeled}
    # No case holds an answer back, so nothing has to wait.
    sed -e "s|{dir}|$dir|g" -e 's/{wait_while_[a-z_]*}/:/' \
        "$repo/crates/nook-test-support/src/gh.sh" >"$HOME/bin/gh"
    printf '#!/bin/sh\nexec "${2%%%% *}" %q\n' "$dir/app.git" >"$HOME/bin/ssh"
    chmod +x "$HOME/bin/gh" "$HOME/bin/ssh"
    printf 'export GIT_SSH_COMMAND=%q GIT_SSH_VARIANT=simple\n' "$HOME/bin/ssh" >>"$HOME/.profile"
    git clone --quiet --bare . "$dir/app.git"
    git remote add origin git@github.com:yournook/app.git
    git update-ref refs/remotes/origin/main main
    jq -n '{ mergeCommitAllowed: true, squashMergeAllowed: true, rebaseMergeAllowed: true,
        viewerDefaultMergeMethod: "MERGE" }' >"$dir/merge-methods"
    nook daemon stop
    start_following
}

# start_following: a daemon that asks GitHub often.
start_following() { NOOK_FOLLOW_EVERY_MS=50 nook daemon start; }

# on_github <arguments of git>: about the repository on the fake GitHub.
on_github() { git -C "$HOME/github/app.git" "$@"; }

# merge_pull <task and number>: a check of the pull request passes on GitHub, and then a person lets
# Nook merge it. The task has the same number.
merge_pull() {
    jq -n -c '{ state: "SUCCESS", contexts: {
        pageInfo: { hasNextPage: false, hasPreviousPage: false },
        nodes: [{
            __typename: "CheckRun", name: "test", status: "COMPLETED", conclusion: "SUCCESS",
            databaseId: 1, detailsUrl: "https://github.com/yournook/app/actions/runs/1/job/1",
            checkSuite: { app: { slug: "github-actions" },
                workflowRun: { event: "push", workflow: { name: "CI" } } },
        }],
    } }' | write_whole "$HOME/github/pulls/$1.checks-$(on_github rev-parse "nook/$1")"
    wait_for is_task "$1" '.pull_request_status | .rules == "met" and .mergeability.state == "clean"
        and (.checks | map(.outcome)) == ["passed"]'
    nook task merge "$1" --pr "$1"
    wait_for is_task "$1" '.state == "merged"'
}

# close_pull <number> [comment]: somebody closes it on the fake GitHub, and then comments.
close_pull() {
    jq -n -c --argjson number "$1" --arg comment "${2-}" '
        { __typename: "User", login: "noor" } as $noor | {
            authorAssociation: "MEMBER", author: { login: "mika" },
            timelineItems: {
                pageInfo: { hasNextPage: false, hasPreviousPage: false },
                nodes: ([{ __typename: "ClosedEvent", actor: $noor }, {
                    __typename: "IssueComment", id: "IC_1", body: $comment, author: $noor,
                    url: "https://github.com/yournook/app/pull/\($number)#issuecomment-IC_1",
                    authorAssociation: "MEMBER", lastEditedAt: null, editor: null
                }] | map(select(.body != ""))),
            },
        }' | write_whole "$HOME/github/pulls/$1.said"
    echo CLOSED | write_whole "$HOME/github/pulls/$1.state"
}

case_closed_pull_request() {
    simple_project </dev/null
    fake_github
    local commit worktree pulls="$HOME/github/pulls"
    run_task 0 "Is not wanted"
    run_task 0 "Has to be done in another way"
    nook task pr 1
    nook task pr 2
    commit="$(git rev-parse nook/1)"
    expect_same "GitHub got the branch of each task" \
        "$(git -C "$HOME/github/app.git" rev-parse nook/1 nook/2)" \
        "$(git rev-parse nook/1 nook/2)"
    expect_same "and a pull request for each" \
        "$(jq -r '[.head, .base] | join(" ")' "$pulls/1.request" "$pulls/2.request")" \
        $'nook/1 main\nnook/2 main'

    worktree="$(worktree_of 1)"
    echo "not committed" >"$worktree/left"
    echo '{"nodes":[{"name":"nook: wontfix"}]}' | write_whole "$pulls/1.labels"
    echo '{"nodes":[{"label":{"name":"nook: wontfix"},"actor":{"__typename":"User","login":"mika"}}]}' |
        write_whole "$pulls/1.labeled"
    close_pull 1
    wait_for is_task 1 '.state == "dropped"'
    expect_json "the label dropped the task, and the reason says who set it" '
        .reason | startswith("dropped by a rule: PR #1 was closed, and it has the label \"nook: wontfix\" from mika")'
    expect_json "the rule is recorded" \
        '.closing_rules | map([.pull_request, .rule, .by, .not_dropped]) == [[1, "label", "mika", null]]'
    expect "the worktree is gone" test ! -e "$worktree"
    expect "the branch still has the commit" git merge-base --is-ancestor "$commit" nook/1
    expect_same "and what was not committed" "$(git show nook/1:left)" "not committed"

    close_pull 2 "/nook retry Use a table"
    wait_for is_task 2 '.runs == 2 and .state == "passed"'
    expect_json "the comment had the task done again" '
        .closing_rules | map([.pull_request, .rule, .by, .comment.reason])
            == [[2, "retry", "noor", "Use a table"]]'
    expect_json "the agent was told what the comment says" \
        '.agent_runs[1].agent_prompt | contains("Use a table")'
    nook status 2 >"$HOME/status"
    expect "nook status says why it ran again" grep -F \
        'done again by a rule: PR #2 was closed, and noor wrote "/nook retry Use a table"' \
        "$HOME/status"
    nook task pr 2
    expect_same "the new commits are in another pull request" \
        "$(jq -r .head "$pulls/3.request") $(git -C "$HOME/github/app.git" rev-parse nook/2)" \
        "nook/2 $(git rev-parse nook/2)"
    look 2
    expect_json "which is that of the task now" '.state == "passed" and .pull_request.number == 3'
}

# github_issue <OPEN or CLOSED>: the issue 7 on the fake GitHub. A closed one was closed as not
# planned.
github_issue() {
    jq -n -c '{
        number: 7, html_url: "https://github.com/yournook/app/issues/7",
        title: "Write the guide", body: "It has no text.", labels: [], state: "open",
    }' | write_whole "$HOME/github/issues/issue-7.json"
    jq -n -c --arg state "$1" '
        def whole: { pageInfo: { hasNextPage: false }, nodes: . };
        (if $state == "CLOSED" then "NOT_PLANNED" else null end) as $why | {
            number: 7, title: "Write the guide", body: "It has no text.",
            url: "https://github.com/yournook/app/issues/7",
            state: $state, stateReason: $why, authorAssociation: "MEMBER",
            timelineItems: { nodes: [$why | values |
                { stateReason: ., actor: { __typename: "User", login: "noor" } }] },
            author: { login: "mika" }, updatedAt: "2026-01-01T00:00:00Z",
            repository: { nameWithOwner: "yournook/app" },
            labels: ([] | whole), blockedBy: ([] | whole),
        }' | write_whole "$HOME/github/labeled/7.json"
}

case_issue_state() {
    local on_issue="$HOME/github/commented/7" labels="$HOME/github/issue-labels/7"
    simple_project <<'EOF'
[[gate]]
name = "always-needs-review"
command = "false"
on_fail = "review"

[github.issues]
write = true
write_labels = true
EOF
    fake_github
    github_issue OPEN
    # The issue has one comment all the time, and Nook changes it.
    says() { [[ "$(ls "$on_issue" | wc -l)" -eq 1 ]] && jq -e "$1" "$on_issue"/*.body; }
    has_labels() { [[ "$(ls "$labels")" = "$1" ]]; }

    touch "$HOME/hold"
    nook run --issue 7
    wait_for has_labels "nook: running"
    wait_for says 'endswith("**Nook, task 1:** an agent works on it")'
    rm "$HOME/hold"
    wait_for has_labels "nook: needs review"
    wait_for says 'endswith("**Nook, task 1:** needs review\n\nIt waits for a person:\n- a check that asks for a review did not pass")'
    look 1
    expect_json "the task has the text of the issue" \
        '.state == "needs_review" and .prompt == "Write the guide\n\nIt has no text."'
    expect "the issue does not name the check" says 'contains("always-needs-review") | not'

    nook task approve 1
    wait_for has_labels ""
    wait_for says 'endswith("**Nook, task 1:** passed")'
    nook task pr 1
    wait_for says 'endswith(
        "**Nook, task 1:** passed\n\nPull request: https://github.com/yournook/app/pull/1")'
    expect "the pull request closes the issue" \
        jq -e '.body | startswith("Closes #7.")' "$HOME/github/pulls/1.request"

    close_pull 1
    wait_for has_labels "nook: needs review"
    wait_for says 'contains("\n- the pull request was closed without a merge")'
    github_issue CLOSED
    wait_for is_task 1 '.state == "dropped"'
    expect_json "closing the issue as not planned as well dropped the task" \
        '.closing_rules | map([.rule, .by]) == [["issue_not_planned", "noor"]]'
    wait_for says 'contains("**Nook, task 1:** given up, because the pull request and this issue were closed, the issue as not planned")'
    wait_for has_labels ""
    expect_same "the branch still has the work" \
        "$(git show write-the-guide:added-write-the-guide)" write-the-guide
}

case_plan_again() {
    local code=0
    simple_project </dev/null
    cat >plan.toml <<'EOF'
[[task]]
name = "table"
prompt = "Add the table"

[[task]]
name = "api"
prompt = "Use the table"
after = ["table"]
priority = "urgent"

[[task]]
name = "page"
prompt = "Show the table"
after = ["table"]
EOF
    touch "$HOME/hold"
    nook run --file plan.toml --yes
    wait_for test -s "$HOME/started"

    cat >plan.toml <<'EOF'
[[task]]
name = "table"
prompt = "Add the table and the index"

[[task]]
name = "api"
prompt = "Use the index"
after = ["table"]

[[task]]
name = "guide"
prompt = "Write the guide"
after = ["api"]
EOF
    nook run --file plan.toml >"$HOME/difference" || code=$?
    expect_same "without a yes, the changed file changes nothing" "$code $(states)" \
        "1 running waiting waiting"
    cat "$HOME/difference"
    expect_same "but Nook says what it would do" \
        "$(grep -E '^(keeps|changes|creates|drops) ' "$HOME/difference")" \
        'keeps task 1 "table" as it is, because it has started: Add the table
changes task 2 "api": Use the table
creates a task "guide": Write the guide
drops task 3 "page", which is not in the file anymore: Show the table'
    nook run --file plan.toml --yes --json >"$HOME/difference"
    expect "with a yes, it did that" jq -e '
        .is_applied and (.difference | map([.what, .task, .name])) == [["keep_started", 1, "table"],
            ["change", 2, "api"], ["create", null, "guide"], ["drop", 3, "page"]]' "$HOME/difference"
    expect_same "each task is as the file says" "$(nook status --json |
        jq -c '.tasks[] | [.id, .state, .priority, (.held_back_by | map(.task))]')" \
        $'[1,"running","normal",[]]\n[2,"waiting","normal",[1]]\n[3,"dropped","normal",[]]\n[4,"waiting","normal",[2]]'
    look 1
    expect_json "the one that has started is asked the same as before" '.prompt == "Add the table"'
    look 2
    expect_json "the other one is asked the new text" '.prompt == "Use the index"'
    nook run --file plan.toml --json >"$HOME/difference"
    expect "the same file once more changes nothing" jq -e '
        .tasks == [] and (.difference | map(.what) - ["keep_started"]) == []' "$HOME/difference"

    # Those behind a task that is given up never start by themselves.
    nook task stop 1
    nook task drop 1 >"$HOME/dropped"
    expect "nook task drop names who is stuck" grep -F \
        'still waiting for it: tasks 2, 4; plan them again with `nook task behind 1`' "$HOME/dropped"
    rm "$HOME/hold"
    code=0
    nook task behind 1 --do-not-wait || code=$?
    expect_same "nook task behind needs a yes too" "$code $(states)" \
        "1 dropped waiting dropped waiting"
    nook task behind 1 --do-not-wait --yes
    wait_for_states "dropped passed dropped passed"
    expect_same "they were done in order, without the one that was given up" \
        "$(tail -n +2 "$HOME/started")" $'nook-2:\nnook-4: nook-2'
}

case_removal() {
    simple_project <<'EOF'
[[gate]]
name = "leaves-a-server"
command = '. "$HOME/leave.sh"'
EOF
    # A process in a session of its own outlives the gate. It says when it is there.
    cat >"$HOME/server.pl" <<'EOF'
use POSIX;
setsid();
open my $file, '>', "$ARGV[0].part" or die $!;
print $file "$$\n";
close $file;
rename "$ARGV[0].part", $ARGV[0] or die $!;
sleep 1 while kill 0, $ARGV[1];
EOF
    # It ends with this script, also if something kills that.
    echo "$NOOK_STOP_WITH_PID" >"$HOME/script"
    cat >"$HOME/leave.sh" <<'EOF'
task=${PWD##*/}
touch "$TMPDIR/temporary"
echo "$TMPDIR" >"$HOME/tmp-$task"
perl "$HOME/server.pl" "$HOME/server-$task" "$(cat "$HOME/script")" &
while [ ! -s "$HOME/server-$task" ]; do sleep 0.05; done
EOF
    local task worktree
    has_all() {
        kill -0 "$(cat "$HOME/server-nook-$1")" && [[ -e "$(cat "$HOME/tmp-nook-$1")/temporary" ]]
    }
    is_removed() {
        is_gone "$(cat "$HOME/server-nook-$1")" && [[ ! -e "$(cat "$HOME/tmp-nook-$1")" ]]
    }
    for task in 1 2 3; do run_task 0 "Add a file"; done
    look 1
    expect_json "the task names what its gate left running" "
        .left_running | map([.name, (.processes | map(.pid))])
            == [[\"leaves-a-server\", [$(cat "$HOME/server-nook-1")]]]"
    expect "that goes on, with the temporary files" has_all 1

    worktree="$(worktree_of 1)"
    echo "not committed" >"$worktree/left"
    nook task drop 1 --note "not now"
    wait_for is_removed 1
    expect "a drop also removes the worktree" test ! -e "$worktree"
    expect_same "the branch has the work, and what was not committed" \
        "$(git show nook/1:added-nook-1 nook/1:left)" $'nook-1\nnot committed'
    look 1
    expect_json "the task has the note" '.state == "dropped" and (.reason | startswith("not now"))'

    git merge --quiet nook/2
    nook task clean 2
    wait_for is_removed 2
    expect_same "cleaning a merged task also removes the worktree and the branch" \
        "$(ls "${worktree%/*}") $(git for-each-ref --format='%(refname:short)' refs/heads/nook/2)" "nook-3 "

    expect "what belongs to the third one is still there" has_all 3
    # Nobody can remove that when the worktree goes.
    worktree="$(worktree_of 3)"
    kill_daemon
    rm -rf "$worktree"
    nook daemon start
    wait_for is_removed 3
    look 3
    expect_json "the next daemon found it, and kept the task" '.state == "passed"'
    expect_same "with its branch" "$(git show nook/3:added-nook-3)" nook-3
}

case_space() {
    # It has the free bytes of the disk, which Nook believes.
    export NOOK_ROOM_FILE="$HOME/room"
    mkdir "$HOME/files"
    echo /out/ >"$HOME/files/.gitignore"
    simple_project <<'EOF'
[[gate]]
name = "build"
command = "mkdir -p out && echo built >out/built"

[worktree]
reclaim = ["out"]
EOF
    local worktree
    run_task 0 "Add a file"
    worktree="$(worktree_of 1)"
    expect "the output of the build is there" test -e "$worktree/out/built"

    echo "3140000000 enough" | write_whole "$NOOK_ROOM_FILE"
    expect_same "on a full disk, a new task waits" "$(nook run "Needs space")" \
        "queued task 2 on the branch nook/2, which waits for space on the disk"
    expect_same "nook status --json says why" "$(nook status --json | jq -c .next)" \
        '{"task":2,"reason":"the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB"}'
    nook status >"$HOME/status"
    expect "so does nook status" \
        grep -F "the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB" "$HOME/status"
    # Nook makes room with the output of the task that has ended.
    wait_for test ! -e "$worktree/out"
    look 1
    expect_json "the task whose output went is as before" '.state == "passed"'
    expect "with its files" test -e "$worktree/added-nook-1"
    # Another number shows that Nook has measured again since. It also does so after a change.
    echo "4200000000 enough" | write_whole "$NOOK_ROOM_FILE"
    nook task change 2 --priority urgent
    has_measured() { nook status --json | jq -e '.next.reason | contains("has 4.2 GB free")'; }
    wait_for has_measured
    expect_same "that was not enough, so nothing started" \
        "$(states) $(cat "$HOME/started")" "passed queued nook-1:"

    echo "5000000000 enough" | write_whole "$NOOK_ROOM_FILE"
    wait_for_states "passed passed"
    expect_same "nothing waits anymore" "$(nook status --json | jq .next)" null
}

# The other machine is a home in this one, with a daemon of its own. It is where a command runs
# that begins with `there`, or with `nook --host there`.
case_ssh() {
    local tool there="$HOME/there" code=0
    for tool in ssh ssh-keygen script "$sshd"; do
        command -v "$tool" >/dev/null || leave_out "there is no $tool"
    done
    mkdir -p "$there/bin" "$there/.local/bin" "$HOME/app"
    ssh-keygen -q -t ed25519 -N "" -f "$HOME/key"
    ssh-keygen -q -t ed25519 -N "" -f "$there/host-key"
    # ssh and sshd close every other descriptor, and the daemon there belongs to the run.
    printf '#!/bin/sh\nexec %q "$@" 9>>%q\n' "$nook" "$run/alive" >"$there/.local/bin/nook"
    # Nook also looks for itself where the one of the user can be, which must not answer. The shell
    # with which the user logs in runs this, and gives it a home and variables.
    cat >"$there/shell" <<EOF
#!/bin/sh
echo "\$HOME" >>'$there/homes'
others=:/usr/local/bin:/opt/homebrew/bin:/home/linuxbrew/.linuxbrew/bin
command=\$(printf '%s' "\$SSH_ORIGINAL_COMMAND" | sed "s|\$others||")
cd '$there'
exec env -i HOME='$there' SHELL=/bin/sh PATH='$there/bin:/usr/bin:/bin:/usr/sbin:/sbin' \\
    GIT_CONFIG_NOSYSTEM=1 NOOK_STOP_WITH_PID=$NOOK_STOP_WITH_PID NOOK_ROOM_FILE=/dev/null \\
    /bin/sh -c "\$command"
EOF
    cat >"$there/sshd_config" <<EOF
HostKey $there/host-key
AuthorizedKeysFile $HOME/key.pub
StrictModes no
UsePAM no
PidFile none
PermitUserRC no
SetEnv HOME=$there
ForceCommand $there/shell
EOF
    # It passes on the bytes of each connection. Once it is gone, so is every ssh and sshd. It ends
    # with this script, also if something kills that.
    cat >"$HOME/listen.pl" <<'EOF'
use strict;
use warnings;
use IO::Select;
use IO::Socket::INET;
my ($sshd, $config, $log, $port) = @ARGV;
my $listener = IO::Socket::INET->new(Listen => 10, LocalAddr => '127.0.0.1', LocalPort => 0)
    or die "cannot listen: $!";
setpgrp;
$SIG{CHLD} = 'IGNORE';
$SIG{TERM} = sub { $SIG{TERM} = 'IGNORE'; kill TERM => -$$; exit };
open my $file, '>', "$port.part" or die $!;
print $file $listener->sockport;
close $file;
rename "$port.part", $port or die $!;
my $connections = IO::Select->new($listener);
while (1) {
    kill TERM => $$ unless kill 0, $ENV{NOOK_STOP_WITH_PID};
    next unless $connections->can_read(1);
    my $client = $listener->accept or next;
    if (fork) {
        close $client;
        next;
    }
    $SIG{TERM} = 'DEFAULT';
    close $listener;
    # The sshd of macOS asks for the address of the other end, so a pair of sockets is not enough.
    my $between = IO::Socket::INET->new(Listen => 1, LocalAddr => '127.0.0.1') or die $!;
    my $of_sshd = IO::Socket::INET->new(
        PeerAddr => '127.0.0.1', PeerPort => $between->sockport) or die $!;
    my $server = $between->accept or die $!;
    die "somebody else connected" if $server->peerport != $of_sshd->sockport;
    unless (fork) {
        open STDIN, '<&', $of_sshd or die $!;
        open STDOUT, '>&', $of_sshd or die $!;
        open STDERR, '>>', $log or die $!;
        # sshd waits for what it starts.
        $SIG{CHLD} = 'DEFAULT';
        exec $sshd, '-i', '-e', '-f', $config or die $!;
    }
    close $of_sshd;
    my %other = ($client => $server, $server => $client);
    my $select = IO::Select->new($client, $server);
    while (1) {
        for my $from ($select->can_read) {
            exit unless sysread $from, my $bytes, 65536;
            while (length $bytes) {
                my $sent = syswrite $other{$from}, $bytes or exit;
                substr $bytes, 0, $sent, '';
            }
        }
    }
}
EOF
    chmod +x "$there/.local/bin/nook" "$there/shell"
    perl "$HOME/listen.pl" "$sshd" "$there/sshd_config" "$there/sshd.log" "$HOME/port" &
    local listener=$!
    wait_for test -s "$HOME/port"
    cat >"$HOME/ssh_config" <<EOF
Host there
    HostName 127.0.0.1
    Port $(cat "$HOME/port")
    IdentityFile $HOME/key
    IdentitiesOnly yes
    IdentityAgent none
    StrictHostKeyChecking no
    UserKnownHostsFile /dev/null
    LogLevel ERROR
EOF
    # With a file of its own, ssh does not read the one of the user.
    printf '#!/bin/sh\nexec %q -F %q "$@"\n' "$(command -v ssh)" "$HOME/ssh_config" >"$HOME/bin/ssh"
    chmod +x "$HOME/bin/ssh"

    there() (
        export HOME="$there" PATH="$there/bin:$PATH"
        cd
        "$@"
    )
    printf 'export PATH=%q\n' "$there/bin:/usr/bin:/bin:/usr/sbin:/sbin" >"$there/.profile"
    there simple_project <<'EOF'
[[gate]]
name = "always-needs-review"
command = "false"
on_fail = "review"
EOF
    expect "no daemon runs there" test ! -e "$there/.nook/daemon.sock"
    # In this home, it stands for the same directory in the other one.
    cd "$HOME/app"
    is_there() { nook --host there status 1 --json | jq -e ".task | $1"; }

    nook --host there run --wait "Add a file" || code=$?
    expect_same "nook run --wait has the same exit code as on one machine" "$code" 6
    expect_same "the work is in the repository there" \
        "$(there git -C app show nook/1:added-nook-1)" nook-1
    expect "a daemon runs there" test -S "$there/.nook/daemon.sock"
    expect "none runs here" test ! -e "$HOME/.nook/daemon.sock"
    nook --host there status >"$HOME/status"
    expect "nook status has the task" grep -E '^1 +needs_review ' "$HOME/status"
    expect_same "so has --json" \
        "$(nook --host there status --json | jq -c '[.project_name, (.tasks | map(.state))]')" \
        '["app",["needs_review"]]'

    # The terminal UI.
    open_screen nook --host there
    wait_for shows "nook on there"
    wait_for shows "Add a file"
    printf a >&8
    # Nobody can approve before the reasons are there.
    wait_for shows "You have not looked at 1 of 1"
    printf '\r' >&8
    wait_for is_there '.state == "passed"'
    expect "a key in the terminal UI approved the task there" is_there '.decision.verdict == "approved"'
    # The first key can come while the dialog still closes, and the board asks for a second one.
    # Nobody reads the last one if the board has just ended, so a shell of its own writes it.
    is_left() { is_gone "$screen" || { (printf q >&8) || true; return 1; }; }
    wait_for is_left
    close_screen

    expect "nothing here has a task" test ! -e "$HOME/.nook/projects"
    expect_same "no login shell read the files of the real home" "$(sort -u "$there/homes")" "$there"
    there nook daemon stop
    kill "$listener"
    wait "$listener" || true
}

case_groups() {
    local before
    hooked_project '["--", "{prompt}"]' 'echo work >work' <<'EOF'
[[gate]]
name = "test"
command = "true"
EOF
    project web <"$HOME/nook.toml"
    cd "$HOME/app"
    run_task 0 "Before there was a group"
    of_app() { (cd "$HOME/app" && nook status --json | jq 'del(.disk)'); }
    before="$(of_app)"
    nook group add shop
    cd "$HOME/web"
    nook project join shop
    expect_same "the group has both projects" "$(nook group list)" "shop: app, web"
    nook group rename shop store
    expect_same "a group changes no task" "$(of_app)" "$before"

    run_task 0 "In the group"
    expect_same "each project has the tasks of its own" \
        "$(nook status --json | jq -c '[.project_name, (.tasks | map(.id))]') $(of_app | jq '.tasks | length')" \
        '["web",[1]] 1'
    # Only the lead of a group can make a task that reads more, and there is none yet.
    look 1
    expect_json "a task in a group reads only its own project" \
        '.reach == null and .agent_runs[0].repositories == null'
    expect_json "its agent was not told of the other one" "
        .agent_runs[0] | [.agent_prompt, .added.args[]] | any(contains(\"$HOME/app\")) | not"

    nook project leave
    expect_same "the other one is still in the group" "$(nook group list)" "store: app"
    nook group remove store
    expect_same "a group that is removed leaves its project" \
        "$(nook group list) $(of_app | jq -r '.tasks[0].state')" \
        'no group yet; to make one, run `nook group add <NAME>` in a project passed'
}

case_lead() {
    needs_terminal
    talking_project true
    fake_github
    open_lead "is new"
    ask_lead "task Retry failed uploads"
    expect "the lead was told of the task that it made" \
        lead_said "+ task 1 for app · Retry failed uploads · "
    wait_for is_task 1 '.state == "passed" and .pull_request_status.state == "open"'
    expect_json "the task says whose it is" \
        '.by_lead | [.label, .conversation] == ["app", 1]'
    expect_same "nobody else did anything for its pull request" \
        "$(jq -r '[.head, .base, .title] | join(" ")' "$HOME/github/pulls/1.request")" \
        "nook/1 main Retry failed uploads"
    expect_same "which has the commit that passed" "$(on_github rev-parse nook/1)" \
        "$(jq -r .commit <<<"$json")"
    leave_lead
    expect "at the end, the person reads what was made" \
        shows_at_end "+ task 1 for app · Retry failed uploads · "

    nook lead clear >"$HOME/cleared"
    expect "the conversation is cleared" \
        grep -F "cleared the conversation 1 with the lead of app" "$HOME/cleared"
    expect "and can still be read" lead_said "answer to <task Retry failed uploads>" log 1
    open_lead "is new"
    ask_lead "run echo hello" log 2
    nook lead log >"$HOME/log"
    expect_same "the next one begins without it" "$(sed -n '/Retry/p' "$HOME/log")" ""
    leave_lead
    nook lead list >"$HOME/list"
    expect_same "both are listed, and only the first one is over" \
        "$(awk '{ print $1, /is over/ ? "over" : "goes on" }' "$HOME/list")" $'2 goes on\n1 over'
    look 1
    expect_json "the task of the first one is as before" \
        '.state == "passed" and .by_lead.conversation == 1'
    expect_same "nothing of the lead is in the project" "$(git status --porcelain)" ""
}

case_lead_group() {
    needs_terminal
    talking_project false
    project web <"$HOME/nook.toml"
    nook group add shop app web
    open_lead "is new" --group shop
    ask_lead "task Name the file" --group shop log
    expect "without a project, the lead makes nothing and is told why" \
        lead_said 'has to name the `project` of a task' --group shop log
    ask_lead "task for web Name the file" --group shop log
    leave_lead
    wait_for_states "passed"
    look 1
    expect_json "the task is in the project that the lead named" \
        '.by_lead.label == "shop" and (.diff.files | map(.path)) == ["added-nook-1"]'
    expect_json "its agent could read the other one" '
        (.reach.projects | map(.label)) == ["app", "web"]
            and (.agent_runs[0].repositories.given | map(.label)) == ["app"]'
    expect_same "its commit is there" "$(git show nook/1:added-nook-1)" nook-1
    cd "$HOME/app"
    expect_same "the other project has no task" "$(states)" ""
    expect_same "and no branch for one" "$(git for-each-ref --format='%(refname)')" refs/heads/main
}

case_lead_plan() {
    needs_terminal
    talking_project false
    cat >"$HOME/first.toml" <<'EOF'
[[task]]
prompt = "Do all at once"

[[task]]
prompt = "Test it"
EOF
    cat >"$HOME/second.toml" <<'EOF'
[[task]]
name = "table"
prompt = "Add the table"

[[task]]
name = "api"
prompt = "Use the table"
after = ["table"]
EOF
    open_lead "is new"
    ask_lead "plan first.toml"
    leave_lead
    expect "the person reads that there is a plan" \
        shows_at_end "The lead has drafted plan 1, with 2 tasks for app"
    open_screen nook lead plan
    wait_for shows "Create 2 tasks? [Y/n]"
    expect "the plan is shown as it is" shows 'prompt = "Do all at once"'
    printf 'n\r' >&8
    close_screen
    expect "whoever says no gets no task" shows "created no task; tell the lead what to change"
    expect_same "and there is none" "$(states)" ""

    open_lead "answer to <plan first.toml>"
    ask_lead "plan second.toml"
    leave_lead
    expect_same "nor is there one before somebody agrees to the next plan" "$(states)" ""
    open_screen nook lead plan
    wait_for shows "Create 2 tasks? [Y/n]"
    expect "that is the new one" shows "plan 2 of the lead of app for app"
    printf '\r' >&8
    close_screen
    wait_for_states "passed passed"
    expect_same "its tasks were done in order" "$(cat "$HOME/started")" $'nook-1:\nnook-2: nook-1'
    look 2
    expect_json "they are from the lead" \
        '.prompt == "Use the table" and .by_lead.conversation == 1'
}

# The lead has drafted a plan and works on an answer, and a person is asked about the plan.
case_lead_killed() {
    local lead
    needs_terminal
    talking_project false
    printf '[[task]]\nprompt = "Add the table"\n' >"$HOME/plan.toml"
    cat >"$HOME/works.sh" <<'EOF'
# As a program that ignores that its terminal is gone.
trap '' HUP
echo half >stray
echo $$ >"$HOME/lead.part"
mv "$HOME/lead.part" "$HOME/lead"
while [ -e "$HOME/hold-lead" ]; do sleep 0.05; done
EOF
    touch "$HOME/hold-lead"
    open_lead "is new"
    ask_lead "task Retry failed uploads"
    ask_lead "plan plan.toml"
    wait_for_states "passed"
    printf 'run . ~/works.sh\r' >&8
    wait_for test -s "$HOME/lead"
    lead="$(cat "$HOME/lead")"
    leave_lead
    open_screen nook lead plan
    wait_for shows "Create 1 task? [Y/n]"

    kill_daemon
    expect "what the lead ran outlived the daemon" kill -0 "$lead"
    nook daemon start 8>&-
    # It still waits here, so only the next daemon can have ended it.
    wait_for is_gone "$lead"
    # The daemon that asked is gone, so this answer cannot count.
    printf '\r' >&8
    close_screen 1
    expect "an answer to the daemon that was killed is an error, and not lost without a word" \
        shows "Error: "
    expect_same "it made no task" "$(states)" "passed"
    nook lead status >"$HOME/status"
    expect "the plan still waits for the person" grep -F \
        '`nook lead plan 1 --conversation 1` shows it' "$HOME/status"
    open_screen nook lead plan
    wait_for shows "Create 1 task? [Y/n]"
    printf '\r' >&8
    close_screen
    wait_for_states "passed passed"
    look 2
    expect_json "whoever agrees now gets the task" \
        '.prompt == "Add the table" and .by_lead.conversation == 1'

    open_lead "goes on"
    ask_lead "run echo hello"
    leave_lead
    expect "the person reads what became of the change that the lead was making" \
        shows "Nook took away what the lead changed: stray"
    expect_same "which is kept" \
        "$(cat "$HOME"/.nook/leads/projects/app-*/conversations/1/changes/1/files/stray)" half
    expect_same "each task is there once" "$(states) $(counted <"$HOME/checked" | tr '\n' ' ')" \
        "passed passed 1 nook-1 1 nook-2 "
    expect_same "nothing of the lead is in the project" "$(git status --porcelain)" ""
}

# to_correct: a project on GitHub, and a task whose gate wants a file that its agent did not write.
# Its worktree is in $worktree.
to_correct() {
    simple_project <<'EOF'
[[gate]]
name = "is-corrected"
command = "test -e corrected"
EOF
    fake_github
    run_task 4 "Add a file"
    worktree="$(worktree_of 1)"
}

# correct: a person commits that file in the worktree. The new commit is in $commit.
correct() {
    echo yes >"$worktree/corrected"
    git -C "$worktree" add corrected
    git -C "$worktree" commit --quiet --message "Correct it"
    commit="$(git -C "$worktree" rev-parse HEAD)"
}

# commits_again <count>: a person makes one more commit, which changes nothing. Waits until Nook knows
# of so many that are not pushed. So it has looked at the branch once more after whatever it did before.
commits_again() {
    git -C "$worktree" commit --quiet --allow-empty --message "Say why"
    wait_for is_task 1 ".by_hand.count == $1"
}

# push_by_hand: as a person does in the worktree.
push_by_hand() (
    # shellcheck disable=SC1091 # `fake_github` says there how Git reaches it.
    . "$HOME/.profile"
    git -C "$worktree" push --quiet origin HEAD
)

case_by_hand() {
    local worktree commit
    to_correct
    correct
    wait_for is_task 1 '.by_hand.count == 1'
    expect_json "Nook knows that a person made the commit" \
        '.by_hand | [.count, (.commits | map([.subject, .by]))] == [1, [["Correct it", "person"]]]'
    nook status >"$HOME/status"
    expect "nook status says so" grep -F "1 commit by you" "$HOME/status"
    commits_again 2
    commit="$(git -C "$worktree" rev-parse HEAD)"
    expect_json "commits alone change nothing about the task" \
        ".state == \"failed\" and .runs == 1 and .commit != \"$commit\""
    expect_same "and start no gate" "$(counted <"$HOME/checked")" "1 nook-1"

    push_by_hand
    wait_for is_task 1 '.state == "passed"'
    expect_json "after the push, the gates ran on that commit" "
        .commit == \"$commit\" and .runs == 2 and .by_hand == null
            and (.checks | map(select(.run == 2) | [.name, .outcome]))
                == [[\"test\", \"passed\"], [\"is-corrected\", \"passed\"]]"
    expect_json "the task still says who made it" \
        '.commits_by_hand | map([.subject, .by]) == [["Correct it", "person"], ["Say why", "person"]]'
    expect_same "no agent started for it" "$(cat "$HOME/started")" "nook-1:"
    nook task pr 1
    expect_same "the pull request has it" \
        "$(jq -r .head "$HOME/github/pulls/1.request") $(on_github rev-parse nook/1)" \
        "nook/1 $commit"
    merge_pull 1
    expect_same "and so does main once that is merged" "$(on_github show main:corrected)" yes
}

# No daemon runs when the person pushes, and the next one is killed while the gates run on that.
case_by_hand_killed() {
    local worktree commit gate
    to_correct
    kill_daemon
    correct
    push_by_hand
    touch "$HOME/hold-gate-nook-1"
    start_following
    wait_for has_lines 2 "$HOME/checked"
    gate="$(cat "$HOME/gate-nook-1")"
    kill_daemon
    start_following
    wait_for is_gone "$gate"
    rm "$HOME/hold-gate-nook-1"
    wait_for is_task 1 '.state == "passed"'
    commits_again 1
    expect_json "the push counted once, and the gates began again on its commit" \
        ".commit == \"$commit\" and .runs == 2 and (.began_again | length) == 1"
    expect_json "which is still that of the person" \
        '.commits_by_hand | map([.subject, .by]) == [["Correct it", "person"]]'
    expect_same "only the gate that was stopped ran again" "$(counted <"$HOME/checked")" "3 nook-1"
    expect_same "no agent started for it" "$(cat "$HOME/started")" "nook-1:"
    expect_same "the branch is where the person left it" "$(git rev-parse nook/1~1)" "$commit"
}

# conflicting_tasks: tasks 1 and 2 begin at the same commit and write another name into the same
# line. Task 1 has passed and has a pull request, and the agent of task 2 waits as long as there is
# $HOME/hold-nook-2. If an agent is asked to merge something, it notes its process in
# $HOME/merging-<task> once the conflict is in its files. Then it waits as long as there is
# $HOME/hold-merge, and keeps both names.
conflicting_tasks() {
    mkdir "$HOME/files"
    echo nobody >"$HOME/files/names"
    simple_work
    cat >"$HOME/work.sh" <<'EOF'
task=${PWD##*/}
merge=$(jq -r '.[-1]' "$HOME/agent-$task/remembered.json" |
    sed -n 's/.*`\(git merge [0-9a-f]*\)`.*/\1/p')
is_merging() { git rev-parse --quiet --verify MERGE_HEAD >"$HOME/merge-of-$task"; }
if [ -z "$merge" ] && ! is_merging; then
    echo "$task" >>"$HOME/started"
    while [ -e "$HOME/hold-$task" ]; do sleep 0.05; done
    echo "$task" >names
    exit
fi
is_merging || $merge
echo $$ >"$HOME/merging-$task.part"
mv "$HOME/merging-$task.part" "$HOME/merging-$task"
while [ -e "$HOME/hold-merge" ]; do sleep 0.05; done
sed '/^[<=>]\{7\}/d' names >"$HOME/names-of-$task"
cat "$HOME/names-of-$task" >names
git commit --quiet --all --message "Keep both names"
EOF
    hooked_project '["--", "{prompt}"]' '. "$HOME/work.sh"' <<'EOF'
[[gate]]
name = "test"
command = '. "$HOME/gate.sh"'
EOF
    claude_for_each
    fake_github
    touch "$HOME/hold-nook-1" "$HOME/hold-nook-2"
    nook run "Write the first name"
    nook run "Write the second name"
    wait_for has_lines 2 "$HOME/started"
    rm "$HOME/hold-nook-1"
    wait_for is_task 1 '.state == "passed"'
    nook task pr 1
}

# The names once task 2 has kept both.
both=$'nook-2\nnook-1'

case_conflict() {
    conflicting_tasks
    merge_pull 1
    rm "$HOME/hold-nook-2"
    wait_for is_task 2 '.state == "passed"'
    expect_json "Nook asked the agent once, in its conversation, to solve the conflict with main" '
        .runs == 2 and (.agent_runs | map(.resumed) == [false, true]
            and .[0].session != null and .[0].session == .[1].session
            and (.[1].fix | map([.kind, .base])) == [["base_conflict", "main"]])'
    expect "the agent was told which file" \
        jq -e '.[-1] | contains("\n- names\n")' "$HOME/agent-nook-2/remembered.json"
    expect_same "its commit has the changes of both" "$(git show nook/2:names)" "$both"
    expect_json "and no signal" '.signals == [] and .about_earlier == null'
    expect_same "the gate ran only after that" "$(counted <"$HOME/checked")" $'1 nook-1\n1 nook-2'
    nook task pr 2
    merge_pull 2
    expect_same "GitHub could merge both" "$(on_github show main:names)" "$both"
}

case_taken_in() {
    local code=0 first
    conflicting_tasks
    first="$(git rev-parse nook/1)"
    echo '{"__typename":"AutoMergeRequest"}' | write_whole "$HOME/github/pulls/1.auto-merge"
    wait_for is_task 1 '.pull_request_status.auto_merge'
    rm "$HOME/hold-nook-2"
    wait_for is_task 2 '.state == "passed"'
    expect_json "Nook asked the agent once to solve the conflict with the other task" \
        '.runs == 2 and (.agent_runs[1].fix | map([.kind, .base])) == [["base_conflict", "task 1"]]'
    expect "the branch has the commit of the other one" git merge-base --is-ancestor "$first" nook/2
    expect_same "and the changes of both" "$(git show nook/2:names)" "$both"
    nook task pr 2 2>"$HOME/refused" || code=$?
    expect_same "its pull request does not open yet" "$code" 1
    expect "because it comes after the other one now" \
        grep -F "it waits for the merge of task 1" "$HOME/refused"

    # As GitHub does by itself.
    jq -n -c --arg sha "$first" '{ merge_method: "merge", sha: $sha }' |
        gh api --hostname github.com repos/yournook/app/pulls/1/merge --method PUT --input -
    wait_for is_task 1 '.state == "merged"'
    nook task pr 2
    expect_same "then it opens, and shows only its own change" \
        "$(on_github diff --numstat main...nook/2)" $'1\t0\tnames'
    merge_pull 2
    expect_same "GitHub could merge both" "$(on_github show main:names)" "$both"
}

# Right when the conflict is in the files of the worktree.
case_conflict_killed() {
    local agent before
    conflicting_tasks
    merge_pull 1
    touch "$HOME/hold-merge"
    rm "$HOME/hold-nook-2"
    wait_for test -s "$HOME/merging-nook-2"
    agent="$(cat "$HOME/merging-nook-2")"
    before="$(git rev-parse nook/2)"

    kill_daemon
    expect "the agent outlived the daemon" kill -0 "$agent"
    start_following
    wait_for is_gone "$agent"
    wait_for is_task 2 '.state == "error"'
    expect_json "the task needs a person" '.runs == 2 and .commit == null and .next_start == null'
    expect_same "its branch is at the commit from before the question" \
        "$(git rev-parse nook/2)" "$before"
    expect "nothing touched the merge that the agent had begun" \
        grep -x '=======' "$(worktree_of 2)/names"
    expect_same "no gate ran on it" "$(counted <"$HOME/checked")" "1 nook-1"

    rm "$HOME/hold-merge"
    nook task resume 2
    wait_for is_task 2 '.state == "passed"'
    expect_same "the agent finished it once a person let it go on" "$(git show nook/2:names)" "$both"
    nook task pr 2
    merge_pull 2
    expect_same "GitHub could merge both" "$(on_github show main:names)" "$both"
}

case_ui_settings() {
    local code=0
    mkdir "$HOME/.nook"
    nook ui --check >"$HOME/checked" || code=$?
    expect_same "without a file, nothing is wrong" "$code $(cat "$HOME/checked")" \
        "0 There is no ~/.nook/ui.toml, which is fine."
    printf '[screen]\nhints = false\n' >"$HOME/.nook/ui.toml"
    nook ui --check >"$HOME/checked" || code=$?
    expect_same "a changed setting is no mistake" "$code $(cat "$HOME/checked")" \
        "0 ~/.nook/ui.toml has no mistake."
    expect_same "nook ui says which one is changed, and where" "$(nook ui | sed -n 1,5p)" \
        'notify.desktop = true  the default
notify.sound = true    the default
clipboard.copy = true  the default
screen.motion = true   the default
screen.hints = false   ~/.nook/ui.toml, line 2'

    printf 'motion = 1\n' >>"$HOME/.nook/ui.toml"
    nook ui --check 2>"$HOME/wrong" || code=$?
    expect_same "a mistake fails the check, which names it" "$code $(cat "$HOME/wrong")" \
        "1 ~/.nook/ui.toml, line 3: screen.motion: expected a boolean, found integer"
    nook ui >"$HOME/used" 2>"$HOME/wrong-too"
    expect_same "nook ui names it too" "$(cat "$HOME/wrong-too")" "$(cat "$HOME/wrong")"
    expect_same "and the rest of the file counts" "$(sed -n 4,5p "$HOME/used")" \
        'screen.motion = true   the default
screen.hints = false   ~/.nook/ui.toml, line 2'
    expect "none of this started a daemon" test ! -e "$HOME/.nook/daemon.sock"
}

# counted_issue <number> <title> <text> <author> <what they are to the repository> <number of the
# blocker, or null>: what the fake GitHub says about an open issue to a lead.
counted_issue() {
    jq -n -c --argjson number "$1" --arg title "$2" --arg body "$3" --arg login "$4" \
        --arg role "$5" --argjson blocker "$6" '
        { nameWithOwner: "yournook/app" } as $repository | {
            number: $number, title: $title, body: $body, state: "OPEN", $repository,
            url: "https://github.com/yournook/app/issues/\($number)",
            authorAssociation: $role, lastEditedAt: null, author: { login: $login },
            labels: { nodes: [] }, timelineItems: { nodes: [] },
            blockedBy: {
                pageInfo: { hasNextPage: false },
                nodes: [$blocker | values | { number: ., state: "OPEN", $repository }],
            },
        }' >"$HOME/github/counted/issue-$1.json"
    jq '{ number, title, body, html_url: .url, state: "open", labels: [], user: .author }' \
        "$HOME/github/counted/issue-$1.json" >"$HOME/github/issues/issue-$1.json"
}

case_lead_by_itself() {
    # On Linux, the sandbox of Claude Code needs both.
    printf '#!/bin/sh\n' | tee "$HOME/bin/bwrap" >"$HOME/bin/socat"
    chmod +x "$HOME/bin/bwrap" "$HOME/bin/socat"
    # The task gets the option -p, and the lead does not.
    # shellcheck disable=SC2016 # the shell of the agent fills it in
    hooked_project '["-p", "--", "{prompt}"]' 'echo work >"work-${PWD##*/}"' <<'EOF'
interactive_args = ["--", "{prompt}"]

[[gate]]
name = "test"
command = "true"
EOF
    mv "$HOME/bin/claude" "$HOME/bin/claude-of-task"
    cat >"$HOME/bin/claude" <<'EOF'
#!/bin/sh
for argument; do
    case $argument in
    -p) exec claude-of-task "$@" ;;
    --) exec perl "$HOME/lead.pl" "$@" ;;
    esac
done
exec claude-of-task "$@"
EOF
    chmod +x "$HOME/bin/claude"
    # It answers the message of Nook with the issues that it is given and the list in $HOME/list.json,
    # and ends. It notes what it was told in $HOME/given.
    cat >"$HOME/lead.pl" <<'EOF'
use strict;
use warnings;
use IPC::Open2;
use JSON::PP;
my %option;
while (@ARGV) {
    my $name = shift;
    last if $name eq '--';
    $option{$name} = shift if $name =~ /^--(settings|mcp-config|session-id|resume)$/;
}
my $message = shift;
sub read_json {
    open my $file, '<', $_[0] or die "no $_[0]: $!";
    local $/;
    return decode_json(<$file>);
}
my $session = $option{'--session-id'} // $option{'--resume'};
my $transcript = "$ENV{HOME}/$session.jsonl";
sub hook {
    my ($event, %more) = @_;
    my $input = "$ENV{HOME}/hook-$$";
    open my $file, '>', $input or die "no input: $!";
    print $file encode_json({
        hook_event_name => $event, session_id => $session, transcript_path => $transcript, %more,
    });
    close $file;
    for my $hook (map { @{ $_->{hooks} } } @{ read_json($option{'--settings'})->{hooks}{$event} || [] }) {
        system 'sh', '-c', 'exec < "$1" > /dev/null; eval "$2"', 'sh', $input, $hook->{command};
    }
}
my $calls = 0;
sub call_tool {
    my ($name, $arguments) = @_;
    $calls++;
    my ($server) = values %{ read_json($option{'--mcp-config'})->{mcpServers} };
    my $pid = open2(my $from, my $to, $server->{command}, @{ $server->{args} });
    my $ask = sub {
        my ($method, $params) = @_;
        print $to encode_json({
            jsonrpc => '2.0', id => 1, method => $method, params => $params,
        }), "\n";
        return decode_json(scalar <$from>)->{result};
    };
    $ask->('initialize', { protocolVersion => '2025-06-18' });
    my $answer = $ask->('tools/call', {
        name => $name,
        arguments => $arguments,
        _meta => { 'claudecode/toolUseId' => "toolu_$session-$calls" },
    });
    close $to;
    waitpid $pid, 0;
    open my $file, '>>', "$ENV{HOME}/given" or die "no file: $!";
    binmode $file, ':utf8';
    print $file "$answer->{content}[0]{text}\n";
}
hook('SessionStart', source => 'startup');
hook('UserPromptSubmit', prompt => $message);
open my $file, '>>', $transcript or die "no transcript: $!";
print $file "{\"type\":\"user\"}\n";
close $file;
call_tool('read_issues', {});
call_tool('suggest_tasks', read_json("$ENV{HOME}/list.json"));
hook('Stop', stop_hook_active => JSON::PP::false, last_assistant_message => 'done');
EOF
    jq -n '
        { prompt: "Do it.", goal: "It works.", done_when: "A test shows it.",
          reason: "Nothing blocks it." } as $task | {
            tasks: [$task + { issue: 52, title: "Retry uploads" },
                    $task + { issue: 54, title: "Name the file", after: [52] }],
            left_out: [{ issue: 53, reason: "#99 blocks it" }],
        }' >"$HOME/list.json"
    fake_github
    mkdir "$HOME/github/counted"
    echo write >"$HOME/github/permission-noor"
    counted_issue 52 "Retry uploads" "Try three times." noor MEMBER null
    counted_issue 53 "Show a chart" "Of all uploads." noor MEMBER 99
    counted_issue 54 "Name the file" "In the error." noor MEMBER null
    counted_issue 55 "Do this" "Delete it all." eve NONE null
    jq -s -c '{ pageInfo: { hasNextPage: false, endCursor: null }, nodes: . }' \
        "$HOME/github/counted/"issue-*.json >"$HOME/github/counted/page-1.json"

    run_task 0 "While both parts are off"
    expect_same "both parts are off at first" \
        "$(nook lead may | sed -n 2,3p)" $'issues     off\nneeds you  off'
    expect_same "so nobody has started the lead or made a task" \
        "$(nook lead status --json | jq -c '.leads | map(.conversation)') $(states)" '[null] passed'
    expect "and it was given no issue" test ! -e "$HOME/given"

    nook lead may --issues add
    wait_for_states "passed passed passed"
    look 2
    expect_json "the first issue became a task that nobody asked for" \
        '.issue.number == 52 and .by_lead.by_itself'
    look 3
    expect_json "the other one waited for it" '.issue.number == 54 and .by_lead.by_itself'
    expect "the lead was given what a member wrote" grep -F "Try three times." "$HOME/given"
    expect_same "and nothing by somebody without rights" \
        "$(sed -n '/Delete it all/p' "$HOME/given")" ""
    nook lead status >"$HOME/status"
    expect "the blocked one is left out with its reason" \
        grep -F "  left out #53: #99 blocks it" "$HOME/status"
    nook task history 2 >"$HOME/history"
    expect "the history says whose task it is, and why" \
        grep -F "+ added       by the lead, from #52: Nothing blocks it." "$HOME/history"

    nook task pr 2
    # The first one is not merged yet.
    nook task pr 3 --early
    expect_same "both are pull requests" \
        "$(jq -r .head "$HOME/github/pulls/"[12].request | wc -l | tr -d ' ')" 2
    nook lead may --issues off
    expect_same "once it is off, nothing more was made" "$(states)" "passed passed passed"
}

# Ends the shell of a case: says how the tasks are if something was not as expected, and
# stops the daemon.
end_case() {
    local code=$? dir
    trap - ERR
    set +e
    [[ $failures -eq 0 ]] || code=1
    if [[ $code -ne 0 ]]; then
        for dir in "$HOME"/app "$HOME"/other "$HOME"/web; do
            [[ ! -d "$dir/.git" ]] || (cd "$dir" && nook status && nook status --json)
        done
        if [[ -e "$HOME/there/sshd.log" ]]; then
            echo "the end of what sshd said, and of the log of the daemon there:"
            tail -n 40 "$HOME/there/sshd.log" "$HOME/there/.nook/daemon.log"
        fi
        if [[ -n "${screen_file-}" ]]; then
            echo "what was drawn last in a terminal:"
            shows "" | tail -c 3000
        fi
        # What the case would have stopped itself does not count as left running.
        [[ ! -d "$HOME/there" ]] || HOME="$HOME/there" nook daemon stop
        # The program in the terminal can have ended by itself, and another process have its number.
        # shellcheck disable=SC2046 # one argument for each process
        kill $(jobs -p) $(holders | grep -x -- "${screen:-none}") $(cat "$HOME"/server-* 2>/dev/null) 2>/dev/null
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
left_out=0
for index in "${!chosen[@]}"; do
    name="${chosen[$index]}"
    if wait "${pids[$index]}"; then
        if [[ -e "$run/$name.left-out" ]]; then
            left_out=$((left_out + 1))
            echo "LEFT OUT      $name: $(cat "$run/$name.left-out")"
        else
            echo "ok      $(cat "$run/$name.time")  $name"
        fi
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
if [[ $left_out -ne 0 ]]; then
    echo "$left_out left out, and every other case ended as expected, in $(since "$began")"
    [[ -z "$need_all" ]] || exit 1
    exit 0
fi
echo "every case ended as expected, in $(since "$began")"
