# What Nook took out of a worktree and keeps

Nook moves output out of the worktree before it deletes it, and looks then whether you can need it, for example because somebody made a Git repository in it. If so, it moves it back. If something new is in its place by then, it goes next to that, with `.nook-kept` after its name.

Sometimes neither is possible: the daemon was killed before it had looked, or both names are taken. Then nobody knows whether you need it, so Nook never deletes it, also not when the task is dropped, cleaned, or merged. It moves it to `~/.nook/tmp/<project>/<task-id>.kept/`, and the task closes as always.

- **You find it** in the section `Taken out of the worktree and kept` in the details of the task, in `nook status <task-id>`, and in [`kept_output`](../status-json.md#one-task) of the JSON output, also after the task is closed. If it is there when the task closes, the reason of the task names it too.
- **To be rid of it,** move what you need to another place and delete the rest. The section is gone when you open the details again.
- **If it cannot be moved there,** for example because the disk is full, it stays with the temporary files of the task, which Nook then does not delete either. The same places name it there, and Nook tries again later.
