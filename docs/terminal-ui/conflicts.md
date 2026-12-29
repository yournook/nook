# Conflicts between tasks

While an agent works, Nook finds out whether its changes conflict with those of another task or with the base branch. The card says so in its second line, before any gate has run:

```
╭─ ▸ 21 ──────────── 21m ─╮
│ Rework the settings…    │
│ conflicts with 23       │
╰─────────────────────────╯
```

Both tasks show it. It says `conflicts with 23 and 25` for two tasks, `conflicts with 3 tasks` for more, and `conflicts with main` for the base branch. What a person has to act on comes first in that line, and then a card without room for both shows only that. A very narrow card says `conflicts: 23`.

In the details, `conflicts` in the list says how much there is and how old that is. Chosen, it has each of them:

```
conflicts with 23 · Show unread messages (working)
  src/settings.rs
  src/config.rs
Nothing to do now. The one that is merged later gets the conflict with main then. Before its gates, Nook can ask its agent once to solve that. Later, a fix does it.
```

If the task has [taken the other one in](../task-model.md#a-task-whose-pull-request-merges-by-itself) before its gates, that is there until the other one is merged:

```
conflicts with 19 · Add rate limiting (PR #40, merges by itself)
  src/api.rs
Taken in before the gates. This task comes after 19 now.
```

The card does not show it, because the conflict is solved. If the other task changes its mind, for example because its auto-merge is turned off, the last line says so and what you can do.

The brackets have the state of the other task and its pull request, and whether GitHub merges that by itself. At most ten files are named, and then how many more there are. `nook status <task-id>` prints the same, and [the JSON output](../status-json/conflicts.md) has it as fields.

What a look has found is a hint. Nothing in Nook relies on it: no task waits, no gate runs again, and nothing is merged or refused because of it. Before Nook takes another task in, it compares the two once more.

## What is compared

Nook compares each two tasks of a project whose changes are not merged, and each of them with the base branch as your repository knows it. If the branch here and the one of `origin` differ, the newer one counts, and if each has commits that the other lacks, that of `origin`. Nook fetches nothing for it.

- **A task whose agent works** counts with the files in its worktree, also those that are not committed. New files count, and ignored ones do not. What the setup made does not either.
- **A task whose agent was stopped or has failed** counts in the same way, because Nook has not committed what the agent left.
- **Every other one** counts with its last commit. If it has a pull request, that is what was pushed, or a newer commit that Nook has not pushed yet.
- **Not compared** are tasks that have not started or have changed nothing, and those that are merged, cleaned, or dropped.
- **A task and one that it comes after** are not compared with each other, because it has the changes of that one.

Only the own changes of a task count. What it has from an earlier task, or from the base branch because it started later or has taken that in, is no conflict between it and another task. If two tasks started with different commits, Nook first moves the changes of both onto what the two started with together, and then merges them there. So a file that the base branch has renamed in between is found, and named as it is called now. Where one of them conflicts with what the other one started with, Nook takes the whole place as changed by it. If the other one has changed something there too, both show it.

## When Nook looks

Every 5 minutes while an agent of the project works, once when an agent has ended, and once when a task gets a commit without one, such as from `nook task update`. Nook merges two tasks again only if one of them has changed since, or if the settings or the attributes of the repository that say how Git merges have. In a project in which nobody works, no Git starts by itself. While an agent works, none starts if no agent has done anything since the last look, unless something was not known then. An agent in the middle of an operation, such as a long command, or one that does not tell Nook when an operation ends, as Codex and OpenCode do not, can have changed anything, so Nook looks each time. The same goes for Claude Code to the end of its run once it has started a command in the background. It also goes for a task whose agent was stopped or has failed, if that can have left something running: if it ended in the middle of an operation or with a command in the background, if a process that it left still runs, or if the daemon has started again since. Nook reads its worktree in each look then. What a command leaves running without saying so, such as `docker compose up -d`, Nook does not know, and sees what it changes only after the next operation. If only the base branch moves, the next look sees it that something else causes.

A look reads only the worktrees in which something can have changed, and those that are merged with one of these. If the base branch has moved, it merges each task with that again and keeps what it has found between two tasks. So if the base branch has just got a change that was in conflict between them, such as one that both had from a third task, both cards show that until one of the two tasks changes. What you change by hand in the worktree of a task whose agent has ended counts once the task has a new commit or its agent has run again.

A look may not get to everything within [its limits](#when-nook-does-not-know). What it did not get to is not known, and Nook begins with it the next time.

What was found holds until the next look. If one of the two is merged, cleaned, or dropped, or comes after the other one now, both stop to show it at once.

## What to do

| The conflict | What happens |
|---|---|
| With another task | Nothing to do now. The one that is merged later gets the conflict with the base branch then. If its gates have not run yet, Nook can [ask its agent once](../task-model.md#a-conflict-with-the-base-branch) to solve that. Later, a fix does it. |
| With another task whose pull request GitHub merges by itself, before the gates of this one | Nook [asks the agent once](../task-model.md#a-task-whose-pull-request-merges-by-itself) to merge that pull request, and this task comes after the other one from then on. The card says `the agent solves the conflict with task 19` meanwhile. If the agent does not solve it, [`f` or `nook task fix`](fix.md) lets it try again. |
| With the base branch, while the agent works | It comes once the base branch is taken in. That is [before the gates](../task-model.md#the-base-branch-before-the-gates) if Nook does it there, and then Nook can ask the agent once to solve it. Otherwise it comes with the pull request. |
| With the base branch, while the agent solves it | Nothing to do now. Nook has asked the agent, and the card says `the agent solves the conflict with main`. |
| With the base branch, once the agent has ended | It comes after the next run of the agent or with the pull request. If the gates or GitHub have found it already, [`f` or `nook task fix`](fix.md) lets the agent solve it now. |

`nook task update` is not for this. It takes in [the changes of earlier tasks](../task-model.md#when-an-earlier-task-changes).

## When Nook does not know

A card says nothing then. The details and `nook status <task-id>` have one line, such as `conflicts not known: Nook has not looked since its daemon started`. What was found about other tasks still counts, with `not known if there are more` below it. If two tasks conflict in one file and another one is not known, Nook names only the first.

- **After a start of the daemon,** nothing is known until Nook looks. The result is only in the memory of the daemon.
- **A file that a program has to read or merge,** such as one of Git LFS, with a `filter` or a driver in `merge` of the `.gitattributes`. The setting `merge.default` of Git can name such a driver for every other file. Nook starts no such program, because an agent could have chosen it. A driver counts only if both tasks have changed the file. If they conflict in other files too, Nook names these. With `merge.renormalize`, the same goes for a `filter`. But as long as a file that needs a `filter` is changed and not committed, nothing is known of its task.
- **A submodule of which both tasks have another commit.** Only the repository of the submodule could say whether one of them has the other. If files are in conflict too, Nook names these.
- **A conflict for which Git names no file,** such as a new file in a directory that the other task has split into several.
- **A file that one task has deleted or replaced** and that the base branch has changed before the other task started, if that one has changed it too. Git keeps only one side of such a file.
- **A file in which two starts are in conflict with each other,** such as an earlier task and the base branch, if both tasks have changed it. Nobody can tell then what is a change of their own.
- **More than 100 MB of new and changed files** in one worktree, or 200 MB in all that a look reads. Nook has to write them a second time.
- **A worktree in which Git does not say what is there:** it is gone, another branch is checked out, a merge has left files in conflict, or `git update-index` has hidden files.
- **An object that is missing,** as in a partial clone. Nook does not fetch it.
- **Git takes longer** than 30 seconds for one step or 4 minutes for a whole look.

This never holds up a task, and it is not known only for the tasks that it is about.
