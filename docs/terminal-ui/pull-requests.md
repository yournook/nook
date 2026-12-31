# Pull requests

When a task passes, or you approve it, Nook pushes its branch and opens a pull request without being asked. When the task passes again with a new commit, Nook pushes that to the same pull request. Nook never merges on its own and never forces a push. [Merging and closing](#merge-or-close-it) are up to you.

- If it fails, the task stays Passed and in Ready. The card says why, such as `no PR: nook/1 was not pushed`, the details have the whole reason, and Nook does not try again on its own. `p` does.
- If only the connection failed, you have nothing to do. The card says `no PR: Nook tries again: nook/1 was not pushed`, and Nook pushes the task about a minute after GitHub can be reached again. If the push then still finds no connection, Nook waits longer after each try, up to an hour. `p` pushes at once.
- If the pull request was closed or merged, Nook does not open another one, unless you let the agent [do a closed one again](fix.md). `p` does.
- If the task needs others, its pull request [waits for their merge](../task-model.md#the-pull-request-of-a-later-task), so that it shows only its own changes. The card says so. After a squash or a rebase, Nook first merges the default branch into the task and runs the gates again. If that fails, the task moves to Needs you. `p` and `nook task pr --early` do not wait.
- If a task that it needs [has a new commit](../task-model.md#when-an-earlier-task-changes), Nook does not push the task before you have looked at it.
- A daemon that starts again goes on with a push that was cut short, and opens no second pull request.

To push only with `p` or `nook task pr`, turn this off in `~/.nook/nook.toml` for every project, or in the `nook.toml` of a repository for that one:

```toml
[pull_request]
auto = false
```

If either file turns it off, it is off. Turning it on again pushes only tasks that run after that. If you push the branch and open the pull request yourself, press `p`, and Nook [follows it all the same](by-hand.md#if-you-pushed-your-commits).

`p` asks GitHub and then shows the repository, the branch, the number of commits, and the text that Nook writes: the gates, who approved the task, and [what you asked for](#what-the-pull-request-says). You can change the title, and open the pull request as a draft. `enter` pushes the branch and opens it. The title and the text are those that Nook uses on its own, and it opens no drafts.

For both:

- It needs a remote `origin` on github.com and the [GitHub CLI](https://cli.github.com) with a login (`gh auth login`). A login with a fine-grained token needs these rights for the repository: read checks, statuses, and actions, and write contents and pull requests. If Nook writes to issues, it also needs to write those. If something is missing, the dialog or the card says what.
- The title is the one of `nook run --title`, or else the first line of the first prompt.
- Only the commit that the gates ran on is pushed. If the branch has moved since, nothing is pushed.
- If the branch already has an open pull request, the commits go to that one, and its title and text stay.
- Commits that are on your base branch but not on GitHub are pushed too, because the branch contains them. The dialog of `p` says how many there are.
- If the push is refused, the dialog says why, and the task stays Passed. If only opening the pull request fails, `enter` tries that again and pushes nothing twice.

## What the pull request says

Your prompt is in a closed block at the end of the text, because it is written for the agent. What Nook or the `prompt` of an agent in `nook.toml` adds to it is left out.

- **If the task had more than one run,** a line such as `runs: 3` says so, and the name of each block says which runs had that prompt. The same prompt is there only once.
- **If you added a text when you retried the task,** what you added last comes first, and the prompt of the first run follows. What you added in the runs between them is left out.
- **The prompt of [a fix](fix.md) is left out,** also if you changed it, because it can have logs and comments of others in it. The line about the runs says which of them were fixes. What you asked for in the last run before the fix counts as the last prompt.
- **What you type in a conversation** is not in the text.
- **For a task from an issue,** the text begins with `Closes #52.`, so that GitHub closes the issue when the pull request is merged into the default branch. The text of the issue is left out, and what you added to it in the first run follows. If you changed the text of the issue itself, your whole prompt follows. If you asked for something else in the last run, that is in a closed block at the end.
- **GitHub takes at most 65,536 characters.** If the text would be longer, Nook cuts the first prompt, and then the last one if that is not enough. A line that begins with `cut:` says so.

The text is written when the pull request is opened. A later run does not change it.

## After the pull request is open

Nook asks GitHub about once a minute, and right after a push. The details show the checks, the reviews, and the comments. While nothing is wrong, the task stays in Ready, and the card, the details, and `nook status` say whether it can be merged:

| On GitHub | The card says |
|---|---|
| A check runs | `PR #40 ▸ checks run` |
| GitHub has not answered about the last commit yet | `PR #40 ▸ waits for GitHub` |
| Every check passed or was skipped, and it can be merged | `PR #40 ✓ ready to merge` |
| It has no checks, and it can be merged | `PR #40 ✓ ready to merge` |
| Every check passed, and a rule stops the merge | `PR #40 ✓ checks passed, draft`, or `needs an approval`, `behind main`, `blocked by a rule` |
| It has no checks, and a rule stops the merge | `PR #40 draft` |
| It is in [the merge queue](#a-merge-queue) | `PR #40 ▸ in the merge queue` |
| Its branch has commits that Nook did not push | `PR #40 has other commits, ✓ checks passed`, or what else GitHub says about them |

- **Right after a push,** GitHub may not have registered the checks of the commit yet. A commit without checks counts as one without any only two minutes after Nook pushed it, and until then the card says `▸ waits for GitHub`.
- **If GitHub still talks about an earlier commit** than the one that Nook pushed last, that does not count, and the card waits.
- **If somebody else pushed to the branch,** for example a merge of `main`, the card says `has other commits`. Your gates did not check them, so Nook does not merge the pull request. Merge it on GitHub, which `O` opens. The checks, the reviews, and a conflict that you see are those of the last commit on GitHub. If one of them is wrong, the task needs you as always. A commit without checks counts as one without any two minutes after GitHub first told Nook about it.
- **`behind main`** is there only if the repository requires a branch to be up to date before a merge.

The task stays Passed whatever GitHub says, but it moves to Needs you if something is wrong, and the card says what:

| The card says | What you can do |
|---|---|
| `PR #40 conflicts with main` | `f`: the agent merges the base branch into the branch of the task and solves the conflict |
| `PR #40 changes requested` | `f`: the agent does what the comments that are not resolved ask for |
| `PR #40 CI failed: test` | `f`: the agent gets the log of the failed check and fixes it. A check that was cancelled or cut off counts as failed too. If its machine was the reason, run it again on GitHub |
| `PR #40 was taken out of the merge queue: failed checks` | `m` puts the same commit into [the queue](#a-merge-queue) again. If the change has to be another one, `i` and then `t` talk with the agent about it |
| `PR #40 was closed without a merge` | `f`: the agent does the task again in another way. `p` opens another pull request, and `D` drops the task. See [below](#a-pull-request-that-was-closed) |
| `PR #40 was merged, but the task is open` | Mostly, the task has commits that the pull request lacked. `p` opens another one for them, and `D` drops the task. If Nook [could not close it](#a-merged-task-that-stays-open), the details say why, and that Nook tries again |

- **`f` is [a fix](fix.md)** that the agent does alone. With `i` in the details, or `i` and then `t` on the board, you talk with the agent about the same things.
- **After both,** all gates run again. If the task is Passed, its new commit goes to the same pull request. Nothing is fixed until you ask.
- **It goes back to Ready on its own** when nothing is wrong anymore, for example after a check passed that was run again. While that check runs, the card says `▸ checks run`. The task stays where it is while GitHub has not decided about a conflict. A request for changes is answered by a push, and counts again with the next review.
- **Every check counts,** also one that GitHub does not require. One that timed out, was cancelled, was cut off, or could not start has failed, and one that was skipped has passed. Only people who can write to the repository can request changes.
- **When the pull request is merged,** the task is closed as merged and leaves the board. Its worktree and its local branch are removed, and its logs stay until 20 more tasks are closed. Changes that were not committed are committed to the branch first. Ignored files, such as build output, are deleted with the worktree, and nobody asks you. The branch stays if its last commit is not the one that GitHub merged, for example because of such changes, if another worktree has it checked out, or if Git cannot delete it. [The list of closed tasks](closed-tasks.md) then says why. It does not matter whether your local base branch has the merge, or whether it was a squash or a rebase. Neither does it matter who pushed the commit of the task, nor whether its gates failed. If somebody pushed more on top before the merge, Nook gets that from GitHub to see that your commit is in it. Some merged tasks [stay open](#a-merged-task-that-stays-open).
- **If GitHub does not answer,** the card keeps its last mark and says how old it is, such as `PR #40 ✓ ready to merge, as of 5m ago`, and the details show what GitHub said last. No task moves because of it. If there is no connection, Nook goes on asking once a minute, so it knows soon that GitHub is back. If GitHub refuses, for example because of a limit, Nook asks less and less often until there is an answer.

### A pull request that was closed

When the pull request of a task is closed without a merge, the task moves to Needs you, and you decide: `f` lets the agent [do the task again](fix.md), `p` opens another pull request, and `D` drops the task.

- **Until you have decided, nothing starts by itself:** no [automatic retry](../resume.md#automatic-retries), and no resume at [the end of a usage limit](usage.md#a-task-that-waits-for-its-limit).
- **That is so too for a task that Nook had already let wait** for a slot or for another task. It has no place in the order anymore, and the tasks that need it have none either. Drop it with `D`, and retry it from [the list of closed tasks](closed-tasks.md) if you still want it. A task that you let wait yourself after the close starts as always.
- **A conversation and a recheck decide nothing.**
- **If the pull request is opened again on GitHub,** Nook follows it as before, and what was planned goes on. If you let the agent do the task again in between, it is followed again only after `p`.

### A merged task that stays open

A task that ended in an error after its last push stays open after the merge, because it can hold work that was never checked. Close it with `nook task clean`.

A task also stays open while Nook cannot get from GitHub what was merged, if it needs that to see whether your commit is in it, for example because `git fetch` cannot log in. `nook task clean` is refused then too, because the tasks that need this one would wait for its merge for ever. `p` and `nook task pr` are refused as well, because they could open a second pull request for what was merged already. If it stays like this, drop the task with `D`, which keeps its branch. Then decide [what the tasks behind it do](board.md#a-task-that-waits-for-others).

A task also stays open if you took a commit out of it that Nook knows to have been in the pull request: you moved the branch back, for example with `git reset`, and let the gates run on that with `c`. Nook never forces a push, so the base branch can have something then that the task does not have anymore. The reason names the last commit that Nook knew in the pull request. If you moved the branch forward to that commit again before the merge, the task stays open too, until you press `c` and the gates have run on it. As long as the gates have not run again on the branch that you moved back, this does not count, and the task is closed as merged. So you can reset the branch to the base branch after the merge. Look at what was merged, and then close the task with `nook task clean`, or with `D`. If you had not been told yet, `nook task clean` is refused once with this reason, and works a moment later. The task does not count as merged then, so decide [what the tasks behind it do](board.md#a-task-that-waits-for-others).

A task also stays open if its worktree cannot be removed. That is so for a worktree with a commit that is [only in a submodule](../security-model.md#what-nook-protects), or with an edited file that Nook had copied there, such as `.env`. The task then needs you, and the card says that the pull request was merged, but the task is open.

- **`nook status <task-id>` says what is in the way,** and so does the [notification](notifications.md). Both say it only once the second try failed too, because the first one can fail for a reason that passes by itself.
- **Nook tries again by itself.** The first tries are a minute apart. As long as the same thing is in the way, each wait is twice as long as the one before, up to an hour. If something else is in the way, the waits begin at a minute again.
- **To try at once,** run `nook task clean <task-id>`. It closes the task as merged, as Nook does by itself, so the tasks that wait for it can go on. Changes that were not committed are committed to the branch first, and the worktree is removed. The branch then stays, and the command says which commit has the changes and why the branch was kept. If somebody switched the worktree to another branch, the task is cleaned instead, and the worktree stays as it is. If it is refused too, it says why, and Nook tries again within moments and then after the next wait. A daemon that starts also tries at once.
- **If the worktree has no branch checked out,** as in the middle of a rebase or after `git checkout origin/main`, nothing closes the task, because the worktree can have work that is on no branch. Finish or abort what is in progress there, or switch the worktree back to the branch of the task. Then run `nook task clean <task-id>` again. The command and `nook status <task-id>` say this too.
- **Once nothing is in the way anymore,** the next try closes the task as merged, and it leaves the board.

## Merge or close it

`m` merges the pull request of the chosen task, on the board and in the details. The row of the state in the details says whether that is possible now, such as `✓ ready to merge`, or why not, such as `▸ checks run` or `CI failed: test`. At the top right is `m merges it` or `it cannot be merged yet`, or what a fix would do if something is wrong. The details also have a button. If the pull request cannot be merged now, the button is dim and says `Merge, not yet`, or `no merge` in a small window. If [somebody else pushed to it](#after-the-pull-request-is-open), it says `Merge, not here`, and at the top right is `O opens GitHub, to merge it there`. Pressing it, or `m`, says why.

`m` asks GitHub again and then shows what would be merged: the pull request, the branch that it goes into, the commit, its checks, its reviews, and the way of merging. Nothing happens on GitHub before you press `enter`, and `esc` leaves everything as it is. A merge cannot be undone.

- **The way of merging.** The dialog has only those that the repository allows: a merge commit, a squash, or a rebase. It begins with the default that GitHub names, or else with a merge commit. If there are several, `left` and `right` choose another one.
- **Exactly that commit.** GitHub gets the commit that the dialog showed, and refuses if the branch has another one by then. So a push in between is not merged unseen.
- **What stops a merge.** Nook refuses while a check runs or after one failed, if there is a conflict, if a request for changes has no answer yet, for a draft, if a rule of GitHub is not met, if the branch on GitHub has commits that Nook did not push, and if the branch in the worktree has [commits that you added](by-hand.md#what-the-card-says) and that the gates have not seen. It says which of these it is, and it has no way around them. Because [every check counts](#after-the-pull-request-is-open), Nook also refuses after a failed check that GitHub does not require. You can still merge such a pull request on GitHub.
- **After the merge,** the same happens as after one on GitHub: the task is closed as merged, and [its worktree and its local branch are removed](#after-the-pull-request-is-open). Whether the branch on GitHub is deleted is up to the settings of the repository.

`X` closes the pull request without a merge. You can write a reason, which becomes a comment there, and `enter` closes it. Nook does not ask whether you are sure, because a closed pull request can be opened again on GitHub. The task keeps its worktree and its branch and moves to Needs you. If the comment cannot be written, the pull request stays open, and the dialog says why.

`nook task merge <id> --pr <number>` and `nook task close-pr <id> --reason <text>` do the same without a terminal. Without `--pr`, or with the number of another pull request, nothing is merged. `--method` chooses the way of merging: `merge`, `squash`, or `rebase`. It is refused if there is a merge queue.

### A merge queue

If the base branch has a [merge queue](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue) on GitHub, `m` and `nook task merge` put the pull request into it, and the dialog and the command say so. GitHub tests it there together with the others, merges it if it passes, and Nook then closes the task. Nook never merges past the queue.

- **The settings of the queue say how it merges,** so there is no way of merging to choose. The branch need not be up to date with the base branch.
- **While it is in the queue, Nook pushes nothing to it,** also not after `p`. GitHub would not take the new commit into the queue: it would merge the one that was queued, and the new one would be missing. Nook pushes by itself once the pull request has left the queue. To push earlier, take it out on GitHub.
- **If GitHub takes it out,** the task moves to Needs you, and the card has the reason. That is over once the branch has a new commit or the pull request is in the queue again. If a person took it out, nothing is wrong, and the card says `✓ ready to merge` again.
- **If somebody else pushes while it is in the queue** and GitHub merges the queued commit, Nook does not count the new one as merged. If the task has it, the task stays open.
