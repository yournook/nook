# The issues that nook reads

`issues` is a field of [all tasks](../status-json.md#all-tasks). It says how far nook has read [the issues with the label](../terminal-ui/issues.md#tasks-from-a-label) of the project, and which of them have no task:

| Field | Type | Meaning |
| --- | --- | --- |
| `repository` | string or null | The repository on GitHub that the issues are from, as `owner/name`, or null if nook has not found it yet. |
| `label` | string | The label that the issues have. |
| `last_read_ms` | number or null | When nook last read the whole list, in milliseconds since 1970 in UTC, or null if it has not yet. |
| `problem` | string or null | Why nook could not read everything it asked for the last time, or null if it could. The wording can change. |
| `no_tasks` | string or null | Why no issue gets a task, although nook read them: Git is [too old](../install.md#where-it-runs). The reason is given once here, and these issues are not in `left_out`. Null if nothing is in the way, or if no issue was ready for a task. If nook has not been able to read the issues since, this is as old as the last list. The wording can change. |
| `left_out` | array | The open issues with the label that would have a task if nothing prevented it. |
| `circles` | array | The circles in which issues, or tasks because of their issues, would wait for each other, each as a text such as `#7 needs #9 needs #7`. What their tasks wait for stays unchanged. |

Each item of `left_out`:

| Field | Type | Meaning |
| --- | --- | --- |
| `number` | number | Its number in the repository. |
| `title` | string | Its title. |
| `reason` | string | Why it has no task. The wording can change. |
| `needs_agreement` | boolean | Whether it waits until a person [agrees to its text](../terminal-ui/issues.md#an-issue-of-somebody-else). |

## What blocks an issue

`blocked_by` is a field of every task. Each item is an issue on GitHub that blocks the issue of the task:

| Field | Type | Meaning |
| --- | --- | --- |
| `repository` | string or null | Its repository as `owner/name`, or null if it is that of the project. |
| `number` | number | Its number there. |
| `status` | string | `task` if it has a task, which has to pass. Otherwise `open`, `completed`, `not_planned` if it was closed as not planned or as a duplicate, or `unreadable` if GitHub does not say what became of it. The task waits for every status except `completed`, and `not_planned` needs a person. |
| `task` | number | For `task`, the ID of that task. |
| `base_commit` | string or null | For `completed`, a commit of the default branch on GitHub. The task starts from at least this commit. Null if the issue is in another repository. |
| `why` | string | For `unreadable`, why. The wording can change. |
