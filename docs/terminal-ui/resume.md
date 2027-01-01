# Resume or retry

Two keys let the agent of a stopped task work again. Both keep what the agent changed, and all gates run again after both. Only one keeps the conversation:

| Key | The conversation | What the agent is told | When |
|---|---|---|---|
| `t` | Continues. The agent remembers it | How the task stands now, and what you write | Needs review, Failed, Error, Passed, or Dropped |
| `T` | A new one. The agent remembers nothing | What you asked for before, and what you write | Failed, Error, or Dropped |

To let the agent repair a gate or a pull request, [`f`](fix.md) is quicker: it writes the prompt for you. [Resume or retry a task](../resume.md) explains when to use which, and has the commands.

- **The field can stay empty.** After `t`, the agent then continues from where it stopped. After `T`, it gets the first prompt again. If no agent got what you wrote last, for example because you dropped the task while it waited, the agent gets that text after either key. After `t`, the dialog shows it.
- **A task that began as a conversation** is one again after both keys. If there is no text for the agent, it is told nothing, and you begin on the terminal.
- **After `T`, the field can already have a text.** If you rejected the task, that is your reason. After [a usage limit](usage.md#when-a-limit-is-reached), it tells the agent to continue from its changes. You can change it. After `t` the field is empty, because the agent is told your reason anyway and remembers its work.
- **The agent** of a resume is the one that has the conversation, even if another agent was chosen for the last run. For a retry you can choose another one.
- **The account** of a resume is the one in which the conversation began, even if you have chosen [another one](accounts.md) since. A retry uses the chosen one. If the task stopped at a limit and there is another account, the dialog says which account it waits for.
- **At a usage limit,** the dialog says when the limit ends, and whether [nook resumes the task by itself](usage.md#a-task-that-waits-for-its-limit) after that. `enter` resumes it now.
- **A dropped task** gets a new worktree from its branch, which has the changes.

## When the task cannot be resumed

nook looks for the conversation when you press `t`. The dialog is open in the meantime, and you can already write. `enter` does nothing until nook knows what is possible, and what you wrote stays.

If the conversation can't be continued, the dialog says why, and becomes the one for a retry. If you rejected the task or it stopped at a usage limit, the text that `T` proposes is then below what you wrote.

You can't retry a task that needs review or has passed. If it can't be resumed either, the dialog says why and what you can do instead, and `esc` closes it.

If the daemon doesn't answer, the dialog says so, and `enter` asks again.
