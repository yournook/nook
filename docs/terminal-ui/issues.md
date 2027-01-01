# Tasks from an issue

In the dialog for a new task, press `ctrl+t` or click `From a GitHub issue` to list the open issues of the repository, the newest first. Type to find one by its number, its title, or a label, choose it with `up` and `down`, and press `enter`. Its title and text are then in the field for the prompt. Read them, and change or add what you like, before `enter` starts the task.

- What you wrote in one tab is still there when you come back to it. `ctrl+t` from the text of an issue goes back to the list.
- The branch gets its name from the title, and the directory of the worktree has the same name: `Fix the login` becomes `fix-the-login`, and `Añadir el menú` becomes `anadir-el-menu`. A long title is cut at the end of a word, after at most 55 characters. In some cases the name is the number of the issue instead, such as `issue-52`:
  - The title has a letter that isn't an English one even without its accent, such as in `OAuthのログインを直す`.
  - The title has no letter or digit at all.
  - The title is only `nook` or `HEAD`, because such a branch would be in the way of others.
- The name is in the field for the branch, where you can change it. If you leave it as it is and it is taken, nook adds a number, as in `fix-the-login-2`. A name is taken if a local branch, a branch on `origin` that your repository knows, or an earlier task has it. A name that you typed is used as it is, and the task doesn't start if it is taken. It also stays in the field if you choose another issue afterwards. Empty the field to get the name from the title.
- If a task was started from an issue, the issue shows the number of that task at the right, and `enter` opens the task. Once the task is closed, you can start another one.
- nook records the issue as you read it. If it changes on GitHub later, the task still shows the text from then. `o` shows it, and below it [what was asked](details.md#what-was-asked) in every run.
- Anyone can write an issue in a public repository. nook removes escape sequences and other control characters from its text, and the agent gets it as one text. If the title begins with a character such as `-` or `/`, which could be an option or a command for the agent, the text begins with `Issue #52: ` instead.
- nook doesn't read the comments of an issue.
- The list has the newest 1,000 entries, and GitHub counts pull requests among them.
- The list has the same requirements as [a pull request](pull-requests.md). If something is missing, the tab says what, `enter` tries again, and you can still write a task in the other tab.

`nook run --issue 52` starts the same task without the dialog. The prompt, the name of the branch, and what nook records are the same, and the board, the details, and the pull request show the issue in the same way. The differences are:

- You don't see the text before the agent gets it, so read the issue on GitHub first.
- A prompt after the number, as in `nook run --issue 52 "Keep it short."`, is added to the text of the issue as a separate paragraph. `--branch` names the branch, and `--interactive` starts a conversation about the issue.
- Any issue of the repository works, even one that is too old for the list. For a closed one, you get a warning, and the task starts.
- If an issue already has a task, it gets another one.
- If the issue doesn't exist, was moved to another repository, or is a pull request, the command says so and creates no task. The same happens if `gh` is missing or not logged in.

## Tasks from a label

nook can read the open issues with a label once a minute and make a task from each of them, so you can plan on GitHub. The task is the one that `nook run --issue` makes. This is off until you turn it on in the `nook.toml` of the repository, or in `~/.nook/nook.toml` for every project:

```toml
[github.issues]
sync = true
label = "nook"
```

What happens on GitHub determines what happens to the task:

| On GitHub | A task that has not started | A task that has started |
| --- | --- | --- |
| The label is added | is created | |
| The label is removed, or the issue is closed | is dropped, with the reason | continues, and nook shows the change. |
| The title or the text changes | starts with the new text, or [is dropped](#an-issue-of-somebody-else) if somebody else wrote the issue. If you [changed its text yourself](prompt.md), it keeps yours, and nook shows the change | continues with the old one, and nook shows the change |
| An issue that blocks it is added or removed | waits for it, or no longer does | continues, and nook shows the change |
| A [label for the priority](#labels-for-the-priority) is added or removed | gets the new priority | keeps its priority |

`nook status <task-id>` shows the change as `issue now`, the details have it under `The issue changed`, and [the card](board.md#the-marks-on-a-card) says it in a few words, such as `Issue: closed`.

If nook couldn't read the issues, the second row of the board says why, and when they were read last. If Git is [too old](../install.md#where-it-runs) for a task, the row says that. `S` reads the issues now, and tells you when it is done.

- Without `label`, the label is `nook`. If both files have a key, the one of the repository counts.
- **Only the issues of an owner, a member, or a collaborator of the repository get a task on their own.** Anyone can write an issue in a public repository, and the agent does what it says. Any other issue waits until you [agree to its text](#an-issue-of-somebody-else), even if it has the label.
- An issue gets one task. If you drop that task, or it is done and the issue is still open, there is no second one. To get another one, remove the label, wait until nook has seen that, and add it again.
- A task that you started from an issue yourself counts as its task, and nook never drops or changes it.
- If other issues block an issue, its task [waits for them](#issues-that-block-each-other).
- `nook status` lists each issue that has no task, and why.
- `nook issue sync` reads the issues at once and does all of this, even if `sync` is off. If something couldn't be read, it changes no task and ends with the exit code 1. If Git is too old, an issue that needs a task gets none, and the exit code is 1 too. Existing tasks still follow their issues.
- nook asks for the issues in the same request as for the [pull requests](pull-requests.md), and less often while GitHub refuses to answer. It reads a text only if the issue is new or has changed, about a minute after it noticed that.
- If an issue is missing from the list, it stays as it is until nook asks GitHub for that one. It changes only if GitHub says that the issue was closed, moved, or deleted, or lost the label.
- `nook status` says when the issues were read last, such as `issues labeled "nook": read 40s ago`, and why if something couldn't be read. In that case, no task changes. If Git is too old, a separate line says `no issue gets a task`, and why.
- If you turn `sync` off, nook removes the issues from the database, and the tasks stay. Another label or another repository removes them too, and nook then reads the issues there. If you change the label, a task that hasn't started is dropped if its issue doesn't have the new one.

### The agent for these tasks

By default, these tasks run with the first `[[agent]]`. Those in the `nook.toml` of the repository come before those in `~/.nook/nook.toml`. The key `agent` names another one:

```toml
[github.issues]
agent = "claude-sandboxed"
```

- Either file can have the key, and the agent can be in the other file. So you can use an agent of your own without changing the repository, unless the `nook.toml` there has the key too.
- **If no agent has that name, nook makes no task,** not even with another agent. `nook status` and `nook issue sync` say so beside each issue. Once the name is right, nook makes the tasks the next time that it reads the issues.
- The key applies when a task is made. An existing task keeps its agent.
- `nook task change 12 --agent <name>` changes the agent of a task that is Waiting or Queued, whether it comes from an issue or not. If the task waits to run again, that run gets the agent. Once the task has started, nook refuses the change.
- `nook run --issue` and the dialogs don't use the key. You choose the agent there.

### Labels for the priority

Two more labels determine which of the tasks [starts first](../task-model.md#which-task-is-next). These keys name them, here with their defaults:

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
- **A priority that you set stays.** After `nook task change --priority`, the labels no longer change the priority of that task, even if you named the one that it already had. If you change only what the task waits for, the labels still decide the priority.
- These labels make no task. The issue needs the one of `label` too.
- If you change the keys, the tasks that still follow the labels get their new priority the next time that nook reads the issues.
- Upper and lower case don't matter, as on GitHub.
- Only a task that the label made follows them. If you started a task from an issue yourself, it has the priority that you gave it.

### Issues that block each other

An issue is blocked by what GitHub lists under "Blocked by", and by the issues in each line of its text that begins with `Depends on`, such as `**Depends on:** #12, yournook/other#7`. You can also use the address of an issue's page. The task of a blocked issue waits until all of these issues are done:

| The blocker | What the task does |
| --- | --- |
| Has a task | Waits until that task has passed or is merged, as with `nook run --after` |
| Has no task and is open | Waits until the issue is closed as completed |
| Has no task and was closed as completed | Starts, at least from the commit that the default branch had on GitHub when nook saw that |
| Has no task and was closed as not planned, or as a duplicate | Needs you. Remove the blocker on GitHub, reopen it, or drop the task |
| Cannot be read, such as a pull request or an issue in a repository that your login cannot see | Waits, and says why |

- If a dependency comes from GitHub, the details and `nook status` name the issue, as in `waits for task 12 (running, #4 on GitHub), #5 (open)`. A dependency without an issue was added by a person, and nook never removes it because of GitHub.
- What comes from GitHub can be removed only there. `nook task change --not-after` refuses to remove it.
- If issues block each other in a circle, their tasks keep waiting for what they waited for before, and an issue without a task gets none. `nook status` and [the list of `A`](#the-issues-that-wait-for-you) name the issues, such as `in a circle: #7 needs #9 needs #7`. The same applies to a circle with a dependency that a person added.
- If you drop the task of a blocker that is still open, the tasks behind it need you, as with [any other task](board.md#a-task-that-waits-for-others).
- Only a task that the label made follows the blockers. A task that you started from an issue yourself doesn't.

### An issue of somebody else

If the author of an issue isn't an owner, member, or collaborator of the repository, the label makes no task until you have read the text and agreed to it. You can do this [on the board](#the-issues-that-wait-for-you), or with a command that `nook status` names beside the issue:

```sh
nook issue agree 53
```

The command prints the title and the text that the agent would get, and asks. Only `y` or `yes` agrees.

- **You agree only to the text that was printed.** If the title or the text changes on GitHub, the issue waits again. A task that hasn't started is dropped, and the issue gets another one after you agree to the new text. A task that has started continues with the text that you agreed to.
- Each line of the text has a `│` at its left, so the text can't look like what nook says. If a terminal doesn't show a character, it is written out, such as `\u{200b}`, because the agent reads it. Some emoji are made of such characters and look odd here.
- The agent never gets the comments of the issue. A link in the text can lead to something that changes later, and nook doesn't check that.
- With `sync = true`, nook makes the task right after you agree. Otherwise, `nook issue sync` makes it.
- nook remembers one text for each issue, even after you turn `sync` off. To take an agreement back, remove the label or close the issue.
- An agent can't agree to an issue. The daemon refuses it.

### The issues that wait for you

`? 3 issues wait for you` in the second row of the board counts the issues of others that need your agreement, and the circles. `A` lists them. `enter` on an issue reads it on GitHub and shows who wrote it and its whole text.

| Key | What it does |
| --- | --- |
| `a` | Agrees to the text |
| `esc` | Leaves the issue out, and goes back to the list |
| `O` | Opens its page on GitHub |
| `enter` | Tries again, if the text couldn't be read |

- **You agree only to the text on the screen.** `a` works only once the end of the text was on the screen. If the text changes on GitHub after that, no task is made, and the issue waits again.
- **If the text has changed since you agreed to it,** the removed and the new lines come first, after `-` and `+`. The whole text follows.
- **nook doesn't record that you left an issue out.** It stays in the list. To get rid of it, remove its label on GitHub.
- A circle has no text to agree to. Remove one of its blockers on GitHub.

## The state of a task on its issue

nook can report the state of a task on the issue that it was made from. Whoever reads the issue then knows that somebody is working on it, or that it waits for a person. This is off until you turn it on in the `nook.toml` of the repository, or in `~/.nook/nook.toml` for every project:

```toml
[github.issues]
write = true
write_labels = true
```

With `write`, each task gets one comment, which nook changes when the state changes. That way, the issue doesn't send a notification each time. The comment looks like this:

> **nook, task 12:** needs review
>
> It waits for a person:
> - a protected file changed
>
> Pull request: https://github.com/yournook/app/pull/34

If you also set `write_labels`, the issue has the label `nook: running` while its task runs, and `nook: needs review` while it waits for a person. If the agent of a conversation waits for an answer, the comment says so and the label stays `nook: running`, because there is nothing to review yet.

The issue says that a task waits for a person whenever the board has it under Needs you. If nook is going to retry a failed task by itself, the issue says that instead, and it has no label until the retry starts.

- **If one of the two files says `false`, that counts.** So a repository can't turn it on if `~/.nook/nook.toml` turns it off. `write_labels` does nothing without `write`.
- It applies to every task with an issue, including one that you started yourself. A task that was merged, cleaned, or dropped before you turned it on gets no comment. Every other one does, even an old one that is Passed or Failed.
- **The comment has only the state, the reasons in nook's words, and the link.** What the agent wrote, the names of files and checks, the logs, the diff, and errors are never in it. Look at the task for them.
- nook looks once a minute, so a state that ends sooner may not be written.
- nook changes only the comment that it wrote for this task. If somebody deletes it, nook writes another one when the state changes the next time. If the issue was deleted or moved to another repository, nook writes nothing more for the task.
- If the repository gets another name or owner on GitHub, nook keeps using the same comment.
- If you log `gh` in as somebody else who may not change the comment, nook writes a new one with that login. The old one stays as it was.
- If one issue has two tasks, each has its own comment, and they share the labels. A label stays as long as one of them needs it. If nook can't read the settings of a project, the issues of its tasks keep their labels until it can, because a task there may need them. If it can't read the project's database, every issue keeps its labels.
- If you turn `write_labels` off, nook removes the labels that it set. If you turn `write` off, the comments and the labels stay as they are.
- If GitHub refuses it, for example because the issue is locked, the task stays as it is. `nook status <task-id>` says why under `not on issue`, and so do the details when you open them. nook tries again, after longer and longer pauses of up to ten minutes.
