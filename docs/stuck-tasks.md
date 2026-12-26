# The tasks behind a dropped one

A task that [waits for another one](terminal-ui/board.md#a-task-that-waits-for-others) never starts if that one was dropped or cleaned, and neither do the tasks that wait for it. You decide what happens to all of them at once. Nook never chooses for you.

If tasks wait for the one that you close, `nook task drop` and `nook task clean` show them in a terminal and ask what to do. The terminal UI has [a dialog](terminal-ui/stuck-tasks.md) for the same. `nook task behind` does it later, and `nook status <task-id>` names that command for each task that is stuck:

```console
$ nook task behind 1
These wait for task 1 and never start by themselves:
task  waits            title
2     for it           Use the table
3     for it           Show the table
4     through another  Write the guide
x         do not wait       takes task 1 away from tasks 2, 3, with task 4 still behind
w <task>  wait for another  makes tasks 2, 3 wait for another task instead, with task 4 still behind
d         drop them all     drops tasks 2, 3, 4
Which way? Only enter changes nothing.
```

The list has every task that is stuck: those that wait for the dropped one itself, and those that wait only through another one. Below it are the three ways, and which tasks each of them changes.

| Answer | Option | What it does |
|---|---|---|
| `x` | `--do-not-wait` | The tasks that wait for the dropped one itself do not wait for it anymore |
| `w <task>` | `--wait-for <TASK_ID>` | The same tasks wait for another task instead |
| `d` | `--drop-all` | All of them are dropped, also those that wait only through another one. It asks first |
| `enter` | | Nothing is changed |

- **After the first two, the chain stays as it is.** If task 4 waits for task 2 and task 2 for the dropped task 1, only task 2 is changed, and task 4 goes on behind it. A task that waits for nothing anymore is Queued at once, unless [the changes of the others that it needs conflict](task-model.md#where-a-task-starts). The command says so then.
- **No way touches a task that has started.** One that was retried and waits again can still have the worktree of an earlier run. The first two ways change it like the others, but dropping all is refused then: drop that one by itself first, so that Nook can commit what is in its worktree. If only its branch is left, it is dropped with the others, and the branch stays. If Nook cannot tell whether the worktree is still there, for example because its disk is away, dropping all is refused too, and Nook names the path that it cannot read.
- **Nobody waits for a teardown.** To look for such a worktree, Nook must not be at work on another one of the project. If it still is after a few seconds, for example because another task is being closed, dropping all is refused, and nothing has changed. Try again when that is over.
- **All of them are changed, or none is.** If something is wrong, Nook says everything that is, and nothing has changed. This is so if the other task is closed, not in the project, or stuck itself behind another one, if tasks would wait for each other in a circle, or if a task waits because of [an issue that blocks its issue](terminal-ui/issues.md#issues-that-block-each-other), which ends only on GitHub.
- **You decide about the tasks that you saw.** If others wait by the time of your answer, for example because you were faster in another terminal, nothing is changed, and they are shown anew.
- **You can also retry the dropped task** with [`nook task retry`](resume.md). Then the others wait for it as before.

With an option, the command says what it changes and asks once. Without a terminal, for example in a script, it changes nothing unless you add `--yes`, and `nook task drop` only names the tasks that are stuck and the command for them.
