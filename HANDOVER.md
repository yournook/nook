# Handover for #690: tell an agent that its time is nearly over

**One commit is not in main yet: b2ddf6d8.** #747 merged this work from an earlier state of the branch.
What is missing there is only a test: `work_stays_unfinished_if_the_agent_that_was_told_fails` in main
passes also without the correction of finding 1, because the agent of the retry is told as well. The code
of nook is the same in main and here, and the test next to the code (`history/tests.rs`) did notice it.
The commits in this file are those of this branch, not those that #747 brought to main.

## What changed

- **An agent with a kind hears that its time is nearly over**, once in each run, together with the
  result of an operation: at what time the run ends, what state the worktree should be in, and that
  it should end. Claude Code, Codex, and OpenCode 2 can all be told. If the agent ends by itself,
  the gates run as usual.
- **Work of an agent that was told counts as unfinished until an agent says that all is done,** with
  the line `<nook-done/>` at the end of its last message, however its run ended. If the gates pass
  without that line, nook goes on in the same conversation if `[retry]` has `timeout`, a retry is left,
  and nothing waits for a person. Otherwise, the task needs review with the signal `work_unfinished`,
  which says why and points to the last message.
- **The reason of a run that its limit ended names the last three operations**, the latest first:
  `the agent timed out after 3600s; what it did last, the latest first: command "cargo test" (no end
  reported), edit "src/a.rs", command "make" (failed)`. Because it is in the reason, it is in the
  details, in `nook status`, in `reason` and `needs_you.causes[].detail` of the JSON, in the history,
  and in what the next agent of the task is told. It is translated into ja, es, fr, and de.
- **Protocol, additive only:** `can_be_told` in the message of an agent, `news` in
  `operation_answered`, the events `end_announced` and `done_said`, the signal `work_unfinished`, and
  the trigger `work_unfinished` from Verifying to Error, also in `formal/`. A missing `answer` is still
  an error, and blocks the operation.
- **Documents:** `docs/agent-behavior.md` (who can be told, with what, and how it was tried),
  `docs/terminal-ui/agents.md` ("The time limit"), `docs/terminal-ui/notes.md` ("When everything is
  done"), `docs/task-model.md`, `docs/security-model.md`, `docs/resume.md`, `docs/how-nook-decides.md`,
  and `docs/status-json/`.

## The seven findings of the second review

`REVIEW.md` is on `claude/nook-review-06qhls`. I took each
correction out, all in one build, and saw every test in this table fail for its reason.

| Finding | Corrected | Commit | The test |
| --- | --- | --- | --- |
| 1. Unfinished work passes if the run did not end with success | `change_state` in `history.rs` sets `unfinished` at every change out of Running. An agent that only solves a conflict changes nothing, as before | 55f12a48 | `work_is_unfinished_from_the_end_of_an_agent_that_was_told_until_one_says_that_it_is_done` (the case after a limit expects the opposite now), and `work_stays_unfinished_if_the_agent_that_was_told_fails` with a daemon and a fake Claude Code (corrected in b2ddf6d8: it had passed without the correction) |
| 2. A locked database refuses allowed operations | The record waits for at most 0.5 s (`PATIENCE`), also while it opens the database. After a failure, nook tries again 30 s later (`PAUSE`) | 16380a49 | `a_locked_database_holds_up_one_operation_for_a_moment_and_refuses_none`, `an_agent_that_could_not_be_told_hears_it_half_a_minute_later` |
| 3. nook retries although a person is needed | `unfinished_and_retried` also asks for unread notes and for gates with `on_fail = "review"` that did not pass | 28568c0e | `nook_does_not_go_on_with_unfinished_work_if_something_waits_for_a_person` |
| 4. An Error that nothing retries | `Task::would_be_retried`, next to `planned_start`, asks the task and its retries. `AutoRetries::would_follow` is no longer public | 4035759b | `a_task_would_be_retried_only_if_that_is_planned_once_it_has_stopped`, `nook_does_not_go_on_with_unfinished_work_once_the_pull_request_was_closed` |
| 5. Something follows the list of operations | `StateChanged::add_to_reason` puts it before the list. The recovery and a stop by the user use it | 7f4ac256 | `what_nook_adds_to_a_reason_comes_before_what_the_agent_did_last`, `what_an_agent_did_last_stays_at_the_end_of_the_reason`, `what_an_agent_did_before_its_time_was_over_stays_as_it_is` (the translation) |
| 6. OpenCode may never hear it | `docs/terminal-ui/agents.md` ("The time limit") and `docs/agent-behavior.md` say so | a528cb7c | None: only documents |
| 7. An untrue sentence for an agent that solves a conflict | "Without that line, nook takes the work as unfinished." is left out for it | ce078bd2 | `an_agent_that_only_solves_a_conflict_does_not_hear_that_its_work_can_count_as_unfinished`, `an_agent_that_is_asked_to_solve_a_conflict_is_told_about_its_end_in_words_that_are_so` |

**Decided for these corrections:**

- **The other automatic retries do not have the rule of finding 3, and I did not give it to them.** After
  a failed gate or a failed agent, nook retries although there is an unread note. It did so before #690,
  and `docs/terminal-ui/notes.md` says that the note stays over the next run. A gate that asks for a review
  does not run at all if another one failed. To hold those retries back too would change what users have
  today, and nobody asked for that here. So the two conditions are in one place,
  `unfinished_and_retried`. What holds for every automatic retry (a changed Git setting, commits of a
  person, a closed pull request) is in one place too, next to `planned_start`.
- **An agent that says that all is done counts as done also if its run then fails.** It said it, and
  the failure is handled as always.
- **Half a second and 30 seconds:** `nook hook` gives up after 5 s, and the shortest time in which an
  agent is told is half of its limit. In a run with a limit below a minute, there is no second try. The agent
  then ends at its limit without having been told, as before #690.
- **An end that the database could not note is not told,** as before. The opposite would let the
  work pass.
- **The agent that solves a conflict is still asked for the line `<nook-done/>`.** Only the sentence that
  is not so is gone, as decided. The line has no effect there.
- **The translation of the list is one text of its own now,** because something can stand between it
  and the time limit. nook translates the sentences of a reason one after the other, and the last one can
  have a `; ` in a command.
- **No state and no trigger changed,** so `formal/` is as the author left it.

## The six findings of the first review

Each correction has a test that fails without it. The author took each correction out, some of them in
the same build, and saw its test fail for that reason. The tests for every kind in `nook-cli` were not
tried that way.

| Finding | Corrected | The test |
| --- | --- | --- |
| 1. Unfinished work passes | nook records that the agent was told, before it is told, and looks only for the line `<nook-done/>` | `an_agent_that_was_told_and_does_not_say_that_all_is_done_needs_a_look` (every kind), `an_agent_that_ends_when_it_is_told_may_not_be_done` (the retry), `a_task_that_would_be_passed_again_is_verified_if_its_work_may_be_unfinished`, and those next to the code |
| 2. Wrong minutes | The sentence names the time of day. Only Claude Code, which reads it at once, also hears the minutes | `the_time_that_an_agent_hears_is_that_of_the_end_of_its_limit`, and `an_agent_whose_time_is_nearly_over_is_told_so_once_and_ends_by_itself` (every kind) |
| 3. No warning for the next agent | The next agent reads that these are the words of the last one, and no instruction of the user | `what_an_agent_did_last_is_marked_as_no_instruction_of_the_user` |
| 4. Garbled letters, and no real limit | Only quotes, backslashes, control characters, and what nobody sees are escaped. The limit counts what is shown | `what_an_agent_says_stays_in_its_quotes_on_one_short_line` |
| 5. A first command that hangs | The adapter says whether its kind reports ends (`Hook::tells_ends`) | `the_last_three_operations_are_named_with_how_they_ended` |
| 6. "No gate runs" | The document names the exception, and the list of operations is always the end of the reason | `what_the_agent_did_last_comes_after_all_that_nook_says_about_its_end` |

**Two more things were wrong in the branch that the author took over:**

- Its last commit had lost one condition (`is_unfinished` in `run/agent.rs`), although the comment
  above still described it. So a task that had Passed, and whose agent ran out of time and changed
  nothing, was Passed again at once. It is back, and now has a test.
- The sentence asked the agent for a note about what is missing. A note stays until a person decides,
  so the task needed review even after a retry had finished the work. The sentence now asks for that in
  the last message, without a note. The signal has that message in `look_at`.

## What I decided, and why

- **When:** in the last sixth of the limit, at least 1 and at most 15 minutes, and never more than
  half of the limit. With the default of 1 hour, that is 10 minutes. What an agent has to do at its
  end doesn't grow with a longer limit.
- **Claude Code hears it from `PostToolUse` and `PostToolUseFailure`**, not from `PreToolUse`. The
  model reads either only next to the result, and a hook after the operation cannot block anything.
- **Unfinished work stays so** over later runs, until an agent says that all is done, or a person
  approves or rejects. After a recheck or a conversation, nook does not go on by itself: a person is
  there. An agent that only solves a conflict is not asked, and what it says changes nothing.
- **If nook cannot record that the agent is told, it does not tell it.** Otherwise the work would pass
  as if nobody had asked the agent to end.
- **Codex hears it from `PreToolUse`**, the hook that nook has already. Another hook would have to
  be trusted by every user again.
- **OpenCode** asks nook before an operation, and the plugin adds the text to the result.
- **The sentence says what is so and why, and asks.** The documentation of Claude Code says that
  text that reads like an order from outside can look like an attack to the model.
- **A subagent isn't told.** It would end, and the agent of the task would not know why.
- **A conversation isn't told.** Its limit counts only the time in which nothing happens, and a
  person is there. Its reason names the last operations all the same.
- **"More time" is a new run today**, and a new run is told again. Nothing in nook extends a run that
  works. `Asking::ends_in` can be called again for a new end, and the agent then hears it once more.
- **The last operations are kept in memory**, not read from the list on the disk, because that list
  stops at 64 MiB and would then name old ones.
- **Text of the agent is untrusted:** on one line, at most 100 characters for each operation, without
  escape sequences, and in quotes that it cannot end.
- **A command line in the reason stays** after `nook task delete-logs`, as refused operations do
  already. It can contain a secret. `docs/security-model.md` says so.

## What I ran

**For the corrections of the second review,** on Linux (x86-64), with origin/main merged up to cf9a11a6.

On e6a19d8a, which has every correction and main, as a normal user:

- `cargo nextest run --workspace --locked --no-fail-fast`: 5974 tests, 5970 passed, 4 failed, 22 skipped.
  The 4 are in `update::app`. They compare the permissions of files, and my user had the umask 002. With
  022, all 8 tests of `update::app` pass.
- `cargo test -p nook-cli --test all --locked e2e_script -- --include-ignored`: 5 passed, with `ssh` and
  `sshd`.
- `gui/` without `nook-app`: format and clippy clean, 160 tests passed.
- `scripts/mutants.py 67a8cc11` (the changed lines of the corrections): all 5974 tests
  passed in its build, here with the umask 022. Of 59 mutants, 10 do not compile, 46 were caught, and 3
  were missed. Those 3 are in `run/terminal.rs`, in f807af1c of main, and not in this branch's change.

On b2ddf6d8, which changes only one test and its fake agent:

- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings`: clean.
- As root: the 45 tests of `transitions` in `nook-cli`, and every test of `nook-test-support` that is not
  ignored, passed.
- `scripts/mutants.py` against main (cf9a11a6), so every changed line of the whole branch, as a normal
  user on 3b2c0f39, which adds only this file: all 5974 tests passed in its build. Of 154 mutants, 22 do
  not compile, 127 were caught, none was missed, and the script left out 5.

As root, three tests fail that need a folder in which one cannot write:
`a_database_that_cannot_be_made_is_named` and two of `store` in `gui/crates/link`. They pass as a normal
user.

Not run for the corrections: `formal/check.sh` (no state or trigger changed), anything on macOS, the app
for the Mac, and the real agents.

**By the author, before the corrections,** on Linux (x86-64), as a normal user, with origin/main merged up
to 8795d8f6.

On 62ea8c0f, which has all code of this branch and main up to 36dc93c8:

- `cargo clippy --workspace --all-targets --locked -- -D warnings`: clean.
- `cargo test -p nook-cli --locked --no-fail-fast`: 821 passed, none failed, 11 ignored.
- `cargo test --workspace --exclude nook-cli --locked --no-fail-fast`: 4991 passed, none failed, 10
  ignored. With the line above, that is every test of the workspace.
- `cargo test -p nook-cli --test all --locked e2e_script -- --include-ignored`: 5 passed, and every one
  of the 30 cases ended as expected, `ssh` too. They need `ssh` and `sshd`.

On bdcfc59f, the last commit before this file. It adds only two commits of main, in `gui/crates/link`:

- `cargo fmt --all --check`: clean. `cargo test -p nook-words --locked`: every test passed.
- `gui/` without `nook-app`: format and clippy clean, 160 tests passed.

Before the merge of main, which did not change `formal/` or the table in Rust:

- `formal/check.sh` with Lean 4.37.1: the proofs hold, and `table.txt` is what Lean writes.

Two tests of `nook-cli` that list every kind of signal had failed on the branch as I took it over,
because they did not know `work_unfinished`. They are corrected. In the first run of the author, the tests
of `nook-cli` ended without a result, and the reason was not found: that log is gone. It did not happen in
the two later runs.

Not run by the author: the ignored tests that only measure time or need the real `cargo-mutants`, and the
mutation tests of CI.

**The real agents, tried by the session before that of the author, without an account, and not again since:** nook ran
Claude Code 2.1.358, Codex 0.180.0, and OpenCode 2.6.7 from npm with a `timeout` of 24 s, each with an
empty home, an invented key, and a fake model server. The fake model asked for commands until it read
the sentence. Each run ended by itself, the gate passed, and the last request had the sentence once.
The way in which the sentence gets to the agent is the same, but its words are new since then. **That
nook finds `<nook-done/>` in what a real agent prints was not tried.** It reads the last message in the
same way as for a note.

## What is missing

- **OpenCode may never hear that its time is nearly over,** if the operation that would bring the
  sentence fails as a whole and no other one follows (finding 6). The documents say so. It is not solved.
- **No real model was asked**, so nobody knows yet how well one follows the sentence, or how often it
  forgets the line `<nook-done/>`. If it forgets, a retry or a review is the result, never a pass.
- **An agent that waits for one long command hears nothing** until that command ends. I found
  no way around this in any of the three.
- **Nothing was run on macOS,** and the app for the Mac was not built. It shows the reason as it is.
- **That a subagent of Claude Code has an `agent_id`** comes from the documentation. I did not try it.
- If the answer of the daemon gets lost on its way to the agent, the sentence is not repeated.
- An operation that the agent's own permissions refused is marked `no end reported`, because Claude
  Code tells nook of no end for it.

## Look at first

For the corrections: `change_state` in `crates/nook-core/src/records/task/history.rs`,
`unfinished_and_retried` in `crates/nook-core/src/run/check.rs` with `Task::would_be_retried` in
`crates/nook-protocol/src/next_start.rs`, `put_off` in `crates/nook-core/src/run/operation/ending.rs`, and
`StateChanged::add_to_reason` in `crates/nook-protocol/src/task/event.rs`. For the whole:

1. `unfinished_by_now` in `crates/nook-core/src/records/task/history.rs`, and `unfinished_and_retried`
   in `crates/nook-core/src/run/check.rs`: when work counts as unfinished, and what follows.
2. `crates/nook-core/src/run/operation/ending.rs`: when it is said, and the words.
3. `crates/nook-core/src/run/operation/latest.rs`: how text of the agent gets into the reason.
4. `Hooks::hear` in `crates/nook-core/src/run/operation.rs`, and `ask` in `crates/nook-cli/src/hook.rs`:
   a refusal always wins over the sentence.
5. `crates/nook-agent/src/opencode/plugin.js`, the only part that is not Rust.
6. The three new tests for every kind in `crates/nook-cli/tests/hook.rs`.
