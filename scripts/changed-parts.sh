#!/usr/bin/env bash
# Prints for .github/workflows/ci.yml whether what changed between the commit $1 and HEAD can affect
# the daemon, the CLI, and the terminal UI (`core`), and the graphical interface (`gui`).
# Without a commit, both.
set -euo pipefail
cd "$(dirname "$0")/.."

if [ -z "${1:-}" ]; then
    echo "core=true"
    echo "gui=true"
    exit 0
fi

core=false
gui=false
# It is a variable, so that a failure of Git ends the script.
changed="$(git diff --name-only --no-renames "$1" HEAD)"
while IFS= read -r file; do
    case "$file" in
    "") ;;
    gui/*) gui=true ;;
    # What the graphical interface is built from, and what decides how both are checked.
    crates/nook-protocol/* | crates/nook-client/* | crates/nook-agent/* | crates/nook-shell/* | \
        crates/nook-presets/* | crates/nook-words/* | Cargo.toml | rustfmt.toml | .github/* | scripts/*)
        core=true
        gui=true
        ;;
    *) core=true ;;
    esac
done <<<"$changed"
echo "core=$core"
echo "gui=$gui"
