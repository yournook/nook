# What a step leaves running

When the setup, the agent, a gate, or the teardown ends, nook stops every process in its process group. A process that moved to another group or session goes on. If there is one, the details of the task have a section `Still ran afterwards` under `More`, with one item for each step that left something. The item shows the process IDs and the commands:

```
4242  /usr/bin/java -Xmx512m org.gradle.launcher.Daemon
```

`nook status <task-id>` has the same list, and `nook status <task-id> --json` has it as [`left_running`](../status-json/left-running.md).

- **nook does not stop them before the worktree goes,** for example when you drop the task. [Then it does](../security-model.md#what-nook-protects). Until then, the task passes or fails as it would without them. Some build tools leave a daemon running on purpose, so that the next build is faster.
- **If you do not want a process,** stop it with `kill <pid>`, and change the gate so that it stops what it starts. Processes that pile up slow every other task down.
- **It is what nook saw when the step ended.** nook does not look again, so a process can have ended since.
- **`(may be another program)`** is there after a crash of the daemon. The process has the ID of the process group of the step, but the process that nook started for the step has ended, and nothing else tells whose it is, or the system still did not say it [after 5 minutes](../resume.md#after-the-daemon-stopped-unexpectedly). For a teardown, and for a task that you stopped in these 5 minutes, nook lists it at once, and still stops it if the system says by then that it is of the step, unless nook could not note when that step started. So it can be a rest of the step, or for example a shell that got the ID later. nook lets it go on, also when the worktree goes, unless its environment names the task by then. So look what it is before you stop it. The temporary files of the task [stay until the computer starts again](../security-model.md#what-nook-protects), because it may need them. A process that an old version of nook recorded says the same.
- **`Something that nook could not find`** means that something still ran, but not which process, for example because it runs as another user. The temporary files of the task then [stay until the computer starts again](../security-model.md#what-nook-protects), because it may still need them.
- **nook does not notice every process.** A program that closes the files that it inherits, as many daemons do when they start, is not listed. The [platform notes](../platform-behavior.md#16-what-a-step-leaves-running-258) say why.
- There is no setting for programs that may stay.
