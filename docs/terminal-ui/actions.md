# What you can do with a task

Each key but `i` opens a dialog, and nothing happens before you press `enter` there. The last row of the board and of the details shows only the keys that the state of the task allows. Another one says why it does nothing.

| Key | What it does | When | The same as |
|---|---|---|---|
| `n` | Starts a new task | Always | `nook run` |
| `a` | Approves the task, with a note if you write one | Needs review | `nook task approve` |
| `r` | Rejects the task. It needs a reason | Needs review | `nook task reject` |
| `s` | Stops the setup, the agent, or the gates | Working | `nook task stop` |
| `s` | Keeps Nook from [resuming the task by itself](usage.md#a-task-that-waits-for-its-limit). It then waits for you | Error, if it waits for the end of its usage limit | `nook task no-resume` |
| `i` in the details, `i` `t` on the board | Starts [a conversation](talking.md#a-conversation-about-a-task-that-has-stopped) with the agent about the task, at once | Needs review, Failed, Error, or Passed | |
| `C` | Changes [when the task starts](#when-a-task-starts): its priority, and the tasks that it waits for | Waiting or Queued | `nook task change`, which can change the agent too |
| `E` | Changes [what the task is asked](prompt.md) before it starts, or adds to what it is told when Nook retries or resumes it by itself | Waiting or Queued, if it has not started, or if Nook starts it again by itself | `nook task prompt` |
| `f` | Lets the agent [fix what is wrong](fix.md) | Failed, Passed with a pull request that needs you, or Needs review or Passed with a conflict with the last changes of a task that it needs | [`nook task fix`](fix.md#from-the-command-line), which does not ask |
| `t` | [Resumes the task](resume.md): its agent goes on in the same conversation and remembers it. If that is not possible, the dialog says why and offers a retry | Needs review, Failed, Error, Passed, or Dropped | `nook task resume`, which retries only with `--or-retry` |
| `T` | [Retries the task](resume.md): an agent starts a new conversation on the same changes, with what you asked for before and what you add to it | Failed, Error, or Dropped | `nook task retry` |
| `c` | Runs the gates again on the same commit, or gives those that [did not finish](gates.md#gates-that-did-not-finish) more time | Needs review, Failed, or Error, if there is a commit and you did not reject the task | `nook task recheck` |
| `c` | Runs the gates on [the commits that you added](by-hand.md) to the branch, after the dialog has named them | Needs review, Failed, Error, or Passed, also if you rejected the task, if the branch is not at the commit that the gates checked | `nook task recheck`, which asks only if commits get lost or may not be yours |
| `c` | Asks GitHub to [run the checks of the pull request again](rerun-ci.md) that did not succeed. If the gates can run again too, `g` in the dialog does that instead | If a check of GitHub Actions failed or was cut off on the commit of the task, and the task does not work | `nook task rerun-ci`, which does not ask |
| `U` | Merges [the last changes of the tasks that it needs](../task-model.md#when-an-earlier-task-changes) into the task, and runs the gates again | Needs review, Failed, or Passed, if one of these tasks has a new commit or was merged, and you did not reject the task | `nook task update` |
| `p` | Pushes the task and opens a [pull request](pull-requests.md). If a task that it needs is not merged or has changed, the dialog says that it is too early | Passed, if it has no open pull request, or commits that the open one lacks | `nook task pr`, which does not ask. If it is too early, it needs `--early` |
| `m` | [Merges the pull request](pull-requests.md#merge-or-close-it) on GitHub | Passed, if its pull request can be merged now | `nook task merge <id> --pr <number>`, which does not ask |
| `X` | [Closes the pull request](pull-requests.md#merge-or-close-it) on GitHub without a merge, with a comment if you write a reason | If the task has an open pull request | `nook task close-pr`, which does not ask |
| `D` | Drops the task, with a note if you write one: removes the worktree and keeps the branch and the logs. Cancels a task that has never run | Every open state but Working | `nook task drop` |
| `B` | Plans [the tasks behind a dropped or cleaned one](stuck-tasks.md) again, all at once | A task that is stuck, or the dropped or cleaned one while others wait for it | `nook task behind` |
| `I` | Opens [an issue from a note](notes.md#an-issue-from-a-note) of the agent | If the agent left a note | |

- **The daemon decides.** A dialog stays open until the daemon has answered. If the task has changed in the meantime and the daemon refuses, the dialog says why, and nothing else happens.
- **Approve** lists every reason why the task needs you and says how many you have not looked at, also from the board. It can be confirmed once the reasons of the last run have been shown.
- **An approval or a rejection is for the run that you saw.** If the task ran again in the meantime, for example because you ran its gates again in another terminal, nothing is decided, and the dialog says so. Look at the new results, and then confirm again.
- **Retry** takes what you want to add. The agent gets the first prompt, with the text of the issue if there is one, then what you added in earlier retries, and this last. After a rejection, your reason is already in the field. After [a usage limit](usage.md#when-a-limit-is-reached), the field has a text that tells the agent to go on from its changes, and the dialog says when the limit ends. If you leave the field empty, the agent gets only the first prompt again, or what you wrote last if no agent got it yet. The agent is that of the last run until you choose another one.
- **New task** takes the prompt, and after `tab` the agent, whether you [talk with it](talking.md), the name of the branch, the scope, and [when it starts](#when-a-task-starts). A branch that you do not name is called `nook/<id>`, or after the title of the [issue](issues.md), with a number after it if that name is taken. There cannot be a `nook/<id>` next to a branch `nook`, also if that is only on `origin`, so the branch is called `nook-<id>` then. Once the task is created, a message says the name that it got. Patterns of the scope are separated by spaces, so a pattern with a space in it needs `nook run --scope`.
- **Drop** commits what was not committed to the branch first, and says which commit that is. Ignored files, such as build output, are deleted, and so are the task's temporary files. Processes that it left running are stopped. If you edited a file that Nook copied into the worktree, such as `.env`, the task is not dropped, because Nook does not commit those, also if Git ignores the file. Copy what you need to somewhere else and delete the file, and then drop the task again. The same goes for a changed file outside the patterns of a [sparse checkout](../security-model.md#what-nook-protects), and for a change or a commit that is [only in a submodule](../security-model.md#what-nook-protects). Neither is a task that is being pushed: try again when that is over. Nor is one if Nook cannot tell whether its worktree is still there, for example because its disk is away: the message names the path that cannot be read. To remove a merged branch too, use `nook task clean`. If the `nook.toml` has a `teardown`, it runs before the worktree is removed, and the message says so if it fails. If somebody makes a commit in a submodule meanwhile that may be nowhere else, the task is not dropped, although the teardown has run, and the message [says what to do](../security-model.md#what-nook-protects).
- After an action in the details, they stay open and show the new state. Only dropping goes back to the board, and a merge that closed the task. If others wait for the dropped task, [a dialog about them](stuck-tasks.md) opens there. On the board, the next task that needs you is chosen once this one does not need you anymore, unless you approved one that can get a pull request: it stays chosen, so that you see its pull request, or why there is none. After `n`, the new task is chosen.

| Key in a dialog | What it does |
|---|---|
| `enter` | Confirms |
| `esc`, or a click on `✕` | Closes the dialog without doing anything. A request that was already sent is not taken back |
| `tab` | Goes to the next row |
| `shift+tab` | Goes to the previous row |
| `ctrl+t` | For a new task, switches between writing it and the [open issues](issues.md) |
| `ctrl+s` | In the list of open issues, marks one, to [add several at once](issues.md#several-issues-at-once) |
| `left`, `right` | Chooses another agent or priority, in its row, or another way of merging |
| `space` | Chooses whether you talk with the agent, or turns the draft on or off, in its row. In the row `after`, lists the tasks to wait for |
| `up`, `down` | Scrolls the reasons, what is wrong, or the text of a pull request, if they do not fit |

A click outside closes a dialog too, but not one in which you wrote something.

`space` lists what you can do on the screen that you see. Press the key of an entry, choose it with `up`, `down`, and `enter`, or click it. `esc`, `space`, or a click outside closes the list.

## What helps first

In the details of a task that needs you, the row of buttons begins with `then`. It has what helps, the best first, in the same order as [`nook status <task-id>`](../status-json/needs-you.md).

```text
then  a Approve all 5    r Reject   or   i Talk to the agent    O Open on GitHub
      4 not looked at yet
```

- **What goes on is in front,** and what else you can do is behind `or`. Only the first button is filled.
- **What would be refused, or does not help,** is not there, and also not in the list behind `space`. Its key still works, or says why it does not.
- **With the mouse on a button,** the line below says what it does.
- **`4 not looked at yet`** counts [the reasons that you have not seen](details.md#why-a-task-needs-you). The button to approve is not filled until you have seen all, but it always works.
- **What you do outside of Nook,** or with another command, is a sentence and has no key, such as `nook task clean 12`. The list has the whole sentence under `to do yourself`, because the row can be too short for it.
- **If Nook does not know what helps,** it says so. What the state of the task allows is behind `or`.
- **With less than 26 rows,** there is no row of buttons. The last row then begins with `then` and the keys of what goes on.
- **What does not fit** is left out from the end. `space` lists everything that has a key.
- **On the board,** what goes on is after `then` in [the box below the cards](board.md#the-box-below-the-cards). The last row has the same actions and the others that the task allows now, in the same order, as far as there is room. `space` lists them all.

## When a task starts

The dialog for a new task ends with two rows, and `C` shows the same two for a task that is Waiting or Queued. [The order of the tasks](../task-model.md#which-task-is-next) says what they mean.

- **`priority`** is `low`, `normal`, or `urgent`. A new task is `normal`.
- **`after`** names the tasks that have to be Passed or Merged first. A new task waits for none.

`space` in the row `after`, or a click on it, lists the open tasks of the project with their number, title, and state, the newest first. A closed task is only listed if this one waits for it already.

| Key in the list | What it does |
|---|---|
| Any text | Finds tasks by a word of the title, the state, or the number |
| `up`, `down`, the wheel | Goes to another task |
| `space`, or a click | Chooses the task, or takes it away. So a space cannot be a part of what you look for |
| `enter` | Goes back to the dialog with what you chose. Nothing is sent yet |
| `esc`, or a click outside | Goes back with what was chosen before |

- **Tasks cannot wait for each other in a circle.** The list says which tasks are in it as soon as you choose one that makes a circle, and `enter` does not leave it until you take one of them away.
- **If a task that it waits for was dropped or cleaned,** the task never starts. The dialog of `C` says so, and has two more keys: `x` takes that task out of `after`, which `enter` then confirms, and `D` opens the dialog that drops this one too. `B` on the board does the same for [all the tasks that are stuck](stuck-tasks.md) at once.
- **If the task starts while its dialog is open,** the change is refused. The dialog says so and keeps what you chose.
