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
- **It is the usual drop.** What is not committed is committed to the branch first, the teardown runs, the worktree is removed, and the branch and the logs stay. `t` and `T` in [the list of closed tasks](closed-tasks.md) bring the task back.
- **Whatever refuses a drop refuses this one too.** See [when Nook does not drop the task](#when-nook-does-not-drop-the-task).
- **If you were first, Nook does nothing.** That is so after `f`, after `p`, and after you retried, cleaned, or dropped the task. A conversation and a recheck decide nothing, so a rule can still drop the task after them, but never while something runs in it.
- **If the pull request is opened again,** Nook follows it as before, and the label does nothing. If the label is still there at the next close, it counts.

## Who may close the issue

The author of an issue can close it as not planned without any rights in the repository. So Nook leaves the task to you, and the details say why, in these cases:

- The author closed it, and is no owner, member, or collaborator of the repository. This is the rule for [the text of an issue](issues.md#an-issue-of-somebody-else) too.
- An app closed it, such as one that closes old issues.
- GitHub does not say who closed it, for example because the account was deleted.

Everybody else who can close an issue has rights in the repository. The same is true for everybody who can set a label, so the label always counts. An issue that was closed as completed or as a duplicate does not count.

Only the label counts, and you decide about the rest, if

- the issue is in another repository than the pull request. If the repository was renamed after the task was made and before its pull request was opened, Nook takes them for two.
- the login of `gh` must not read the issues of the repository. The details then say that Nook could not read how the issue was closed, and that it asks again.

## When Nook does not drop the task

The task then stays under Needs you, and the details and `nook status <task-id>` say why. What happens next depends on the reason:

| Why | What Nook does |
|---|---|
| Something in the worktree that only you can solve: a copied file was edited, the worktree is locked or on another branch, it has a submodule that was filled in or a Git repository of its own, or a staged change that Nook cannot commit | Leaves the task to you and does not try this way again, whoever sets the label or closes the issue again. The other way still works, and so does `D` once you have solved it |
| [Somebody without rights closed the issue](#who-may-close-the-issue) | Leaves the task to you. If somebody with rights closes the issue later, that counts |
| Anything else, for example a mistake in `nook.toml`, a lock of Git that somebody holds, a file that cannot be read, or no answer from GitHub | Tries again, at first in the next minute and later about every ten. The reason stays in sight until it works. A restart of the daemon begins this anew |

As long as the task waits, the details and the dialog of `P` name only the ways that still work. For one that was refused, they say that Nook does not try it again and that `D` drops the task.

## What Nook says about it

The details have a section `rules about the closed pull request`. It names the rule, the pull request, and who set the label or closed the issue, and it stays after the task is closed and after a retry. What Nook tries again is there only as long as that is so. `nook status <task-id>` has the same, and `--json` has [`closing_rules`, `drop_rules`, and `rule_put_off`](../status-json/pull-request.md). If Nook [writes to the issue](issues.md#the-state-of-a-task-on-its-issue), its comment says that the task was given up and because of which rule.
