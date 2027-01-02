# Bring the base branch in when a pull request has to be up to date (#734)

For the lead. Remove this file before the merge.

## What changed for a user

A repository can require a branch to be up to date before a merge. If that is all that a pull request lacks, nook merges the base branch into the branch of the task, runs the gates on the merge, and pushes it if they pass. Then nook or the person merges it, without a visit to GitHub. The rules are in `docs/task-model.md#a-pull-request-that-has-to-be-up-to-date`.

- `nook status <task-id>` has a row `base branch`, the details in the terminal UI and in the apps have a line, and the JSON output has `up_to_date`: how often the base branch was brought in, and whose turn it is.
- `U` and `nook task update <task-id>` do it at once, before it is the turn of the task, or again after a failure.
- If the merge cannot be made, the task needs the person with the new cause `base_failed`.

## Where to look first

1. `crates/nook-protocol/src/pull_request/up_to_date.rs`: decides which task is next. Every decision is there.
2. `crates/nook-core/src/service/scheduler/follow/bring_in_base.rs`: the step after `merge_what_passed` in each round. `may_pass` says what is tried again and what needs the person.
3. The approval: `are_known` in `nook-protocol/src/judgment.rs`, `Found::accepted` in `records/task/history.rs`, and its use in `run/check.rs`.
4. `run/recovery/left.rs` and `run/task_run/take_in.rs`: a daemon that was killed before the branch moved makes the move when it is back.

In the files of #740, I changed only these: two functions of `by_nook.rs` are `pub(super)`, `follow.rs` has the call, and `round_with_change` in its tests is `pub(super)`.

## Decisions

- **Order.** For each base branch, one task at a time: first one that is already getting the base branch, then those that nook merges, then one that got it before, then the lowest ID. A task that a person holds back is last. One that is ready to be merged keeps the others waiting, but one that only a person merges does not keep those of nook waiting. A task that needs the person gives up its turn.
- **The rule on GitHub.** One question asks for the classic protection and for the rulesets. Only an administrator sees the classic one, so for anybody else its absence counts as "unknown". nook goes on with "required" and "unknown", because GitHub says `BEHIND` only under such a rule. It stops with "not required".
- **Approval.** You asked me to do the same as other updates do. Those keep no approval: the documents say that an approved task can need review again after an update. That would break your rule that an approval is not taken back, so I added one only for this kind of update. The task passes if every signal is word for word one that the person had accepted. A gate that did not pass and a result that changed always ask again. A signal whose line number moved asks again too, which errs on the side of asking.
- **A failure is not tried again by itself,** also not if the base branch moves. A missing connection, a limit of GitHub, no free slot, too little space, and a stopped project are no failures, and a later round tries again.
- **Pushed also with `auto = false`,** because the pull request is open already.
- **The count** is since the last run of an agent.
- **`Error::NoAnswer`** now comes from `git ls-remote` too if the connection failed (`run/refs/pulled.rs`). So one message reads differently: "origin was not asked: no answer less than … seconds ago".
- **Text of a refusal.** "task … did not start from the changes of another task" goes on with what else can be updated. The old sentence is in `daemon-earlier.txt`.

`PROTOCOL_VERSION` and the `VERSION` of the database are as before. New fields are additive: `Update.for_pull_request`, `PushFailed.base`, `Task.brought_in`, `TaskDetails.up_to_date`.

## What I ran

RESULTS

## What is missing or not certain

- **Nothing ran against the real GitHub.** That `mergeStateStatus` is `BEHIND` only under such a rule, and `BLOCKED` while something else is missing too, is from what others report, not from the documentation of GitHub. The GraphQL question was tested only with answers that I wrote. Please try one repository with classic protection and one with a ruleset.
- **A rule that dismisses approvals after a push** makes the pull request wait for a new approval on GitHub after each merge of the base branch. The task then gives up its turn. nook cannot avoid that.
- **A repository that allows only a rebase** gets a merge commit in the branch, so nook leaves that merge to the person, by the existing rule.
- **The safety list of the merge before the gates** (a changed `.gitignore`, files with filters, and so on) does not apply here. This is an update, as with the changes of earlier tasks, and can be stopped.
- **The translations** in ja, es, fr, and de were not read by a native speaker.
- **Lean is not installed here,** so the proofs did not run. Only two comments changed in `formal/`, and no table.
- **The app for the Mac** cannot be built on Linux.
