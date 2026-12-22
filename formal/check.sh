#!/usr/bin/env bash
# Checks the proofs, that they rest on no `sorry` and no axiom of our own, and that
# table.txt is what Lean writes. Needs Lean, see docs/task-model.md.
set -euo pipefail
cd "$(dirname "$0")"

lake build --wfail
lake env lean --run Audit.lean
if ! lake env lean --run WriteTable.lean | diff -u table.txt -; then
    echo "formal/table.txt is old. In formal/, run: lake env lean --run WriteTable.lean > table.txt" >&2
    exit 1
fi
echo "table.txt is what Lean writes"
