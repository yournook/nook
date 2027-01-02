#!/usr/bin/env bash
# Goes the way of somebody who has never used nook, with the files of a release:
#
#     scripts/try-release.sh DIRECTORY [NEWER]
#
# It installs nook from DIRECTORY, takes one task to its result, stops the daemon, and removes
# the program. With NEWER, a directory with the files of a later version, it also updates to that
# one and goes back, and looks each time whether the task is still known. Both versions need the
# same version of the database, and the one in Cargo.toml has to be higher in NEWER. On macOS,
# the app takes part in this, which is never opened.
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
    local code=$?
    # Only the nook of this trial, and never another one that is in the PATH.
    if [ -x "$home/.local/bin/nook" ]; then
        # After an update, the next daemon starts a moment later. This waits for it, so that it
        # is stopped too.
        as_user nook status 1 >"$home/status" 2>&1 || true
        as_user nook daemon stop >/dev/null 2>&1 || echo "a daemon may still run for $home" >&2
    fi
    if [ "$code" != 0 ]; then
        echo "error: the trial ended with $code. What nook says about the task, and the end of each log:" >&2
        cat "$home/status" >&2 || true
        find "$home/.nook" \( -name '*.stdout' -o -name '*.stderr' -o -name daemon.log \) \
            -size +0 -exec tail -n 30 {} + >&2 || true
    fi
    rm -rf "$home"
}
# Without them, the code in `clean_up` is 0 in the bash of macOS after a signal.
trap 'exit 130' INT
trap 'exit 143' TERM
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
    # The tests of this script have no release, and the workflow refuses a build that is none.
    case "$(as_user nook --version)" in
        "nook $1" | "nook $1 (build for developers"*) ;;
        *) fail "nook says $(as_user nook --version), not $1" ;;
    esac
}
# Stops if the output does not have the text.
says() {
    grep -qF -- "$1" <<<"$2" || fail "this does not say \"$1\":
$2"
}

app="$home/Applications/nook.app"
# The tests of this script have no release, which would not replace itself.
nook_self() { as_user NOOK_TEST_REPLACES_BUILD="$home/.local/bin/nook" "$@"; }
update() { nook_self NOOK_DOWNLOAD_URL="file://$1" nook self update "${@:2}"; }
app_is_version() {
    [ "$(as_user "$app/Contents/MacOS/nook" --version)" = "nook $1" ] || fail "the app is not $1"
}

# A task finds its programs through the login shell, as for every user. Without this, it can get
# the Git of the Xcode tools, which is too old in some versions.
echo "PATH=\"$(dirname "$(command -v git)"):\$PATH\"" >"$home/.profile"

step "Install"
as_user NOOK_DOWNLOAD_URL="file://$files" sh "$files/install.sh"
is_version "$(version "$files")"

if [ "$(uname -s)" = Darwin ]; then
    step "Unpack the app"
    mkdir "$home/Applications"
    tar -xzf "$files/nook-app-aarch64-apple-darwin.tar.gz" -C "$home/Applications"
    app_is_version "$(version "$files")"
    output="$(update "$files" --app "$app")"
    says "and the app are up to date" "$output"
fi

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
output="$(as_user nook task diff 1)"
says "hello world" "$output"
[ "$(cat greeting.txt)" = hello ] || fail "the task changed the files of the user"

if [ -n "$newer" ]; then
    step "Update and go back"
    update "$newer"
    is_version "$(version "$newer")"
    output="$(as_user nook status 1)"
    says "Greet the world" "$output"
    as_user nook self rollback
    is_version "$(version "$files")"
    output="$(as_user nook status 1)"
    says "Greet the world" "$output"
fi

if [ -n "$newer" ] && [ "$(uname -s)" = Darwin ]; then
    step "Update the app too and go back"
    update "$newer" --app "$app"
    is_version "$(version "$newer")"
    app_is_version "$(version "$newer")"
    as_user nook self rollback
    is_version "$(version "$files")"
    nook_self nook self rollback --app "$app"
    app_is_version "$(version "$files")"
fi

step "Take the change"
as_user git merge -q nook/1
[ "$(cat greeting.txt)" = "hello world" ] || fail "the merge did not bring the change"
as_user nook task clean 1
[ "$(as_user git worktree list | wc -l)" -eq 1 ] || fail "a worktree is left"

step "Remove nook"
as_user nook daemon stop
rm "$home/.local/bin/nook"
output="$(as_user git status --porcelain)"
[ -z "$output" ] || fail "something is left in the project"
echo "Left in the home: $(cd "$home" && ls -A | tr '\n' ' ')"
echo "Left in ~/.nook: $(cd "$home/.nook" && ls -A | tr '\n' ' ')"
echo "The release $(version "$files") works."
