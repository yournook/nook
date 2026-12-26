# What a step leaves running

When the setup, the agent, a gate, or the teardown ends, Nook stops every process in its process group. A process that moved to another group or session goes on. If there is one, the details of the task have a section `still ran afterwards`, with one item for each step that left something. The item shows the process IDs and the commands:

```
4242  /usr/bin/java -Xmx512m org.gradle.launcher.Daemon
```

`nook status <task-id>` has the same list, and `nook status <task-id> --json` has it as [`left_running`](../status-json/left-running.md).

- **Nook does not stop them before the worktree goes,** for example when you drop the task. [Then it does](../security-model.md#what-nook-protects). Until then, the task passes or fails as it would without them. Some build tools leave a daemon running on purpose, so that the next build is faster.
- **If you do not want a process,** stop it with `kill <pid>`, and change the gate so that it stops what it starts. Processes that pile up slow every other task down.
- **It is what Nook saw when the step ended.** Nook does not look again, so a process can have ended since.
- **After a crash of the daemon,** a `teardown` in the list may be another program. What is listed has the ID of the process group of the teardown, but the process that Nook started for it has ended. So it can be a rest of the teardown, or for example a shell that got the ID later. Nook lets it go on.
- **`something that Nook could not find`** means that something still ran, but not which process, for example because it runs as another user. The temporary files of the task then [stay until the computer starts again](../security-model.md#what-nook-protects), because it may still need them.
- **Nook does not notice every process.** A program that closes the files that it inherits, as many daemons do when they start, is not listed. The [platform notes](../platform-behavior.md#16-what-a-step-leaves-running-258) say why.
- There is no setting for programs that may stay.
