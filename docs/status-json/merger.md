# Who merges a task

`merger` and `merge_holds` are fields of every task in `nook status --json`. They are about [letting nook merge](../terminal-ui/pull-requests.md#let-nook-merge). `nook status <task-id>` has the same in its row `merge`.

## `merger`

`merger` is null if the task is not merged and the settings do not let nook merge it by itself, or if the task was dropped or cleaned.

| Field | Type | Meaning |
| --- | --- | --- |
| `by` | string | `nook` or `person`. |
| `is_merged` | boolean | Whether the task is merged. Then `by` says who did it. A `person` merged it with nook or on GitHub, and nook does not know who it was. |
| `why` | array | Why it is the person. If `by` is `nook`, what nook is waiting for besides the checks and rules of GitHub, which are in [`pull_request_status`](pull-request.md). Empty if there is nothing to say. |
| `can` | string or null | What `nook task hold-merge` can change: `hold`, `release`, or null if it would not change who merges the task, such as if nook cannot prove that it may merge it, or if its pull request is closed. |

Each item of `why` has a `kind`, the same as a `text` for people, whose wording can change, and a `detail` or null. The `detail` can contain the name of a file or words from GitHub, so clean it before you print it. More values of `kind` can be added later:

| Value | Meaning |
| --- | --- |
| `held_by_person` | A person holds the task back. |
| `held_in_queue` | The same, but the pull request is in the merge queue, which may still merge it. |
| `held_too_late` | The same, but nook had asked GitHub for the merge before, and GitHub may still merge it. |
| `queue_may_merge` | It comes before the reasons for which the task is held back, if you do not hold it back yourself. The pull request is in the merge queue, which may still merge it. |
| `github_may_merge` | The same, but nook had asked GitHub for the merge before. |
| `unknown_origin` | An earlier nook did not record who started the task. |
| `started_by_issue`, `by_lead` | The text of the task is from an issue, or a lead started it or wrote something for it. |
| `commit_by_hand`, `commit_unknown` | You made a commit, or nook cannot tell who made it. The `detail` names it. |
| `files_by_hand` | Files changed, and nook cannot tell who did that. The `detail` names them. |
| `files_of_gate` | Files changed after a gate had started that was interrupted, and nook cannot tell who did that. The `detail` names them. |
| `files_in_gates` | The same if the gates could not go on for another reason. |
| `files_unseen`, `files_unwatched` | nook could not look at the files, or had no reason to, because the setting was off. |
| `pull_request_closed` | The pull request is closed without a merge. |
| `other_commits` | The pull request has commits that nook did not push, so it is merged on GitHub. |
| `did_not_pass` | The task is Failed or in Error. |
| `needed_person` | The task needed a person before. |
| `refused` | GitHub refused the merge. The `detail` is its answer. |
| `taken_out_of_queue` | Somebody took the pull request out of the merge queue. |
| `had_conflict` | This commit had a conflict with the base branch. |
| `settings_not_there` | The `nook.toml` of the last run is not in the default branch on GitHub. |
| `changes_ci`, `skips_ci` | The task changes what GitHub checks, or tells GitHub to check nothing. |
| `messages_unread` | nook could not read the messages of the commits. |
| `not_passed`, `nothing_ran` | Something on GitHub did not end well, or no check ran. |
| `other_base` | The pull request goes into another branch than the task started from. |
| `open_comment` | A comment on a line is not resolved. |
| `unread` | GitHub has more about the pull request than nook reads. |
| `other_changes` | GitHub compares the commit with another one than the gates did. |
| `earlier_task`, `changes_requested`, `project_stopped` | nook merges the task after another one, once a reviewer agrees, or once the project goes on. |
| `tries_again` | nook could not merge the task yet and tries again. The `detail` says what went wrong. |

## `merge_holds`

Each item is something that `nook task hold-merge <id> --release` can end, in this order: that a person holds the task back, then what came from somewhere else, in the order in which it happened, and then a refusal of GitHub. The array is there even if the settings are off, because it counts for the task once you turn them on. Most tasks have `unwatched` in it then, because nook does not look for changes by hand while the settings are off.

Each item has two fields:

- **`number`** is what the command ends, such as `nook task hold-merge 1 --release 7,9`. If the same comes again later, it has a higher number. One number can have two items, and both end with it.
- **`what`** is the reason:

| `what` | Meaning |
| --- | --- |
| `"by_person"` | `held_by_person` in the table above. |
| `{"by": …}` | What did not come from a person who asked for it and an agent who wrote it. |
| `{"refused": …}` | The answer of GitHub. |

What is in `by` is `"unknown"`, `"issue"`, `"lead"`, `"unwatched"`, or one of the following objects:

| `by` | Meaning |
| --- | --- |
| `{"commit": {"hash", "by"}}` | A commit, and who made it: `person`, `agent`, or `unknown`. |
| `{"files": {"names", "more"}}` | The first names of files that changed, and how many more there are. |
| `{"in_gates": {"names", "more", "is_interrupted"}}` | The same for files that changed while the gates ran. |
| `{"unseen": {"why"}}` | Why nook could not look at the files. |
