# What is on the disk

[The page about the terminal UI](../terminal-ui/disk.md) says when Nook measures and what counts. A command never makes it measure: the numbers are as old as they say.

`disk` of [one task](../status-json.md#one-task) is about its worktree. It is null if there is none, if there is a link in its place, and until Nook has measured it. It becomes null again when Nook removes output from the worktree or begins with the `teardown` to close the task, until Nook has measured it anew:

| Field | Type | Meaning |
| --- | --- | --- |
| `bytes` | number | What the worktree takes on the disk. |
| `is_complete` | boolean | Whether that is everything. If it is false, something in the worktree could not be read or changed while Nook measured, or the path of a directory in it is longer than the system looks up, which is about 1,000 bytes on macOS and 4,000 on Linux. It is also false if a file that changed in the last minute took less than its length, because [some file systems](../terminal-ui/disk.md) say only some seconds later what a new file takes. Then it can take more than `bytes`, and less if something was removed meanwhile. |
| `reclaimable_bytes` | number or null | How much of `bytes` is in directories that Nook can remove before the worktree goes, see `reclaim` of `[worktree]`. At most this much comes free: the files can be clones of others, and then it is much less. It is 0 for a closed task. Null if Nook could not find it out, for example because a directory in the output cannot be read. |
| `measured_at_ms` | number | When Nook began to measure, in milliseconds since 1970. |

`disk` next to [`tasks`](../status-json.md#all-tasks) is about the worktrees of all tasks of the project, also of closed ones whose worktree is still there:

| Field | Type | Meaning |
| --- | --- | --- |
| `worktrees` | number | How many worktrees there are. Nook looks after each run and every 10 minutes, so one that somebody removes by hand counts until then. |
| `incomplete` | number | For how many of them the size is missing or not complete. If it is not 0, `bytes` is not all. |
| `bytes` | number | The sum of the sizes that are known. A file that several worktrees have counts once, so it can be less than the sum of `bytes` of the tasks. |
| `reclaimable_bytes` | number | The sum of what is known of `reclaimable_bytes`. |
| `reclaimable_unknown` | number | For how many of the worktrees with a complete size `reclaimable_bytes` is null. |
| `oldest_measured_at_ms` | number or null | When the oldest of the numbers was measured, in milliseconds since 1970, or null if none was. |
