# What an agent can read

A task reads only its own project. Nook gives its agent no other repository, and you cannot choose one, neither in the dialog for a new task nor with `nook run`.

One kind of task is to read more: one that the lead of a [group](groups.md) makes reads the other projects of the group too. A **lead** is the agent of a whole project or of a whole group. It answers questions about all of it and makes tasks for other agents. **There is no lead of a group yet,** and [the lead of a project](../lead.md) makes no tasks yet, so no task of yours reads another project so far. This page says how it works once there is one. What the lead of a project reads itself is on [its own page](../lead.md#what-it-reads).

## In the details of such a task

The first row says which projects it reads, and whose lead made it:

```text
reads app, api · from the lead of shop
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

Every agent that starts with a text is also told only to read there. That is all that holds back a command outside of a sandbox, so Nook also [compares the clones](#if-another-repository-changed) after the agent has ended. [The security model](../security-model.md#what-nook-does-not-protect-against) says more, also about text in another repository that can steer the agent.

**If your prompt is very long,** the agent is told about fewer projects, because a program can get only [so much text](prompt.md#how-long-a-text-can-be). The text then says how many more there are. If there is not even room for that, the agent is told nothing about them. It can still read them, and Nook compares them all the same. What you asked for is never cut. `nook status <id>` has the whole text that the agent got.

## If another repository changed

Nook reads each clone right before the agent starts and compares it right after the agent has ended. If something is different, the task ends as Needs review instead of Passed. The signal names the project, its directory, and what changed, at most 20 branches or settings and 20 files:

```text
the clone of api in /src/api is not as it was before the agent of run 1 (src/main.rs); Nook does not know whether that was the agent or somebody else, and undid nothing
```

In the dialog that approves the task, the same is one short line, such as `api: src/main.rs` or `api: branch main, tag v2 and 3 more`.

**You may have done that yourself,** because you can work in your clone at any time. Nook cannot tell who did it, and it changes nothing there.

- **If it was you, or if it is fine,** approve the task. That is all you have to do.
- **If it was the agent,** undo it in that clone, and then decide about the task as always.
- **You are asked until you decide, and then not again.** Only an approval or a rejection ends it. Checking the task again, updating it, or talking to its agent does not, so the task does not pass by itself after that. Once you have decided, the same change does not hold the task again. Only a new one does.
- **A conversation in which you write nothing leaves the task where it was,** also if you saved a file in the other clone meanwhile. A task that failed or was dropped stays so, and the change holds it after its next checks. Only a task that is Passed or needs a review is checked again at once, because it could pass without other checks, and nobody would see the change.
  - It does not matter how the conversation ended: with `f`, because the agent exited, also with an error, because nobody did anything for too long, or with `s`. The same holds if Nook could not find out whether the clone changed.
  - `s` stops only the conversation then, and the gates run. Press `s` again to stop them. If the project is [stopped](projects.md#stopping), they wait until you start it.
  - If you stop Nook itself, or the project with `--now`, no gate can start. The task is an Error then, and `c` runs its gates, which still have the change. If Nook was gone before it recorded how the conversation ended, [`c` cannot run them](talking.md).
  - A Passed task that you resumed with `t` does not go back by itself, whether or not a clone changed. After `f`, its gates run. After `s`, a timeout, or an agent that failed, it is an Error. `c` cannot run its gates then, because Nook has recorded no commit for that run. `t` goes on with the task, or `T` begins anew, and the gates after that have the change.
  - What you wrote for the agent is kept for the next one as if the task had gone back, and `t` goes on in the conversation before.
- `nook status <id>` keeps the change of each run, also for a task that failed.
- **It is no sign that the agent worked.** If an agent fails and did nothing in its own worktree, the next one is asked the same again, whatever changed elsewhere.

These count:

- a file that Git does not ignore: changed, new, or deleted, also if you had not committed it before,
- what is staged, and which branch or commit is checked out,
- a branch, a tag, or a note, so also a commit of yours and a `git pull` that moves your branch,
- a stash that is gone. The signal has its commit, and `git stash apply <commit>` brings it back,
- a setting of the repository, a hook, or a pattern in `.git/info`, and
- what a branch follows (`branch.*` in `.git/config`), because `git pull` goes by that.

These do not count, so Nook does not see them, whoever did it:

- the branch of a task of that project, if the task ran or was closed meanwhile. Only if one step of Nook takes very long, such as the teardown of a large worktree for more than 30 seconds, can that branch count,
- what the branch of any task of that project follows, also long after the task,
- the files in the worktrees of those tasks, and in any other worktree of that repository than your clone,
- what a fetch brings, such as `origin/main`, unless it is a new tag,
- a new stash, because the tasks of that project have the same stashes as your clone. What it took out of your files counts,
- ignored files, because builds, editors, and servers write them all the time,
- files inside a submodule or inside another repository there, but another commit of a submodule counts,
- a file that Git was told to take for unchanged, with `--assume-unchanged` or `--skip-worktree`,
- your own Git settings, such as `~/.gitconfig`, and
- what somebody changed and changed back before the agent ended.

A file of more than 1 MiB that is not committed as it is counts as changed if its size or its time is another one. Nook does not read all of it.

**If a setting or a hook changed, Nook does not look at the files,** the stashes, and which branch is checked out. Git runs the programs that a setting names when it reads the files, and nobody knows who named them. The signal then has the settings, branches, and tags that changed, and says that the rest is not known. Look with `git status` once you know that the settings are fine. What a branch follows names no program, so Nook goes on after that.

**If Nook cannot find out whether a clone changed, that holds the task too,** and the signal says why. That is so if

- the clone cannot be read, before the agent or after it,
- the look takes longer than a minute, for example because a network disk does not answer,
- you stop the task or Nook while it compares. If you stopped the agent itself, Nook still compares, but only for 3 seconds,
- a process of the agent may still run, because Nook could not stop it. It could change the clone right after the look, so Nook does not look, or
- Nook was killed, and the next one could not compare the clone. All tasks that were left share 3 seconds for that, so that Nook starts soon.

A clone that cannot be compared does not keep Nook from comparing the others.

**If you stop Nook while an agent runs,** what the agent started gets a few seconds to end, as always, and is then killed. Nook compares only after that. If Nook is gone before, or cannot find out what still runs, it records nothing, and the next one compares.

**What runs after the agent is not compared,** such as the gates, because that can take hours in which you work there yourself. A gate that runs [before the agent ends](gates.md#gates-before-the-agent-ends) counts like the agent.

**How long it takes:** for a clone with 50,000 files, 0.1 to 0.2 seconds before the agent, and as long after it. If all 50,000 of them are not committed, it is about 3 seconds each time, because Nook reads their content. This was measured on a busy Mac. Nook looks at several clones at the same time.

**What was tried:** Nook itself was tested with a program that shows what it is given. The rules for Claude Code were tried with the real one on macOS, and those for Codex were not. [How the agents behave](../agent-behavior.md#112-reading-other-repositories) says what is open and how to try it.
