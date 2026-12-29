# What a task conflicts with

These are fields of [one task](../status-json.md#one-task). [The page about the terminal UI](../terminal-ui/conflicts.md) says what Nook compares and when. It is a hint, and nothing in Nook relies on it.

`conflicts` is null if the task has nothing that could conflict: it has not started or has changed nothing, or it is merged, cleaned, or dropped.

| Field | Type | Meaning |
| --- | --- | --- |
| `looked_at_ms` | number or null | When Nook looked last, in milliseconds since 1970, or null if it has not since the daemon started. |
| `not_known` | string or null | Why Nook does not know all conflicts of the task, for people. There can be more then than in `with`, so an empty `with` does not mean that there is none. Null if it knows all of them as of the last look. |
| `with` | array | What the task conflicts with: the base branch first, and then the other tasks, ordered by ID. Empty if nothing was found. |

Each item of `with`:

| Field | Type | Meaning |
| --- | --- | --- |
| `base` | string | The name of the base branch. |
| `task` | object or null | The other task, or null if the conflict is with the base branch. |
| `files` | array | The paths of the first ten files in conflict, relative to the root of the repository. They can have control characters in them. |
| `more_files` | number | How many more there are. |
| `comes` | string | When somebody has to solve it. `after_a_merge`: once one of the two tasks is merged, for the other one. `after_the_agent`: once the base branch is taken in, before the gates or with the pull request. `being_solved`: the agent of this task solves it now, because Nook [asked it to](../task-model.md#a-conflict-with-the-base-branch). `after_another_run`: after the next run of the agent or with the pull request. `now`: the gates or GitHub have found it, and `nook task fix` lets the agent solve it. |

`task` has the `id`, the `title`, and the `state` of the other task as it is now, and in `pull_request` the number of its pull request, or null if it has none. The title can have control characters in it.
