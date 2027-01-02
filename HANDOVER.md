# Handover: refuse an action that was decided about an earlier run (#720), corrected after the review

This branch has the work of the author (`claude/nook-task-requests-oberkj`), merged with `main` in `e5bc01f3`, and then the corrections for the nine findings in `REVIEW.md` of `claude/review-nook-task-requests-vanjrc`. To see only the corrections: `git diff e5bc01f3..`.

In the merge, `hold_merge.rs` was the only conflict. It has what `main` does, and the run as the author added it.

## The findings, one by one

| Finding | Commit | What it does now | The test that fails without it |
| --- | --- | --- | --- |
| 1. A stop is refused although the task never stopped working | `17830a11` | `Seen::ensure_same_work`, beside `ensure_still`, accepts an earlier run if nook began every run since by itself. `stop_task` and `interrupt` ask it. | `a_stop_counts_also_for_the_runs_that_nook_began_by_itself_after_the_one_that_was_seen`, `a_task_counts_the_last_runs_that_nobody_asked_for`, `a_stop_that_was_decided_while_the_agent_still_worked_stops_it_while_it_solves`, `the_pull_request_opens_after_the_merge_with_only_its_own_changes` |
| 2. The dialog sends the run of the board | `c73ae9cf` | `App::run_on_screen`: the run of the results in the details if they are open, otherwise that of the board. A conversation uses it too. | `a_dialog_over_the_details_is_about_the_run_that_they_show` |
| 3. The next `enter` can act on the new run although nobody could read the refusal | `70726eef`, `a259fefe` | The refusal is kept apart from other errors (`Form::ran_again`). Until it was drawn, `enter` does nothing, and neither a key nor a new plan removes it. | `what_is_pressed_before_the_refusal_was_drawn_does_nothing_and_does_not_hide_it`, `a_retry_in_place_of_a_resume_still_says_that_the_task_ran_again`, `that_the_task_ran_again_goes_away_once_the_user_goes_on` |
| 4. A pull request can be closed although the task runs again | `052b59e9` | The daemon looks at the run once more after the comment, right before it closes. `docs/task-model.md` names the gap that stays. | `a_pull_request_stays_open_if_the_task_runs_again_while_github_is_asked` |
| 5. The new run comes from the board | `70726eef`, `f245b7ba` | `ErrorCode::TaskRanAgain` has `last`, and the dialog moves to that run. | `each_action_names_the_run_that_was_shown_until_the_user_hears_of_another` |
| 6. What a lead is allowed to do names no run | `19c16dfe` | One sentence in `docs/lead.md`. | Only a document |
| 7. The refusal can say what is not so | `0291b792` | "so nothing was done now", in all languages. | `only_what_was_decided_about_the_run_of_now_counts`, and the tests of `nook-words` |
| 8. One check has no test | `70f3afc2` | Something can come between the two, so the check under the lock stays. The one before it is gone, because no test could notice it. | `a_task_that_ran_again_since_it_was_seen_is_not_cleaned` |
| 9. A page is out of date | `491a050a`, `ce211039` | `docs/terminal-ui/actions.md` is about everything that is confirmed, with the exceptions. `docs/security-model.md` names the apps too. I searched the other pages and found no more. | Only documents |

## What I decided

- **The event of an update says whether nook began it** (`StateChanged::auto_update`). Nothing else told an update before a pull request from one that a person asked for. An older event does not have it, so that update counts as asked for, and the stop is refused: the safe side.
- **A task counts the runs that nobody asked for** (`Task::unasked_runs`), so the rule needs only the task and not its history. Both fields are additive. All of `ways.jsonl` changed for it, and I compared the file: the new field is the only difference.
- **`TaskRanAgain` with data** is not additive to the branch of the author, but it is to `main`, where no message has this code yet.
- **A run that a lead began** refuses a stop, as decided.
- **A dialog that is open keeps the run that it began with,** even if the details below it move on. An approval still takes its run from the results whose reasons were shown.
- **The apps** need no correction for 2, 3, and 5: they take the run from the details, and ask the whole question again after the refusal. Only the call of `Refusal` changed.
- **The old words of the refusal** moved to `daemon-earlier.txt` with their translations, because daemons of `main` say them.

## What is still true from the author

- Each request that acts on a task has an optional `run`. Without it, the request works as before, and the command line sends none. `PROTOCOL_VERSION` and the `VERSION` of the database are not raised.
- Every other request asks `Seen::ensure_still` under the lock that keeps the task from running again, or once more after it waited for Git or GitHub. Closing a pull request has no such lock, see finding 4.
- Not bound to a run: `hold_merge` with `held: true` (it only keeps nook from something), `open_pull_request` and `merge_pull_request` (they name the commit), `open_issue` (it names the note), `attach`, and `delete_logs`. `a_request_that_acts_on_a_task_can_name_the_run_that_was_seen` fails if a new request about a task is neither bound nor listed.
- No file in `gui/apps` changed.

## What I ran

On Linux x86-64 with Git 2.43.0. The tests ran as a normal user (`tester`), because this container works as root. The container caused some failures, and those tests passed once the cause was gone:

| What | Result |
| --- | --- |
| `cargo fmt --all --check`, in the root and in `gui` | clean |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | clean |
| The same in `gui`, with `--exclude nook-app` | clean |
| `cargo test -p nook-core` | 2762 passed, 4 failed. One was `ways.jsonl`, which lacked the new field and has it now. Two in `repository_config.rs` failed because Git refuses a repository of another user, and passed as root. `an_enter_goes_only_some_time_after_the_program_has_read_the_text` failed while other builds kept the machine busy, and passed alone. This change does not touch it. |
| `cargo test` of every other crate but `nook-cli` | 2308 passed |
| `cargo test -p nook-cli` | 779 passed, 33 failed: 32 in `update` and `hook` because Linux lets nobody link a file of root, and 1 in `init` because the user has no `cargo`. With the file given to the user, all of `update` and `hook` passed (86). The one in `init` passed as root. |
| The end-to-end cases, `e2e_script -- --include-ignored` | every case ended as expected |
| `cargo test` in `gui`, with `--exclude nook-app` | 159 passed |
| `cargo test -p nook-words` with the texts of the apps, as in CI | passed |

After the whole runs, only the golden file and one assertion in `form/tests.rs` changed, and I ran both again.

**I took each correction out by hand** in a copy, 22 changes one at a time: both places that ask for a stop, each of the three kinds of runs that nook begins, the recorded `auto_update` both ways, the rule itself, each look at the run in `close_pull_request` after the first, the one in `clean.rs`, `last` in the daemon and in the client, and each part of the dialog. A test failed for every one. For one of them, that took a new assertion (`a259fefe`).

**`scripts/mutants.py e5bc01f3`**, as in CI but with all steps in one run: 40 mutants in the corrections, 20 caught, 0 missed, 14 that do not compile, and 6 left out in samples. Four tests in `update::app` failed there without a mutant, because that shell made files with the mode 775 and they expect 755. The script does not try `crates/nook-tui`, so what I took out by hand is the only check there. It also says nothing about the lines that the author changed.

## What is missing

- **Not built or run:** `nook-app` (the Mac) and the app for iOS. Neither calls anything whose parameters changed.
- **Not run:** the proofs in Lean. `formal/` is not changed.
- The translations in de, es, fr, and ja were not read by a native speaker.

## What a reviewer should look at first

1. `Seen::ensure_same_work` and `StateChanged::is_unasked` in `nook-protocol`: which runs count as begun by nook.
2. `RanAgain`, `what_went_wrong`, and `was_drawn` in `crates/nook-tui/src/form.rs`, and its one call in `form_view.rs`.
3. The third look in `close_pull_request`, `crates/nook-core/src/service/scheduler/end.rs`.
