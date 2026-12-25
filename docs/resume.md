# Resume or retry a task

Two commands run the agent of a task again, and so do [`t` and `T` in the terminal UI](terminal-ui/resume.md). Nook can also [do it by itself](#automatic-retries). Both commands keep its changes, and every gate runs again after both. They differ in what the agent remembers:

| Command | The conversation | When |
| --- | --- | --- |
| `nook task resume 1 "Keep the old name"` | The same. The agent remembers what was said and done | After an interruption or [a usage limit](terminal-ui/usage.md#when-a-limit-is-reached), and for a small correction |
| `nook task retry 1 --prompt "Use a table"` | A new one. The agent gets what you asked for before, and your text | To change the approach, or if the task cannot be resumed |

`nook task resume` works with Claude Code, and with Codex if Nook [knows the conversation](terminal-ui/agents.md#resume-codex). It does not work [with OpenCode](terminal-ui/agents.md#opencode), so retry its tasks. It takes a task that failed, ended in an error, needs review, passed, or was dropped. Without a text, the agent is told to go on.

## When a task cannot be resumed

`nook status 1` says in the row `resume` whether it works for this task, and if not, why:

- **The agent cannot go on.** It has no [`kind`](terminal-ui/agents.md#the-kind-of-an-agent) or the one of OpenCode, or its `args` have an option that decides about the conversation, such as `--continue`. For Codex, [some other settings](terminal-ui/agents.md#resume-codex) prevent it too.
- **Its last conversation is not known.** For example, the agent was stopped in its first moments, it ran before Nook kept this, or you do not trust the hooks of Nook in Codex. Nook never takes another conversation instead, such as the last one of the agent.
- **The record is gone.** The agents keep their conversations in files. Claude Code deletes them after 30 days unless you changed that.

If the record is gone only when the agent starts, the task is Failed, and its reason asks whether to retry it. What you wrote for the resume is kept until an agent gets it, also if you drop the task meanwhile: the next `nook task retry` or `nook task resume` gives it to the agent, and you need not write it again.

What an agent was told counts as delivered once its process has started, unless its conversation was gone, its hook never ran and it failed, or Nook lost sight of it before it did anything. Codex and OpenCode often run no hook although they work. For them, a started process is enough, unless the conversation was gone, or the agent failed and showed no sign of work: it told Nook of no operation, left no note, and changed no file, branch, tag, or setting of the repository. An expired login looks like this. If Nook cannot be sure, an agent can get the same text twice, because that does less harm than a lost one. A text also stays if the agent was not told it: with `--prompt` and exactly the words of your first prompt, a retry says only that, and an agent whose `interactive_args` have no `{prompt}` gets no text at all.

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
| The agent failed | `agent` | That the last run failed |
| The agent ran out of time | `timeout` | That it ran out of time |

Nothing else is retried: the setup or the commit failed, a protected Git setting changed during the run, for which [Nook can stop the project](terminal-ui/projects.md#stopping), the task needs review, the agent reached [the limit of its plan](terminal-ui/usage.md#when-a-limit-is-reached), you stopped or rejected the task, or you were talking to the agent when it ended. If Nook could not find out whether a protected Git setting changed, it does not retry the task either, and the reason of the task says so.

- **The agent goes on in its conversation** if the task can be resumed. Otherwise, it starts a new one and gets what you asked for before. If the conversation turns out to be gone, Nook does not ask, and starts a new one in the same run. It never waits for you, also in a task that you started with `--interactive`.
- **The same gate twice in a row ends the retries,** even if some are left. Nook compares the names of the gates and not their output. A run in which no gate came to a result, such as one in which the agent failed, does not count in between. Neither does the result of a gate that a recheck did not run again.
- **Nothing sets the count back.** A retry of your own gives the task no new automatic ones.
- **A retry waits for a slot** like a new task, behind the urgent ones. In a stopped project none starts, and one that was due starts after `nook project start`.
- **The agent gets at most 32 KiB of output,** because an operating system limits how long the arguments of a program are. The gates share that, and a gate that prints little leaves its part to the others. Every gate is named with the files that hold all of its output. If what you asked for is very long, there is less room for output.
- **What you do goes first.** If you retry, resume, fix, or drop the task before the retry is due, the planned one is gone. It is planned again if nothing happened: you only opened and closed a conversation, or the agent of a fix changed nothing. The wait then begins again.
- **If a retry cannot start,** for example because the worktree was removed, `nook status` says why, and the task needs you. Nook tries again about once a minute, so the retry starts once the reason is gone.
- **An agent without `{prompt}` in its `args`** cannot be told anything when it works alone. If you started its task with `--interactive`, a retry waits until you add it.

`nook status` says when the next retry starts, and `nook status 1` also how many the task had. On [the board](terminal-ui/board.md), a task that will be retried is in the group Queued. It moves to Needs you once no other retry comes. `nook run --wait` ends at the first failure, also if a retry follows.
