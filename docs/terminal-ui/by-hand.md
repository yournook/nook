# Correct a task yourself

You can correct a task that has stopped: change its files in its worktree, and commit them there. `!` in its details [opens a terminal](terminal.md) in the worktree. Its gates haven't seen your commits, so the state of the task says nothing about them. Press `c` to run the gates on them. No agent starts.

| What you did | What nook does |
|---|---|
| Changed files | Nothing. The details name the files that aren't committed |
| Committed | The task stays where it is, and its card begins with `2 commits by you`. `c` or `nook task recheck` takes the commits over: the task goes to Working, and its gates run |
| Committed and pushed | The same as after a commit. Press `c` too |

This applies to a task in Needs review, Failed, Error, or Passed, with and without a pull request. A task that is working, waiting, or closed takes nothing over.

- **A commit or a push starts nothing by itself.** Otherwise, if you commit in several steps, the gates would run on unfinished work.
- **nook looks at the branches every 10 seconds**, and at once when you open the details or `nook status <task-id>`. The list of files that aren't committed is from the moment when you opened the details.

## If you pushed your commits

You can push the branch to `origin` before or after `c`. The gates judge the commits that are in the worktree.

- **If somebody else pushed to the branch,** nook takes over nothing that isn't in the worktree. If the task passed, the card says [`has other commits`](pull-requests.md#after-the-pull-request-is-open). On any other task it doesn't, so look at the pull request. Pull their commits into the worktree, and press `c`.
- **If you opened a pull request yourself,** nook follows it once `p` has found it. `p` also finds one that was merged with your commit. It tells you so, and nook asks GitHub about it at once and closes the task. If nook can't get what was merged, `p` opens nothing and says why.
- **If you merge the pull request while the gates run,** the task is closed as merged once they are over, whatever they found, because the merge has the commit. If the gates ended in an error, or you stopped them, it [stays open](pull-requests.md#a-merged-task-that-stays-open).
- **You can't approve the task** while the branch has commits that the gates haven't seen.

## What the dialog says

`c` opens a dialog that names the commits, who made them, and what is in the way. `enter` starts the gates on exactly these commits. If the branch has moved again in the meantime, the daemon refuses, and the dialog shows what is there now.

- **Your earlier decisions don't count for the new commits.** An approval or a rejection was about other content. The risk, the protected files, and all other signals are judged again on the whole change.
- **Every gate runs.** Gates that did not finish can't get more time in the same step.
- **If the task passes,** it is in Ready with the new commit. If it has a pull request, the commits get there [like those of an agent](pull-requests.md), unless the branch was rewritten. If the task doesn't pass, it needs you, with the reason.
- **You merge the task yourself,** also if nook [merges by itself](../task-model.md#what-nook-merges-by-itself) what passed. `M` [lets nook do it](pull-requests.md#let-nook-merge) after all. nook can't tell who wrote what no agent wrote.

`nook task recheck` names the same commits. It asks you to confirm where the dialog wants a second `enter`, and also if nook can't tell whose the commits are. `--yes` answers that, in a script too.

## What the card says

| On the card | Meaning |
|---|---|
| `2 commits by you` | Somebody committed after the run of the task was over |
| `2 newer commits` | Not all of the new commits are by you, or nook can't tell. The details say who made each one |
| `Newer commits of the base branch` | The branch only caught up with the base branch, for example with `git merge --ff-only main` |
| `The branch was rewritten` | It no longer has the commit that the gates checked, for example after `git commit --amend` or a rebase |
| `The branch was moved back` | The same, and there is nothing new, for example after `git reset` |

- **Git doesn't say who made a commit,** because an agent works with your name. So nook notes where the branch is as soon as the agent or a gate is over, before the task is shown as ended. What comes later is yours, unless something that the run started may still have been running then, or the daemon was stopped at that moment.
- **nook doesn't guess.** It can't tell who made a commit that came while the setup, the gates, or a recheck ran. The same goes for a commit that nook made itself. The dialog says `nook cannot tell by whom`, and you decide. What nook said first about a commit stays. A commit that came while the agent worked counts as one of the agent's.
- **Commits of the base branch belong to nobody.** If you rebase the branch on `main`, what `main` has is neither listed nor counted. The dialog only says `Newer commits of the base branch`. If you merge `main` instead, the merge is one commit, by you.
- **While nook can't read the settings,** for example after a typo in `nook.toml`, it doesn't know which branch is the base. It still finds new commits, but it doesn't say that they are yours, and it can list those of the base branch too. Once it can read the settings again, it corrects that.
- **After a rebase or an amend, nook can't tell** who made the commits that have a new hash, because the agent's commits get one too.
- **A commit by the agent of a run that failed** is in the details, as `By the agent`, and not on the card. `c` runs the gates on it.
- **If the branch was rewritten, commits get lost.** The dialog names them, and you have to press `enter` twice. If the task has a pull request, the gates run and the task can pass, but its new commits don't get to GitHub: GitHub refuses them, and nook never forces a push. The task says so, and you have to push the branch yourself. nook then follows the pull request with them.
- **If somebody commits while the gates run,** the result belongs to the older commit, whatever it is. The task doesn't pass, fail, or wait for your review because of it. Instead it is in Error, the reason says what the gates found, and the card says that there is a newer commit.
- **`m` and `nook task merge` refuse** while the branch has commits that the card names, because a merge closes the task, and `c` could no longer take them over. They say `the branch has 1 commit by you that is not in pull request #12; let the gates run on it with c, or undo it`. If nook can't read the branch, they refuse too. If the pull request is merged on GitHub, your commits stay in the local branch, and `nook status <task-id>` says that nook kept it.

## What is in the way

The gates start only if the worktree holds exactly the commits that you saw. In the following cases nothing changes, and nook says what to do about it:

- Some files are changed or new and not committed. Those that Git ignores don't count.
- Another branch is checked out in the worktree, or none.
- A merge, a rebase, or something similar isn't finished.
- A Git repository inside the worktree is part of the changes. Its files wouldn't be in the pull request.
- The worktree was never ready, for example because its setup failed. No gate can run there. Retry the task instead: the agent continues with your commits.
- No slot is free, the project is stopped, or there is no room on the disk. A recheck never waits in the queue. Your commits stay on the card, so press `c` again later.
- nook can't read Git or the worktree. The details say so. That never means that there are no commits.

## What starts by itself

While the branch has commits from after the run, nook doesn't start a planned retry, and doesn't resume the task at the end of its usage limit. You are working on the task, and an agent would change the same files.

- If nook has already begun such a start, the task goes back to where it was: within 10 seconds while it waits, and otherwise right before its agent would start. It also goes back if nook can't read the branch right before the agent would start. That start doesn't count as a retry, and it is planned again.
- What you start yourself, such as `T`, `t`, `f`, or a conversation, does start. The agent continues with your commits, and the details still say that they are yours.

Once `c` has taken commits over, nook retries the task by itself only after you have started its agent again. So if a gate fails on your commit, the task waits for you, whatever `[retry]` allows.

If you undo your commits, the start is planned again. If you don't want that, [keep the task from resuming](usage.md#a-task-that-waits-for-its-limit) with `s` or `nook task no-resume`. You can do that while the commits are there, too.

If the daemon was stopped while an agent worked, nook doesn't know who made the commits that the next daemon finds. They are on the card, but they don't keep the task from starting again. Commits that are made after that do.

## Who made what

Once a commit was added by hand, the details mark each commit of the task: `By you`, `By the agent`, or that nook can't tell. If you rebased the task and ran the gates on that, the commits of the base branch can be among them, and each one that nobody added by hand is marked `Not by hand`. If the agent dropped or rewrote a commit of yours, it is no longer one of the task, and isn't marked. `nook status <task-id>` lists those that are not from the agent, and [its JSON output](../status-json/by-hand.md) has them too.
