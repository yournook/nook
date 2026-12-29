# Fix what is wrong

If it is clear what is wrong with a task, `f` says what it is and what the agent will get. `enter` starts the agent without a conversation, in the same worktree and on the same branch. Nook starts a fix without you in two cases only: somebody with rights in the repository [wrote `/nook retry`](closed-pull-requests.md#do-the-task-again-with-a-comment) on the closed pull request of the task, or the last changes of the base branch, or of [a task whose pull request merges by itself](../task-model.md#a-task-whose-pull-request-merges-by-itself), conflict [before the gates](../task-model.md#a-conflict-with-the-base-branch). In the second one, the agent that has just ended is asked once, and goes on in its conversation.

| What is wrong | What the agent gets |
|---|---|
| A gate did not pass | The end of its log |
| A check of the pull request failed | The end of its log |
| A check of the pull request was [cut off](rerun-ci.md#failed-or-cut-off) and has no result | The end of its log if there is one, that it was cut off each time, and how long it ran |
| The pull request conflicts with its base branch | The commit to merge and the files in conflict |
| The task conflicts with [the last changes of the tasks that it needs](../task-model.md#when-an-earlier-task-changes) | The commit to merge and the files in conflict |
| The task conflicts with the last changes of the base branch, or of a task that it was to take in, as Nook found [before the gates](../task-model.md#the-base-branch-before-the-gates) | The commit to merge and the files in conflict. If the branch has the merge already, only the files that are not solved |
| A review requests changes | The comments of the pull request |
| The pull request was closed without a merge | The comments of the pull request. It does the task again in another way |

The dialog lists everything that is wrong, and one fix is for all of it. The agent also gets what you asked for in the first place, and what you added in later retries. Nook writes the prompt from fixed texts, not with an AI.

| Key in the dialog | What it does |
|---|---|
| `enter` | Starts the fix |
| `e` | Shows the whole prompt, to change it or to choose another agent first |
| `i` | Starts [a conversation](talking.md#a-conversation-about-a-task-that-has-stopped) instead |
| `f` | [Retries](resume.md) a Failed task with what you asked for, and with what you add to it |
| `D` | Drops the task, if its pull request was closed |
| `esc` | Does nothing |

- **All gates run again,** and the result is judged like any other change. An approval from before does not count for the new commit. If the task is Passed, Nook pushes the commit to the same pull request, unless you set `auto = false`. If that one was closed, a new one is opened. Nothing is pushed if the task is not Passed.
- **The details show what the fix changed,** in a section of its own.
- **If the agent changed nothing,** the card says so, nothing is pushed, and the task still needs you.
- **Nook asks GitHub again** when you open the dialog and when you press `enter`. If nothing is wrong anymore, or something else is, no agent starts, and the dialog says why. If GitHub does not answer, what it said last counts.
- **Of a long log,** the agent gets at most the last 16 KiB, and less if there are many logs. The prompt then says that the log was cut and where the file is.
- **What you asked for goes first.** Logs and comments get only the room that your texts leave, because an operating system limits how long the arguments of a program are. The prompt says where a comment was cut, and which logs or comments had no room. If your texts are very long and a lot is wrong, even that does not fit. The prompt then has all about the conflicts and the review first, then about the gates and the checks as far as there is room, and only names the rest. Of a long list of files in conflict, it has the first ones and the number of the others. A fix is never refused because of what Nook says in it.
- **What you [add to the task](prompt.md) while the dialog is open** comes at the end of the prompt. What you take out of the prompt with `e` stays out of this fix. The task was still asked for it, so a later fix or retry can have it again.
- **Only comments of people who belong to the repository** are in the prompt: its owner, members of its organization, and collaborators. Anyone can comment in a public repository, and nobody watches the agent while it works. The dialog says how many comments were left out. You can add one with `e`.

## From the command line

`nook task fix <task-id>` does what `f` and then `enter` do: it finds the same faults, gives the agent the same prompt, and is refused for the same reasons. It does not ask. It prints what the agent is to fix, and returns before the agent is done:

```
$ nook task fix 12
fixing task 12: conflict with main; CI failed: test
```

- **`--prompt "..."` adds a text** at the end of the prompt, as you can with `e`. Only this fix gets it. A later retry or fix does not.
- **If there is nothing to fix,** the command says so, exits with code 1, and starts no agent. For a task that you rejected, that ended in an error, or that was dropped, use `nook task retry`.
- **If comments were left out,** a second line says how many.
- **If no slot is free,** the task waits in the queue. Follow it with `nook status <task-id>`.
