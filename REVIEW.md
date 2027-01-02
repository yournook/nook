# Review of keep-what-a-teardown-and-a-dying-daemon-leave (811c0202)

Early version. Verdict so far: **after corrections**, because of finding 1.

## 1. After a teardown that did not finish, the next drop commits what Git ignored to the branch

`run/worktree/teardown.rs:163`, `run/worktree/drop_task.rs:346`. Ran it. The list of ignored files is
made anew at each try and kept nowhere. If a first try ends after the teardown has removed the
`.gitignore`, the second drop commits the `.env` to the branch of the task.
