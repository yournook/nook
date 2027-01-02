# What you can do with a task

Each key except `i` opens a dialog, and nothing happens until you press `enter` there. The last row of the board and of the details shows only keys that the state of the task allows, and `space` lists all of them. If you press another key, nook tells you why it does nothing.

| Key | What it does | When | The same as |
|---|---|---|---|
| `n` | Starts a new task | Always | `nook run` |
| `a` | Approves the task, with a note if you write one | Needs review | `nook task approve` |
| `r` | Rejects the task. It needs a reason, or [a note on a line](review.md#notes-on-lines) | Needs review | `nook task reject` |
| `s` | Stops the setup, the agent, or the gates | Working | `nook task stop` |
| `s` | Keeps nook from [resuming the task by itself](usage.md#a-task-that-waits-for-its-limit). The task then waits for you | Error, if it waits for the end of its usage limit | `nook task no-resume` |
| `i` in the details, `i` `t` on the board | Starts [a conversation](talking.md#a-conversation-about-a-task-that-has-stopped) with the agent about the task, at once | Needs review, Failed, Error, or Passed | |
| `C` | Changes [when the task starts](#when-a-task-starts): its priority, and the tasks that it waits for | Waiting or Queued | `nook task change`, which can change the agent too |
| `E` | Changes [what the task is asked](prompt.md) before it starts, or adds to what it is told when nook retries or resumes it by itself | Waiting or Queued, if it hasn't started, or if nook starts it again by itself | `nook task prompt` |
| `f` | Lets the agent [fix what is wrong](fix.md) | Failed, Passed with a pull request that needs you, or Needs review or Passed with a conflict with the last changes of a task that it needs | [`nook task fix`](fix.md#from-the-command-line), which doesn't ask |
| `t` | [Resumes the task](resume.md): its agent continues the same conversation and remembers it. If that isn't possible, the dialog says why and offers a retry | Needs review, Failed, Error, Passed, or Dropped | `nook task resume`, which retries only with `--or-retry` |
| `T` | [Retries the task](resume.md): an agent starts a new conversation on the same changes, with what you asked for before and what you add to it | Failed, Error, or Dropped | `nook task retry` |
| `c` | Runs the gates again on the same commit, or gives those that [did not finish](gates.md#gates-that-did-not-finish) more time | Needs review, Failed, or Error, if there is a commit and you didn't reject the task | `nook task recheck` |
| `c` | Runs the gates on [the commits that you added](by-hand.md) to the branch, after the dialog has named them | Needs review, Failed, Error, or Passed, even if you rejected the task, if the branch isn't at the commit that the gates checked | `nook task recheck`, which asks only if commits get lost or may not be yours |
| `U` | Merges [the last changes of the tasks that it needs](../task-model.md#when-an-earlier-task-changes) into the task, and runs the gates again | Needs review, Failed, or Passed, if one of these tasks has a new commit or was merged, and you didn't reject the task | `nook task update` |
| `p` | Pushes the task and opens a [pull request](pull-requests.md). If a task that it needs isn't merged or has changed, the dialog says that it is too early | Passed, if it has no open pull request, or commits that the open one lacks | `nook task pr`, which doesn't ask. If it is too early, it needs `--early` |
| `m` | [Merges the pull request](pull-requests.md#merge-or-close-it) on GitHub | Passed, if its pull request can be merged now | `nook task merge <id> --pr <number>`, which doesn't ask |
| `M` | Keeps nook from [merging the task by itself](pull-requests.md#let-nook-merge). The task then waits for you | If the settings let nook merge it, in every open state | `nook task hold-merge`, which doesn't ask |
| `M` | Lets nook merge the task by itself again. The dialog lists everything that held it back | If something holds the task back that you can release | `nook task hold-merge --release`, which [asks unless it has the numbers of the reasons](pull-requests.md#let-nook-merge) |
| `X` | [Closes the pull request](pull-requests.md#merge-or-close-it) on GitHub without a merge, with a comment if you write a reason | If the task has an open pull request | `nook task close-pr`, which doesn't ask |
| `D` | Drops the task, with a note if you write one: removes the worktree, but keeps the branch, and keeps the logs until 20 more tasks are closed. Cancels a task that has never run | Every open state except Working | `nook task drop` |
| `I` | Opens [an issue from a note](notes.md#an-issue-from-a-note) of the agent | If the agent left a note | |

- **The daemon decides.** A dialog stays open until the daemon has answered. If the task has changed in the meantime and the daemon refuses, the dialog says why, and nothing else happens.
- **Approve** lists [everything that there is to look at](../task-model.md#what-there-is-to-look-at) and says how much you haven't looked at. This also works from the board. You can confirm once the reasons of the last run have been shown.
- **What you confirm applies to the run that you saw.** If the task ran again in the meantime, for example because you ran its gates again in another terminal, nothing is done, and the dialog says so. Look at the task as it is now, and then confirm again. This holds for every action on a task in the table, except that [a stop, a push, and a merge](../task-model.md#what-you-decide-is-about-the-run-that-you-saw) have rules of their own, and that an issue is about the note, whatever the task does.
- **Reject** lists [your notes on lines](review.md#notes-on-lines) that are not settled. They go along, and you can add a reason.
- **Retry** takes what you want to add. The agent gets the first prompt, with the text of the issue if there is one, then what you added in earlier retries, and then your new text. After a rejection, your reason is already in the field. After [a usage limit](usage.md#when-a-limit-is-reached), the field has a text that tells the agent to continue from its changes, and the dialog says when the limit ends. If you leave the field empty, the agent gets only the first prompt again, or what you wrote last if no agent got it yet. The agent is that of the last run until you choose another one.
- **New task** takes the prompt. After `tab`, it takes the agent, whether you [talk with it](talking.md), the name of the branch, the scope, and [when it starts](#when-a-task-starts).
  - If you don't name the branch, it is called `nook/<id>`, or after the title of the [issue](issues.md), with a number after it if that name is taken. If there is a branch `nook`, even if only on `origin`, there can't be a `nook/<id>` next to it, so the branch is called `nook-<id>`. Once the task is created, a message tells you the name.
  - Spaces separate the patterns of the scope, so a pattern with a space in it needs `nook run --scope`.
  - If the names in a row, such as the agents, don't all fit, `+N` at an end says how many are left out there. Click it to choose the next one.
- **Drop** first commits any uncommitted changes to the branch, and says which commit that is. It deletes ignored files, such as build output, and the task's temporary files, and it stops processes that the task left running. To remove a merged branch too, use `nook task clean`. If the `nook.toml` has a `teardown`, it runs before the worktree is removed, and the message says so if it fails. nook doesn't drop the task in these cases:
  - You edited a file that nook copied into the worktree, such as `.env`. nook doesn't commit those files. This applies even if Git ignores the file. Copy what you need to somewhere else, delete the file, and then drop the task again. The same goes for a changed file outside the patterns of a [sparse checkout](../security-model.md#what-nook-protects), and for a change or a commit that is [only in a submodule](../security-model.md#what-nook-protects).
  - The task is being pushed. Try again when that is over.
  - nook can't tell whether the worktree is still there, for example because its disk isn't connected. The message names the path that can't be read.
  - While the teardown runs, somebody makes a commit in a submodule that may be nowhere else. The teardown has run by then, and the message [says what to do](../security-model.md#what-nook-protects).
- **After an action in the details, you are back on the board,** and the next task that needs you is chosen, so `enter` opens it. The last row says what was done. It names a key for the task only while that task is chosen.
  - The details stay open if the daemon refuses, and after `C`, `E`, `I`, `M`, and the `s` that keeps nook from resuming a task, because the task doesn't go on then.
  - If no other task needs you, the same one stays chosen.
  - If you closed the dialog before the daemon answered, nothing closes once you have pressed another key or clicked somewhere, or while [the conversation](talking.md) with the agent is open. The last row still says what was done.
  - If you opened the details from [the closed tasks](closed-tasks.md), you are back in that list, or on the board if the task is open again.
- **After an action on the board,** the next task that needs you is chosen once this one doesn't need you anymore. If you approved a task that can get a pull request, it stays chosen, so that you see its pull request, or why there is none.
- After `n`, the new task is chosen.

| Key in a dialog | What it does |
|---|---|
| `enter` | Confirms |
| `esc`, or a click on `✕` | Closes the dialog without doing anything. A request that was already sent isn't taken back |
| `tab` | Goes to the next row |
| `shift+tab` | Goes to the previous row |
| `ctrl+t` | For a new task, switches between writing it and the [open issues](issues.md) |
| `left`, `right` | Chooses another agent or priority, in its row, or another way of merging |
| `space` | Chooses whether you talk with the agent, or turns the draft on or off, in its row. In the row `After`, lists the tasks to wait for |
| `up`, `down` | Scrolls the reasons, your notes, what is wrong, or the text of a pull request, if they don't fit |

A click outside closes a dialog too, unless you wrote something in it.

`space` lists what you can do on the current screen. Press the key of an entry, choose it with `up`, `down`, and `enter`, or click it. `esc`, `space`, or a click outside closes the list.

## What helps first

In the details of a task that needs you, the row of buttons begins with `Then`. It shows what helps, with the best first, in the same order as [`nook status <task-id>`](../status-json/needs-you.md).

```text
Then  a Approve all 5    r Reject   or   i Talk to the agent    O Open on GitHub
      4 not looked at yet
```

- **The buttons that move the task forward come first,** and what else you can do is behind `or`. Only the first button is filled.
- **What nook would refuse, or what doesn't help,** isn't there, and it isn't in the list behind `space` either. Its key still works, or says why it doesn't.
- **When the mouse is on a button,** the line below says what the button does.
- **`4 not looked at yet`** counts [the reasons that you haven't seen](details.md#why-a-task-needs-you). The button to approve isn't filled until you have seen all of them, but it always works.
- **What you do outside of nook,** or with another command, is a sentence without a key, such as `nook task clean 12`. The row can be too short for it, so the list has the whole sentence under `To do yourself`.
- **If nook doesn't know what helps,** it says so. What the state of the task allows is behind `or`.
- **With fewer than 26 rows,** there is no row of buttons. The last row then begins with `Then` and the keys that move the task forward.
- **What doesn't fit** is left out from the end. `space` lists everything that has a key.
- **On the board,** the last row has the main actions that the task allows now, in the same order, as far as there is room. Less common actions, such as `c`, `C`, `E`, `X`, and `D`, are in the list that `space` opens. Until the daemon has answered what helps, the list leaves out those that could be refused. If the daemon can't answer that, the list shows what the state of the task allows.

## When a task starts

The dialog for a new task ends with two rows, and `C` shows the same two for a task that is Waiting or Queued. [The order of the tasks](../task-model.md#which-task-is-next) explains what they mean.

- **`Priority`** is `low`, `normal`, or `urgent`. A new task is `normal`.
- **`After`** names the tasks that have to be Passed or Merged first. A new task waits for none.

Press `space` in the row `After`, or click it, to list the open tasks of the project with their number, title, and state, the newest first. A closed task is listed only if this one already waits for it.

| Key in the list | What it does |
|---|---|
| Any text | Finds tasks by a word of the title, the state, or the number |
| `up`, `down`, the wheel | Goes to another task |
| `space`, or a click | Chooses the task, or removes it. So you can't search for text with a space in it |
| `enter` | Goes back to the dialog with what you chose. Nothing is sent yet |
| `esc`, or a click outside | Goes back with what was chosen before |

- **Tasks can't wait for each other in a circle.** If you choose a task that makes a circle, the list says at once which tasks are in it, and `enter` doesn't leave the list until you remove one of them.
- **If a task that this one waits for was dropped or cleaned,** this one never starts. The dialog of `C` says so, and has two more keys: `x` takes that task out of `After`, which `enter` then confirms, and `D` opens the dialog that drops this one too.
- **If the task starts while its dialog is open,** the change is refused. The dialog says so and keeps what you chose.
