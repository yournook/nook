#!/usr/bin/env bash
# Goes the way of somebody who has never used nook, with the files of a release:
#
#     scripts/try-release.sh DIRECTORY [NEWER]
#
# It installs nook from DIRECTORY, takes one task to its result, stops the daemon, and removes
# the program. With NEWER, a directory with the files of a later version, it also updates to that
# one and goes back, both while the task of before is still known.
#
# All of it happens in a home of its own, which is gone afterwards. The agent is a script, and
# there is no GitHub. Only bash, git, curl, and what every system has are needed.
set -euo pipefail

[ $# = 1 ] || [ $# = 2 ] || {
    echo "usage: scripts/try-release.sh DIRECTORY [NEWER]" >&2
    exit 64
}
files="$(cd "$1" && pwd -P)"
newer="${2:+$(cd "$2" && pwd -P)}"

# A short path, because the name of the socket of the daemon has a limit.
home="$(mktemp -d /tmp/nook-try.XXXXXX)"
home="$(cd "$home" && pwd -P)"
clean_up() {
    [ ! -x "$home/.local/bin/nook" ] || as_user nook daemon stop >/dev/null 2>&1 || true
    rm -rf "$home"
}
trap clean_up EXIT

# Nothing of this machine is there but its programs.
as_user() {
    env -i HOME="$home" PATH="$home/.local/bin:$PATH" SHELL=/bin/sh TERM=dumb LC_ALL=C "$@"
}
step() { echo "== $1"; }
fail() {
    echo "error: $1" >&2
    exit 1
}
# The version of the files in a directory.
version() { sed -n 's/^  version "\(.*\)"$/\1/p' "$1/nook.rb"; }
is_version() {
    [ "$(as_user nook --version)" = "nook $1" ] || fail "nook says $(as_user nook --version), not $1"
}
# Stops if the output does not have the text.
says() {
    grep -qF -- "$1" <<<"$2" || fail "this does not say \"$1\":
$2"
}

step "Install"
as_user NOOK_DOWNLOAD_URL="file://$files" sh "$files/install.sh"
is_version "$(version "$files")"

step "Set up a project"
as_user git config --global user.name "New User"
as_user git config --global user.email "new@example.com"
as_user git config --global init.defaultBranch main
project="$home/hello"
as_user git init -q "$project"
cd "$project"
echo "hello" >greeting.txt
cat >nook.toml <<'TOML'
[[agent]]
name = "script"
command = "sh"
args = ["-c", "echo 'hello world' > greeting.txt", "{prompt}"]

[[gate]]
name = "test"
command = "grep -q world greeting.txt"
TOML
as_user git add .
as_user git commit -qm "Begin"
as_user nook init

step "Run a task"
as_user nook run --wait "Greet the world"
says "hello world" "$(as_user nook task diff 1)"
[ "$(cat greeting.txt)" = hello ] || fail "the task changed the files of the user"

if [ -n "$newer" ]; then
    step "Update and go back"
    as_user NOOK_DOWNLOAD_URL="file://$newer" nook self update
    is_version "$(version "$newer")"
    says "Greet the world" "$(as_user nook status)"
    as_user nook self rollback
    is_version "$(version "$files")"
    says "Greet the world" "$(as_user nook status)"
fi

step "Take the change"
as_user git merge -q nook/1
[ "$(cat greeting.txt)" = "hello world" ] || fail "the merge did not bring the change"
as_user nook task clean 1
[ "$(as_user git worktree list | wc -l)" -eq 1 ] || fail "a worktree is left"

step "Remove nook"
as_user nook daemon stop
rm "$home/.local/bin/nook"
[ -z "$(as_user git status --porcelain)" ] || fail "something is left in the project"
echo "Left in the home: $(cd "$home" && ls -A | tr '\n' ' ')"
echo "Left in ~/.nook: $(cd "$home/.nook" && ls -A | tr '\n' ' ')"
echo "The release $(version "$files") works."
