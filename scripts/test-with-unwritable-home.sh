#!/usr/bin/env bash
# Runs the workspace tests with a HOME that cannot be written, so a test that
# touches the real home directory fails:
#
#     scripts/test-with-unwritable-home.sh [ARGUMENT ...]
#     scripts/test-with-unwritable-home.sh --doc [ARGUMENT ...]
#
# The first form needs https://nexte.st, and the arguments go to `cargo nextest run`.
# nextest does not run doctests, so the second form does that, with `cargo test`.
set -euo pipefail

export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"

unwritable_home="$(mktemp -d)"
trap 'chmod 755 "$unwritable_home"; rm -rf "$unwritable_home"' EXIT
chmod 555 "$unwritable_home"

if [ "${1:-}" = --doc ]; then
    HOME="$unwritable_home" cargo test --locked --workspace "$@"
    exit
fi

if ! HOME="$unwritable_home" cargo nextest --version > /dev/null; then
    workflow="$(dirname "$0")/../.github/workflows/ci.yml"
    version="$(sed -n 's/^  CARGO_NEXTEST_VERSION: //p' "$workflow")"
    echo "The tests run with cargo-nextest, and it did not start. To install it, run:" >&2
    echo "    cargo install cargo-nextest@$version --locked" >&2
    exit 1
fi

# - --config-file ignores a .config/nextest.toml, with which an agent could leave out
#   tests or repeat those that fail.
# - --no-fail-fast runs the other tests after one has failed, so that one run names all
#   that fail.
# - --failure-output prints what the failed tests said at the end, because Nook gives an
#   agent the end of the output.
HOME="$unwritable_home" cargo nextest run --config-file /dev/null \
    --no-fail-fast --failure-output final --locked --workspace "$@"
