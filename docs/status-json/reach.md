# What an agent can read

A task reads [only its own project](../terminal-ui/reach.md), unless the lead of a group made it. These fields say which projects such a task reads, and what its agents found there.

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

`repositories_changed` is a field of each run of the agent, too. It has those of the `given` ones that [were not as before](../terminal-ui/reach.md#if-another-repository-changed) when the agent had ended, and those of which Nook does not know that. Empty if all of them were as before. Null if the agent could read none, and until Nook has compared them. It stays when the task goes on. Nook does not know who made a change. Each item has the `name` and the `label` of the project, and these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `dir` | string | The directory of the clone, as above. |
| `refs` | array | Each branch, tag, setting, and hook that changed, ordered by name. Each has `name`, `old`, and `new`, as [the subject of the type `ref`](judgment.md) has them. A stash that is gone has the name `refs/stash` and its commit in `old`, and there can be several. The name is `the checked out branch` if another one is checked out now. |
| `files` | array | The paths of the changed files, relative to the root of the clone, ordered, at most 20. A file also counts if something else is staged. |
| `more_files` | number | How many other files changed. |
| `not_compared` | string or null | Why Nook does not know what else changed, for people, or null if it does. The wording can change. If it is not null, `files` is empty. So is `refs`, unless a setting or a hook changed: Nook [does not look at the files](../terminal-ui/reach.md#if-another-repository-changed) then, and `refs` has the settings, hooks, branches, and tags. |

The names in `refs` and `files` are on one line. A line break is a space, and a control character is written as `\u{1b}`.
