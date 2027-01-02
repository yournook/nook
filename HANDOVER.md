# Bring the base branch in when a pull request has to be up to date (#734)

For the lead. Remove this file before the merge. This branch is `bring-the-base-branch-in` with `start-tasks-from-the-newest-base` (#714) merged in, and the ten findings of the review corrected.

## What a reviewer should look at first

1. `crates/nook-core/src/service/scheduler/follow/bring_in_base.rs`, `newest_on_github`: the only place where a commit of the base branch is chosen. Nothing but what the API of GitHub names is merged.
2. `crates/nook-protocol/src/pull_request/up_to_date.rs`, `base_turn`: whose turn it is. Everything that it needs to know of the past is in `at_base.rs` beside it, and is folded from events.
3. `bring_base_branches_in` and `passing`, in the first file: what is recorded as a failure, and what is only tried again.
4. `follow.rs`: one pause for all questions about the base branch (`Pause`, `GitHubNow`).

## The findings

| Finding | What happens now | Tests (in `follow/tests/bring_in_base/corrected.rs` unless named) |
| --- | --- | --- |
| 1. A commit from elsewhere | nook fetches as #714 does, asks the API for the newest commit, and merges only if both name the same one. Otherwise nothing is merged, and the task says why | `only_the_commit_that_github_names_is_merged`, `a_base_branch_that_moves_between_the_two_questions_is_asked_for_again`, `nobody_is_asked_after_an_agent_changed_whom_git_asks` |
| 2. A broken base branch | One task fails. The others wait and say so. `U` works from Failed and Needs review | `a_broken_base_branch_fails_one_task_and_an_update_repairs_it`, `a_person_can_update_what_needs_review_after_the_base_branch_came_in` |
| 3. The failed gate starts an agent | No retry and no fix by itself | `a_gate_that_fails_then_starts_no_agent` |
| 4. No limit | Begins again once before a push, pushes what a person approved, and stops after three rounds with the new cause `base_moves` | `nook_begins_again_only_once_before_a_push`, `what_a_person_approved_is_pushed_although_the_base_branch_moved`, `after_three_rounds_the_person_decides` |
| 5. A stop of the daemon, an edit in the worktree | Nothing is recorded, and it goes on by itself | `a_daemon_that_stops_is_no_failure`, `work_in_the_worktree_puts_it_off_and_stays_as_it_is` |
| 6. One task holds up the others | The turn ends one hour after the push, or with a failed merge. The screens say whose turn it is and since when | `a_pull_request_that_is_not_merged_within_an_hour_gives_up_its_turn`, and `up_to_date/tests/turns.rs` in nook-protocol |
| 7. The pause is ignored | No question during a pause, and none without a free slot | `after_a_refusal_of_github_nothing_is_asked_during_a_pause`, `a_refusal_of_the_first_question_of_a_round_counts_too`, `without_a_free_slot_nothing_is_asked_or_made` |
| 8. `take_in_base = false` | nook merges nothing in, says so, and `U` does it | `the_setting_leaves_it_to_the_person` |
| 9. This file | Written again | |
| 10. The missing test | An approval does not stay after an update with the changes of an earlier task | `an_approval_is_asked_for_again_if_an_earlier_task_changed` in `bring_in_base.rs` of the tests |

A lost `git ls-remote` is a missing answer again and no failure (`repository/remote.rs`, `only_a_lost_connection_is_no_answer`), which the review named as a contradiction with #714.

## What I decided

- **A round** is a push of such a merge. Rounds are counted since a person last updated the task or an agent last worked on it. So `U` after three rounds starts anew.
- **The two questions are asked once more if they do not agree,** because the base branch can move between them. If they still do not agree, that is recorded as `base_failed`, and the person has to look at it.
- **If a Git setting that decides who answers has changed** while an agent or a lead worked, nobody is asked, as in #714. This is recorded as `base_failed` too.
- **A broken base branch stops holding the others** when it moves, when a person updates any task on it, or when the gates of the failed task pass with it or a person approves that. A fix by an agent does not show that the base branch is whole, so it does not free the others. A task that only needs review for a signal says nothing about the base branch.
- **The row.** Tasks that nook merges come before those that only a person merges. Then the one that was pushed first comes first. After a lost turn, a task stands where it would if it had been pushed when the turn ended.
- **A person's `U` is refused during a pause too,** and says that GitHub refused a moment ago. Decision 7 has no exception for a person.
- **Without a free slot, what passed is pushed as it is,** and a later round brings in what is new.
- **A worktree with changes is only in the log of the daemon.** The next task goes on meanwhile.
- **The age of a turn** is counted by the client. The terminal UI counts on while the text is open. The app for the Mac counts when it reads the task again, which it does after each change, so the age there can be older than it says.
- **`Task.brought_in` is replaced by `Task.at_base`.** Neither was in a release. `Update.by_person` is new and optional.
- **In the test `without_a_connection_a_round_looks_at_the_base_branch_for_one_task_only` I raised both counts by one.** It fails on #714 alone: that change asks once more in each round, for the tasks that start next. Please check that this is what #714 wants. If that branch corrects the test in another way, take its side.

## What I ran

The results are added at the end of the work.

## What is missing or not certain

- **Nothing ran against the real GitHub.** That `mergeStateStatus` is `BEHIND` only under such a rule is from what others report. The questions were tested only with answers that I wrote. Please try one repository with classic protection and one with a ruleset.
- **A rule that dismisses approvals after a push** makes the pull request wait for a new approval on GitHub after each merge of the base branch.
- **The safety list of the merge before the gates** (a changed `.gitignore`, files with filters, and so on) does not apply here. This is an update, as with the changes of earlier tasks.
- **The translations** in ja, es, fr, and de were not read by a native speaker.
- **Lean is not installed here,** so the proofs did not run. This work did not change the table of transitions.
- **The app for the Mac** cannot be built on Linux. Its code did not change, only the crates that it uses.
