# Handover: refuse an action that was decided about an earlier run (#720)

This branch starts from `merge-passed-tasks-by-itself` (#740) at `fe525f53`. It has the commits of the earlier session (`claude/nook-solo-work-aaozg2`), which I read in full, and mine on top.

## What changed

- **Protocol:** each request that acts on a task has an optional `run`, the one that the person saw (`Task::runs`). Without it, a request works as before. There is one new error code, `task_ran_again`. `PROTOCOL_VERSION` and the `VERSION` of the database are not raised.
- **The rule** is in one place: `Seen::ensure_still` in `crates/nook-protocol/src/task/seen.rs`. The daemon asks it under the lock that keeps the task from running again, and once more after it had to wait for Git or GitHub.
- **The refusal** is the same for every request, an approval too, and says what the task does now: "task 7 ran again since you looked at it, so nothing was decided about run 1; run 2 is running now; look at it and decide again". It is translated to ja, es, fr, and de.
- **Terminal UI:** a dialog sends the run that the task had when the dialog was opened. After this refusal, which the dialog shows, the next `enter` is about the run of now. After any other error, such as a lost connection, it stays with the old run, so nothing is done twice.
- **Apps:** everything is in `gui/crates/model`. A question sends the run of the details that the person read. After the refusal, the question is asked again about the task as it is now, with what the person wrote, through the `asks_anew` that the apps had already.
- **Command line:** it sends no run, so nothing changes, except for the new words of the refusal.
- **Documents:** `docs/task-model.md`, "What you decide is about the run that you saw", and "A request" in `CONTRIBUTING.md`.

No file in `gui/apps/desktop` or `gui/apps/ios` changed. In `gui/crates/ffi`, only a comment did.

## Every request that acts on a task

| Request | Bound to | Why |
| --- | --- | --- |
| `finish_session` | run | It ends the conversation that the person sees, not a later one. |
| `interrupt`, `stop_task` | run | They would stop a run that the person does not know of. |
| `change_task` | run | A queued retry is another run than the one before it. |
| `edit_prompt` | run, and the text that it replaces (`expects`, as before) | The text goes into the next run, so it has to be known which one that is. |
| `decline_resume` | run | It is about the resume after this run. |
| `clean_task`, `drop_task` | run | They remove the worktree, which the new run needs. |
| `decide_task` | run (as before) | An approval also needs the branch at the recorded commit. |
| `recheck_task` | run, and the commit of the branch (`seen`, as before) | |
| `update_task` | run | Asked again after Git has merged, because that takes time. |
| `retry_task`, `resume_task` | run | Sent again after a lost answer, they start no second run. |
| `fix_task` | run, and the faults of the plan (`as_of`, as before) | |
| `start_conversation` | run | As a retry. |
| `close_pull_request` | run, and the number of the pull request (as before) | Asked before and after GitHub answers. |
| `hold_merge` with `held: false` | run | nook can merge what the task has right after it. |
| `hold_merge` with `held: true` | nothing | It only keeps nook from something, and it lasts for every later run. To refuse it would be the more dangerous answer. |
| `open_pull_request`, `merge_pull_request` | commit, in `target` | No other commit is pushed or merged, which is stricter than the run. |
| `open_issue` | the run whose note it is, in `confirmed` | A later run does not change that note. |
| `attach` | nothing | It shows the terminal, and the person sees what they type into. |
| `delete_logs` | nothing | Only the command line sends it, and only the logs of closed tasks go. |

`stop_project`, `remove_project`, and the requests about issues act on tasks too, but what the person decides there is about the project or the text of an issue, so they have no run.

`a_request_that_acts_on_a_task_can_name_the_run_that_was_seen` in `crates/nook-protocol/src/protocol/tests.rs` fails if a new request about a task has no `run` and is not listed there as an exception.

## Between the press and the daemon

- **nook retries or resumes by itself, or another window or device does:** each of these raises `Task::runs`, so the request is refused.
- **A queued run that has not started:** a retry that waits in the queue counts as the next run already, so what was decided about the run before it is refused. The first run has the number 1 from the time when the task is created. If it starts before the request arrives, the run is the same, and the table of states decides as before.
- **Sent again after a lost connection:** a retry, resume, recheck, update, or conversation that was done already is refused. A second drop or clean is refused because the task is closed.
- **The daemon restarts and checks the same run again:** the number stays, so the request counts.
- **The agent is asked to solve a conflict before the gates:** nook counts that as a run of its own. So a stop that was pressed just before it is refused and has to be pressed again.

## What I did in this session

- Wrote the two tests that were missing. To find them, I switched off each of the 20 places in the daemon that ask for the run, one at a time, in a throwaway copy. 18 had a test that failed. `scheduler/clean.rs` (the task has a merged pull request) and the first check in `scheduler/end.rs` (the pull request is closed already) had none. Both have one now, which I saw fail without the check.
- Corrected the documents: to end a hold is about the run, although to hold is not.
- Wrapped two lines that `cargo fmt` leaves alone, and renamed a parameter.

## What I ran

On Linux x86-64 with Git 2.43.0. The tests of the workspace ran as a normal user, not as root.

| What | Result |
| --- | --- |
| `cargo fmt --all --check`, in the root and in `gui` | clean |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | clean |
| The same in `gui`, with `--exclude nook-app` | clean |
| `cargo test -p nook-core` | 2738 passed |
| `cargo test` of every other crate but `nook-cli` | 2300 passed |
| `cargo test -p nook-cli` | 791 passed, and 21 failed because the container had no `ssh` |
| These 21 again, with OpenSSH installed: `host::` and `e2e_script` | all passed |
| The end-to-end cases, with `--include-ignored` | all 30 cases as expected |
| `cargo test` in `gui`, with `--exclude nook-app` | 121 passed, and 2 tests of `nook-app-link` failed as root. All 37 of that crate passed as a normal user. |
| `cargo test -p nook-words` with the texts of the apps, as in CI | passed |

After the last two tests were added, I ran again: formatting, clippy, the tests that are about this rule, and `decisions.rs`. The whole run above is from before that, and only tests changed since.

## What is missing

- **Not built or run:** `nook-app` (the app for the Mac) and the app for iOS. I searched both for calls of the methods that changed, and found none: they go through `Machine::perform`, `approve`, and `finish_conversation`, whose parameters are as before.
- **Not run:** the tests with the real `cargo-mutants` and the proofs in Lean. Neither tool is installed here, and `formal/` is not changed.
- **Nothing sends `hold_merge`:** on this branch, neither the command line nor the terminal UI nor the apps do, although `Request::allowed` names `nook task hold-merge`. That comes from #740. Whoever adds it to a client sends the `run` that it showed.

## What a reviewer should look at first

1. The decision that a hold is not refused, in `crates/nook-core/src/service/scheduler/hold_merge.rs`.
2. `crates/nook-core/src/service/scheduler/seen_tests.rs`, which sends every request through the daemon.
3. `was_answered` in `crates/nook-tui/src/form/answers.rs`: only this refusal moves a dialog to the run of now.
4. `finish_conversation` in `gui/crates/model/src/ask.rs` and `Talk::run` in `crates/nook-tui/src/talk.rs`: they send no run as long as the client has not heard of the conversation from the daemon.
