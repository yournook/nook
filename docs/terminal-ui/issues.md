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
| The label is removed, or the issue is closed | is dropped, with the reason | goes on, and Nook shows the change |
| The title or the text changes | starts with the new text | goes on with the old one, and Nook shows the change |

`nook status <task-id>` shows the change as `issue now`, and the details have it under `the issue changed`.

- Without `label`, it is `nook`. Where both files have a key, the one of the repository counts.
- **Only the issues of an owner, a member, or a collaborator of the repository get a task.** Anyone can write an issue in a public repository, and the agent does what it says. Nook leaves out any other, also with the label. Read it, and start it yourself in the dialog or with `nook run --issue`.
- An issue gets one task. If you drop that task, or it is done and the issue is still open, there is no second one. To get another one, remove the label, wait until Nook has seen that, and add it again.
- A task that you started from an issue yourself counts as its task, and Nook never drops or changes it.
- An issue that is blocked by an open one gets no task until that one is closed. The same goes for a blocker that GitHub does not show, such as a pull request or an issue in a repository that your login cannot see.
- `nook status` lists each issue that has no task, and why.
- `nook issue sync` reads the issues at once and does all of this, also if `sync` is off. If something could not be read, it changes no task and ends with the exit code 1.
- An issue is blocked by what GitHub lists under "Blocked by", and by the issues in each line of its text that begins with `Depends on`, such as `**Depends on:** #12, yournook/other#7`. The page of an issue works too.
- Nook asks for the issues in the same request as for the [pull requests](pull-requests.md), and less often while GitHub does not answer. It reads a text only if the issue is new or has changed, about a minute after it noticed that.
- An issue that is missing in the list stays as it is until GitHub says, asked for that one, that it was closed, moved, or deleted, or lost the label.
- `nook status` says when the issues were read last, such as `issues labeled "nook": read 40s ago`, and why if something could not be read. No task changes then.
- Turning it off removes the issues from the database, and the tasks stay. Another label or another repository removes them too, and Nook then reads the issues there. With another label, a task that has not started is dropped if its issue does not have that label.
