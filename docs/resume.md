# Resume or retry a task

Two commands run the agent of a task again, and so do [`t` and `T` in the terminal UI](terminal-ui/resume.md). nook can also [do it by itself](#automatic-retries). Both commands keep the agent's changes and then run every gate again. `nook task history 1` lists [when and why the task stopped and started again](task-history.md). The two commands differ in what the agent remembers:

| Command | The conversation | When |
| --- | --- | --- |
| `nook task resume 1 "Keep the old name"` | The same. The agent remembers what was said and done | After an interruption or [a usage limit](terminal-ui/usage.md#when-a-limit-is-reached), and for a small correction |
| `nook task retry 1 --prompt "Use a table"` | A new one. The agent gets what you asked for before, and your text | To change the approach, or if the task cannot be resumed |

`nook task resume` works with Claude Code, and with Codex if nook [knows the conversation](terminal-ui/agents.md#resume-codex). It does not work [with OpenCode](terminal-ui/agents.md#opencode), so retry those tasks instead. You can resume a task that failed, ended in an error, needs review, passed, or was dropped. If you give no text, the agent is told to go on.

If you want to write what is wrong and leave, add `--or-retry`: `nook task resume 1 "Keep the old name" --or-retry` resumes the task, or retries it if it cannot be resumed, and says which of the two it did. If it starts a new conversation, the agent gets everything you have asked for so far, even if you give no text now. Any text you give comes at the end. A plain `nook task retry` without a text gives the agent only what you asked for first, unless there is still something that no agent got. A task that needs review or has passed cannot be retried, so if it cannot be resumed either, nook still refuses. nook also refuses if the record of the conversation exists but cannot be read at the moment, because a retry would give up the conversation.

If a task has not started yet, or nook is going to retry it by itself, `nook task prompt 1 "Keep the old name"` gives your text to the run that is coming anyway. [Add to what a task is asked](terminal-ui/prompt.md) has the rules.

## When a task cannot be resumed

The row `resume` in `nook status 1` says whether this task can be resumed, and if not, why:

- **The agent cannot go on.** It has no [`kind`](terminal-ui/agents.md#the-kind-of-an-agent), its kind is OpenCode, or its `args` have an option that decides about the conversation, such as `--continue`. For Codex, [some other settings](terminal-ui/agents.md#resume-codex) prevent it too.
- **Its last conversation is not known.** For example, the agent was stopped in its first moments, it ran before nook kept track of this, or you don't trust the hooks of nook in Codex. nook never uses another conversation instead, such as the agent's last one.
- **Its account is gone or cannot be used.** A conversation can only go on in [the account](terminal-ui/accounts.md) in which it began. If you removed that account, retry the task. A variable in your environment may now decide about the login. If so, and the record of the conversation is still there, you can remove the variable to go on, or retry the task. If the variable is set in your login shell, run `nook daemon stop` too, because the daemon reads the shell only when it starts.
- **The record is gone.** The agents keep their conversations in files. Claude Code deletes them after 30 days unless you changed that.

If this only becomes clear when the agent starts, the task is Failed, even if it was Passed or needed a review before. What was found about it still counts, and a task that you rejected stays rejected. The reason says what you can do:

- **The record or the account is gone:** it asks whether to retry the task.
- **A variable decides about the login:** nook looks for the record too. If the record is there, the reason names the variable and says that the conversation still exists. Remove the variable and resume the task again, or retry it in a new conversation. If the record is gone as well, the reason says only that, because the variable makes no difference then. If nook cannot tell right now, for example because the account is just being removed, the reason says that too.

The agent that goes on after that is not told about it. It learns where the task stood before, such as why you rejected it.

With `--or-retry`, you have already answered the question: the agent starts a new conversation in the same run and gets everything you asked for. The task ends in an Error only if a Git setting, a hook, or the default branch has changed by then. None of this applies to a task in which you talk to the agent. There, the reason still asks.

nook keeps what you wrote for the resume until an agent gets it, even if you drop the task in the meantime. The next `nook task retry` or `nook task resume` gives it to the agent, so you don't have to write it again.

A text counts as delivered to an agent once the agent's process has started, unless its conversation was gone, its hook never ran and it failed, or nook lost sight of it before it did anything. Codex and OpenCode often run no hook even though they work. For them, a started process is enough, unless the conversation was gone, or the agent failed and showed no sign of work: it told nook of no operation, left no note, and changed no file, branch, tag, or setting of the repository. An expired login looks like this. If nook cannot be sure, an agent may get the same text twice, because that does less harm than losing it. A text is also kept if the agent was not told it. This happens in two cases: if you use `nook task retry` with `--prompt` and exactly the words of your first prompt, the agent is told only that prompt, and an agent whose `interactive_args` have no `{prompt}` gets no text at all.

## Automatic retries

After a failure that the agent may be able to fix, nook can run the agent again by itself. This is off unless a `nook.toml` turns it on. The file that `nook init` writes allows one retry:

```toml
[retry]
max = 1                             # retries of one task, 0 for none
wait = "1m"                         # before the first retry, twice as long before each next one
on = ["check", "agent", "timeout"]  # which failures are retried
```

If you leave out `wait` or `on`, they have these values. The section can be in the `nook.toml` of a project and in `~/.nook/nook.toml`. A key in the project's file wins over the same key in yours. A task keeps the settings it started with.

| Why the task stopped | In `on` | What the agent is told |
| --- | --- | --- |
| A gate failed or timed out | `check` | The name of each such gate and the end of its output |
| The agent failed, or the daemon [stopped unexpectedly](#after-the-daemon-stopped-unexpectedly) while it ran | `agent` | That the last run failed |
| The agent ran out of time | `timeout` | That it ran out of time, and [what the last one did at the end](terminal-ui/agents.md#the-time-limit) |
| The agent ended because its time was nearly over, and [did not say that everything is done](terminal-ui/agents.md#the-time-limit). Every gate passed | `timeout` | That it ran out of time, and that it is to finish what is missing or to say that nothing is |

nook retries nothing else. There is no automatic retry in these cases:

- The setup or the commit failed.
- A protected Git setting changed during the run, for which [nook can stop the project](terminal-ui/projects.md#stopping). If nook could not find out whether one changed, it does not retry the task either, and the task's reason says so.
- The task needs review.
- You stopped or rejected the task, or you were talking to the agent when it ended.

A task whose agent stopped at [a usage limit](terminal-ui/usage.md#a-task-that-waits-for-its-limit) is not retried either. nook resumes it once the limit is over, even without `[retry]`, and that does not count as a retry.

Neither the retry nor this resume starts while the branch of the task has [commits that you added](terminal-ui/by-hand.md#what-starts-by-itself) after the run. Once you have had those commits checked, no automatic retry starts until you start the agent again.

- **The agent goes on in its conversation** if the task can be resumed. Otherwise, it starts a new one and gets what you asked for before. If the conversation turns out to be gone, nook doesn't ask you but starts a new one in the same run. The task ends in an Error only if a Git setting, a hook, or the default branch has changed by then. If anything ends the task before the new conversation starts, such as you or a crash of the daemon, what you wrote is kept for the next agent. The agent never waits for you, even in a task that you started with `--interactive`.
- **The same gate twice in a row ends the retries,** even if some are left. nook compares the names of the gates, not their output. A run in which no gate came to a result, such as one in which the agent failed, does not interrupt the row. Neither does the result of a gate that a recheck did not run again.
- **Nothing sets the count back.** If you retry a task yourself, it gets no new automatic retries.
- **A retry waits for a slot** like a new task, behind the urgent ones. In a stopped project no retry starts. One that was due starts after `nook project start`.
- **The agent gets at most 32 KiB of output,** because operating systems limit the length of a program's arguments. The gates share this space, and a gate that prints little leaves its part to the others. For every gate, the agent also gets the names of the files that hold all of its output. If what you asked for is very long, there is less room for output.
- **You can tell the next retry more** with `nook task prompt 1 "..."`, or with [`E` in the terminal UI](terminal-ui/prompt.md#before-an-automatic-retry). This doesn't make it start earlier.
- **What you do goes first.** If you retry, resume, fix, or drop the task before the retry is due, the planned retry is canceled. nook plans it again if nothing happened: you only opened and closed a conversation, or the agent of a fix changed nothing. The wait then starts over.
- **If a retry cannot start,** `nook status` says why, and the task needs you. For example, the worktree was removed, or nook cannot read [the accounts](terminal-ui/accounts.md) or the record of the conversation at the moment. nook tries again about once a minute, so the retry starts once the reason is gone.
- **If the account of the conversation is [left over](terminal-ui/accounts.md#remove-an-account) from a removal,** no retry gives up the conversation without you. A retry that is due does not start, and one that has begun ends in an Error. Remove the account, with `D` in the dialog or with `nook account remove`. After that, the conversation is gone for good. If a retry is still planned, it then starts a new conversation by itself. After an Error, start a new one with `T` or `nook task retry`.
- **An agent without `{prompt}` in its `args`** cannot be told anything when it works alone. If you started its task with `--interactive`, a retry waits until you add `{prompt}`.

`nook status` says when the next retry starts, and `nook status 1` also says how many the task has had. On [the board](terminal-ui/board.md), a task that will be retried is in the group Queued. It moves to Needs you once there are no more retries to come. `nook run --wait` ends at the first failure, even if a retry or [a resume after a usage limit](terminal-ui/usage.md#a-task-that-waits-for-its-limit) follows. If you press `Ctrl-C` just as the task ends, nook does not resume it after its limit. A retry still follows, and the command says so.

## After the daemon stopped unexpectedly

If the daemon crashed, was killed, or the machine went down, the next daemon finds the tasks that were running. What happens to each one depends on how far it had got:

| Where the task was | What the next daemon does |
| --- | --- |
| Preparing | The task ends in an Error. If nook had resumed it after [a usage limit](terminal-ui/usage.md#a-task-that-waits-for-its-limit), it tries that again later |
| Running | The task ends in an Error. With `[retry]` and `agent` in `on`, it is retried like one whose agent failed, and goes on in its conversation if it can. If its agent had stopped at a usage limit, or nook had resumed it after one and its agent had not started yet, it waits as before, even without `[retry]` |
| Verifying | The gates run again from the first one, on the commit that was recorded. The agent does not run, and nothing new is committed |

- **On a very busy computer, this can take a moment longer.** nook first stops what the task left running, and for that the system has to tell it which processes these are. When the daemon starts, it has only a few seconds for this. If the system doesn't answer in that time, the task stays as it was, such as Running, and the same daemon looks again, at once and then at most 5 seconds after each look. As soon as it knows, the task goes on as in the table, and you don't have to do anything. The same happens if a process of the task takes longer to end than the daemon has at its start. Until then the task keeps its slot.
  - **If you stop the task meanwhile,** it ends after the look that is going on or the next one. That takes up to 25 seconds, or longer if a branch moved in the meantime and the remote is slow to say whether that was [a pull](security-model.md#what-nook-protects). If the task's process is still running then, nook keeps looking and stops it once it can. The one exception is a step whose start time nook could not note: after you stopped the task, nook does not look again, because it could mistake a later process for this one.
  - **If there is still no answer after 5 minutes,** the task ends in an Error, and its reason says what may still be running. The [platform notes](platform-behavior.md#a-busy-machine-after-a-crash) have the details.
- **How the agent ended is not lost.** If it ended just before the stop, the reason of the task says how, and `on` treats it that way. If it had succeeded but its changes were not committed yet, the task ends in an Error, and its changes stay in the worktree.
- **The gates run again at most 3 times in one run.** A gate can itself be what stops the daemon, for example because it uses up all the memory. At the next stop, the task ends in an Error. A start counts even if the daemon stopped again before the first gate, because a setup that runs before that gate can be the reason too. `nook task recheck` starts a new run with a new count. How often an agent starts again is limited by `max` of `[retry]`.
- **The gates do not run again if something is not as it was.** The commit was not recorded, the branch is gone or points to another commit, the worktree is gone or a gate that was stopped left changes in it, a protected Git setting changed, or nook could not find out. The task ends in an Error, and its reason says which of these it is.
- **If nook was just [taking the base branch in](task-model.md#the-base-branch-before-the-gates),** no work is lost. nook first stops the Git process that may still be writing the files of the merge. What happens next depends on how far Git got:
  - If the branch of the task already has the merge, the gates run on that. But if a file differs from the merge, the task ends in an Error, so that nothing is committed that nobody asked for.
  - If Git had written nothing yet, the gates run on the commit of the task without the merge.
  - If Git had written some of the files, the task ends in an Error that names them, with the commands to give them up or to keep them. No run of the task begins until you have done one of these.

  If you stop the daemon in the normal way, it waits until the branch has the merge. The reason why the gates began again says whether they run on the merge.
- **A gate with another result than before the stop** makes the task Needs review, [as after a recheck](security-model.md#what-nook-protects).
- **A stopped project stays stopped.** The gates of its tasks wait until you start it.

The details and the row `began again` of `nook status 1` say why the gates or the agent ran again.

**What you stopped stays stopped.** If you stop a task, its project with `--now`, or the daemon with `nook daemon stop`, the tasks that are running end in an Error, and neither their agents nor their gates start again by themselves. nook notes this before it stops the first process, so it also holds if a task takes longer to end than the daemon waits, or if the daemon is killed in the meantime. The next daemon then records the Error, after it has stopped what the task left running.

What happened just before your stop still matters:

- **You stopped the task:** if the agent or a gate had just failed, or the agent had just stopped at a usage limit, the reason of the task says both, and nook neither retries nor resumes it.
- **You stopped the project with `--now`:** a task whose agent had just stopped at its limit goes on waiting, like every other task that waits for one, and is resumed after `nook project start`.
- **You stopped the daemon:** if an agent had already failed by itself, that is the reason of the task, and `[retry]` applies to it as usual. A task that waits for its usage limit goes on waiting after `nook daemon stop`, even if nook was just about to resume it and its agent had not started.
