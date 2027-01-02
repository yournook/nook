# Corrections after the review of #748

For the lead, who removes this file. It covers the eight findings of `REVIEW.md` on `claude/nook-code-review-inx3ze`.
The branch starts at 6583cde9 and has taken in 3578fe5f, the newest commit of the branch of #748.

## Look at this first

1. `crates/nook-core/src/run/by_hand/files.rs`: `changed`, `compare_staged`, `follow`, and `record`. They decide what is from somebody else.
2. `crates/nook-protocol/src/pull_request/by_nook.rs`: how the numbers of the reasons are kept and released (`change_hold`, `hold_because`, `change_merge_holds`).
3. `crates/nook-core/src/repository/prepared/made.rs` and `add_changes` in `repository/task_git.rs`: which files stay out of a commit.

## What changed

| Finding | Now | Test that fails without it |
| --- | --- | --- |
| 1, waits around a setup | nook compares right before each setup and each agent, after every wait, and keeps what is there right after each. A worktree that nook has just made is kept at once. | `what_somebody_writes_before_the_first_setup_…`, `what_somebody_writes_between_two_setups_…` in `worktree/prepare/tests.rs` |
| 2, files named like those of macOS | Such a file stays out only if it is untracked and begins as macOS writes it. Every other one is committed. | `a_file_is_from_macos_only_with_such_a_name_and_such_a_content`, `files_that_macos_writes_by_itself_…` |
| 3, what changes during a gate | Before a setup, an agent, or a commit, such a file holds the task if it is still there and Git would commit it. | `what_changes_while_a_gate_runs_is_noticed_before_the_next_agent_starts` |
| 4, a release of files that nobody was shown | nook goes on comparing while the task is held, except after it could not look. | `files_are_compared_also_while_others_hold_the_task` |
| 5, an old release of a new edit | Each reason has the number of its event, and a release ends only the numbers that it names. | `a_release_is_for_what_the_person_was_shown` |
| 6, `shown` | Required, a list of numbers. `Request::release_merge` makes the request from a task. The refusal to a lead names the reasons. | `a_request_to_release_has_the_number_…`, `a_lead_hears_what_a_release_allows_…` |
| 7, the recheck | It has a test with a setup, in which no gate finds the edit first. | `an_edit_before_the_setup_of_a_recheck_is_noticed` |
| 8, what is staged | nook compares the tree that it is about to commit. | the tests of `compare_staged` in `by_hand/files/tests.rs` |

## What I decided

- **An equal reason is kept once, with its newest number.** Lists stay short, and a release with the old number ends nothing. So each thing that a lead does records a hold, also if the task is held already.
- **A release event without `ends` ends every reason.** Only events from before this branch have none.
- **A release takes the files as they are only if it ends every reason that says that nobody could look.** Any other release does not touch what nook keeps of the files, so an edit that it has not found yet still counts.
- **The hold is recorded before the new state of the files is kept.** If the daemon is killed in between, the reason comes twice, and none is lost.
- **What is left from a gate is told once,** and not before another gate, which starts only if the worktree has nothing but the commit.
- **`Request::release_merge` also names the run** that the person saw, which the base branch asks for since it took in `main`.
- **A staged `.DS_Store` or `._name` whose file is gone counts as work,** because nobody can look at its content.
- **I took in the newest commit of #748,** because it changed the same request. You would have had the conflicts otherwise.

## What a reviewer should know

- **The question of Claude Code shows only the command.** nook can name the reasons only in its refusal to a lead whose program does not ask. For the other case, whoever writes the command has to show them, with `Origin::describe()`.
- **The command `nook task hold-merge <id> --release`** is named in the refusal and does not exist yet. The table in `docs/lead.md` does not list it either. That is for the session that writes it.
- **These edits are still not seen:** one in the moment between the creation of a worktree and the first record of its files, and a file that is changed, staged, taken back before the first look, and changed again before the second.
- **A setup that ends because the daemon was killed** can leave files that look like somebody else's. The task is held then.
- **The `!` in `bring_in`** was gone already at 6583cde9. The two mutants in `files.rs` have tests now.

## What I ran

The final runs are still going, so there is no result here yet.
