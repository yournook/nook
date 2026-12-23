# When a task starts

These fields say in which order the tasks of a project start. [The rules of a task](../task-model.md#which-task-is-next) has the rules.

`turn` is a field of every task, and null unless the task is `waiting` or `queued`:

| Field | Type | Meaning |
| --- | --- | --- |
| `since_ms` | number | Since when it has waited to start, in milliseconds since 1970 in UTC: when it was created, or when the retry or the fix was asked for. |
| `place` | number or null | Its place in the order in which the tasks start, from 1, if every task passes before the next one starts. With several slots, a task that waits for another one can be overtaken. Null if it waits for a task that ended and is not `passed` or `merged`, directly or through others. |
| `taken_over` | object or null | The priority that counts instead of its own, if a task with a higher one waits for it. `priority` is that priority, and `from` is the ID of the task that has it. |
| `stuck_behind` | array | The `dropped` and `cleaned` tasks that it waits for, directly or through others, each with the ID of the `task` and its `state`. If there are any, the task needs the user: `nook task change --not-after` takes a dependency away, and `nook task drop` gives the task up too. |

`next` is a field next to `tasks`, and null if no task has a `place`:

| Field | Type | Meaning |
| --- | --- | --- |
| `task` | number | The ID of the task whose `place` is 1. |
| `reason` | string | Why it has not started yet: the slots are in use, or what it waits for. The wording can change. |
