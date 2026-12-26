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
- **`counted but not complete`** means that something could not be read, or that the worktree changed while Nook measured. It can take more than the number says. The sum counts such worktrees as `not fully measured`, and also those that have no number yet. Nook tries again after an hour.
- **`not known how much can go`** often means that the `nook.toml` has a mistake.
- **Nook measures after a run,** when the gates are done, and never during one, because the numbers would be old at once and the agent needs the disk. It measures the same worktree at most every 10 minutes, and once a day if nothing ran. Until then, the last numbers stay with their age, also after you change `reclaim`. Nothing is measured because you look.
- **After a start of the daemon** there are no numbers until Nook has measured again, which begins at once.
- **What counts** is the space that the files take, not their length. A file with several names counts once, also in the sum if several worktrees have it, and only as something that can go if all its names are in those directories. Links are not followed, and other file systems that are mounted in the worktree do not count. What Git keeps for the worktree in the repository does not count either.
- **On a disk that is away,** the worktrees keep the numbers from before, with their age. It holds up nothing else.
- **The details** show a new number at most a minute after Nook has measured. The dialog of a project shows the sum as it was when you opened it, and only its age goes on.
