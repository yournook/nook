# What is on the disk

The section `disk` in the details of a task says what its worktree takes, how much of that Nook can remove before the worktree goes, and how old the numbers are:

```
6.1 GB, up to 5.8 GB can go       3m ago
```

The dialog of a project, `e` in [the list of projects](projects.md), has the sum of its worktrees. A closed task counts too if its worktree is still there:

```
disk     41 GB in 8 worktrees, up to 38 GB can go, the oldest 3h ago
```

`nook status <task-id>` and `nook status` say the same, and [the JSON output](../status-json/disk.md) has the numbers.

- **What can go** are the directories in `reclaim` of `[worktree]`. Nook [removes them by itself](../security-model.md#what-nook-protects) when nobody has used the task for a while, or as soon as the disk is short and a task waits for that. Without `reclaim`, there is nothing to reclaim.
- **`up to`** is there because the files can be clones of others, such as those of a cache. Then [much less comes free](../platform-behavior.md#17-what-a-task-leaves-on-the-disk-482) than they seem to take.
- **`counted but not complete`** means that something could not be read, that the worktree changed while Nook measured, or that the path of a directory in it is longer than the system looks up, which is about 1,000 bytes on macOS and 4,000 on Linux. It can take more than the number says. The sum counts such worktrees as `not fully measured`, and also those that have no number yet. Nook tries again after an hour.
- **`not known how much can go`** often means that the `nook.toml` has a mistake, or that a directory in the output cannot be read. Nook tries again after an hour.
- **Nook measures after a run,** when the gates are done, and never during one, because the numbers would be old at once and the agent needs the disk. It measures the same worktree at most every 10 minutes, and once a day if nothing ran. Until then, the last numbers stay with their age, also after you change `reclaim`, and also if you remove something by hand. Nothing is measured because you look.
- **When Nook removes output,** the task has no number from that moment, so nothing is offered that is gone. Nook measures the worktree again right after that. If it measures others at that moment, they come first. Until then, the sum counts the worktree as `not fully measured`. If nothing could be removed, the last number comes back.
- **After a start of the daemon** there are no numbers until Nook has measured again, which begins at once.
- **What counts** is the space that the files take, not their length. A file with several names counts once, also in the sum if several worktrees have it, and only as something that can go if all its names are in those directories of the same worktree. Links are not followed. So a worktree that you moved elsewhere, with a link in its place, is not measured, and the sum counts it as `not fully measured`. Other file systems that are mounted in the worktree do not count. What Git keeps for the worktree in the repository does not count either.
- **On a disk that is away,** the worktrees keep the numbers from before, with their age. If a disk stops to answer while Nook measures, Nook waits 5 minutes for it. Then it measures no project with its worktrees and its repository on the same disks until that one answers again, and goes on with the others. If a project has only one of the two on that disk, Nook waits 5 minutes for it too. A file system that is mounted in a worktree and does not answer can hold up the disk of the worktree in the same way. No command and no screen waits for any of that.
- **Open details and the open dialog of a project** ask the daemon every 5 seconds for its last numbers. So they show a change of these a few seconds later.
