#!/usr/bin/env bash
# Opens an issue about a nightly run of .github/workflows/ci.yml in which a job failed, or adds a
# comment to the one that is open:
#
#     scripts/nightly-failure.sh RUN
#
# Needs `gh` with GH_TOKEN, and GITHUB_REPOSITORY, GITHUB_SERVER_URL and GITHUB_SHA as in a job.
#
# It writes only names of jobs, steps, and tests, and no other text of a log, because an agent may
# read the issue as its prompt. A job without a failed step got no runner or was stopped, which
# says nothing about the code.
set -euo pipefail

if [ $# -ne 1 ]; then
    echo "usage: scripts/nightly-failure.sh RUN" >&2
    exit 64
fi
api="repos/$GITHUB_REPOSITORY"
title="The nightly run of CI failed"

jobs="$(gh api --paginate "$api/actions/runs/$1/jobs?per_page=100" --jq '.jobs[]
    | select(.conclusion == "failure")
    | [.steps[] | select(.conclusion == "failure").name] as $steps
    | select($steps != [])
    | "\(.id)\t\(.name): \($steps | join(", "))"')"
if [ -z "$jobs" ]; then
    echo "No job failed because of the code."
    exit
fi

# The names of the tests that nextest and e2e.sh say failed.
failed_tests() {
    sed -E $'s/\x1b\\[[0-9;]*m//g; s/^[0-9TZ:.-]+ +//' | sed -nE \
        -e 's/^ *(FAIL|TIMEOUT|ABORT|SIG[A-Z]+) +\[[^]]*\] +(\([^)]*\) +)?([A-Za-z0-9_:-]+ [A-Za-z0-9_:]+)$/\3/p' \
        -e 's/^FAILED +[0-9.]+s +([a-z0-9-]+)$/e2e.sh \1/p' | sort -u
}

# A log has colors. Newer versions of `gh` print them only with this option, and older ones do not
# know it. Without a log, the issue still names the job.
log() {
    gh api --allow-escape-sequences "$api/actions/jobs/$1/logs" </dev/null ||
        gh api "$api/actions/jobs/$1/logs" </dev/null || true
}

body="$(
    echo "The run $GITHUB_SERVER_URL/$GITHUB_REPOSITORY/actions/runs/$1 of \`$GITHUB_SHA\` failed."
    while IFS=$'\t' read -r id job; do
        printf '\n- %s\n' "$job"
        log "$id" | failed_tests | sed 's/.*/  - `&`/'
    done <<< "$jobs"
)"

open="$(gh api "$api/issues?state=open&labels=ci&creator=github-actions%5Bbot%5D&per_page=100" \
    --jq "[.[] | select(.title == \"$title\").number][0] // empty")"
if [ -n "$open" ]; then
    gh issue comment "$open" --repo "$GITHUB_REPOSITORY" --body "$body"
else
    gh issue create --repo "$GITHUB_REPOSITORY" --title "$title" --label ci --label nook --body "$body"
fi
