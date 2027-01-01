# What nook took out of a worktree and keeps

Before nook deletes output, it moves it out of the worktree and checks whether you may need it, for example because somebody made a Git repository in it. If so, nook moves it back. If something new is in its place by then, the output goes next to that, with `.nook-kept` after its name.

Sometimes neither is possible: the daemon was killed before it had checked, or both names are taken. Then nobody knows whether you need the output, so nook never deletes it, not even when the task is dropped, cleaned, or merged. It moves the output to `~/.nook/tmp/<project>/<task-id>.kept/`, and the task closes as always.

- **You find it** in the section `Taken out of the worktree and kept` in the details of the task, in `nook status <task-id>`, and in [`kept_output`](../status-json.md#one-task) of the JSON output, even after the task is closed. If it is there when the task closes, the reason of the task names it too.
- **To get rid of it,** move what you need to another place and delete the rest. The section is gone when you open the details again.
- **If nook can't move it there,** for example because the disk is full, it stays with the temporary files of the task, which nook then doesn't delete either. The same places name it there, and nook tries again later.
