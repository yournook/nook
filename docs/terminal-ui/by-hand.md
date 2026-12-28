# Correct a task yourself

You can correct a task that has stopped: change its files in its worktree, and commit that there. Its gates have not seen your commits, so the state of the task says nothing about them. `c` lets the gates run on them. No agent starts.

| What you did | What Nook does |
|---|---|
| Changed files | Nothing. The details name the files that are not committed |
| Committed | The task stays where it is, and its card begins with `2 commits by you`. `c` or `nook task recheck` takes the commits over: the task goes to Working, and its gates run |

This goes for a task in Needs review, Failed, Error, or Passed, with and without a pull request. A task that works, waits, or is closed takes nothing over.

- **A commit starts nothing by itself.** You may commit in several steps, and the gates would run on work that is not finished. A push of your own does not start the gates either.
- **Nook looks every 10 seconds** at the branches, and at once when you open the details or `nook status <task-id>`. The files that are not committed are those of the moment when you opened the details.

## What the dialog says

`c` opens a dialog that names the commits, who made them, and what is in the way. `enter` starts the gates on exactly these commits. If the branch has moved again meanwhile, the daemon refuses, and the dialog shows what is there now.

- **What you decided before does not count for them.** An approval or a rejection was about other content. The risk, the protected files, and all other signals are judged again on the whole change.
- **Every gate runs.** Gates that did not finish cannot get more time in the same step.
- **If the task passes,** it is in Ready with the new commit. If it has a pull request, the commits get there [as those of an agent do](pull-requests.md). If it does not pass, it needs you, with the reason.

`nook task recheck` names the same commits. It asks where the dialog wants another `enter`, and if Nook cannot tell whose the commits are. `--yes` answers that, also in a script.

## What the card says

| On the card | Meaning |
|---|---|
| `2 commits by you` | Somebody committed after the run of the task was over |
| `2 newer commits` | Not all of the new commits are by you, or Nook cannot tell. The details say who made each one |
| `the branch was rewritten` | It does not have the commit anymore that the gates checked, for example after `git commit --amend` or a rebase |
| `the branch was moved back` | The same, and there is nothing new, for example after `git reset` |

- **Git does not say who made a commit,** because an agent works with your name. So Nook notes where the branch is when a run is over. What comes later is yours, unless something that the run started may still have run then, or the daemon was stopped at that moment. Commits that Nook made itself, and those that somebody made while the gates ran or a recheck was preparing, count as unknown too. What Nook said first about a commit stays. The dialog says `Nook cannot tell by whom`, and you decide.
- **A commit by the agent of a run that failed** is in the details, `by the agent`, and not on the card. `c` runs the gates on it.
- **A branch that was rewritten loses commits.** The dialog names them, and `enter` has to be pressed twice.
- **If somebody commits while the gates run,** the result belongs to the older commit. The task does not pass with it. It is in Error, and the card says that there is a newer commit.

## What is in the way

The gates start only if the worktree holds exactly the commits that you saw. Otherwise nothing changes, and Nook says what to do about it:

- Files that are changed or new and not committed. Those that Git ignores do not count.
- Another branch is checked out in the worktree, or none.
- A merge, a rebase, or something like it is not finished.
- A Git repository inside of the worktree is part of the changes. Its files would not be in the pull request.
- The worktree was never ready, for example because its setup failed. No gate can run there. Retry the task instead: the agent goes on with your commits.
- No slot is free, the project is stopped, or there is no room on the disk. A recheck never waits in the queue. Your commits stay on the card, so press `c` again later.
- Git or the worktree cannot be read. The details say so. That never means that there are no commits.

## What starts by itself

A planned retry, or a task that would be resumed at the end of its usage limit, does not start while the branch has commits from after the run. You work on the task, and an agent would change the same files. A [comment on the closed pull request](closed-pull-requests.md#do-the-task-again-with-a-comment) and what you start yourself, such as `T`, `t`, `f`, or `i`, do start. The agent goes on with your commits, and the details still say that they are yours.

Once `c` has taken commits over, Nook retries the task by itself only after you have started its agent again. So if a gate fails on your commit, the task waits for you, whatever `[retry]` allows.

If you undo your commits, the planned start is there again. If you do not want that, [keep the task from resuming](usage.md#a-task-that-waits-for-its-limit) with `s` or `nook task no-resume`, also while the commits are there.

If the daemon was stopped while an agent worked, Nook does not know who made the commits that the next daemon finds. They are on the card, but they do not keep the task from starting again. Commits that are made after that do.

## Who made what

Once a commit was added by hand, the details mark each commit of the task: `by you`, `by the agent`, or that Nook cannot tell. `nook status <task-id>` lists those that are not from the agent, and [its JSON output](../status-json/by-hand.md) has them too.
