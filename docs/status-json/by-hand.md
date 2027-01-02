# Commits that a person added

[The terminal UI page](../terminal-ui/by-hand.md) explains when a commit counts as that of a person, and how the gates run on it.

`by_hand` is a field of every task, in the list too. It describes what the branch has instead of `commit`, as of the last time nook looked. nook looks every 10 seconds, and when one task is shown. The field is null for a task that is active or closed, if the branch is at `commit`, and if nook has not looked yet.

| Field | Type | Meaning |
| --- | --- | --- |
| `commit` | string | The commit that the branch points to. |
| `commits` | array | The commits that nook did not record and that the base branch does not have, the oldest first, at most the newest 100. A merge is one commit. |
| `count` | number | How many there are, even if `commits` does not have all of them. 0 if the branch only caught up with the base branch or was moved back. |
| `from_base` | boolean | Whether the branch also has newer commits of the base branch that came without a merge commit, for example through a rebase. They are not included in `commits` and `count`. |
| `lost` | array | The commits of the task that the branch no longer has, the oldest first, at most the newest 100. Empty if the branch was not moved back or rewritten. |
| `after_run` | boolean | Whether the branch may have moved after the agent had ended. False if the last run did not reach its checks and the branch is where that run left it, or where the next daemon found it. While it is true, nook does not retry or resume the task by itself. |
| `is_from_run` | boolean | Whether the last run certainly left the branch like this: its agent, or its setup if the task had no agent yet. |

Each item of `commits` and `lost`:

| Field | Type | Meaning |
| --- | --- | --- |
| `hash` | string | The full hash. |
| `author`, `subject` | string | The name of the author and the first line of the message, each on one line and without control characters, at most 200 characters before those are escaped. |
| `by` | string | Only in `commits`: `person`, `agent`, or `unknown` if nook cannot tell. |

`commits_by_hand`, `has_base_commits`, and `worktree_now` are fields of [one task](../status-json.md#one-task).

`commits_by_hand` has items of the same form as `commits`. They are the commits that are not from the agent and that a run of the task continued with, in the order in which nook found them. A commit that is in neither the branch nor `commit` anymore is left out: a person undid it, or the agent dropped or rewrote it.

A commit of the task that is in neither `commits_by_hand` nor `by_hand` is from the agent, or from nook, which commits the agent's changes. If `has_base_commits` is true, it can also be a commit of the base branch: a run continued with `from_base`, and nook does not say which commits those are.

`worktree_now` is what currently keeps the checks from running on the new commits. It is null if nook knows of nothing that does, and for a task that is active or closed:

| Field | Type | Meaning |
| --- | --- | --- |
| `uncommitted` | array | The files with uncommitted changes, without ignored files, at most ten. |
| `more` | number | How many more there are. |
| `in_the_way` | string or null | A text for people that says that another branch or none is checked out, or that a merge or a rebase is not finished. |
| `not_known` | string or null | A text for people that says why nook could not find out any of this, or whether there are new commits. In that case, the other fields say nothing. |
