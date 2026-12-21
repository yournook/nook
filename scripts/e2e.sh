#!/usr/bin/env bash
# Runs four real tasks with Claude Code on a fresh clone of this repository: one
# that must end Passed, one that must end Failed, and two that must end in Needs
# review, because of a protected file and of a gate with `on_fail = "review"`. It
# approves the first of those two, which must make it Passed, and rejects the
# other, which must make it Failed. Exits with 0 only if every case ends as
# expected.
#
# Needs cargo, cargo-mutants, cargo-nextest, jq, and Claude Code with a login in your home
# directory, and uses that account. It tests the commit that is checked out, not
# uncommitted changes. Nook runs with a temporary HOME, so it does not use
# ~/.nook. Only the agent gets the real HOME, because Claude Code finds its login
# there.
#
# If a case ends in another way, the temporary directory with the logs is kept.
set -euo pipefail

for tool in cargo cargo-mutants cargo-nextest claude git jq rustc; do
    command -v "$tool" >/dev/null || { echo "error: $tool is not installed" >&2; exit 1; }
done

repo="$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
claude="$(command -v claude)"
real_home="$HOME"
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
# The toolchain itself, because the shims of rustup and mise depend on HOME.
toolchain="$(cd "$repo" && rustc --print sysroot)/bin"
export PATH="$toolchain:$PATH"

tmp="$(mktemp -d)"
clone="$tmp/nook"
nook="$tmp/bin/nook"
export HOME="$tmp/home"
export SHELL=/bin/sh
# Shared by the build and the tasks, so the dependencies are compiled once.
export CARGO_TARGET_DIR="$tmp/target"
mkdir -p "$HOME/bin" "$tmp/bin"

cleanup() {
    local code=$?
    if [[ -x "$nook" ]]; then
        "$nook" daemon stop || code=1
    fi
    if [[ $code -eq 0 ]]; then
        rm -rf "$tmp"
    else
        echo "kept $tmp" >&2
    fi
    exit "$code"
}
trap cleanup EXIT

cat >"$HOME/bin/claude" <<EOF
#!/usr/bin/env bash
HOME=$(printf %q "$real_home") exec $(printf %q "$claude") "\$@"
EOF
chmod +x "$HOME/bin/claude"

# The daemon takes the environment of agents and checks from the login shell.
cat >"$HOME/.profile" <<EOF
export PATH=$(printf %q "$HOME/bin:$PATH")
export CARGO_HOME=$(printf %q "$CARGO_HOME")
export CARGO_TARGET_DIR=$(printf %q "$CARGO_TARGET_DIR")
EOF

git clone --quiet "$repo" "$clone"
cd "$clone"
# Without the remote, nothing in the clone leads back to the original.
git remote remove origin
git checkout --quiet -B main
git config user.name "Nook E2E"
git config user.email "e2e@example.invalid"
tested="$(git rev-parse HEAD)"
echo "testing $(git log -1 --format='%h %s')"

cargo build --quiet --locked --package nook-cli
# A copy, because the builds of the tasks replace the binary in the target directory.
cp "$CARGO_TARGET_DIR/debug/nook" "$nook"
"$nook" init nook

prompt='In crates/nook-cli/src/run.rs, add a one-line doc comment to the function
`exit_code`, or reword the one it has. Change nothing else, and leave no note.'
failures=0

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

# run_task <id> <exit code>: runs the next task, which gets this ID, to its end
# and puts its status in $json.
run_task() {
    local code=0
    "$nook" run --wait "$prompt" || code=$?
    json="$("$nook" status "$1" --json)"
    echo "$json"
    expect "nook run --wait exited with $2" test "$code" -eq "$2"
}

# configure <message>: commits the nook.toml of the tested commit with the settings
# on stdin in place of its gates. So nothing that an earlier case committed is
# left, and no gate judges what Claude Code wrote.
configure() {
    {
        git show "$tested:nook.toml" | awk '/^\[/ { gate = /^\[\[gate\]\]/ } !gate'
        cat
    } >nook.toml
    git commit --quiet --message "$1" nook.toml
}

echo "== passing case"
run_task 1 0
expect "the task passed" jq -e '.task.state == "passed"' <<<"$json"
expect "the changes are in a new commit" \
    jq -e '.task.commit != .task.diff.base_commit and .task.diff.files != []' <<<"$json"
expect "the commit is the head of the task branch" \
    test "$(jq -r .task.commit <<<"$json")" = "$(git rev-parse refs/heads/nook/1)"
for check in test clippy; do
    expect "the check \"$check\" passed" jq -e --arg name "$check" \
        'any(.task.checks[]; .name == $name and .outcome == "passed" and .exit_code == 0)' <<<"$json"
done

echo "== failing case"
cat >>nook.toml <<'EOF'

[[gate]]
name = "always-fails"
command = "cargo test --test does_not_exist"
EOF
git commit --quiet --message "Add a check that always fails" nook.toml
run_task 2 4
expect "the task failed" jq -e '.task.state == "failed"' <<<"$json"
expect "the check \"always-fails\" failed" \
    jq -e 'any(.task.checks[]; .name == "always-fails" and .outcome == "failed")' <<<"$json"
status="$("$nook" status)"
echo "$status"
expect "nook status names the check" grep -E '^2 +failed .*"always-fails"' <<<"$status"

echo "== protected file case"
configure "Protect the file that the prompt asks to change" <<'EOF'

[[gate]]
name = "always-passes"
command = "true"

[[protect]]
paths = ["crates/nook-cli/src/run.rs"]
reason = "A person looks at every change"
EOF
run_task 3 6
expect "the task needs review" jq -e '.task.state == "needs_review"' <<<"$json"
expect "the protected file is a signal" jq -e \
    'any(.task.signals[]; .kind == "protected_file_changed"
        and .subject.path == "crates/nook-cli/src/run.rs")' <<<"$json"
expect "nook task approve exited with 0" "$nook" task approve 3
json="$("$nook" status 3 --json)"
expect "the approved task passed" \
    jq -e '.task.state == "passed" and .task.decision.verdict == "approved"' <<<"$json"

echo "== review gate case"
configure "Add a check that always fails and asks for a review" <<'EOF'

[[gate]]
name = "always-needs-review"
command = "false"
on_fail = "review"
EOF
run_task 4 6
expect "the task needs review" jq -e '.task.state == "needs_review"' <<<"$json"
expect "the check \"always-needs-review\" is a signal" jq -e \
    'any(.task.signals[]; .kind == "gate_not_passed"
        and .subject.name == "always-needs-review")' <<<"$json"
expect "nook task reject exited with 0" \
    "$nook" task reject 4 --reason "rejected by the end-to-end check"
json="$("$nook" status 4 --json)"
expect "the rejected task failed" \
    jq -e '.task.state == "failed" and .task.decision.verdict == "rejected"' <<<"$json"

if [[ $failures -ne 0 ]]; then
    echo "$failures expectations were not met"
    exit 1
fi
echo "all four cases ended as expected"
