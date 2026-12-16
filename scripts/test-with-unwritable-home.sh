#!/usr/bin/env bash
# Runs the workspace tests with a HOME that cannot be written, so a test that
# touches the real home directory fails. Extra arguments go to `cargo test`.
set -euo pipefail

export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"

unwritable_home="$(mktemp -d)"
trap 'chmod 755 "$unwritable_home"; rm -rf "$unwritable_home"' EXIT
chmod 555 "$unwritable_home"

HOME="$unwritable_home" cargo test --workspace --locked "$@"
