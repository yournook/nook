#!/usr/bin/env bash
# Runs the workspace tests with a HOME that cannot be written, so a test that
# touches the real home directory fails. Extra arguments go to `cargo test`.
#
# With `--part <name>` first, it runs one of the parts that CI runs at the same time
# on macOS, and extra arguments go to the tests, for example `--list`. Each test is in
# exactly one part:
# - libraries: every crate but nook-cli, also a new one.
# - cli-slow: the tests of nook-cli that match one of the names in `slow`.
# - cli-rest: the tests of nook-cli that match none of them, also those in a new file.
set -euo pipefail

# Files of crates/nook-cli/tests that together take about half of the time of nook-cli.
slow=(judgment:: pull_request:: recheck:: retry:: subscribe:: transitions::)

if [ "${1:-}" = --part ]; then
    part="${2:-}"
    shift 2 || true
    case "$part" in
        libraries)
            set -- --workspace --exclude nook-platform-experiments --exclude nook-cli -- "$@"
            ;;
        cli-slow) set -- --package nook-cli -- "${slow[@]}" "$@" ;;
        cli-rest) set -- --package nook-cli -- "${slow[@]/#/--skip=}" "$@" ;;
        *)
            echo "There is no part \"$part\", only libraries, cli-slow and cli-rest" >&2
            exit 2
            ;;
    esac
else
    set -- --workspace "$@"
fi

export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"

unwritable_home="$(mktemp -d)"
trap 'chmod 755 "$unwritable_home"; rm -rf "$unwritable_home"' EXIT
chmod 555 "$unwritable_home"

HOME="$unwritable_home" cargo test --locked "$@"
