# When a task starts

These fields say in which order the tasks of a project start. [The rules of a task](../task-model.md#which-task-is-next) has the rules.

`turn` is a field of every task, and null unless the task is `waiting` or `queued`:

| Field | Type | Meaning |
| --- | --- | --- |
| `since_ms` | number | Since when it has waited to start, in milliseconds since 1970 in UTC: when it was created, or when the retry or the fix was asked for. |
| `place` | number or null | Its place in the order in which the tasks start, from 1, if every task passes before the next one starts. With several slots, a task that waits for another one can be overtaken. Null if it waits for a task that ended and is not `passed` or `merged`, or for an issue without a task, directly or through others, or if there is a `conflict`. Null too if its pull request was closed and [its drop by a rule was refused](../terminal-ui/closed-pull-requests.md), and for a task that needs such a one. |
| `taken_over` | object or null | The priority that counts instead of its own, if a task with a higher one waits for it. `priority` is that priority, and `from` is the ID of the task that has it. |
| `stuck_behind` | array | The `dropped` and `cleaned` tasks that it waits for, directly or through others, each with the ID of the `task` and its `state`. If there are any, the task needs the user: `nook task behind` plans [all the tasks behind such a task](../stuck-tasks.md) again at once. For this one alone, `nook task change --not-after` takes a dependency away, and `nook task drop` gives the task up too. |
| `conflict` | object or null | Why the task is `waiting` although every task that it needs is done: [their changes conflict](../task-model.md#where-a-task-starts). The task needs the user, unless `held_back_by` has a task, which then runs again. Null if no conflict was found. |
| `same_files` | array | The IDs of the tasks that run and [may change the same files](../task-model.md#what-else-holds-a-task-back). The task does not start before they have ended, and others go first. It does not change its `place`. Empty for a conversation, and for a task that is `waiting`. |

`conflict`:

| Field | Type | Meaning |
| --- | --- | --- |
| `tasks` | array | The tasks whose changes conflict, ordered by ID, as they were when Nook tried to merge them. Each has the ID of the `task`, its `state`, which is `passed` or `merged`, and its `commit`, or null if it has none. |
| `files` | array | The paths of the files in conflict, relative to the root of the repository. |

`next` is a field next to `tasks`, and null if no task has a `place`:

| Field | Type | Meaning |
| --- | --- | --- |
| `task` | number | The ID of the task with the lowest `place` among those without `same_files` that neither [a rule about a closed pull request](../terminal-ui/closed-pull-requests.md) nor [the stop of the automatic retries](../terminal-ui/stopped-retries.md) keeps from starting now, or among all if there is none. |
| `reason` | string | Why it has not started yet: which [limit](../task-model.md#what-else-holds-a-task-back) is reached, or what it waits for, such as `the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB`. If its pull request was closed and a rule may drop the task, that follows after a semicolon, or is all of it. It is about this moment. The wording can change. |
