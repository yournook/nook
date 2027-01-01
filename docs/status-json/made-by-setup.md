# What the setup made

These are fields of [one task](../status-json.md#one-task).

Each item of `made_by_setup` is a file or a directory that `worktree.setup` made in the worktree and that Git does not ignore. It is [not part of the change](../task-model.md#what-the-setup-made), and the state of the task does not depend on it. The list shows what was there when the setup ended. It is empty for a dropped task until a retry prepares a new worktree.

| Field | Type | Meaning |
| --- | --- | --- |
| `ignore` | string | The line for the `.gitignore` in the root of the repository that makes Git ignore it, such as `/shelf.egg-info/`. It can contain control characters. |
| `as_a_whole` | boolean | Whether nook left out a directory without looking at each file. If true, nothing in it is part of the change, unless it was committed. If false, a file in it counts once it changes. |
