# What an agent can read

A task reads only its own project. Nook gives its agent no other repository, and you cannot choose one, neither in the dialog for a new task nor with `nook run`.

One kind of task is to read more: one that the agent of a [group](groups.md) makes reads the other projects of the group too. **There is no agent of a group yet,** so no task of yours reads another project so far. This page says how it works once there is one.

## In the details of such a task

The first row says which projects it reads, and whose agent made it:

```text
reads app, api · from the agent of shop
```

- **The list is from when the task was made.** A project that joins the group later is not added, and the row stays when the group is gone.
- **If the agent started without a project, the row says which and why,** such as `without web: it was removed from Nook`. In a narrow terminal, the end of it can be cut off.
- `nook status <id>` has the whole list as `reads`. For each run it also lists the other projects, with the directory, the commit, and the branch that the agent saw there, or why it did not get one.
- A task without this row reads only its own project.

## What the agent gets

**It reads your clone as it is,** on whatever branch that is, with the changes that are not committed. Nook switches, pulls, and cleans nothing there. Right before each run, it looks at the clones and tells the agent which commit and which branch it sees, and whether something is not committed. Changes in the files of a submodule do not count. If you [stop the project](projects.md#stopping) of the task during that look, the agent does not start. Once you start the project again, Nook looks again, so the agent is told what is there then. What you change meanwhile, there or in the repository of the task, does not count as a change by the agent.

**An agent that starts without a text is told nothing,** as in a conversation that you resume without writing one. The row and `nook status <id>` still tell you.

The agent starts without a project, and is told so, if

- the project was removed from Nook,
- its clone was moved or deleted, or cannot be read,
- the look at its clone took longer than a minute, for example because a network disk does not answer,
- Nook knows only its Git directory and not where its files are, as for a bare repository,
- its clone is around the worktree of the task or around the Git directory that the task needs, because the agent has to change these,
- for Codex, its sandbox lets commands write in the clone, as [the table](#what-each-agent-can-do) says, or
- the path of the clone has a character that the agent cannot be told about: for Claude Code one of `* ? [ ] { } ( ) \`, and for every agent one that is not UTF-8.

## What each agent can do

| Kind | Reads other projects | What keeps it from changing them |
|---|---|---|
| `claude-code` | Yes. Nook adds rules to its `--settings` that allow it to read these directories. If its `args` have `--restricted`, as `nook init` writes them, Nook also adds `--add-dir`, because the agent sees only its own directories otherwise. | Rules that deny its tools every edit there, whatever your `args` allow. The hook of Nook refuses such an edit too. With [`sandbox = true`](agents.md#the-sandbox), or with a sandbox that your own `--settings` in the `args` turn on, commands cannot write there either, also if a directory around it is open. Nook does not see a sandbox that only a settings file of yours turns on. |
| `codex` | Yes. It can read everything anyway, so Nook adds nothing. | The hook of Nook refuses a patch there, once [you trust it](agents.md#codex). Its sandbox keeps commands from writing there. With `--sandbox workspace-write`, commands can write in `/tmp`, in the `TMPDIR` of the agent, and in the directories of `sandbox_write`, each as the agent of this task gets it: `$NOOK_TASK_ID` in the `[env]` stands for its number. So the agent does not get a clone that is in one of them or around one, and is told why. The same holds if the `args` name no mode. With `read-only`, it gets every clone. With `danger-full-access` or `--yolo`, there is no sandbox, and commands can write in every clone. Nook does not look at `writable_roots` in your own `config.toml`, or, without `sandbox = true`, at `writable_roots` and `--add-dir` in the `args`. |
| `opencode` | No | Nobody has tried how it can be kept from changing them. |
| No `kind` | No | Nook does not know how to tell it. |

An agent that cannot read other projects does not start with such a task. A retry, a fix, a conversation, or a change of the agent is refused with the reason, and the task stays as it was. If `nook.toml` changes while the task waits to start, the task is an Error that says so, before a worktree is made.

Every agent that starts with a text is also told only to read there. That is all that holds back a command outside of a sandbox. **Nook does not compare the other repositories yet** after the agent has ended, so it does not notice if one changed. [The security model](../security-model.md#what-nook-does-not-protect-against) says more, also about text in another repository that can steer the agent.

**What was tried:** Nook itself was tested with a program that shows what it is given. The rules for Claude Code were tried with the real one on macOS, and those for Codex were not. [How the agents behave](../agent-behavior.md#112-reading-other-repositories) says what is open and how to try it.
