# What a step leaves running

When the setup, the agent, a gate, or the teardown ends, nook stops every process in its process group. A process that moved to another group or session keeps running. If there is one, the details of the task have a section `Still ran afterwards` under `More`, with one item for each step that left something. The item shows the process IDs and the commands:

```
4242  /usr/bin/java -Xmx512m org.gradle.launcher.Daemon
```

`nook status <task-id>` has the same list, and `nook status <task-id> --json` has it as [`left_running`](../status-json/left-running.md).

- **nook doesn't stop them until it removes the worktree,** for example when you drop the task. [Then it does](../security-model.md#what-nook-protects). Until then, the task passes or fails as it would without them. Some build tools leave a daemon running on purpose, so that the next build is faster.
- **If you don't want a process,** stop it with `kill <pid>`, and change the gate so that it stops what it starts. Processes that pile up slow down every other task.
- **The list is what nook saw when the step ended.** nook doesn't look again, so a process can have ended since.
- **`(may be another program)`** appears after a crash of the daemon. The process has the ID of the process group of the step, but the process that nook started for the step has ended. Either nothing else tells whose it is, or the system still didn't say it [after 5 minutes](../resume.md#after-the-daemon-stopped-unexpectedly). So it can be left over from the step, or it can be a shell, for example, that got the ID later. Check what it is before you stop it.
  - For a teardown, and for a task that you stopped in these 5 minutes, nook lists the process at once. If the system says by then that it belongs to the step, nook still stops it, unless nook couldn't note when that step started.
  - nook lets the process run, even when the worktree is removed, unless its environment names the task by then.
  - If it may be left from a teardown, an update of the task [after a merge](../task-model.md#the-pull-request-of-a-later-task) waits until it has ended, and so does a task [in the queue](../task-model.md#what-else-holds-a-task-back). If it is another program, drop the task and retry it instead. A merged task waits too before nook closes it, but `nook task clean <task-id>` closes it at once.
  - The temporary files of the task [stay until the computer starts again](../security-model.md#what-nook-protects), because the process may need them.
  - A process that an old version of nook recorded says the same.
- **`Something that nook could not find`** means that something was still running, but nook doesn't know which process, for example because it runs as another user. The temporary files of the task then [stay until the computer starts again](../security-model.md#what-nook-protects), because it may still need them.
- **nook doesn't notice every process.** If a program closes the files that it inherits, as many daemons do when they start, it isn't listed. The [platform notes](../platform-behavior.md#16-what-a-step-leaves-running-258) say why.
- There is no setting to allow programs to stay.
