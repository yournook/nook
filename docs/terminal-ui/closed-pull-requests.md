# Closed pull requests

When the pull request of a task is closed without a merge, the task moves to Needs you and you decide: `f` lets the agent [do the task again](fix.md), `p` opens another pull request, and `D` drops the task. Two things on GitHub decide it without you:

| On GitHub | What Nook does |
|---|---|
| The pull request has the label `nook: wontfix` | Drops the task |
| Somebody with rights in the repository closed [the issue of the task](issues.md) as not planned | Drops the task |
| Anything else | Leaves it to you |

The details of the task say so as long as you have not decided, and so does the dialog of `P`. Nook does not make the label, so add it to the repository first.

- **Only the label and the state of the issue count.** Nook reads no comment for this and decides nothing with an AI.
- **It can happen days later.** Nook asks about once a minute, for as long as the task waits for you. It asks for all such pull requests in the same request as for the open ones, but in a part of its own, so what GitHub cannot say about a closed one holds up no open one.
- **What counts is what GitHub says right before the drop.** Nook asks once more for this pull request alone. If it was opened again or the label was taken away meanwhile, nothing happens. Nook drops one task of a project at a time, about one a minute, after it has followed all pull requests.
- **You never wait for GitHub because of it.** While Nook asks, you can drop, clean, retry, and push as always. If you do one of these at the moment of the drop, Nook puts the drop off and asks GitHub again in the next minute. Only while Nook looks through the worktree and removes it do other tasks of the project wait, as when you drop a task yourself.
- **It is the usual drop.** What is not committed is committed to the branch first, the teardown runs, the worktree is removed, and the branch and the logs stay. `t` and `T` in [the list of closed tasks](closed-tasks.md) bring the task back.
- **Ignored files are deleted, and nobody asks you.** What Git ignores is not committed, such as build output or an `.env` that you or the agent wrote in the worktree. It is gone with the worktree, as after your own drop and after a merge. Nook cannot tell build output from a file that you still need, so keep such a file somewhere else. Three things keep the task although Git ignores them: an edited file that Nook had copied there, a file that is staged, and a Git repository.
- **The teardown runs without you.** It is the command of your project, but it runs on files that the agent wrote, [outside of the sandbox](../security-model.md). No agent and no gate starts.
- **Whatever refuses a drop refuses this one too.** See [when Nook does not drop the task](#when-nook-does-not-drop-the-task).
- **If you were first, Nook does nothing.** That is so after `f`, after `p`, and after you retried, cleaned, or dropped the task. A conversation and a recheck decide nothing, so a rule can still drop the task after them, but never while something runs in it.
- **What Nook starts by itself decides nothing either.** A task can wait for [the end of its usage limit](usage.md#a-task-that-waits-for-its-limit) or for [an automatic retry](../resume.md#automatic-retries) when its pull request is closed. It stays in the group Queued then, and its details say that the pull request is closed. It does not start before GitHub has answered, also after a restart of the daemon, so it waits longer if GitHub does not answer. If the answer says that a rule asks for its drop, it does not start, also while Nook puts the drop off. If no rule asks for it, the task goes on when it is due, and a rule can still drop it after that run. It also goes on if GitHub answers but cannot say how the issue was closed, for example because the login of `gh` must not read issues. Only if this daemon has heard before that the issue asks for the drop does the task wait on. After a restart, the daemon does not know that anymore. If Nook [leaves the task to you](#what-only-you-can-solve) after a rule asked for its drop, it moves to Needs you and does not start by itself.
- **The same is true for a task that Nook has already let wait for a slot,** also if it has to wait for [another task](board.md#a-task-that-waits-for-others) first. Other tasks start before it as long as it may not start. Until it starts, its card and `nook status` say that the pull request was closed and that a rule can drop the task. They say so also after GitHub has answered that no rule asks for that, because somebody can still set the label. If the task waits for something else too, such as a slot, they name that as well, but only `nook status` names `max_in_review` and `max_parallel_total` here. The task keeps its [place in the order](../task-model.md#which-task-is-next). If its drop was refused, it moves to Needs you, has no place in the order anymore, and never starts by itself. The tasks that need it have no place either until you decide. Drop it with `D`, and then retry it from [the list of closed tasks](closed-tasks.md) if you still want it, or open the pull request again. A task that you let wait for a slot yourself starts as always, because you decided first.
- **If the pull request is opened again,** Nook follows it as before, and the label does nothing. If the label is still there at the next close, it counts.

## Who may close the issue

The author of an issue can close it as not planned without any rights in the repository. So Nook leaves the task to you, and the details say why, in these cases:

- The author closed it, and is no owner, member, or collaborator of the repository. This is the rule for [the text of an issue](issues.md#an-issue-of-somebody-else) too.
- An app closed it, such as one that closes old issues.
- GitHub does not say who closed it, for example because the account was deleted.
- The closing and the issue do not have the same reason. Somebody can change the reason later, for example from completed to not planned, and GitHub does not say who did. If the closing or the issue has no reason, that is the same. To let it count, somebody with rights opens the issue and closes it again as not planned.

Everybody else who can close an issue has rights in the repository. The same is true for everybody who can set a label, so the label always counts. An issue that was closed as completed or as a duplicate does not count.

Only the label counts, and you decide about the rest, if

- the issue is in another repository than the pull request. If the repository was renamed after the task was made and before its pull request was opened, Nook takes them for two.
- the login of `gh` must not read the issues of the repository. The details then say that Nook could not read how the issue was closed, and that it asks again.

## When Nook does not drop the task

The task then stays under Needs you, and the details and `nook status <task-id>` say why. What happens next depends on the reason:

| Why | What Nook does |
|---|---|
| Something that only you can solve, from [the list below](#what-only-you-can-solve) | Leaves the task to you and does not try this way again, whoever sets the label or closes the issue again. The other way still works, and so does `D` once you have solved it |
| [Somebody without rights closed the issue, or the reason is not clear](#who-may-close-the-issue) | Leaves the task to you. If somebody with rights closes the issue as not planned later, that counts, also if it is the same person who has rights by then |
| Something else goes on: the task is being pushed, its last run is not quite over, or Nook makes or removes another worktree of the project | Tries again in the next minute |
| Anything else, for example a mistake in `nook.toml`, a lock of Git that somebody holds, a file, a directory, or a branch that cannot be read now, a submodule that Git cannot read, or no answer from GitHub | Tries again, at first in the next minute and later about every ten. The reason stays in sight until it works. A restart of the daemon begins this anew, and so does another label or another person who closes the issue |

As long as the task waits, the details and the dialog of `P` name only the ways that still work. For one that was refused, they say that Nook does not try it again and that `D` drops the task.

**A drop that does not happen changes nothing.** Before Nook commits anything, it looks for everything that could refuse the drop. So the branch, what is staged, and your files are as before, whether Nook leaves the task to you or tries again.

There is one exception: Nook has made the commit or begun the teardown, and only then something fails, for example because Git cannot remove the worktree, the daemon is stopped, or somebody made a commit in a submodule during the teardown that [may be nowhere else](../security-model.md#what-nook-protects). Nook then takes nothing back and does not go on by itself. It leaves the task to you, and says what failed and which commit on the branch has what was not committed. No check has seen that commit, so [recheck the task](actions.md) before you push it, or drop the task with `D`. If Nook cannot record that, for example because the disk is full, the details say so, and Nook tries only to record it again, not the drop. That goes on once a minute, also while you talk with the agent or recheck the task, until it is recorded or you have decided. If the daemon is killed at that moment, for example because the computer loses power, it can record nothing. The next daemon then asks GitHub again and finishes the drop if the rule still holds. If it does not, the task waits for you with the commit on its branch.

### What only you can solve

Nobody looks at the worktree before such a drop. So apart from ignored files, everything in it needs a proof that it may go: the commit has it, or Nook or the setup made it and nobody changed it. Nook leaves the rest to you and names it:

- A file that Nook copied into the worktree, such as `.env`, was edited, also if Git ignores it. If you do not need the edit, delete the file, and `D` works.
- Something is staged that the commit would not have, because the file is different by now, Git ignores it, or Nook or the setup made it. A new file after `git add -N` does not count, unless Git ignores it. It counts too if the files of the worktree are gone and only Git still has what was staged. `D` does not look for this.
- A commit was checked out in the worktree that is on no branch and never was on that of the task. It can be one that somebody made on a detached `HEAD`, one that a rebase combined with another or that an aborted rebase left, or one that was only fetched. A commit that only `ORIG_HEAD` names, for example after a reset, counts too. Nook names it. To keep it, give it a branch with `git branch <name> <commit>`. `D` does not look for this.
- A merge, a rebase, a cherry-pick, a revert, or a bisect is not finished in the worktree. Finish or abort it. `D` does not look for this.
- `git merge --autostash` or `git rebase --autostash` put changes aside and has not brought them back. The reason names the commit that has them. `D` refuses this too: keep them with `git branch <name> <commit>`, or move them to the stash with `git merge --quit` or `git rebase --quit`.
- A file in which Git notes such a commit, `MERGE_AUTOSTASH`, `autostash`, or `ORIG_HEAD`, is empty or damaged, for example after the disk was full. Nobody can tell from it what was lost, and the next try would find the same. The reason names the file, and for the worktree itself also up to ten other commits that Nook found and that only the worktree names. It also has the commands for the right repository, that of the project or that of a submodule: `git fsck --no-reflogs` lists every other commit that no branch has as a `dangling commit`, `git show <commit>` shows one, and `git branch <name> <commit>` keeps it. Delete the file only after that, because the next drop then goes on. `D` refuses this too, except for the `ORIG_HEAD` of the worktree itself.
- There is another Git repository in the worktree, also in a directory that Git ignores: a clone, a bare one, one without any commit, or a worktree that somebody made in there. `D` does not look into ignored directories.
- A repository that the [setup](../task-model.md#what-the-setup-made) made has a change that is not committed, no commit at all, or a commit that no remote is known to have. If nothing in it would be lost, it goes with the worktree, except in a directory that Git ignores. `D` deletes it in any case.
- The setup made a directory that is [too large to record each file](../task-model.md#what-the-setup-made), and Git does not ignore it. Nobody can tell whether something in it was changed. Add it to the `.gitignore`, and it does not keep the next task.
- The worktree is locked, or is on another branch or on none. That is so too if its files are gone and Git still has its entry.
- It has a change in a submodule, or a commit that is [only in a submodule](../security-model.md#what-nook-protects). A submodule in which nothing would be lost does not keep the task.
- A submodule needs objects that go with the worktree or with the temporary files of the task, keeps no reflog, or has worktrees of its own. Something that is only staged in what is left of a submodule counts too.
- It has a change that Nook cannot commit, such as a file outside the patterns of a sparse checkout.
- Its branch is gone, or Git does not take it for a worktree of the repository anymore.
- Nook was stopped while it brought new changes of [earlier tasks](earlier-tasks.md) into the worktree, and has not finished that.

## What Nook says about it

The details have a section `rules about the closed pull request`. It names the rule, the pull request, and who set the label or closed the issue, and it stays after the task is closed and after a retry. What Nook tries again is there only as long as that is so, and an open screen changes by itself when it begins or ends. `nook status <task-id>` has the same, and `--json` has [`closing_rules`, `drop_rules`, and `rule_put_off`](../status-json/pull-request.md). If Nook [writes to the issue](issues.md#the-state-of-a-task-on-its-issue), its comment says that the task was given up and because of which rule.
