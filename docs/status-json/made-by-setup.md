# What the setup made

These are fields of [one task](../status-json.md#one-task).

Each item of `made_by_setup` is a file or a directory that `worktree.setup` made in the worktree and that Git does not ignore. It is [no part of the change](../task-model.md#what-the-setup-made), and the state of the task does not depend on it. The list is what was there when the setup ended. It is empty for a dropped task until a retry prepares a new worktree.

| Field | Type | Meaning |
| --- | --- | --- |
| `ignore` | string | The line for the `.gitignore` in the root of the repository that makes Git ignore it, such as `/shelf.egg-info/`. It can have control characters in it. |
| `as_a_whole` | boolean | Whether Nook left out a directory without a look at each file. Then nothing in it is a part of the change, unless it was committed. Otherwise a file in it counts once it changes. |
