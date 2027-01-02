#!/usr/bin/env bash
# Prints the database of a nook as SQL, with tasks in every state, see the
# README in crates/nook-cli/tests/fixtures/releases:
#
#     scripts/release-database.sh PROGRAM >60.sql
#
# Needs git, jq, and sqlite3. The agents are scripts, and GitHub is the one of the tests, so nothing
# leaves the machine. It works in /tmp/nook-release, which must not exist, because the paths and the
# names in the database would be those of the person who runs it otherwise.
set -Eeuo pipefail

root="$(cd "$(dirname "$0")/.." && pwd -P)"
program="$(cd "$(dirname "$1")" && pwd -P)/$(basename "$1")"
for name in $(compgen -e); do
    case "$name" in GIT_* | NOOK_*) unset "$name" ;; esac
done
unset XDG_CONFIG_HOME
mkdir /tmp/nook-release
HOME="$(cd /tmp/nook-release && pwd -P)"
export HOME SHELL=/bin/sh GIT_CONFIG_NOSYSTEM=1 NOOK_ROOM_FILE=/dev/null NOOK_NO_UPDATE_CHECK=1
export NOOK_STOP_WITH_PID=$$
trap 'nook daemon stop >&2 || true; rm -rf "$HOME"' EXIT

nook() { "$program" "$@"; }

# wait_for <task> <condition of jq>
wait_for() {
    local _
    for _ in $(seq 600); do
        if nook status "$1" --json | jq -e ".task | $2" >/dev/null; then return; fi
        sleep 0.05
    done
    echo "task $1 never was: $2" >&2
    nook status "$1" >&2
    return 1
}

# run <state> <arguments of nook run>: waits until the new task is in the state.
tasks=0
run() {
    local state="$1"
    shift
    nook run "$@" >&2
    tasks=$((tasks + 1))
    wait_for "$tasks" ".state == \"$state\""
}

mkdir "$HOME/bin" "$HOME/app"
# What a step does is in the prompt of the task.
cat >"$HOME/step.sh" <<'EOF'
prompt="$(cat "$HOME/prompt-${PWD##*/}" 2>/dev/null || :)"
case "$prompt" in
*"hold $1"*) while [ -e "$HOME" ]; do sleep 0.2; done ;;
*"fail $1"*) echo "the $1 found a problem"; exit 1 ;;
esac
EOF
cat >"$HOME/agent.sh" <<'EOF'
set -eu
. "$HOME/step.sh" agent
echo "$1" >>"work-${PWD##*/}"
EOF
printf 'PATH=%q:$PATH\n' "$HOME/bin" >"$HOME/.profile"

cd "$HOME/app"
cat >nook.toml <<'EOF'
max_parallel = 20

[pull_request]
auto = false

[worktree]
setup = '. "$HOME/step.sh" setup'

[[agent]]
name = "simple"
command = "sh"
args = ["-c", '. "$HOME/agent.sh"', "agent", "{prompt}"]

[[gate]]
name = "test"
command = '. "$HOME/step.sh" test'

[[gate]]
name = "look"
command = '. "$HOME/step.sh" look'
on_fail = "review"
EOF
git init --quiet --initial-branch main
git config user.name "Dev"
git config user.email "dev@example.com"
git add --all
git commit --quiet --message "Begin"
nook init app </dev/null >&2

github="$HOME/github"
mkdir -p "$github"/{pulls,issues,opened,logs,labeled}
sed -e "s|{dir}|$github|g" -e 's/{wait_while_[a-z_]*}/:/' \
    "$root/crates/nook-test-support/src/gh.sh" >"$HOME/bin/gh"
printf '#!/bin/sh\nexec "${2%%%% *}" %q\n' "$github/app.git" >"$HOME/bin/ssh"
chmod +x "$HOME/bin/gh" "$HOME/bin/ssh"
printf 'export GIT_SSH_COMMAND=%q GIT_SSH_VARIANT=simple\n' "$HOME/bin/ssh" >>"$HOME/.profile"
git clone --quiet --bare . "$github/app.git"
git remote add origin git@github.com:yournook/app.git
git update-ref refs/remotes/origin/main main
jq -n '{ mergeCommitAllowed: true, squashMergeAllowed: true, rebaseMergeAllowed: true,
    viewerDefaultMergeMethod: "MERGE" }' >"$github/merge-methods"
jq -n -c '{
    number: 7, html_url: "https://github.com/yournook/app/issues/7",
    title: "Write the guide", body: "It has no text.", labels: [], state: "open",
}' >"$github/issues/issue-7.json"
nook daemon stop >&2
NOOK_FOLLOW_EVERY_MS=50 nook daemon start >&2

# ahead <number> <text>: what the steps of the task with this number do.
ahead() { echo "$2" >"$HOME/prompt-nook-$1"; }

run passed "Fix the login"
nook task pr 1 >&2
checks="$github/pulls/1.checks-$(git -C "$github/app.git" rev-parse nook/1)"
jq -n -c '{ state: "SUCCESS", contexts: {
    pageInfo: { hasNextPage: false, hasPreviousPage: false },
    nodes: [{
        __typename: "CheckRun", name: "test", status: "COMPLETED", conclusion: "SUCCESS",
        databaseId: 1, detailsUrl: "https://github.com/yournook/app/actions/runs/1/job/1",
        checkSuite: { status: "COMPLETED", app: { slug: "github-actions" },
            workflowRun: { event: "push", workflow: { name: "CI" } } },
    }],
} }' >"$checks.part"
mv "$checks.part" "$checks"
wait_for 1 '.pull_request_status | .rules == "met" and .mergeability.state == "clean"
    and (.checks | map(.outcome)) == ["passed"]'
nook task merge 1 --pr 1 >&2
wait_for 1 '.state == "merged"'

run passed "Keep \"remember me\"
on two lines"
nook task pr 2 >&2
wait_for 2 '.pull_request_status.mergeability.state == "clean"'

ahead 3 "fail agent"
run error --title "Explain the login" "Explain it"
ahead 3 "nothing"
nook task retry 3 --prompt "Also say who may log in" >&2
wait_for 3 '.runs == 2 and .state == "passed"'

ahead 4 "fail test"
run failed "Show the name"
ahead 5 "fail agent"
run error "Show the picture"
ahead 6 "fail look"
run needs_review "Change the color"
ahead 7 "fail look"
run needs_review "Change the font"
nook task approve 7 --reason "it is easier to read" >&2
ahead 8 "fail look"
run needs_review "Change the logo"
nook task reject 8 --reason "the old one stays" >&2
run passed "Try a faster search"
nook task clean 9 >&2
run passed "Try a faster list"
nook task drop 10 >&2
run passed --issue 7

run waiting --after 3 --after 4 --priority low "Write the tests"
ahead 13 "hold setup"
run preparing "Sort the list"
ahead 14 "hold agent"
run running --scope "src/**" "Search in the list"
ahead 15 "hold test"
run verifying --after 3 "Count the list"
run queued --scope "src/list.txt" "Print the list"
nook task change 16 --priority urgent >&2

database="$(ls "$HOME"/.nook/projects/*/nook.db)"
boot="$(sqlite3 "$database" "SELECT json_extract(data, '$.boot_id') FROM events
    WHERE kind = 'process_group_started' LIMIT 1")"
echo "-- Written by $(nook --version), see README.md. The home directory is {home}."
echo "PRAGMA user_version = $(sqlite3 "$database" "PRAGMA user_version");"
sqlite3 "$database" .dump | sed -e "s|$HOME|{home}|g" -e "s|$boot|another-boot|g"
