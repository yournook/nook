# Tasks from an issue

In the dialog for a new task, `ctrl+t` or a click on `From a GitHub issue` lists the open issues of the repository, the newest first. Type to find one by its number, its title, or a label, choose it with `up` and `down`, and press `enter`. Its title and text are then in the field for the prompt. Read them, and change or add what you like, before `enter` starts the task.

- What you wrote in one tab is still there when you come back to it. `ctrl+t` from the text of an issue goes back to the list.
- The branch gets its name from the title, and the directory of the worktree has the same name: `Fix the login` becomes `fix-the-login`, and `Añadir el menú` becomes `anadir-el-menu`. A long title is cut at the end of a word, after at most 55 characters. If the title has a letter that is not an English one even without its accent, such as in `OAuthのログインを直す`, or if it has no letter or digit at all, the name is the number of the issue, such as `issue-52`. The same goes for a title that is only `Nook` or `HEAD`, because such a branch would be in the way of others.
- The name is in the field for the branch, where you can change it. If you leave it as it is and it is taken, Nook adds a number, as in `fix-the-login-2`. Taken are the names of local branches, of branches on `origin` that your repository knows, and of earlier tasks. A name that you typed is used as it is, and the task does not start if it is taken. It also stays in the field if you choose another issue afterwards. Empty the field to get the name from the title.
- An issue that a task was started from has the number of that task at the right, and `enter` opens the task. Once the task is closed, you can start another one.
- Nook records the issue as you read it. If it changes on GitHub later, the task still shows the text from then. `o` shows it, and below it [what was asked](details.md#what-was-asked) in every run.
- Anyone can write an issue in a public repository. Nook removes escape sequences and other control characters from its text, and the agent gets it as one text. If the title begins with a character such as `-` or `/`, which could be an option or a command for the agent, the text begins with `Issue #52: ` instead.
- The comments of an issue are not read.
- The newest 1,000 entries are listed, and GitHub counts pull requests among them.
- It needs the same as [a pull request](pull-requests.md). If something is missing, the tab says what, `enter` tries again, and you can still write a task in the other tab.

`nook run --issue 52` starts the same task without the dialog. The prompt, the name of the branch, and what Nook records are the same, and the board, the details, and the pull request show the issue in the same way. These are the differences:

- You do not see the text before the agent gets it, so read the issue on GitHub first.
- A prompt after the number, as in `nook run --issue 52 "Keep it short."`, is added to the text of the issue as a paragraph of its own. `--branch` names the branch, and `--interactive` starts a conversation about the issue.
- Any issue of the repository works, also one that is too old for the list. A closed one gives a warning, and the task starts.
- An issue that has a task already gets another one.
- If the issue does not exist, was moved to another repository, or is a pull request, or if `gh` is missing or not logged in, the command says so and creates no task.

## Several issues at once

In the same list, `ctrl+s` marks the chosen issue, or takes its mark away. A click on its box does the same, and so does a click on any row once there is a mark. The marks stay while you search or look at the other tab. With at least one mark, `enter` shows the tasks that would be created, one for each marked issue. Nothing exists yet.

The tasks are in the order in which they start: each one after those that it waits for, then the highest priority, then the lowest issue number. An urgent task takes the ones that it waits for with it to the front. A task that waits for one that is already on the board can start later than its place says. Each row has the title, the author, what the task waits for, and its priority.

| Key | What it does |
| --- | --- |
| `up` `down` | Choose a task |
| `p` | Gives it the next priority: normal, urgent, low |
| `o` | Shows the whole text of its issue. A click on the number does the same |
| `x` | Takes it out |
| `a` | Adds the open issues that block one of the tasks and are not marked |
| `left` `right` | Choose the agent for all of them |
| `ctrl+t` | Goes back to the list, with the marks |
| `enter` | Creates all of them |

- What a task waits for comes from GitHub, as for [tasks from a label](#issues-that-block-each-other). A marked issue that blocks another one makes its task wait. So does an issue that has a task already.
- **A blocker that is not marked holds nothing back.** The dialog names it, and `a` adds it. A blocker in another repository, or one that was closed as not planned, cannot be added. The dialog names it too, and no task waits for it, also not later.
- An issue that has a task cannot be marked. If it gets one while the dialog is open, it is left out, and the dialog says so.
- An agent gets the text of each issue, so read it first. An author who is not an owner, a member, or a collaborator of the repository stands out as `not a member`.
- Either all tasks are created or none. If something is wrong, the dialog says what, and stays. That is also so if the title or the text of an issue is not the one that the dialog had: Nook then reads the issues again, and you can look at the new text.
- Each branch gets its name from the title, and the prompt is the text of the issue. To change one of them, start that task alone, without a mark.

## Tasks from a label

Nook can read the open issues with a label once a minute and make a task of each of them, so you can plan on GitHub. The task is the one that `nook run --issue` makes. This is off until you turn it on in the `nook.toml` of the repository, or in `~/.nook/nook.toml` for every project:

```toml
[github.issues]
sync = true
label = "nook"
```

What happens on GitHub decides about the task:

| On GitHub | A task that has not started | A task that has started |
| --- | --- | --- |
| The label is added | is created | |
| The label is removed, or the issue is closed | is dropped, with the reason | goes on, and Nook shows the change. If its pull request is closed too, an issue that was closed as not planned [can drop it](closed-pull-requests.md) |
| The title or the text changes | starts with the new text, or [is dropped](#an-issue-of-somebody-else) if somebody else wrote the issue. If you [changed its text yourself](prompt.md), it keeps yours, and Nook shows the change | goes on with the old one, and Nook shows the change |
| An issue that blocks it is added or removed | waits for it, or does not any more | goes on, and Nook shows the change |
| A [label for the priority](#labels-for-the-priority) is added or removed | gets the new priority | keeps its priority |

`nook status <task-id>` shows the change as `issue now`, the details have it under `the issue changed`, and [the card](board.md#the-marks-on-a-card) says it in a few words, such as `issue: closed`.

While `sync` is on, the second row of the board says when the issues were read last, or why not. If they were read but Git is [too old](../install.md#where-it-runs) for a task, it says that. `S` reads them now.

- Without `label`, it is `nook`. Where both files have a key, the one of the repository counts.
- **Only the issues of an owner, a member, or a collaborator of the repository get a task on their own.** Anyone can write an issue in a public repository, and the agent does what it says. Any other waits until you [agree to its text](#an-issue-of-somebody-else), also with the label.
- An issue gets one task. If you drop that task, or it is done and the issue is still open, there is no second one. To get another one, remove the label, wait until Nook has seen that, and add it again.
- A task that you started from an issue yourself counts as its task, and Nook never drops or changes it.
- The task of an issue that others block [waits for them](#issues-that-block-each-other).
- `nook status` lists each issue that has no task, and why.
- `nook issue sync` reads the issues at once and does all of this, also if `sync` is off. If something could not be read, it changes no task and ends with the exit code 1. If Git is too old, an issue that needs a task gets none, and the exit code is 1 too. The tasks that are there still follow their issues.
- Nook asks for the issues in the same request as for the [pull requests](pull-requests.md), and less often while GitHub does not answer. It reads a text only if the issue is new or has changed, about a minute after it noticed that.
- An issue that is missing in the list stays as it is until GitHub says, asked for that one, that it was closed, moved, or deleted, or lost the label.
- `nook status` says when the issues were read last, such as `issues labeled "nook": read 40s ago`, and why if something could not be read. No task changes then. If Git is too old, a line of its own says `no issue gets a task`, and why.
- Turning it off removes the issues from the database, and the tasks stay. Another label or another repository removes them too, and Nook then reads the issues there. With another label, a task that has not started is dropped if its issue does not have that label.

### The agent for these tasks

Without another setting, these tasks run with the first `[[agent]]`, and those in the `nook.toml` of the repository come before those in `~/.nook/nook.toml`. The key `agent` names another one:

```toml
[github.issues]
agent = "claude-sandboxed"
```

- Either file can have the key, and the agent can be in the other file. So you can use an agent of your own without a change to the repository, unless the `nook.toml` there has the key too.
- **If no agent has that name, no task is made,** also not with another agent. `nook status` and `nook issue sync` say so beside each issue. Once the name is right, the tasks are made the next time that Nook reads the issues.
- The key counts when a task is made. A task that is there already keeps its agent.
- `nook task change 12 --agent <name>` changes the agent of a task that is Waiting or Queued, whether it comes from an issue or not. If the task waits to run again, that run gets the agent. Once the task has started, this is refused.
- `nook run --issue` and the dialogs do not use the key. You choose the agent there.

### Labels for the priority

Two more labels say which of the tasks [starts first](../task-model.md#which-task-is-next). These keys name them, here with their defaults:

```toml
[github.issues]
urgent_label = "priority: high"
low_label = "priority: low"
```

| The issue has | The priority of its task |
| --- | --- |
| The label of `urgent_label`, also with the other one | `urgent` |
| Only the label of `low_label` | `low` |
| Neither | `normal` |

- The labels count until the task starts for the first time. A task that waits to run again keeps its priority.
- **A priority that you set stays.** After `nook task change --priority`, the labels do not change the priority of that task anymore, also if you named the one that it had. A change of only what the task waits for leaves the priority to the labels.
- These labels make no task. The issue needs the one of `label` too.
- If you change the keys, the tasks that still follow the labels get their new priority the next time that Nook reads the issues.
- Upper and lower case do not matter, as on GitHub.
- Only a task that the label made follows them. One that you started from an issue has the priority that you gave it.

### Issues that block each other

An issue is blocked by what GitHub lists under "Blocked by", and by the issues in each line of its text that begins with `Depends on`, such as `**Depends on:** #12, yournook/other#7`. The page of an issue works too. Its task waits until all of them are done:

| The blocker | What the task does |
| --- | --- |
| Has a task | Waits until that task has passed or is merged, as with `nook run --after` |
| Has no task and is open | Waits until the issue is closed as completed |
| Has no task and was closed as completed | Starts, at least from the commit that the default branch had on GitHub when Nook saw that |
| Has no task and was closed as not planned, or as a duplicate | Needs you. Remove the blocker on GitHub, reopen it, or drop the task |
| Cannot be read, such as a pull request or an issue in a repository that your login cannot see | Waits, and says why |

- The box below the board, the details, and `nook status` name the issue if a dependency comes from GitHub, as in `waits for task 12 (running, #4 on GitHub), #5 (open)`. One without an issue is one that a person added, and Nook never removes it because of GitHub.
- What comes from GitHub ends only there. `nook task change --not-after` refuses to remove it.
- If issues block each other in a circle, their tasks go on waiting for what they waited for before, and an issue without a task gets none. `nook status` and [the list of `A`](#the-issues-that-wait-for-you) name the issues, such as `in a circle: #7 needs #9 needs #7`. The same goes for a circle with a dependency that a person added.
- If you drop the task of a blocker that is still open, the tasks behind it need you, as with [any other task](board.md#a-task-that-waits-for-others).
- Only a task that the label made follows the blockers. One that you started from an issue does not.

### An issue of somebody else

If the author of an issue is no owner, member, or collaborator of the repository, the label makes no task until you have read the text and agreed to it. You can do so [on the board](#the-issues-that-wait-for-you), or with a command that `nook status` names beside the issue:

```sh
nook issue agree 53
```

It prints the title and the text that the agent would get, and asks. Only `y` or `yes` agrees.

- **You agree to the text that was printed, and to no other.** If the title or the text changes on GitHub, the issue waits again. A task that has not started is dropped, and the issue gets another one after you agree to the new text. A task that has started goes on with the text that you agreed to.
- Each line of the text has a `│` at its left, so the text cannot look like what Nook says. A character that a terminal does not show is written out, such as `\u{200b}`, because the agent reads it. Some emoji are made of such characters and look odd here.
- The agent never gets the comments of the issue. A link in the text can lead to something that changes later, and Nook does not check that.
- With `sync = true`, the task is made right after you agreed. Otherwise, `nook issue sync` makes it.
- Nook remembers one text for each issue, also after you turned `sync` off. To take an agreement back, remove the label or close the issue.
- An agent cannot agree to an issue. The daemon refuses it.

### The issues that wait for you

`? 3 issues wait for you` in the second row of the board counts the issues of others that need your agreement, and the circles. `A` lists them. `enter` on an issue reads it on GitHub and shows who wrote it and its whole text.

| Key | What it does |
| --- | --- |
| `a` | Agrees to the text |
| `esc` | Leaves the issue out, and goes back to the list |
| `O` | Opens its page on GitHub |
| `enter` | Tries again, if the text could not be read |

- **You agree to the text on the screen, and to no other.** `a` works only once the end of the text was on the screen. If the text changes on GitHub after that, no task is made, and the issue waits again.
- **If the text changed since you agreed to it,** the lines that are gone and the new ones come first, after `-` and `+`. The whole text follows.
- **Nook does not record that you left an issue out.** It stays in the list. Remove its label on GitHub to be rid of it.
- A circle has no text to agree to. Remove one of its blockers on GitHub.

## The state of a task on its issue

Nook can write to an issue what became of the task that was made from it. Whoever reads the issue then knows that somebody works on it, or that it waits for a person. This is off until you turn it on in the `nook.toml` of the repository, or in `~/.nook/nook.toml` for every project:

```toml
[github.issues]
write = true
write_labels = true
```

With `write`, each task gets one comment, which Nook changes when the state changes. So the issue does not send a notification each time. The comment looks like this:

> **Nook, task 12:** needs review
>
> It waits for a person:
> - a protected file changed
>
> Pull request: https://github.com/yournook/app/pull/34

With `write_labels` as well, the issue has the label `nook: running` while its task runs, and `nook: needs review` while it waits for a person. If the agent of a conversation waits for an answer, the comment says so and the label stays `nook: running`, because there is nothing to review yet.

The issue says that a task waits for a person whenever the board has it under Needs you. If Nook is to retry a failed task by itself, the issue says that instead, and it has no label until the retry starts.

- **If one of the two files says `false`, that counts.** So a repository cannot turn it on if `~/.nook/nook.toml` turns it off. `write_labels` does nothing without `write`.
- It is for every task with an issue, also one that you started yourself. A task that was merged, cleaned, or dropped before you turned it on gets no comment. Every other one does, also an old one that is Passed or Failed.
- **The comment has only the state, the reasons in words of Nook, and the link.** What the agent wrote, the names of files and checks, the logs, the diff, and errors are never in it. Look at the task for them. If [a rule about the closed pull request](closed-pull-requests.md) dropped the task, the comment says which one.
- Nook looks once a minute, so a state that ends sooner may not be written.
- Nook changes only the comment that it wrote for this task. If somebody deletes it, Nook writes another one when the state changes the next time. If the issue was deleted or moved to another repository, Nook writes nothing more for the task.
- If the repository gets another name or owner on GitHub, Nook goes on with the same comment.
- If you log `gh` in as somebody else who may not change the comment, Nook writes a new one with that login. The old one stays as it was.
- Two tasks of one issue have a comment each and share the labels. A label stays as long as one of them needs it. If the settings of a project cannot be read, the issues of its tasks keep their labels until they can, because a task there may need them. If its database cannot be read, every issue does.
- If [a file that you give again](../task-files.md#giving-a-file-again) gives the task another issue, or none, the comment on the earlier one says that the task has left it. If `gh` is logged in as somebody else who may not change that comment, Nook writes a new one there that says so. If the task has no comment there, it gets none now. The labels there go, unless another task needs them. The new issue gets a comment of its own.
- If you turn `write_labels` off, Nook removes the labels that it set. If you turn `write` off, the comments and the labels stay as they are.
- If GitHub refuses it, for example because the issue is locked, the task stays as it is. `nook status <task-id>` says why under `not on issue`, and so do the details when you open them. Nook tries again, after longer and longer pauses of up to ten minutes.
