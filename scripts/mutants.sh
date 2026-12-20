#!/usr/bin/env bash
# Checks with cargo-mutants that the tests notice wrong code in the lines that
# the diff $NOOK_DIFF changes. Writes its results to $NOOK_CHECK_DIR. Extra
# arguments go to `cargo mutants`.
#
# Needs https://mutants.rs and https://nexte.st.
set -euo pipefail

# The order in which the tests start. It does not change which tests run: all of
# them run if none fails. First the tests that the diff adds, then the unit tests
# and the other tests in the files that it changes, because they are the most
# likely to catch a mutant. Then the slowest tests, because a run that starts them
# last waits for them alone.
added="$(sed -nE 's/^\+[[:space:]]*(async )?fn ([A-Za-z0-9_]+)\(.*/\2/p' "$NOOK_DIFF" | sort -u | paste -sd '|' -)"
changed="$(sed -nE 's#^\+\+\+ b/crates/[^/]+/(src|tests)/([A-Za-z0-9_/]+)\.rs$#\2#p' "$NOOK_DIFF" |
    sed 's#/mod$##; s#/#::#g' | sort -u | paste -sd '|' -)"
slow='thirty_two_threads_create_and_clean_worktrees_without_a_failure|no_sequence_of_actions_and_outcomes_passes_a_task_in_another_way'
config="$NOOK_CHECK_DIR/nextest.toml"
cat > "$config" <<EOF
[[profile.default.overrides]]
filter = 'test(/(^|::)($added)\$/)'
priority = 100

[[profile.default.overrides]]
filter = 'not kind(test) and test(/^($changed)::/)'
priority = 75

[[profile.default.overrides]]
filter = 'test(/^($changed)::/)'
priority = 50

[[profile.default.overrides]]
filter = 'test(/::($slow)\$/)'
priority = 25
EOF

# Nothing reads debug info here, and linking is faster without it.
export CARGO_PROFILE_DEV_DEBUG=0

# - --no-config ignores a .cargo/mutants.toml, with which an agent could leave
#   out its own code, and --config-file ignores a .config/nextest.toml, which
#   decides which tests run and when they fail.
# - --max-fail stops every test at the first failure, which is enough to catch a
#   mutant.
# - --minimum-test-timeout leaves time for the tests that fail only after they
#   waited for 60 s.
# - --test-package adds the tests of the other packages, because tests in
#   nook-cli cover much of nook-core.
exec cargo mutants --no-config --jobs 2 \
    --test-tool nextest --cargo-arg=--config-file="$config" \
    --cargo-test-arg=--max-fail=1:immediate --minimum-test-timeout 120 \
    --test-package nook-cli,nook-client,nook-core,nook-tui \
    --in-diff "$NOOK_DIFF" --output "$NOOK_CHECK_DIR" "$@"
