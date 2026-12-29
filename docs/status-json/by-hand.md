# Commits that a person added

[The terminal UI page](../terminal-ui/by-hand.md) says when a commit counts as that of a person, and how the gates run on it.

`by_hand` is a field of every task, also in the list. It is what the branch has instead of `commit`, as Nook found it last: every 10 seconds, and when one task is shown. It is null for a task that is active or closed, if the branch is at `commit`, and if Nook has not looked yet.

| Field | Type | Meaning |
| --- | --- | --- |
| `commit` | string | The commit that the branch points to. |
| `commits` | array | The commits that Nook did not record and that the base branch does not have, the oldest first, at most the newest 100. A merge is one commit. |
| `count` | number | How many there are, also if `commits` does not have all of them. 0 if the branch only caught up with the base branch or was moved back. |
| `from_base` | boolean | Whether the branch also has newer commits of the base branch that came without a merge commit, for example with a rebase. They are not in `commits` and `count`. |
| `lost` | array | The commits of the task that the branch does not have anymore, the oldest first, at most the newest 100. Empty if it was not moved back or rewritten. |
| `after_run` | boolean | Whether the branch may have moved after the agent had ended. False if the last run did not get to its checks and the branch is where that run left it, or where the next daemon found it. While it is true, Nook does not retry or resume the task by itself. |

Each item of `commits` and `lost`:

| Field | Type | Meaning |
| --- | --- | --- |
| `hash` | string | The whole hash. |
| `author`, `subject` | string | The name of the author and the first line of the message, each on one line and without control characters, at most 200 characters before those are escaped. |
| `by` | string | Only in `commits`: `person`, `agent`, or `unknown` if Nook cannot tell. |

`commits_by_hand`, `has_base_commits`, and `worktree_now` are fields of [one task](../status-json.md#one-task).

`commits_by_hand` has the same items as `commits`. They are those that a run of the task went on with and that are not from the agent, in the order in which Nook found them. One that neither the branch nor `commit` has anymore is not in it: a person undid it, or the agent dropped or rewrote it. A commit of the task that is not in it, nor in `by_hand`, is from the agent, or from Nook for its changes. If `has_base_commits` is true, it can also be one of the base branch: a run went on with `from_base`, and Nook does not say which commits those are.

`worktree_now` is what keeps the checks from running on the new commits now. It is null if Nook knows of nothing that does, and for a task that is active or closed:

| Field | Type | Meaning |
| --- | --- | --- |
| `uncommitted` | array | The files with changes that are not committed, without ignored ones, at most ten. |
| `more` | number | How many more there are. |
| `in_the_way` | string or null | That another branch or none is checked out, or that a merge or a rebase is not finished, for people. |
| `not_known` | string or null | Why Nook could not find out any of this, or whether there are new commits, for people. Then the other fields say nothing. |
| `push_waits` | string or null | Why the gates have not started by themselves yet, although the commits [are pushed](../terminal-ui/by-hand.md#push-your-commits), for people. Nook tries again. |
