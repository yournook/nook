# Pull requests

When a task passes, or you approve it, nook pushes its branch and opens a pull request without being asked. When the task passes again with a new commit, nook pushes that to the same pull request. nook never forces a push. [Merging and closing](#merge-or-close-it) are up to you, unless you [let nook merge](#let-nook-merge).

- If the push or opening the pull request fails, the task stays Passed and in Ready. The card says why, such as `No PR: nook/1 was not pushed`, and the details have the whole reason. nook doesn't try again on its own, but `p` does.
- If only the connection failed, you don't have to do anything. The card says `No PR: nook tries again: nook/1 was not pushed`, and nook pushes the task about a minute after GitHub can be reached again. If the push then still finds no connection, nook waits longer after each try, up to an hour. `p` pushes at once.
- If the pull request was closed or merged, nook doesn't open another one, unless you let the agent [do a closed one again](fix.md). `p` does open one.
- If the task needs others, its pull request [waits for their merge](../task-model.md#the-pull-request-of-a-later-task), so that it shows only its own changes. The card says so. After a squash or a rebase, nook first merges the default branch into the task and runs the gates again. If that fails, the task moves to Needs you. `p` and `nook task pr --early` don't wait.
- If a task that it needs [has a new commit](../task-model.md#when-an-earlier-task-changes), nook doesn't push the task before you have looked at it.
- If the daemon is restarted, it continues a push that was interrupted, and opens no second pull request.

To push only with `p` or `nook task pr`, turn this off in `~/.nook/nook.toml` for every project, or in the `nook.toml` of a repository for that one:

```toml
[pull_request]
auto = false
```

If either file turns it off, it is off. If you turn it on again, nook pushes only tasks that run after that. If you push the branch and open the pull request yourself, press `p`, and nook [follows it all the same](by-hand.md#if-you-pushed-your-commits).

`p` asks GitHub and then shows the repository, the branch, the number of commits, and the text that nook writes: the gates, who approved the task, and [what you asked for](#what-the-pull-request-says). You can change the title, and open the pull request as a draft. `enter` pushes the branch and opens the pull request. When nook opens one on its own, it uses the same title and text, and never opens a draft.

Both ways have this in common:

- You need a remote `origin` on github.com and the [GitHub CLI](https://cli.github.com) with a login (`gh auth login`). A login with a fine-grained token needs these rights for the repository: read checks, statuses, and actions, and write contents and pull requests. If nook writes to issues, it also needs to write those. If something is missing, the dialog or the card says what.
- The title is the one of `nook run --title`, or else the first line of the first prompt.
- nook pushes only the commit that the gates ran on. If the branch has moved since, it pushes nothing.
- If the branch already has an open pull request, the commits go to that one, and its title and text stay.
- If commits are on your base branch but not on GitHub, nook pushes them too, because the branch contains them. The dialog of `p` says how many there are.
- If the push is refused, the dialog says why, and the task stays Passed. If only opening the pull request fails, `enter` tries that again and pushes nothing twice.

## What the pull request says

Your prompt is in a collapsed block at the end of the text, because it is written for the agent. What nook or the `prompt` of an agent in `nook.toml` adds to it is left out.

- **If the task had more than one run,** a line such as `runs: 3` says so, and the name of each block says which runs had that prompt. The same prompt appears only once.
- **If you added a text when you retried the task,** what you added last comes first, and the prompt of the first run follows. What you added in the runs between them is left out.
- **The prompt of [a fix](fix.md) is left out,** even if you changed it, because it can have logs and comments of others in it. The line about the runs says which of them were fixes. What you asked for in the last run before the fix counts as the last prompt.
- **What you type in a conversation** isn't in the text.
- **For a task from an issue,** the text begins with `Closes #52.`, so that GitHub closes the issue when the pull request is merged into the default branch. The text of the issue is left out, and what you added to it in the first run follows. If you changed the text of the issue itself, your whole prompt follows. If you asked for something else in the last run, that is in a collapsed block at the end.
- **GitHub takes at most 65,536 characters.** If the text would be longer, nook cuts the first prompt, and then the last one if that is not enough. A line that begins with `cut:` says so.

nook writes the text when it opens the pull request. A later run doesn't change it.

## After the pull request is open

nook asks GitHub about once a minute, and right after a push. The details show the checks, the reviews, and the comments. While nothing is wrong, the task stays in Ready, and the card, the details, and `nook status` say whether it can be merged:

| On GitHub | The card says |
|---|---|
| A check runs | `PR #40 ▸ checks run` |
| GitHub has not answered about the last commit yet | `PR #40 ▸ waits for GitHub` |
| Every check passed or was skipped, and it can be merged | `PR #40 ✓ ready to merge` |
| It has no checks, and it can be merged | `PR #40 ✓ ready to merge` |
| The same, and [nook merges by itself](#let-nook-merge) | `PR #40 ✓ ready, nook merges it`, or why you merge it, such as `✓ ready: you made a commit, so you merge it` |
| Every check passed, and a rule stops the merge | `PR #40 ✓ checks passed, draft`, or `needs an approval`, `behind main`, `blocked by a rule` |
| It has no checks, and a rule stops the merge | `PR #40 draft` |
| It is in [the merge queue](#a-merge-queue) | `PR #40 ▸ in the merge queue` |
| Its branch has commits that nook did not push | `PR #40 has other commits, ✓ checks passed`, or what else GitHub says about them |

- **Right after a push,** GitHub may not have registered the checks of the commit yet. If a commit has no checks, nook accepts that only two minutes after it pushed the commit. Until then, the card says `▸ Waits for GitHub`.
- **If GitHub still reports on an earlier commit** than the one that nook pushed last, that doesn't count, and the card waits.
- **If somebody else pushed to the branch,** for example a merge of `main`, the card says `has other commits`. Your gates didn't check them, so nook doesn't merge the pull request. Merge it on GitHub, which `O` opens. The checks, the reviews, and a conflict that you see are those of the last commit on GitHub. If one of them is wrong, the task needs you as always. If such a commit has no checks, nook accepts that two minutes after GitHub first told nook about the commit.
- **`behind main`** appears only if the repository requires a branch to be up to date before a merge.

The task stays Passed whatever GitHub says. If something is wrong, it moves to Needs you, and the card says what:

| The card says | What you can do |
|---|---|
| `PR #40 conflicts with main` | `f`: the agent merges the base branch into the branch of the task and solves the conflict |
| `PR #40 changes requested` | `f`: the agent does what the unresolved comments ask for |
| `PR #40 CI failed: test` | `f`: the agent gets the log of the failed check and fixes it. A check that was canceled or cut off counts as failed too. If its machine was the reason, run it again on GitHub |
| `PR #40 was taken out of the merge queue: failed checks` | `m` puts the same commit into [the queue](#a-merge-queue) again. If the change itself has to be different, press `i` and then `t` to talk with the agent about it |
| `PR #40 was closed without a merge` | `f`: the agent does the task again in another way. `p` opens another pull request, and `D` drops the task. See [below](#a-pull-request-that-was-closed) |
| `PR #40 was merged, but the task is open` | Usually, the task has commits that the pull request lacked. `p` opens another one for them, and `D` drops the task. If nook [couldn't close it](#a-merged-task-that-stays-open), the details say why, and that nook tries again |

- **`f` is [a fix](fix.md)** that the agent does alone. With `i` in the details, or `i` and then `t` on the board, you talk with the agent about the same things.
- **After a fix or a conversation,** all gates run again. If the task is Passed, its new commit goes to the same pull request. Nothing is fixed until you ask.
- **The task goes back to Ready on its own** when nothing is wrong anymore, for example after a check that was run again has passed. While that check runs, the card says `▸ Checks run`. The task stays where it is while GitHub hasn't decided about a conflict. A push answers a request for changes, which counts again with the next review.
- **Every check counts,** even one that GitHub doesn't require. One that timed out, was canceled, was cut off, or couldn't start has failed, and one that was skipped has passed. Only people who can write to the repository can request changes.
- **When the pull request is merged,** the task is closed as merged and leaves the board. nook removes its worktree and its local branch, and keeps its logs until 20 more tasks are closed.
  - nook first commits any uncommitted changes to the branch. Ignored files, such as build output, are deleted with the worktree, and nook doesn't ask you.
  - The branch stays if its last commit isn't the one that GitHub merged, for example because of such changes. It also stays if another worktree has it checked out, or if Git can't delete it. [The list of closed tasks](closed-tasks.md) then says why.
  - It doesn't matter whether your local base branch has the merge, whether it was a squash or a rebase, who pushed the commit of the task, or whether its gates failed. If somebody pushed more on top before the merge, nook gets that from GitHub to see that your commit is in it.
  - Some merged tasks [stay open](#a-merged-task-that-stays-open).
- **If GitHub doesn't answer,** the card keeps its last mark and says how old it is, such as `PR #40 ✓ ready to merge, as of 5m ago`, and the details show what GitHub said last. No task moves because of it. If there is no connection, nook keeps asking once a minute, so it soon knows that GitHub is back. If GitHub refuses, for example because of a limit, nook asks less and less often until there is an answer.

### A pull request that was closed

When the pull request of a task is closed without a merge, the task moves to Needs you, and you decide: `f` lets the agent [do the task again](fix.md), `p` opens another pull request, and `D` drops the task.

- **Until you have decided, nothing starts by itself:** no [automatic retry](../resume.md#automatic-retries), and no resume at [the end of a usage limit](usage.md#a-task-that-waits-for-its-limit).
- **This also applies to a task that nook had already put in line** for a slot or behind another task. It has no place in the order anymore, and the tasks that need it have none either. Drop it with `D`, and retry it from [the list of closed tasks](closed-tasks.md) if you still want it. A task that you put in line yourself after the close starts as always.
- **A conversation or a recheck doesn't count as a decision,** also if the task gets the newest commits of the base branch meanwhile.
- **If the pull request is opened again on GitHub,** nook follows it as before, and what was planned continues. If you let the agent do the task again in between, nook follows the pull request again only after `p`.

### A merged task that stays open

A task that ended in an error after its last push stays open after the merge, because it can hold work that was never checked. Close it with `nook task clean`.

A task also stays open while nook can't get from GitHub what was merged, if it needs that to see whether your commit is in it. That happens, for example, when `git fetch` can't log in. nook then refuses `nook task clean` too, because the tasks that need this one would wait for its merge forever. It also refuses `p` and `nook task pr`, because they could open a second pull request for what was already merged. If it stays like this, drop the task with `D`, which keeps its branch. Then decide [what the tasks behind it do](board.md#a-task-that-waits-for-others).

A task also stays open if you took a commit out of it that nook knows to have been in the pull request: you moved the branch back, for example with `git reset`, and ran the gates on that with `c`. nook never forces a push, so the base branch may then have something that the task no longer has. The reason names the last commit that nook knew in the pull request.

- Look at what was merged, and then close the task with `nook task clean`, or with `D`. If nook hadn't told you yet, it refuses `nook task clean` once with this reason, and the command works a moment later. The task doesn't count as merged then, so decide [what the tasks behind it do](board.md#a-task-that-waits-for-others).
- If you moved the branch forward to that commit again before the merge, the task stays open too, until you press `c` and the gates have run on it.
- As long as the gates haven't run again on the branch that you moved back, this doesn't count, and the task is closed as merged. So you can reset the branch to the base branch after the merge.

A task also stays open if nook can't remove its worktree. That is the case for a worktree with a commit that is [only in a submodule](../security-model.md#what-nook-protects), or with an edited file that nook had copied there, such as `.env`. The task then needs you, and the card says that the pull request was merged, but the task is open.

- **`nook status <task-id>` says what is in the way,** and so does the [notification](notifications.md). Both say it only once the second try has failed too, because the first one can fail for a reason that goes away by itself.
- **nook tries again by itself.** The first tries are a minute apart. As long as the same thing is in the way, each wait is twice as long as the one before, up to an hour. If something else is in the way, the waits begin at a minute again.
- **To try at once,** run `nook task clean <task-id>`. It closes the task as merged, as nook does by itself, so the tasks that wait for it can continue.
  - It first commits any uncommitted changes to the branch, and removes the worktree. The branch then stays, and the command says which commit has the changes and why it kept the branch.
  - If somebody switched the worktree to another branch, the task is cleaned instead, and the worktree stays as it is.
  - If nook refuses the command too, it says why, and nook tries again within moments and then after the next wait. A daemon that starts also tries at once.
- **If the worktree has no branch checked out,** as in the middle of a rebase or after `git checkout origin/main`, nothing closes the task, because the worktree can have work that is on no branch. Finish or abort what is in progress there, or switch the worktree back to the branch of the task. Then run `nook task clean <task-id>` again. The command and `nook status <task-id>` say this too.
- **Once nothing is in the way anymore,** the next try closes the task as merged, and it leaves the board.

## Let nook merge

By default, nook merges only what you confirm. To let it merge what passed everything, both of these files need the same two lines, because the one is your decision and the other that of the project:

```toml
[pull_request]
auto_merge = true
```

- **`~/.nook/nook.toml`** is for everything on your machine. `Merge by itself` [in the settings](settings.md#change-them-on-a-screen) turns it on and off there. If nook finds a mistake in the file, the switch says so instead, because nook merges nothing then.
- **The `nook.toml` of the project** counts as it is in the last commit of the default branch on GitHub, so merge that change first. nook never writes this one for you.

It does nothing with `auto = false`, because nook merges only what it also pushes by itself.

nook then merges the pull request of a task into its base branch once every gate passed, GitHub has run its checks and everything there has passed, and nothing needs a person. It merges only the commit that the gates checked, and puts it into [the merge queue](#a-merge-queue) if there is one. [What nook merges by itself](../task-model.md#what-nook-merges-by-itself) has all rules. Afterwards you get [a notification](notifications.md), and [the history](history.md) of the task says `by nook`.

**If nook leaves a merge to you, it says why.** The task is in Needs you then, as it waits for nothing else, and the details have the whole reason in the row `Merge`:

| The card says | What you can do |
|---|---|
| `✓ ready: you hold it back, so you merge it` | `m` merges it, or `M` lets nook do it |
| `✓ ready: you made a commit, so you merge it`, or that nook cannot tell who made a commit or changed the files | The same. The details name the commit or the files |
| `✓ ready: files changed after a gate was interrupted, so you merge it` | The same. nook can't tell whether the gate wrote these files or a person, so look at them first. The details and the dialog of `M` name them |
| `✓ ready: its text is from an issue, so you merge it`, or that a [lead](lead.md) started it or wrote something for it | The same |
| `✓ ready: nook could not merge it, so you merge it` | The same. The details have the answer of GitHub |
| `✓ ready: it needed you before, so you merge it` | `m` merges it. What a person had to look at once, nook never merges |
| `✓ ready: no check ran on GitHub, so you merge it`, or that the change says what GitHub checks | `m` merges it. nook has no proof there |
| `✓ ready, but nook could not merge it yet and tries again` | Nothing. The details say what went wrong |

If a reason names files, the details show their changes first, and the pull request below them.

If several things hold a task back, the card has the first one and how many more there are, such as `+1`. The details have all of them, in the order in which they came.

Some tasks nook cannot merge, whatever you allow, and then `M` does nothing. The details say so: the pull request is closed, the task did not pass, or the pull request has commits that nook did not push, so you merge it on GitHub.

**`M` holds a task back, or lets nook merge it again.** Each asks before it does something.

- **Hold it back at any time,** also before there is a pull request. The task then waits for you. `nook run --no-auto-merge` starts a task that way.
- **A hold can come too late.** If nook has already asked GitHub for the merge, or if the pull request is in the merge queue, GitHub may still merge it, and nook says so. You can take it out of the queue on GitHub.
- **Letting nook merge ends everything that holds the task back.** The dialog lists all of it. If that is more than fits on the screen, `enter` goes on to the next reasons, and lets nook merge only once you have seen the last one. If something new comes up while you read, that still holds the task back, also if it is the same thing once more, and nook says so. Look at the changes before you confirm: nook asks nobody again.

Without a terminal, `nook task hold-merge <id>` holds a task back, and `nook task hold-merge <id> --release` prints what holds it back, each reason with a number, and asks you before it lets nook merge it. In a script, nobody can answer, so that changes nothing and prints the command with the numbers, such as `nook task hold-merge 1 --release 7,9`. This one does not ask. It ends exactly the reasons with these numbers, and nothing if one of them does not hold the task back anymore. `nook status <id>` shows who merges the task in its row `merge`, and [`--json`](../status-json/merger.md) has every reason.

## Merge or close it

`m` merges the pull request of the chosen task, on the board and in the details. In the details, you can see whether that is possible now:

- The row of the state says `✓ Ready to merge`, or why not, such as `▸ Checks run` or `CI failed: test`.
- At the top right is `m merges it` or `It cannot be merged yet`, or what a fix would do if something is wrong.
- There is also a button. If the pull request can't be merged now, the button is dim and says `Merge, not yet`, or `No merge` in a small window.
- If [somebody else pushed to it](#after-the-pull-request-is-open), the button says `Merge, not here`, and at the top right is `O opens GitHub, to merge it there`.

If you press the button or `m` while a merge isn't possible, nook says why.

`m` asks GitHub again and then shows what would be merged: the pull request, the branch that it goes into, the commit, its checks, its reviews, and the way of merging. Nothing happens on GitHub until you press `enter`, and `esc` leaves everything as it is. You can't undo a merge.

- **The way of merging.** The dialog has only those that the repository allows: a merge commit, a squash, or a rebase. It names one: the default that GitHub names, or else a merge commit. If there are others, `left` and `right` choose another one and show all of them. A click on the name shows them too.
- **Exactly that commit.** GitHub gets the commit that the dialog showed, and refuses if the branch has another one by then. So a push in between isn't merged unseen.
- **What prevents a merge.** nook says which of these it is, and gives you no way around them:
  - A check is running or has failed. Because [every check counts](#after-the-pull-request-is-open), nook also refuses after a failed check that GitHub doesn't require. You can still merge such a pull request on GitHub.
  - There is a conflict.
  - A request for changes has no answer yet.
  - The pull request is a draft.
  - A rule of GitHub isn't met.
  - The branch on GitHub has commits that nook didn't push.
  - The branch in the worktree has [commits that you added](by-hand.md#what-the-card-says) and that the gates haven't seen.
  - The branch got commits of its base branch that nook didn't know about when the gates ran. GitHub may then merge more than [the changes that nook shows](../task-model.md#the-base-branch-before-the-gates). Look at the pull request on GitHub, and merge it there.
- **After the merge,** the same happens as after one on GitHub: the task is closed as merged, and [its worktree and its local branch are removed](#after-the-pull-request-is-open). The settings of the repository decide whether the branch on GitHub is deleted.

`X` closes the pull request without a merge. You can write a reason, which becomes a comment there, and `enter` closes it. nook doesn't ask whether you are sure, because you can open a closed pull request again on GitHub. The task keeps its worktree and its branch and moves to Needs you. If the comment can't be written, the pull request stays open, and the dialog says why.

`nook task merge <id> --pr <number>` and `nook task close-pr <id> --reason <text>` do the same without a terminal. Without `--pr`, or with the number of another pull request, nothing is merged. `--method` chooses the way of merging: `merge`, `squash`, or `rebase`. nook refuses it if there is a merge queue.

### A merge queue

If the base branch has a [merge queue](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue) on GitHub, `m` and `nook task merge` put the pull request into it, and the dialog and the command say so. GitHub tests the pull request there together with the others, and merges it if it passes. nook then closes the task. nook never merges past the queue.

- **The settings of the queue determine how it merges,** so you don't choose a way of merging. The branch doesn't need to be up to date with the base branch.
- **While the pull request is in the queue, nook pushes nothing to it,** not even after `p`. GitHub wouldn't take the new commit into the queue: it would merge the one that was queued, and the new one would be missing. nook pushes by itself once the pull request has left the queue. To push earlier, take it out on GitHub.
- **If GitHub takes it out,** the task moves to Needs you, and the card has the reason. That is over once the branch has a new commit or the pull request is in the queue again. If a person took it out, nothing is wrong, and the card says `✓ Ready to merge` again.
- **If somebody else pushes while it is in the queue** and GitHub merges the queued commit, nook doesn't count the new one as merged. If the task has the new commit, the task stays open.
