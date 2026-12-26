# Resume or retry

Two keys let the agent of a stopped task work again. Both keep what the agent changed, and all gates run again after both. Only one keeps the conversation:

| Key | The conversation | What the agent is told | When |
|---|---|---|---|
| `t` | Goes on. The agent remembers it | How the task stands now, and what you write | Needs review, Failed, Error, Passed, or Dropped |
| `T` | A new one. The agent remembers nothing | What you asked for before, and what you write | Failed, Error, or Dropped |

To let the agent repair a gate or a pull request, [`f`](fix.md) is shorter: it writes the prompt for you. [Resume or retry a task](../resume.md) says when to use which, and has the commands.

![The dialog that resumes a task: the changes are kept, the conversation goes on, and what the agent is told](../images/terminal-ui/resume.png)

- **The field can stay empty.** After `t`, the agent then goes on from where it stopped. If no agent got what you wrote last, for example because you dropped the task while it waited, the dialog shows that text, and the agent gets it. After `T`, the agent gets the first prompt again, or what no agent got yet.
- **A task that began as a conversation** is one again after both keys. If there is no text for the agent, it is told nothing, and you begin on the terminal.
- **After `T`, the field can have a text already:** your reason if you rejected the task, or after [a usage limit](usage.md#when-a-limit-is-reached) that the agent is to go on from its changes. You can change it. After `t` the field is empty, because the agent is told your reason anyway and remembers its work.
- **The agent** of a resume is the one that has the conversation, even if the last run was to be one of another agent. For a retry you can choose another one.
- **The account** of a resume is the one in which the conversation began, also if you chose [another one](accounts.md) since. A retry uses the chosen one. If the task stopped at a limit and there is another account, the dialog says which account it waits for.
- **At a usage limit,** the dialog says when the limit ends, and whether [Nook resumes the task by itself](usage.md#a-task-that-waits-for-its-limit) after that. `enter` resumes it now.
- **A dropped task** gets a new worktree from its branch, which has the changes.

## When the task cannot be resumed

Nook looks for the conversation when you press `t`. The dialog is open meanwhile, and you can already write. `enter` does nothing until Nook knows what is possible, and what you wrote stays.

If the conversation cannot go on, the dialog says why, and becomes the one for a retry. If you rejected the task or it stopped at a usage limit, the text that `T` proposes is then below what you wrote:

![The dialog of a task that cannot be resumed: the reason, and a retry in a new conversation](../images/terminal-ui/resume-gone.png)

A task that needs review or has passed cannot be retried. If it cannot be resumed either, the dialog says why and what you can do instead, and `esc` closes it.

If the daemon does not answer, the dialog says so, and `enter` asks again.
