# Closed pull requests

When the pull request of a task is closed without a merge, the task moves to Needs you and you decide: `f` lets the agent [do the task again](fix.md), `p` opens another pull request, and `D` drops the task. Two things on GitHub decide it without you:

| On GitHub | What Nook does |
|---|---|
| The pull request has the label `nook: wontfix` | Drops the task |
| Somebody with rights in the repository closed [the issue of the task](issues.md) as not planned | Drops the task |
| Anything else | Leaves it to you |

The details of the task say so as long as you have not decided, and so does the dialog of `P`. Nook does not make the label, so add it to the repository first.

- **Only the label and the state of the issue count.** Nook reads no comment for this and decides nothing with an AI.
- **It can happen days later.** Nook asks about once a minute, for as long as the task waits for you. It asks for all such pull requests together with the open ones, in the same request.
- **It is the usual drop.** What is not committed is committed to the branch first, the teardown runs, the worktree is removed, and the branch and the logs stay. `t` and `T` in [the list of closed tasks](closed-tasks.md) bring the task back.
- **Whatever refuses a drop refuses this one too,** for example a copied file that was edited. The task then stays under Needs you, and the details and the dialog of `P` say why. Nook does not try that again, but the other way still works. `D` works too, once nothing refuses it.
- **If you were first, Nook does nothing.** That is so after `f`, after `p`, and after you retried, cleaned, or dropped the task. A conversation and a recheck decide nothing, so a rule can still drop the task after them, but never while something runs in it.
- **If the pull request is opened again,** Nook follows it as before, and the label does nothing. If the label is still there at the next close, it counts.

## Who may close the issue

The author of an issue can close it as not planned without any rights in the repository. So Nook leaves the task to you, and the details say why, in these cases:

- The author closed it, and is no owner, member, or collaborator of the repository. This is the rule for [the text of an issue](issues.md#an-issue-of-somebody-else) too.
- An app closed it, such as one that closes old issues.
- GitHub does not say who closed it, for example because the account was deleted.

Everybody else who can close an issue has rights in the repository. The same is true for everybody who can set a label, so the label always counts. An issue that was closed as completed does not count.

Only the label counts, and you decide about the rest, if

- the issue is in another repository than the pull request. If the repository was renamed after the task was made and before its pull request was opened, Nook takes them for two.
- the login of `gh` must not read the issues of the repository.

## What Nook says about it

The details have a section `rules about the closed pull request`. It names the rule, the pull request, and who set the label or closed the issue, and it stays after the task is closed and after a retry. `nook status <task-id>` has the same, and `--json` has [`closing_rules`](../status-json/pull-request.md). If Nook [writes to the issue](issues.md#the-state-of-a-task-on-its-issue), its comment says that the task was given up and because of which rule.
