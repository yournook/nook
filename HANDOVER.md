# Handover: mutants that no test noticed (#704)

Issue #704 lists 109 mutants: 79 that no test noticed, and others for which the time was over. Each
one is now caught, or its code is gone, or it changes nothing that anybody can notice. The last kind
is listed below.

## Look at this first

1. `crates/nook-client/src/lib.rs`, `stop_daemon`: the decision is now `has_released`. It returns
   `found` where it returned `true` for another daemon. That is the same, because `found` is set
   before the second look.
2. `crates/nook-core/src/service/daemon.rs`, `remove_stale_socket`: if nobody can look at the path,
   the error now comes from the bind that follows, and not from the look.
3. `crates/nook-cli/src/session.rs`: what is drawn is now computed by `View::changes`, and `Display`
   only writes it. The code of it has moved and not changed.

## Code that is gone

- `print_help` had its own guard for a closed pipe. It prints like every other command now.
- `Adapter::start` had a default that no kind of agent used. Each kind has to say how it starts.
- `Task::about_other_commits` had no caller. All clients, also those in `gui/`, use the one of
  `TaskDetails`.
- `remove_stale_socket` had a guard for a missing file, which the simpler look does not need.
- `find_with` compared the folder with the home, which the depth of 1 says already.
- `groups_in` compared each group with those that it had. It collects them in a set now.
- Three loops that read again after a signal are one function, `terminal::read`.

## Code that moved so that a test can ask it

`is_to_draw` and `View` (session), `is_to_start_again` and `has_released` (client),
`remove_own_socket` (daemon), `until_one_waits` (room). `gate_log` takes the logs and not all details.

In `service/scheduler/follow` and `records/pull_request`, only tests changed.

## Mutants that nobody can notice

- `service/scheduler/clean.rs`, `keep_from_pushing`, `<` to `<=`: it compares two instants. They
  differ only if the clock says exactly the deadline, and then one more short pause follows.
- `nook-client/src/lib.rs`, `connect_within`, `>` to `>=`: a daemon answers with its version only if
  that is another one, so both are never the same there.

`groups_in`, `!=` to `==`, was never run, as the issue asks. From reading: the mutant would have found
only one group in each look. The comparison is gone. `scripts/mutants.py` still leaves `delete !` in
that function out, which is as dangerous as before.

## Mutants that the tests of today catch already

The time was over for these, and they fail a test that was there before:
`History::leave_branch` (3), `RecordedLeft::may_still_run`, `trim`, the message in `commit`, and
`Task::keep_before_resume`.

## What ran

In a container with Linux on x86-64. The tests ran as a normal user, because some fail as root.

- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings`: clean.
- nook-core, unit tests: 2,452 passed and 1 failed, `the_terminal_ui_gets_each_way_to_a_person`. A new
  case was missing in `tests/golden/ways.jsonl`. With the line added, it passes, and all 20 tests of
  that module do. The whole suite did not run again after that.
- nook-core, integration tests: 272 passed. 2 of `repository_config` failed only because the clone
  belongs to root and git refuses it for another user. They pass as root.
- nook-tui, unit tests, with the new line: 1,442 passed.
- nook-agent, nook-client, nook-protocol, and the other crates: all passed.
- nook-cli: 66 unit tests passed. Of the integration tests, 747 passed and 5 failed in the full run,
  and each of the 5 passed when it ran again:
  - 4 of `hook` (`nothing_happens_once_nook_is_gone` for three agents, and
    `opencode_blocks_an_operation_if_nook_never_answers`), as root had built the program and the tests
    ran as another user. They pass once the build belongs to that user.
  - `status::the_tasks_of_each_release_are_the_same_after_an_update`, once, on a busy machine. The
    task said that GitHub could not be reached. It passed in the full run before and three times
    alone. From reading, the daemon of the test can ask GitHub before the test reads the tasks. This
    branch does not change that code, but the test may need a fix of its own.
- The end-to-end cases (`e2e_script` with `--include-ignored`): 5 passed.
- `gui/` without `nook-app`: clippy is clean and all tests passed. That was before the last two commits,
  which change nothing that `gui/` builds.
- Each mutant with a new test was made by hand in a copy, one at a time in a file. Its test failed each
  time, and the change was taken back.

## What is missing

- `scripts/mutants.py` did not run to its end over these files. The mutants were made by hand instead.
- Nothing ran on macOS, and the app for the Mac was not built.
