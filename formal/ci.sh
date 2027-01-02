#!/usr/bin/env bash
# Installs Lean and runs check.sh, but only if the Lean files or the table in Rust differ
# between the commit $1 and HEAD. For the job "Lean" of .github/workflows/ci.yml, on Linux.
set -euo pipefail
cd "$(dirname "$0")/.."

# The model in formal/tla/ has a job of its own. It also fails if there is no such commit, for
# example after a force push. Then the proofs are checked too.
if git diff --quiet "$1" HEAD -- formal ':!formal/tla' crates/nook-protocol/src/transition.rs; then
    echo "Neither the proofs in formal/ nor the table in Rust changed, so there is nothing to check"
    exit 0
fi

elan="$(mktemp -d)"
curl -sSfL "https://github.com/leanprover/elan/releases/download/v4.1.2/elan-x86_64-unknown-linux-gnu.tar.gz" |
    tar -xz -C "$elan"
# The first `lake` installs the version in formal/lean-toolchain.
"$elan/elan-init" -y --no-modify-path --default-toolchain none
export PATH="${ELAN_HOME:-$HOME/.elan}/bin:$PATH"

bash formal/check.sh
