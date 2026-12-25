# Resume or retry a task

Two commands run the agent of a task again, and so do [`t` and `T` in the terminal UI](terminal-ui/resume.md). Both keep its changes, and every gate runs again after both. They differ in what the agent remembers:

| Command | The conversation | When |
| --- | --- | --- |
| `nook task resume 1 "Keep the old name"` | The same. The agent remembers what was said and done | After an interruption or [a usage limit](terminal-ui/usage.md#when-a-limit-is-reached), and for a small correction |
| `nook task retry 1 --prompt "Use a table"` | A new one. The agent gets what you asked for before, and your text | To change the approach, or if the task cannot be resumed |

`nook task resume` works with Claude Code so far, for a task that failed, ended in an error, needs review, passed, or was dropped. Without a text, the agent is told to go on.

## When a task cannot be resumed

`nook status 1` says in the row `resume` whether it works for this task, and if not, why:

- **The agent cannot go on.** It has no [`kind`](terminal-ui/agents.md#the-kind-of-an-agent) or another one than Claude Code, or its `args` have an option that decides about the conversation, such as `--continue`.
- **Its last conversation is not known.** For example, the agent was stopped in its first moments, or it ran before Nook kept this.
- **The record is gone.** Claude Code keeps its conversations in files, and deletes them after 30 days unless you changed that.

If the record is gone only when the agent starts, the task is Failed, and its reason asks whether to retry it. What you wrote for the resume is kept until an agent gets it, also if you drop the task meanwhile: the next `nook task retry` or `nook task resume` gives it to the agent, and you need not write it again.

What an agent was told counts as delivered once its process has started, unless its conversation was gone, its hook never ran and it failed, or Nook lost sight of it before it did anything. For Codex and OpenCode, which often run no hook although they work, a started process is enough unless the conversation was gone. If Nook cannot be sure, an agent can get the same text twice, because that does less harm than a lost one. A text also stays if the agent was not told it: with `--prompt` and exactly the words of your first prompt, a retry says only that, and an agent whose `interactive_args` have no `{prompt}` gets no text at all.
