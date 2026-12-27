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
  - **Right after a run,** it can also mean that a file changed in the last minute and takes less than its length. Some file systems, such as ZFS, say only some seconds later what a new file takes. Nook measures once more about a minute later. A file with a hole looks the same, and then the second number is complete.
- **`not known how much can go`** often means that the `nook.toml` has a mistake, or that a directory in the output cannot be read. Nook tries again after an hour.
- **Nook measures after a run,** when the gates are done, and never during one, because the numbers would be old at once and the agent needs the disk. It measures the same worktree at most every 10 minutes, and once a day if nothing ran. Until then, the last numbers stay with their age, also after you change `reclaim`, and also if you remove something by hand. Nothing is measured because you look.
- **When Nook removes output,** the task has no number from that moment, so nothing is offered that is gone. Nook measures the worktree again right after that. If it measures others at that moment, they come first. Until then, the sum counts the worktree as `not fully measured`. If nothing could be removed, the last number comes back.
- **After a start of the daemon** there are no numbers until Nook has measured again, which begins at once.
- **What counts** is the space that the files take, not their length. A file with several names counts once, also in the sum if several worktrees have it, and only as something that can go if all its names are in those directories of the same worktree. Links are not followed. So a worktree that you moved elsewhere, with a link in its place, is not measured, and the sum counts it as `not fully measured`. Other file systems that are mounted in the worktree do not count. What Git keeps for the worktree in the repository does not count either.
- **On a disk that is away,** the worktrees keep the numbers from before, with their age. If a disk stops to answer while Nook measures, Nook waits 5 minutes for it. Then it measures no project with its worktrees and its repository on the same disks until that one answers again, and goes on with the others. If a project has only one of the two on that disk, Nook waits 5 minutes for it too. A file system that is mounted in a worktree and does not answer can hold up the disk of the worktree in the same way. No command and no screen waits for any of that.
- **While you clean or drop a task, or Nook closes a merged one,** the task has no number from the moment on at which its `teardown` can run. If the task cannot be closed after all, Nook measures the worktree again, because the teardown can have deleted output. If that just happened before, the new number can take up to 20 minutes. If the close is refused before its teardown, for example because another command holds the project, the last number stays all the time.
- **Open details and the open dialog of a project** show a new number as soon as Nook has it. The daemon tells it, so the terminal UI does not ask for it again and again, also not on [another machine](another-machine.md).

## What Nook took out and keeps

Nook moves output out of the worktree before it deletes it, and looks then whether you can need it, for example because somebody made a Git repository in it. If so, it moves it back. If something new is in its place by then, it goes next to that, with `.nook-kept` after its name, and Nook measures the worktree again. What is under that name counts in the numbers of `disk`, but not as something that can go.

Sometimes neither is possible: the daemon was killed before it had looked, or both names are taken. Then nobody knows whether you need it, so Nook never deletes it, also not when the task is dropped, cleaned, or merged. It moves it to `~/.nook/tmp/<project>/<task-id>.kept/`, and the task closes as always.

- **You find it** in the section `taken out of the worktree and kept` in the details of the task, in `nook status <task-id>`, and in [`kept_output`](../status-json.md#one-task) of the JSON output, also after the task is closed. If it is there when the task closes, the reason of the task names it too.
- **To be rid of it,** move what you need to another place and delete the rest. The section goes away when you open the details again, or the next time that Nook looks at the worktrees of the project, which it does after each run and at least every 10 minutes. The space that it takes is not in the numbers of `disk`, because it is not in the worktree.
- **If it cannot be moved there,** for example because the disk is full, it stays with the temporary files of the task, which Nook then does not delete either. The same places name it there, and Nook tries again later.
