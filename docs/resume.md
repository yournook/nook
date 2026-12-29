# Resume or retry a task

Two commands run the agent of a task again, and so do [`t` and `T` in the terminal UI](terminal-ui/resume.md). Nook can also [do it by itself](#automatic-retries). Both commands keep its changes, and every gate runs again after both. `nook task history 1` lists [when and why the task stopped and started again](task-history.md). They differ in what the agent remembers:

| Command | The conversation | When |
| --- | --- | --- |
| `nook task resume 1 "Keep the old name"` | The same. The agent remembers what was said and done | After an interruption or [a usage limit](terminal-ui/usage.md#when-a-limit-is-reached), and for a small correction |
| `nook task retry 1 --prompt "Use a table"` | A new one. The agent gets what you asked for before, and your text | To change the approach, or if the task cannot be resumed |

`nook task resume` works with Claude Code, and with Codex if Nook [knows the conversation](terminal-ui/agents.md#resume-codex). It does not work [with OpenCode](terminal-ui/agents.md#opencode), so retry its tasks. It takes a task that failed, ended in an error, needs review, passed, or was dropped. Without a text, the agent is told to go on.

To write what is wrong and leave, add `--or-retry`: `nook task resume 1 "Keep the old name" --or-retry` resumes the task, or retries it if it cannot be resumed, and says which of the two it did. A new conversation then gets everything that you asked for so far, with your text at the end, also if you give none. A plain `nook task retry` without a text gives the agent only what you asked for first, unless something is left that no agent got. A task that needs review or has passed cannot be retried, so it is still refused if it cannot be resumed. If the record of the conversation is there and cannot be read at the moment, Nook refuses too, because a retry would give the conversation up.

For a task that has not started, or that Nook retries by itself, `nook task prompt 1 "Keep the old name"` gives your text to the run that comes anyway. [Add to what a task is asked](terminal-ui/prompt.md) has the rules.

## When a task cannot be resumed

`nook status 1` says in the row `resume` whether it works for this task, and if not, why:

- **The agent cannot go on.** It has no [`kind`](terminal-ui/agents.md#the-kind-of-an-agent) or the one of OpenCode, or its `args` have an option that decides about the conversation, such as `--continue`. For Codex, [some other settings](terminal-ui/agents.md#resume-codex) prevent it too.
- **Its last conversation is not known.** For example, the agent was stopped in its first moments, it ran before Nook kept this, or you do not trust the hooks of Nook in Codex. Nook never takes another conversation instead, such as the last one of the agent.
- **Its account is gone or cannot be used.** A conversation goes on only in [the account](terminal-ui/accounts.md) in which it began. If you removed that, retry the task. If a variable in your environment now decides about the login and the record of the conversation is still there, it goes on once you remove the variable. If the variable is in your login shell, run `nook daemon stop` too, because the daemon reads the shell only when it starts. Or retry the task.
- **The record is gone.** The agents keep their conversations in files. Claude Code deletes them after 30 days unless you changed that.

If this turns out only when the agent starts, the task is Failed, also if it was Passed or needed a review before. What was found about it still counts, and a task that you rejected stays rejected. The reason says what you can do:

- **The record or the account is gone:** it asks whether to retry the task.
- **A variable decides about the login:** Nook looks for the record too. If it is there, the reason names the variable and says that the conversation is still there. Remove the variable and resume the task again, or retry it in a new conversation. If the record is gone as well, the reason says only that, because the variable makes no difference then. If Nook cannot tell now, for example because the account is just being removed, the reason says that too.

The agent that goes on after that is not told about it. It learns where the task stood before, such as why you rejected it.

With `--or-retry`, you have answered that already: the agent starts a new conversation in the same run and gets everything that you asked for. Only if a Git setting, a hook, or the default branch changed by then does the task end in an Error. This does not apply to a task in which you talk to the agent. There, the reason still asks.

What you wrote for the resume is kept until an agent gets it, also if you drop the task meanwhile: the next `nook task retry` or `nook task resume` gives it to the agent, and you need not write it again.

What an agent was told counts as delivered once its process has started, unless its conversation was gone, its hook never ran and it failed, or Nook lost sight of it before it did anything. Codex and OpenCode often run no hook although they work. For them, a started process is enough, unless the conversation was gone, or the agent failed and showed no sign of work: it told Nook of no operation, left no note, and changed no file, branch, tag, or setting of the repository. An expired login looks like this. If Nook cannot be sure, an agent can get the same text twice, because that does less harm than a lost one. A text also stays if the agent was not told it: with `--prompt` and exactly the words of your first prompt, `nook task retry` says only that, and an agent whose `interactive_args` have no `{prompt}` gets no text at all.

## Automatic retries

Nook can run the agent again by itself after a failure that the agent may be able to fix. This is off unless a `nook.toml` turns it on. The file that `nook init` writes allows one retry:

```toml
[retry]
max = 1                             # retries of one task, 0 for none
wait = "1m"                         # before the first retry, twice as long before each next one
on = ["check", "agent", "timeout"]  # which failures are retried
```

`wait` and `on` have these values if you leave them out. The section can be in the `nook.toml` of a project and in `~/.nook/nook.toml`. Each key of the project wins over the same key of yours. A task keeps the settings that it started with.

| Why the task stopped | In `on` | What the agent is told |
| --- | --- | --- |
| A gate failed or timed out | `check` | The name of each such gate and the end of its output |
| The agent failed, or the daemon [stopped unexpectedly](#after-the-daemon-stopped-unexpectedly) while it ran | `agent` | That the last run failed |
| The agent ran out of time | `timeout` | That it ran out of time |

Nothing else is retried: the setup or the commit failed, a protected Git setting changed during the run, for which [Nook can stop the project](terminal-ui/projects.md#stopping), the task needs review, you stopped or rejected the task, or you were talking to the agent when it ended. If Nook could not find out whether a protected Git setting changed, it does not retry the task either, and the reason of the task says so.

A task whose agent stopped at [a usage limit](terminal-ui/usage.md#a-task-that-waits-for-its-limit) is not retried either. Nook resumes it once the limit is over, also without `[retry]`, and that does not count as a retry.

Neither starts while the branch of the task has [commits that you added](terminal-ui/by-hand.md#what-starts-by-itself) after the run. Once you had them checked, no automatic retry starts until you start the agent again.

- **The agent goes on in its conversation** if the task can be resumed. Otherwise, it starts a new one and gets what you asked for before. If the conversation turns out to be gone, Nook does not ask, and starts a new one in the same run. Only if a Git setting, a hook, or the default branch changed by then does the task end in an Error. Whatever ends the task before the new conversation starts, such as you or a crash of the daemon, what you wrote stays for the next agent. It never waits for you, also in a task that you started with `--interactive`.
- **The same gate twice in a row ends the retries,** even if some are left. Nook compares the names of the gates and not their output. A run in which no gate came to a result, such as one in which the agent failed, does not count in between. Neither does the result of a gate that a recheck did not run again.
- **Nothing sets the count back.** A retry of your own gives the task no new automatic ones.
- **After 5 automatic retries in a row that failed in one project,** whatever the task, Nook stops [the automatic retries of that project](terminal-ui/stopped-retries.md), because the cause may be outside the tasks. None starts until you allow them again, with `r` in the list of projects or `nook project allow-retries`.
- **A retry waits for a slot** like a new task, behind the urgent ones. In a stopped project none starts, and one that was due starts after `nook project start`.
- **The agent gets at most 32 KiB of output,** because an operating system limits how long the arguments of a program are. The gates share that, and a gate that prints little leaves its part to the others. Every gate is named with the files that hold all of its output. If what you asked for is very long, there is less room for output.
- **You can tell the next retry more** with `nook task prompt 1 "..."`, or with [`E` in the terminal UI](terminal-ui/prompt.md#before-an-automatic-retry). It does not start earlier because of that.
- **What you do goes first.** If you retry, resume, fix, or drop the task before the retry is due, the planned one is gone. It is planned again if nothing happened: you only opened and closed a conversation, or the agent of a fix changed nothing. The wait then begins again.
- **If a retry cannot start,** for example because the worktree was removed or Nook cannot read [the accounts](terminal-ui/accounts.md) or the record of the conversation at the moment, `nook status` says why, and the task needs you. Nook tries again about once a minute, so the retry starts once the reason is gone.
- **If the account of the conversation is [left over](terminal-ui/accounts.md#remove-an-account) from a removal,** no retry gives up the conversation without you. One that is due does not start, and one that has begun ends in an Error. Remove the account, with `D` in the dialog or with `nook account remove`. After that, the conversation is gone for good. A retry that is still planned then starts a new one by itself. After an Error, start a new one with `T` or `nook task retry`.
- **An agent without `{prompt}` in its `args`** cannot be told anything when it works alone. If you started its task with `--interactive`, a retry waits until you add it.

`nook status` says when the next retry starts, and `nook status 1` also how many the task had. On [the board](terminal-ui/board.md), a task that will be retried is in the group Queued. It moves to Needs you once no other retry comes. `nook run --wait` ends at the first failure, also if a retry follows, or [a resume after a usage limit](terminal-ui/usage.md#a-task-that-waits-for-its-limit). If you press `Ctrl-C` just when the task has ended, Nook does not resume it after its limit. A retry still follows, and the command says so.

## After the daemon stopped unexpectedly

If the daemon crashed, was killed, or the machine went down, the next daemon finds the tasks that were running. What becomes of each depends on how far it was:

| Where the task was | What the next daemon does |
| --- | --- |
| Preparing | The task ends in an Error. If Nook had resumed it after [a usage limit](terminal-ui/usage.md#a-task-that-waits-for-its-limit), it tries that again later |
| Running | The task ends in an Error. With `[retry]` and `agent` in `on`, it is retried like one whose agent failed, and goes on in its conversation if it can. If its agent had stopped at a usage limit, or Nook had resumed it after one and its agent had not started yet, it waits as before, also without `[retry]` |
| Verifying | The gates run again from the first one, on the commit that was recorded. The agent does not run, and nothing new is committed |

- **On a very busy computer, this can take a moment longer.** Nook first stops what the task left running, and for that the system has to say which processes these are. If it does not answer in the few seconds that a start of the daemon has, the task stays as it was, such as Running, and the same daemon looks again, at once and then at most 5 seconds after each look. As soon as it knows, the task goes on as in the table, and you have to do nothing. It is the same if a process of the task needs longer to end than the start has time. Until then the task keeps its slot. You can stop it, and it ends after the look that is going on or the next one, which takes up to 25 seconds, and longer if a branch moved meanwhile and the remote is slow to say whether that was [a pull](security-model.md#what-nook-protects). If its process still runs then, Nook goes on looking and stops it once it can. Only if Nook could not note when that step started, it does not look again after you stopped the task, because it could take a later process for this one. If nobody can say it after 5 minutes, the task ends in an Error, and its reason says what may still run. The [platform notes](platform-behavior.md#a-busy-machine-after-a-crash) have the details.
- **How the agent ended is not lost.** If it ended just before the stop, the reason of the task says how, and `on` counts it as that. If it had succeeded and its changes were not committed yet, the task ends in an Error, and its changes stay in the worktree.
- **The gates run again at most 3 times in one run.** A gate can be what stops the daemon, for example because it needs all of the memory. At the next stop, the task ends in an Error. A start counts also if the daemon stopped again before the first gate, because a setup that runs before it can be the reason too. `nook task recheck` starts a new run with a new count. How often an agent starts again is limited by `max` of `[retry]`.
- **The gates do not run again if something is not as it was.** The commit was not recorded, the branch is gone or points to another commit, the worktree is gone or a gate that was stopped left changes in it, a protected Git setting changed, or Nook could not find out. The task ends in an Error, and its reason says which of them it is.
- **If Nook was just [taking the base branch in](task-model.md#the-base-branch-before-the-gates),** no work is lost. Nook first stops the Git that may still write the files of the merge. If the branch of the task has the merge already, the gates run on that. If Git had written nothing yet, they run on the commit of the task without the merge. If it had written some of the files, the task ends in an Error that names them, with the commands to give them up or to keep them. Until you have done one of these, no run of the task begins. It also ends in an Error if the branch has the merge and a file differs from that: nothing is committed that nobody asked for. If you stop the daemon in order, it waits until the branch has the merge. The reason why the gates began again says whether they run on the merge.
- **A gate with another result than before the stop** makes the task Needs review, [as after a recheck](security-model.md#what-nook-protects).
- **A stopped project stays stopped.** The gates of its tasks wait until you start it.

The details and the row `began again` of `nook status 1` say why the gates ran again or why the agent did.

**What you stopped stays stopped.** If you stop a task, its project with `--now`, or the daemon with `nook daemon stop`, the tasks that run end in an Error, and neither their agents nor their gates start again by themselves. Nook notes that before it stops the first process, so it holds also if a task needs longer to end than the daemon waits, or if the daemon is killed meanwhile. The next daemon then records the Error. If the agent or a gate failed, or the agent stopped at a usage limit, just before you stopped the task, its reason says both, and Nook neither retries nor resumes it. If you stopped the project with `--now` instead, a task whose agent had just stopped at its limit goes on waiting, like every other task that waits for one, and is resumed after `nook project start`. If an agent had already failed by itself when you stopped the daemon, that is the reason of the task, and `[retry]` applies to it as usual. A task that waits for its usage limit goes on waiting after `nook daemon stop`, also if Nook was just about to resume it and its agent had not started.
