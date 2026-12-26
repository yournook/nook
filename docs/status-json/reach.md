# What an agent can read

A task reads [only its own project](../terminal-ui/reach.md), unless the agent of a group made it. These fields say which projects such a task reads, and what its agents found there.

`reach` is a field of [one task](../status-json.md#one-task), and null for a task that reads only its own project. It stays as it was when the task was made, also if the group changes or is gone:

| Field | Type | Meaning |
| --- | --- | --- |
| `group` | string or null | What the group was called whose projects these are, or null if they were all projects of Nook. |
| `projects` | array | The projects, in the order in which they were added to Nook. The project of the task is one of them. |

Each item of `projects`:

| Field | Type | Meaning |
| --- | --- | --- |
| `name` | string | The internal name of the project, as in `project`. |
| `label` | string | The name that was shown for it then. |

`repositories` is a field of [each run of the agent](agent-runs.md). It is what Nook found right before that agent started, without the project of the task. Null if the task has no `reach`, and before the agent starts:

| Field | Type | Meaning |
| --- | --- | --- |
| `given` | array | The repositories that the agent can read. |
| `missing` | array | Those that it started without. |

Each item of `given` and of `missing` has the `name` and the `label` of the project, as above. An item of `given` also has these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `dir` | string | The directory of the clone, without symbolic links in its path. |
| `commit` | string or null | The commit that was checked out there, or null if there was none yet. |
| `branch` | string or null | The branch that was checked out there, or null if there was only a commit. |
| `is_changed` | boolean | Whether there were changes that were not committed, or new files. The agent sees them. Changes in the files of a submodule do not count. |

An item of `missing` has a `reason` instead: why the agent did not get it, for people. Its wording can change.
