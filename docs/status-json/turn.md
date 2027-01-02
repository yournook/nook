# When a task starts

These fields give the order in which the tasks of a project start. [The rules of a task](../task-model.md#which-task-is-next) explains how it is decided.

`turn` is a field of every task, and null unless the task is `waiting` or `queued`:

| Field | Type | Meaning |
| --- | --- | --- |
| `since_ms` | number | When it began to wait for its start, in milliseconds since 1970 in UTC: when it was created, or when the retry or the fix was requested. |
| `place` | number or null | Its place in the order in which the tasks start, counted from 1, if every task passes before the next one starts. With several slots, a task that waits for another one can be overtaken. Null if it waits, directly or through others, for an issue without a task, or for a task that ended and is not `passed` or `merged`. Null if there is a `conflict`. Also null if its pull request was closed and [you have not decided](../terminal-ui/pull-requests.md#a-pull-request-that-was-closed), and for a task that needs a task in that situation. |
| `taken_over` | object or null | The priority that counts instead of its own, if a task with a higher priority waits for it. `priority` is that priority, and `from` is the ID of the task that has it. |
| `stuck_behind` | array | The `dropped` and `cleaned` tasks that it waits for, directly or through others, each with the ID of the `task` and its `state`. If there are any, the task needs the user: `nook task change --not-after` removes a dependency, and `nook task drop` gives up this task too. |
| `conflict` | object or null | Why the task is `waiting` although every task that it needs is done: [their changes conflict](../task-model.md#where-a-task-starts). The task needs the user, unless `held_back_by` has a task, which then runs again. Null if no conflict was found. |
| `same_files` | array | The IDs of the running tasks that [may change the same files](../task-model.md#what-else-holds-a-task-back). The task does not start until they have ended, and others go first. This does not change its `place`. Empty for a conversation, and for a task that is `waiting`. |
| `teardown_group` | number or null | The ID of the process group of a teardown that [may still run](../task-model.md#what-else-holds-a-task-back) in the worktree since an earlier daemon was killed. The task does not start until it has ended, and others go first. Null for a conversation, and for a task that is `waiting`. |

`conflict`:

| Field | Type | Meaning |
| --- | --- | --- |
| `tasks` | array | The tasks whose changes conflict, ordered by ID, as they were when nook tried to merge them. Each has the ID of the `task`, its `state`, which is `passed` or `merged`, and its `commit`, or null if it has none. |
| `files` | array | The paths of the files in conflict, relative to the root of the repository. |

`next` is a field next to `tasks`, and null if no task has a `place`:

| Field | Type | Meaning |
| --- | --- | --- |
| `task` | number | The ID of the task with the lowest `place` among those without `same_files` and `teardown_group`, or among all if there is none. |
| `reason` | string | Why it has not started yet: which [limit](../task-model.md#what-else-holds-a-task-back) is reached, or what it is waiting for, such as `the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB`. It describes the current moment. The wording can change. |
