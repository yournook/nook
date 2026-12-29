# Correct a task yourself

You can correct a task that has stopped: change its files in its worktree, and commit that there. Its gates have not seen your commits, so the state of the task says nothing about them. A push of the branch, or `c`, lets the gates run on them. No agent starts.

| What you did | What Nook does |
|---|---|
| Changed files | Nothing. The details name the files that are not committed |
| Committed | The task stays where it is, and its card begins with `2 commits by you`. `c` or `nook task recheck` takes the commits over: the task goes to Working, and its gates run |
| Committed and pushed | The push says that you are done. The task goes to Working by itself, and its gates run |

This goes for a task in Needs review, Failed, Error, or Passed, with and without a pull request. A task that works, waits, or is closed takes nothing over.

- **A commit starts nothing by itself.** You may commit in several steps, and the gates would run on work that is not finished.
- **Nook looks every 10 seconds** at the branches, and at once when you open the details or `nook status <task-id>`. The files that are not committed are those of the moment when you opened the details.

## Push your commits

Push the branch of the task to `origin` under its own name, for example with `git push origin HEAD` in the worktree. The gates start by themselves if the pushed commit is the one that the worktree has, and all new commits are yours. This is as with `c`: every gate runs, and what you decided before does not count. A push to another branch or another remote starts nothing.

- **How soon:** within about 10 seconds if you pushed from this computer. If you pushed from another clone, Nook hears of it only from the pull request, about once a minute, and the worktree must have the commit too. Without a pull request, fetch in the repository or press `c`.
- **If the repository was cloned with `--single-branch` or `--depth`,** Git does not note where your push went, and Nook does not see it before the pull request is known. `git remote set-branches origin '*'` in the repository changes that for the next push. Run it while no task of the project runs, because Nook stops a task if a Git setting changes meanwhile. Otherwise, press `c`, and then `p`.
- **If you commit again after the push,** nothing starts until you push that too, or press `c`.
- **If the gates cannot start,** because of [what is in the way](#what-is-in-the-way), nothing changes, and the details say why. Nook tries again, less and less often, but at least about once a minute. So the gates start once you have committed and pushed the rest, or removed it, and once a slot is free.
- **One push starts the gates once.** If they fail, the task needs you. The same commit does not start them again, also not after a restart of the daemon. Push another commit, or press `c`. A run that ended before its first gate does not count, for example because you saved a file at that moment. Nook starts at most three of them, and none after you stopped one or after a shared Git setting changed in one.
- **What you decide after the push counts.** If you reject the task, or start its agent, the commits that the branch has at that moment start nothing anymore, also not once a slot is free. This is so even if you push them only after that. `c` still runs the gates on them, and so does the push of another commit. An approval is refused while the branch has commits that the gates have not seen. If Nook cannot read the branch when you reject the task, or that takes longer than 5 seconds, the rejection counts all the same. The next commit that Nook finds then waits for `c`, also if you make it later, because Nook cannot tell whether it was there already.
- **If you commit and push while the gates run on your commits,** the result of the older commit does not count, and the gates run again on the new one. That goes for one run: what comes while that second one runs waits for `c`, because Nook cannot tell whether you or a gate made it. If an agent worked in the run, or something that it started still ran, or you stopped the gates, or a shared Git setting changed meanwhile, the commits wait for `c` too.
- **If you rewrote the branch,** for example with a rebase, or if Nook cannot tell whose the commits are, a push starts nothing. The card says so, and `c` asks you.
- **If the pull request was closed or merged,** a push starts no gates, and Nook does not look for another pull request by itself. If you opened a new one, press `c`, and then `p`.
- **If you merge the pull request while the gates run,** the task is closed as merged once they are over, whatever they found, because the merge has the commit. If Nook does not know the pull request yet, it looks for it only once the task has passed. So if a gate fails then, close the task with `nook task clean`. If the gates ended in an error, or you stopped them, it [stays open](pull-requests.md#a-merged-task-that-stays-open).
- **If somebody else pushed to the branch,** nothing starts, also not on your own commits. Nook takes over nothing that is not in the worktree. On a task that passed, the card says [`has other commits`](pull-requests.md#after-the-pull-request-is-open). On any other task, it does not, so look at the pull request. Pull their commits into the worktree and push, or press `c`.

**If the task passes, Nook follows the pull request,** also with `auto = false` in `[pull_request]`, and whoever opened it. If Nook does not know it yet, it asks GitHub for an open one of the branch when the task has passed, then after a minute, and then less and less often, at most an hour apart. If you had it merged into the base branch with exactly that commit by then, Nook finds it too, and closes the task as merged. One that was closed, or merged with another commit or into another branch, is not taken. `p` finds an open one at once. For one that was merged with your commit, also with more on top, `p` says so, and Nook asks GitHub about it at once and closes the task. If Nook cannot get what was merged, `p` opens nothing and says why. Use `p` too if Git has removed `origin/<branch>` after the merge, for example with `git fetch --prune`, because Nook does not look by itself then. With `auto = false`, Nook does not open one for you.

## What the dialog says

`c` opens a dialog that names the commits, who made them, and what is in the way. `enter` starts the gates on exactly these commits. If the branch has moved again meanwhile, the daemon refuses, and the dialog shows what is there now.

- **What you decided before does not count for them.** An approval or a rejection was about other content. The risk, the protected files, and all other signals are judged again on the whole change.
- **Every gate runs.** Gates that did not finish cannot get more time in the same step.
- **If the task passes,** it is in Ready with the new commit. If it has a pull request, the commits get there [as those of an agent do](pull-requests.md), unless the branch was rewritten. If it does not pass, it needs you, with the reason.

`nook task recheck` names the same commits. It asks where the dialog wants another `enter`, and if Nook cannot tell whose the commits are. `--yes` answers that, also in a script.

## What the card says

| On the card | Meaning |
|---|---|
| `2 commits by you` | Somebody committed after the run of the task was over |
| `2 newer commits` | Not all of the new commits are by you, or Nook cannot tell. The details say who made each one |
| `newer commits of the base branch` | The branch only caught up with the base branch, for example with `git merge --ff-only main` |
| `the branch was rewritten` | It does not have the commit anymore that the gates checked, for example after `git commit --amend` or a rebase |
| `the branch was moved back` | The same, and there is nothing new, for example after `git reset` |

- **Git does not say who made a commit,** because an agent works with your name. So Nook notes where the branch is as soon as the agent or a gate is over, before the task is shown as ended. What comes later is yours, unless something that the run started may still have run then, or the daemon was stopped at that moment.
- **Nook does not guess.** It cannot tell who made a commit that came while the setup, the gates, or a recheck ran, nor a commit that Nook made itself. The dialog says `Nook cannot tell by whom`, and you decide. What Nook said first about a commit stays. A commit that came while the agent worked counts as one of the agent.
- **Commits of the base branch are nobody's.** If you rebase the branch on `main`, what `main` has is not listed and not counted. The dialog only says `Newer commits of the base branch`. If you merge `main` instead, the merge is one commit, by you.
- **While Nook cannot read the settings,** for example after a typo in `nook.toml`, it does not know which branch is the base. It still finds new commits, but it does not say that they are yours, and it can list those of the base branch too. Once it can read the settings again, it corrects that.
- **After a rebase or an amend, Nook cannot tell** who made the commits that have a new hash, because those of the agent get one too.
- **A commit by the agent of a run that failed** is in the details, `by the agent`, and not on the card. `c` runs the gates on it.
- **A branch that was rewritten loses commits.** The dialog names them, and `enter` has to be pressed twice. If the task has a pull request, the gates run and the task can pass, but its new commits do not get to GitHub: GitHub refuses them, and Nook never forces a push. The task says so, and you have to push the branch yourself. Nook then follows the pull request with them.
- **If somebody commits while the gates run,** the result belongs to the older commit, whatever it is. The task does not pass, fail, or wait for your review with it. It is in Error, the reason says what the gates found, and the card says that there is a newer commit.
- **`m` and `nook task merge` refuse** while the branch has commits that the card names, because a merge closes the task, and `c` could not take them over anymore. They say `the branch has 1 commit by you that is not in pull request #12; let the gates run on it with c, or undo it`. If Nook cannot read the branch, they refuse too. If the pull request is merged on GitHub, your commits stay in the local branch, and `nook status <task-id>` says that Nook kept it.

## What is in the way

The gates start only if the worktree holds exactly the commits that you saw or pushed. Otherwise nothing changes, and Nook says what to do about it:

- Files that are changed or new and not committed. Those that Git ignores do not count.
- Another branch is checked out in the worktree, or none.
- A merge, a rebase, or something like it is not finished.
- A Git repository inside of the worktree is part of the changes. Its files would not be in the pull request.
- The worktree was never ready, for example because its setup failed. No gate can run there. Retry the task instead: the agent goes on with your commits.
- No slot is free, the project is stopped, or there is no room on the disk. A recheck never waits in the queue. Your commits stay on the card, so press `c` again later. If you pushed them, Nook tries again by itself, but tasks in the queue get a free slot first.
- Git or the worktree cannot be read. The details say so. That never means that there are no commits.

## What starts by itself

A planned retry, or a task that would be resumed at the end of its usage limit, does not start while the branch has commits from after the run. You work on the task, and an agent would change the same files. If Nook has already begun such a start, the task goes back to where it was: within 10 seconds while it waits, and otherwise right before its agent would start. That start does not count as a retry, and it is planned again. If Nook cannot read the branch right before the agent would start, the task goes back too. A [comment on the closed pull request](closed-pull-requests.md#do-the-task-again-with-a-comment) and what you start yourself, such as `T`, `t`, `f`, or a conversation, do start. The agent goes on with your commits, and the details still say that they are yours.

Once `c` or a push has taken commits over, Nook retries the task by itself only after you have started its agent again. So if a gate fails on your commit, the task waits for you, whatever `[retry]` allows.

If you undo your commits, the planned start is there again. If you do not want that, [keep the task from resuming](usage.md#a-task-that-waits-for-its-limit) with `s` or `nook task no-resume`, also while the commits are there.

If the daemon was stopped while an agent worked, Nook does not know who made the commits that the next daemon finds. They are on the card, but they do not keep the task from starting again. Commits that are made after that do.

## Who made what

Once a commit was added by hand, the details mark each commit of the task: `by you`, `by the agent`, or that Nook cannot tell. If you rebased the task and let the gates run on that, the commits of the base branch can be among them, and each one that nobody added by hand is marked `not by hand`. A commit of yours that the agent dropped or rewrote is not one of the task anymore, and is not marked. `nook status <task-id>` lists those that are not from the agent, and [its JSON output](../status-json/by-hand.md) has them too.
