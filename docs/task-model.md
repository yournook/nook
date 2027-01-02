# The rules of a task

The code has the states of a task, and what moves it from one state to another, in a single table: `next` in [transition.rs](../crates/nook-protocol/src/transition.rs). The directory [formal](../formal) has the same table in [Lean](https://lean-lang.org), with proofs that a task, and the tasks of a project together, keep the rules below whatever happens to them. A Rust test compares the two tables.

You need Lean only to change the table or the proofs, not to build or test nook.

## The rules of a single task

1. A task becomes Passed in three ways only:
   - All its gates passed and nothing speaks against the result.
   - A person approved it.
   - A run that began from Passed ended without a change. A person started that run, as a conversation or as a fix. This does not include a [resumed](#tasks-that-run-again) task.
2. A task that is Failed or Error does not become Passed later unless its gates passed or a person approved it in between. The same goes for a new task.
3. Nothing leaves Cleaned or Merged. A Dropped task comes back only if a person asks for it.
4. A task in Needs review stays there until a person does something, or its pull request is merged.

The proofs are in [Rules.lean](../formal/Nook/Rules.lean), with one heading for each rule.

A task that cannot go on without a person says why, and what helps. `nook status <task-id>` prints this, and [its JSON output](status-json/needs-you.md) lists every cause and every action. [cause.rs](../crates/nook-protocol/src/cause.rs) decides both for each state and reason. It asks the same rules that accept or refuse a command, so nook does not name a command that these rules would refuse.

## The rules of the tasks of a project

`nook run --after 12 --after 13 "Write the guide"` starts a task once tasks 12 and 13 are Passed or Merged. Until then it is Waiting. To create several tasks that need each other, run `nook run` once for each, or ask [the lead](lead.md) to do it. `nook project stop` [stops a project](terminal-ui/projects.md#stopping).

1. A task does not start before every task that it depends on is Passed or Merged. This applies to its first run, and to every retry and fix.
2. A task that fails, or ends with an error, changes nothing for a task that does not depend on it, directly or through others. The other task keeps its state, and if it could start before, it still can. It may even start sooner, because a slot becomes free.
3. Dependencies never form a circle, whatever is added or removed.
4. While a project is stopped, no agent and no gate starts in it. Only a person starts the project again.
5. At most `max_parallel` tasks that are not conversations are active in a project. A conversation needs no free slot.

The model is in [Project.lean](../formal/Nook/Project.lean) and the proofs are in [ProjectRules.lean](../formal/Nook/ProjectRules.lean), with one heading for each rule.

The proofs hold only with these details:

- **A queued task can lose its turn.** A dependency that was Passed runs again if a person starts a conversation about it or a fix. A task that depends on it and is already Queued must not start then. So nook checks the dependencies when a task starts, not only when it leaves Waiting.
- **A conversation, a recheck, or an update does not wait for dependencies.** All of these are about a task that was prepared earlier, when its dependencies were done. A new conversation with dependencies does wait for them.
- **A closed dependency can hold a task forever.** Cleaned does not count as Passed, and nothing leaves it. The task that depends on it waits until a person removes the dependency. So nook shows the tasks that depend on a Dropped or Cleaned one, directly or through others, among those that need a person. They stay Waiting: the reason that they need a person lies in the other task, and it is gone once a Dropped one is retried.
- **A stop also applies to conversations.** Rule 4 is stronger than rule 5: in a stopped project, a conversation is refused.
- **A stop applies between the steps of a run.** The agent of a task that is Preparing does not start, and neither does the next gate of a task that is Verifying. A task whose agent ends may still become Verifying, and its gates wait.
- **A conversation is one until its run ends.** Its gates take no slot either. If they did, they could exceed `max_parallel`, because nobody checks for a free slot when the agent ends. A recheck or an update is not a conversation, even if the run before it was one.
- **A lower `max_parallel` stops nothing.** The tasks that are running go on, so for a while there may be more than the new limit allows. No other task starts until there are fewer.

## Tasks that run again

The table has the triggers below for a task that runs again without a person retrying it, or that goes on where it was. So far, nook gives only these:

- `auto_retry` and `auto_retry_at_limit`, for [the automatic retries](resume.md#automatic-retries)
- `resume` and `resume_at_limit`, which `nook task resume` causes
- `condition_met` and `condition_met_at_limit`, but only [after a usage limit](terminal-ui/usage.md#a-task-that-waits-for-its-limit)
- `checks_restarted`, [after the daemon stopped unexpectedly](resume.md#after-the-daemon-stopped-unexpectedly)
- `conversation_gone`
- `work_unfinished`, for [an agent whose time was nearly over](terminal-ui/agents.md#the-time-limit)
- `conflict_to_solve` and `solving_failed`, for [a conflict with the base branch](#a-conflict-with-the-base-branch)

| Trigger | When | From | To |
| --- | --- | --- | --- |
| `auto_retry` | nook retries the task by itself, because a rule says so | Failed, Error | Preparing |
| `auto_retry_at_limit` | The same without a free slot | Failed, Error | Queued |
| `resume` | A person lets the agent go on in its earlier conversation | Failed, Error, Needs review, Passed, Dropped | Preparing |
| `resume_at_limit` | The same without a free slot | Failed, Error, Needs review, Passed, Dropped | Queued |
| `condition_met` | What kept the agent from its work is over: the limit of the plan, or too little disk space or memory | Error, Queued | Preparing |
| `condition_met_at_limit` | The limit of the plan is over, but there is no free slot | Error | Queued |
| `resources_low` | There is too little disk space or memory to start the task | Queued | Queued, with that as the reason |
| `checks_restarted` | The daemon stopped while the gates ran, and the next one runs them again | Verifying | Verifying |
| `conversation_gone` | A person resumed the task, and its agent cannot go on in the conversation, because the conversation is gone or a variable decides about the login | Preparing, Running | Failed, and a person is asked whether to retry, or to resume again without the variable |
| `work_unfinished` | Every gate passed, but the agent ended because its time was nearly over, and did not say that everything is done. nook gives this trigger only if `auto_retry` follows | Verifying | Error |
| `conflict_to_solve` | The base branch conflicts with what the agent made, and nook asks the agent once to solve the conflict | Verifying | Running, in the slot that the task has |
| `solving_failed` | That agent failed, but everything is committed | Running | Verifying |

These rules hold for them:

1. nook retries a task by itself no more often than the limit of that task allows, not counting the retries that gave way before their agent started. Without a limit, it never does.
2. A task in Needs review or Passed never moves by itself. Only something that a person did to this task, or the merge of its pull request, moves it. The one exception is the update of a Passed task [before its pull request opens](#the-pull-request-of-a-later-task), which starts no agent.
3. While a project is stopped, no automatic retry starts in it.
4. Nothing that cleaning may remove belongs to a task that runs, that waits for its start or for a decision, or that is in a conversation. This is about the worktree, the temporary files, and the processes of a task. The build output that `[worktree] reclaim` names is different: it is made again when a gate needs it, so it can also go while a task waits for a decision.
5. A resumed task becomes Passed only if its gates pass or a person approves it, whatever state it had before.
6. The same goes for a task whose agent was asked to solve a conflict before the gates, even in a fix of a Passed task. What the previous run made has not been checked yet.

The proofs are in [RunAgain.lean](../formal/Nook/RunAgain.lean), for rule 4 in [Cleaning.lean](../formal/Nook/Cleaning.lean), and for rule 6 in [Rules.lean](../formal/Nook/Rules.lean). For each rule there is also a proof that the thing itself does happen: a failed task is retried, a resumed one passes, and cleaning finds something to remove.

The proofs hold only with these details:

- **Only a retry that gave way does not count.** That is a retry whose agent never started, because [a person committed](terminal-ui/by-hand.md#what-starts-by-itself) in the meantime. Nothing else sets the count back, which covers the whole life of a task. A retry that a person asks for gives nook no new ones.
- **A task that goes on after the limit of the plan is not retried.** This does not count as a retry, and it needs no rule that allows retries. If the run that the limit interrupted was an automatic retry, the next run still is one.
- **A resumed Passed task gives up its verdict.** Even if its agent changes nothing, the gates run. After a conversation or a fix that changes nothing, the task goes back to Passed instead.
- **A lost conversation is no error.** The same goes for a conversation that still exists but is blocked by a variable. The task is Failed, and what was found about it before the resume holds again. A task that a person rejected still counts as rejected. A task that had passed or needed a review is Failed too, and nothing lets it pass more easily than before the resume. nook does not retry the task by itself, because a person is asked.
- **Only a person who resumed the task is asked.** If the conversation is gone in an automatic retry, nook starts a new one in the same run, and there is no `conversation_gone`. The model does not say who started the run in which a conversation is lost. It allows the trigger in every run, so what is proved also holds for the fewer cases in which nook gives it.
- **An automatic retry is no conversation,** even for a task that was created as one, because nobody may be there. So it needs a slot.
- **Gates that are to run again wait in a stopped project.** The task stays Verifying, as if the daemon had not stopped. The gates start from the first one, and no result from before the stop counts. But a gate that had another result on the same commit before the stop is flaky, so the task needs review. The one exception is the last gate that ended before the stop: if a signal killed it, it does not count as flaky, because the signal can be what stopped the daemon.
- **Gates run again only so often.** After the third time in the same run, the next stop of the daemon makes the task an Error. The model has no such limit, so what is proved also holds for the fewer cases in which nook gives the trigger.
- **Cleaning reads the table.** It may touch a closed task, and a task that `clean` can move and that has nothing to approve. A person can still clean a task that needs review.

### What you decide is about the run that you saw

Between what you read and what you press, a task can run again: nook retries it, or you or somebody else does that in another window or on another device. So the terminal UI and the apps send the run that they showed with everything that you decide about a task, such as to drop, clean, retry, or update it. In the terminal UI, that is the run in the details if they are open, and otherwise the one on the board. If the task is at another run by then, nook does nothing and says what the task does now, so that you can look at it and decide again. What you press before the terminal UI has shown that does nothing. A run that waits in the queue is already another one. If the connection is lost before the answer comes, you can confirm the same again: a retry that nook has started already is not started twice.

- **A stop is about the work on the task.** It also ends a later run if nook began every run since the one that you saw by itself: a retry, a resume after a limit, an update before a pull request, or the one in which the agent [solves a conflict](#the-base-branch-before-the-gates). If you, somebody else, or a lead began one of them, the stop is refused like everything else.
- **A pull request can still be closed although the task runs again.** nook looks at the run once more right before it asks GitHub to close it. If the task runs again after that, while GitHub answers, the pull request is closed all the same. You can open it again on GitHub.
- **A push and a merge are about a commit.** nook pushes and merges the commit that you confirmed, and no other one.
- **To [hold back a merge](#what-nook-merges-by-itself) is about the task,** whatever its run. It keeps nook from something, and lasts until somebody ends it. To end it is about the run that you saw, because nook can then merge what the task has.
- **On the command line, you name only the task.** That means the task as it is when the command runs.

## Where a task starts

A task that needs no other task starts at the newest commit of the base branch on GitHub, so you don't have to run `git pull` before it. The base branch is the default branch, unless `base` under `[worktree]` names another one. nook asks GitHub right before the start, and the `nook.toml` that the task gets is the one that GitHub has. What you have in your clone stays as it is.

It starts at the base branch here instead if that one has something that GitHub doesn't have, or if GitHub can't say what it has. The details of the task and `nook status <task-id>` say where it started, and why:

| What is so | Where it starts |
| --- | --- |
| The base branch here is the same as on GitHub, or behind it | At the newest commit on GitHub |
| The base branch here has commits that GitHub doesn't have | At the base branch here, with your commits, and without what is new on GitHub |
| GitHub doesn't answer within 10 seconds | At the last commit that GitHub named before, if the base branch here is a part of it, and otherwise at the base branch here |
| `origin` is not a repository on GitHub, or it has no such branch | At the base branch here |
| There is no such branch here | At the newest commit on GitHub, or at the last one that GitHub named before |
| `take_in_base = false` is set | At the base branch here |

Tasks that start at the same time ask once. If GitHub answers later than that, the next task has the answer.

A task that needs others starts with their changes:

| The tasks that it needs | Where it starts |
| --- | --- |
| All are merged, and the base branch has their changes | Where a task starts that needs none |
| All are merged, and the base branch, as nook knows it, does not have their changes | At the commit of the default branch that GitHub named when the last of them was merged |
| One is not merged | At the commit of that task that passed |
| Several, and at least one is not merged | At a commit in which nook merges them, in the order of their numbers |

- **No branch of yours moves.** If the commit from GitHub is not here, nook fetches that one commit, without a branch. A merge creates only Git objects. If it fails, it leaves no branch and no directory, and `git gc` removes the objects later.
- **An issue that was closed without a task counts as merged.** A task [whose issue it blocked](terminal-ui/issues.md#issues-that-block-each-other) starts at least at the commit that the default branch had on GitHub when nook saw that the issue was closed.
- **How GitHub merged does not matter.** After a squash or a rebase, the default branch does not have the commit of the task. The commit that GitHub named has the change in every case.
- **Only the task's own changes count.** The diff, the signals, the risk, and `NOOK_DIFF` compare with the commit where the task started. `nook status <task-id>` and [what was asked](terminal-ui/details.md#what-was-asked) name that commit and the tasks whose changes it has.
- **If the daemon is killed while the task starts, none of this is lost.** nook records where the task starts before it creates the branch. The next retry or drop finds the worktree and completes the record. If Git was cut off before it had made the whole worktree, both refuse it and say how to remove it, because the missing files would look deleted. If there is a worktree at that path that nook did not make, a retry ends in Error, and a drop and a clean leave it there.
- **Which `nook.toml` counts.** It is the one in the last commit of the default branch that GitHub named, for a start, a retry, and a recheck. If the default branch here has commits that GitHub doesn't have, the one there counts. If the two files say something different, `nook status` and the details say which one counts. The rules in `~/.nook/nook.toml` are added to it as always. A `nook.toml` that you edited and didn't commit doesn't count. If an earlier task changes the file, the change applies once that task is merged.
- **The pull request waits for the merge of the earlier tasks.** It compares with the default branch, so before that it would show their changes too. See [below](#the-pull-request-of-a-later-task).

If the changes conflict, the task does not start. It goes back to Waiting and says which tasks conflict in which files. It starts by itself once one of these tasks has a new commit or is merged, if that solves the conflict. You can also remove one of them with `nook task change --not-after`.

### Updating the base branch here

The base branch in your clone never moves by itself. If it is behind GitHub, the first row of the board says so, such as `main is 3 commits behind GitHub, as of 2m ago`, and so does `nook status`. Press `B`, click that line, or run `nook project update-base` to bring it to what GitHub has. You need this only for your own work in the clone. While a board is open, nook looks every 2 seconds whether you moved the branch yourself, for example with `git pull`. If it cannot read the branch, it waits longer each time, up to a minute.

nook moves the branch only forward, and never overwrites, stashes, or merges anything of yours. If one of these is so, nothing changes, and nook says what to do:

- The branch has commits that GitHub doesn't have.
- A file that you changed is in the way, or one that Git doesn't track, also if it is ignored. nook names the files. Other changes of yours don't matter and stay as they are.
- A rebase of the branch is going on, or a task has the branch checked out in its worktree.
- GitHub doesn't answer, or `origin` is not there.
- The disk has no room for the new files and for a copy of each file that the update changes.

If Git cannot finish, because a hook refuses, a filter such as that of Git LFS fails, or it takes longer than 10 minutes, the clone is as it was before too: nook puts back every file that Git had changed already, and says what Git said. This also holds if Git or the daemon is killed in the middle: nook copies the files before Git starts, and the next daemon puts them back.

nook leaves a file alone if something else changed it at the same time, and never writes, deletes, or reads through a symbolic link. Such a file, and one that can't be written, doesn't keep nook from the others. The board then says `An update of main stopped halfway: 1 file needs you`. `nook status` names each file with the command that brings back what was there, and the copies stay in `~/.nook/projects/<project>/update-base`. Use these commands, or press `B` to let nook try again. A file that was not there before has no command: move it away or delete it. If you want to keep a file as it is now, commit it. Once all files are as before, or the branch has another commit, nook deletes the copies.

If the branch is checked out, its files are updated too, and your hooks run, as with `git pull`. nook does not wait for what a hook leaves running. A task that runs meanwhile doesn't need you because of it. `take_in_base = false` doesn't turn `B` off.

### When an earlier task changes

An earlier task can get a new commit after it passed, for example from a retry or a fix. What happens to a task that needs it depends on how far that later task has got:

| The later task | What happens |
| --- | --- |
| Has not started | It starts from the new commit |
| Runs | It goes on. When its gates have run, it needs review, with a signal that names both the commit it has and the new one |
| Needs review, Failed, or Passed | Its card and its details name both commits. If it passed, it moves to Needs you, and nook does not push it |

You have two ways to go on:

- **Bring the new changes in,** with `U` or `nook task update <task-id>`. nook merges the new commit into the branch of the task and runs the gates again. No agent runs, and nothing is rewritten. From then on the task counts as started from the new commit, so the signal is gone and the diff has only the task's own changes. nook does this only if you ask, except after a merge, as described below.
- **Leave it as it is,** by approving a task that needs review. This means that you have looked at this commit, so nook shows this again only for a newer one.

If the new changes conflict with those of the task, its branch stays as it was, and the card says which files conflict. [A fix](terminal-ui/fix.md), with `f` or `nook task fix <task-id>`, lets the agent merge them. The task then counts as started from what it merged.

An agent can also merge a newer commit of an earlier task without being asked. The task counts as started from that commit only if the commit has everything that the task started with. If it does not, for example because the task started at a merge of several tasks, the task still has the signal, and an update corrects it.

### The pull request of a later task

nook opens the pull request once all the tasks that the later task needs are merged. Until then the card says which merge it waits for. nook does not wait for an earlier task that changed nothing. If you dropped or cleaned an earlier task, the card names it with its state, because it will not be merged unless you retry it or merge its pull request yourself.

- **You can open it sooner,** with `p`, which says that it is too early, or with `nook task pr --early`. The pull request then shows the changes of the earlier tasks too. nook never opens it against the branch of an earlier task.
- **After a merge commit,** the default branch has the commits of the earlier task. The pull request opens at once and shows only the later task's own changes.
- **After a squash or a rebase,** the default branch does not have those commits. nook first merges the commit that GitHub named into the later task and runs the gates again. The pull request opens when the task passes. This run needs a free slot. Until there is one, the task stays Passed.
- **The signals are judged again too.** A task that you had approved because of a signal can need review again after such an update.
- **If the update conflicts or fails,** the task stays Passed and moves to Needs you with the reason. nook does not try again on its own.

A pull request that is open already gets the new commits of its task without waiting, unless an earlier task has changed.

## The base branch before the gates

While an agent works, others merge their changes. The gates should check what will be merged. So once the agent has ended, nook merges the base branch into the branch of the task if the base branch has moved. This is a commit such as `Merge main for task 21`, and nothing is rewritten. The task then counts as started from the commit that was merged, so the diff, the signals, and `NOOK_DIFF` have only its own changes. The base branch is the one in `base` of `[worktree]`, or the default branch.

- **Each run with an agent does this once,** right before its first gate: the first run, a retry, a resume, a fix, and a conversation that changed something. Gates that run without an agent, such as after a recheck, check the commit that is there. A task that has changed nothing stays as it is.
- **Only if `origin` is on GitHub.** What counts is the commit that the branch has there. nook asks for it before the gates. It fetches that one commit, and no branch of yours moves. If GitHub does not answer within one minute, nook uses the newest commit that GitHub named before. For the next minute, nook uses that commit for the other tasks of the project as well, so that they do not all wait in vain.
- **In a repository from elsewhere, or without an `origin`,** nook takes nothing in by itself. The gates run on the commit of the task, however far the branch here has moved, because the agent can move that branch too. The same holds if nook cannot find out where `origin` is. The log of the daemon then says so.
- **If the agent merged the base branch by itself,** the task counts as started from the newest commit that both its branch and the base branch on GitHub have. So what others changed is not in the diff, also if the rest of the base branch cannot be taken in. This does not hold if the task started with something that the base branch on GitHub does not have, such as an earlier task that is not merged yet. Then the diff has what others changed, too.
- **If nook did not find such a merge out,** for example because GitHub did not answer, the diff can hide that the agent took back what others did. GitHub would merge that as well. So nook looks again before it merges the pull request, and [leaves the merge to GitHub](terminal-ui/pull-requests.md#merge-or-close-it) then.
- **If the base branch conflicts,** nook [asks the agent once](#a-conflict-with-the-base-branch) to solve the conflict. If the conflict is still there afterwards, or the agent cannot be asked, the gates run anyway, and the task needs review, with a signal that names the files. You can then let the agent merge the base branch with [a fix](terminal-ui/fix.md), or approve the task to leave it as it is. A new commit alone does not end the conflict: the task needs review until its branch has the base branch or until you approve it. Until then, an update with newer changes of an earlier task is refused.
- **No failure holds the task up.** If the base branch cannot be taken in, the gates run on the commit of the task alone, and the log of the daemon says why. The same holds if asking GitHub and making the merge together take longer than 90 seconds. So a slow network costs each run 90 seconds at most, once.
- **nook does not stop while the branch gets the merge.** At that point Git only has to write files, which usually takes moments. If you stop the task or the daemon in the meantime, the stop waits for the merge. nook stops Git only if a disk hangs, after 10 minutes.
- **If Git was interrupted while it wrote the files,** for example because the computer went down, the task ends in an Error. The Error names the files that differ, and says why it happened if nook still knows.
  - A file that Git ignores and that was there before, such as a `.env`, is not among them, because Git does not write over it. Git can do that only in an update with the changes of an earlier task, so there such a file is named if it has changed since.
  - The files that differ can include both files of the merge and changes that you made, so nook touches none of them. Until you decide, nothing runs in the worktree, and nothing there is committed or dropped.
  - The Error has the commands for both ways out: `git reset --hard`, with the new files to delete, or a commit of everything.
  - The same holds for [an update](#when-an-earlier-task-changes) that you stopped while its files were written.
- **Nothing but the merge is committed.** If somebody changes a file in the worktree while the branch gets the merge, no gate runs. The task ends in an Error that names the file. Commit or undo the change, and then recheck the task.
- **The setup does not run again.** So a gate can fail because the base branch now needs another version of a dependency. A recheck alone does not help then, because it does not run the setup either. Install what is missing in the worktree and recheck the task, or let the command of the gate install it, such as `npm ci && npm test`.

nook does not take the base branch in where that would do harm, or where Git would have to do more than write files. If the reason is about the merge, the log of the daemon says which one it was:

- The base branch does not have everything that the task started with: an earlier task is not merged yet, or the task started at commits of the branch here that nobody has pushed.
- The pull request of the task goes into another branch, or nook does not know yet where it goes.
- The merge would move a submodule, or would write over a file in the worktree that Git ignores.
- The merge would remove or change a line of a `.gitignore`, or add one with `!`. A file that was ignored, such as one with a password, could then be committed.
- The merge would change a file that needs a filter, such as one in Git LFS. The filter can download the file, or hang.
- The merge would change a `.gitattributes`, or a file that does not fit its attributes, such as one with Windows line endings that is marked as `text`. Git would then show files as changed that nobody has touched.
- The merge would add a file whose path differs from another one only in upper and lower case, such as `readme.md` beside `README.md`, on a disk that does not tell the two apart, as is usual on macOS.
- Somebody else changed or committed something in the worktree after the agent had ended.

To turn this off, set `take_in_base = false` under `[worktree]` in the `nook.toml` of the project or in `~/.nook/nook.toml`. nook then merges nothing in, starts each task at the base branch here, and asks GitHub only if the agent may have merged the base branch by itself, which takes more than one commit. This also applies to the next run of a task that has already started. The `nook.toml` in the default branch here decides this, also if the one on GitHub says something else: update your clone to take the setting over.

### A conflict with the base branch

If the merge has a conflict, nook asks the agent to solve it before any gate runs. The agent goes on in its conversation and gets the same text as [a fix](terminal-ui/fix.md) of that conflict: the commit to merge and the files in conflict. Anything that you [added to the task](terminal-ui/prompt.md) and that no agent got yet comes at the end. This is a run of its own with its own logs, and the task keeps its slot for it. The card says `the agent solves the conflict with main`, and [the history of the task](task-history.md) says that nook asked, why, and what came of it.

- **The agent is asked once.** If the conflict is still there afterwards, the task needs a person. This is recorded together with the question, so a restart of the daemon does not change it. Neither does an [automatic retry](resume.md#automatic-retries) after that agent failed. A run that you begin later may ask again.
- **The base branch is not taken in a second time.** If it moves again in the meantime, the gates run anyway, and the check before the pull request finds it.
- **The commits say whether it is solved,** and never the agent. The branch has to have the commit that was to be merged. nook commits whatever the agent did not commit, including a merge that was left open.
- **A file with conflict markers is not solved.** That means a complete block with `<<<<<<<`, `=======`, and `>>>>>>>`, each at the beginning of a line, that neither side had before. The task then needs review with the names of the files, until somebody changes them or you approve it. A fix asks the agent to solve the conflict there.
- **A file without markers is not solved as long as it is what Git left there.** Git writes no markers into a picture, into a file that one side deleted, or if only the mode is in conflict. It leaves the version of the task, or that of the base branch if the task deleted the file. If something else is there, somebody decided. To keep the version that Git left, stage it with `git add` or commit the merge. Otherwise nobody can tell that somebody decided for it. The agent is told so. If you drop the task while the merge is open, nook commits it and records these files, so they still need somebody after a retry.
- **If the agent throws one side away,** that counts as solved. The gates and the review have to catch it.
- **If the agent fails, runs out of time, or reaches the limit of its plan,** the gates run if everything is committed and the branch still has what was there before. Otherwise the task ends in an Error, and what the agent left stays in the worktree. nook does not wait for the limit of the plan in this case.
- **If you stop the task or the daemon is killed meanwhile,** the same happens as in every other run of an agent. The task ends in an Error, and its last commit is the one from before the question.
- **While the agent works, it keeps nothing from others.** nook holds no lock of the project and no turn of an [exclusive gate](terminal-ui/gates.md#exclusive-gates). So two tasks that conflict with each other never wait for each other.

nook does not ask the agent in these cases:

- The run was a conversation with a person.
- The agent cannot go on in its conversation, such as [OpenCode](terminal-ui/agents.md#opencode).
- The branch has another commit by then.
- The project is stopped.

The gates then run on the commit of the task, or wait in a stopped project, and the signal says why the agent was not asked.

## What nook commits

When the agent has ended, nook commits everything in the worktree that is not committed yet and that Git does not ignore, except:

- the files of `worktree.copy` and the links of `worktree.shared`,
- [what the setup made](#what-the-setup-made) and nobody has changed since,
- files that macOS writes by itself: `.DS_Store`, and those whose name begins with `._`. nook looks at how such a file begins, so one that somebody else wrote is committed like any other.

Such a file does not stop a gate either, and goes away with the worktree. If Git tracks a file, or the agent commits it itself, it counts like any other.

## What the setup made

`worktree.setup` can leave files that Git does not ignore, such as the `shelf.egg-info/` of `pip install -e .` or a `node_modules`. They are not the work of the agent. When the setup has ended, nook records every untracked file that Git does not ignore, with its content. As long as such a file stays as it was recorded, it is not part of the change: it is not committed, it does not stop a gate, and it goes away with the worktree. nook [says so with the task](terminal-ui/made-by-setup.md) and names the lines for the `.gitignore`. This is not a signal, so no task needs review because of it.

| What happens | What holds |
| --- | --- |
| The agent, a person, or a gate changes such a file | It is the work of whoever changed it, and counts like every other new file. The other files beside it stay out |
| It is written again with the same content, or deleted | This is not a change |
| The agent adds a new file beside it | The new file is part of the change |
| The agent commits it itself, for example with `git add --all` | It stays in that commit |
| It is in the `.gitignore` later | Git ignores it, and nothing else changes |
| The setup changes a file that Git tracks | It is part of the change, as before |

**A large directory is recorded as a whole.** nook compares the files before each gate, so in directories where Git tracks nothing it records at most 500 files with 16 MiB in all. A directory that does not fit into what is left of this limit is recorded as a single entry, and so is a repository of its own inside the worktree. Then nothing in it is part of the change, not even what the agent changes or adds there, as if Git ignored it. A file in it that the agent committed counts from then on. Such a directory goes with the worktree when you drop the task. If there are more than 1,000 such directories and single files, the rest is part of the change.

**The record belongs to the worktree:**

- **A retry, a fix, a conversation, a recheck, or an update in the same worktree** does not run the setup again, and the record holds. The exception is when nook has [removed build output](security-model.md#what-nook-protects) since: then the setup runs again first, and what it makes is added to the record. What the agent of an earlier run changed is part of the change.
- **If the preparation runs again,** because the setup failed or was stopped, nook records again after it. If something was there before and is not as the last setup left it, it is somebody's work and part of the change. If the first setup never finished, for example because the daemon crashed, and no agent has run, nook takes what is there as made by that setup.
- **A dropped task** loses its record with its worktree. A retry gets a new worktree, and nook records what the setup makes there.
- **A task that needs another one** has a worktree and a record of its own. It starts at a commit, which does not contain what the setup made for the earlier task.

## Which task is next

Each time a slot is free, nook starts:

1. of the tasks that wait for nothing but a slot,
2. the one with the highest priority, `urgent`, `normal`, or `low`,
3. and among those with the same priority, the one that was added first. A retry or a fix counts as added when it was asked for.

`nook run --priority` sets the priority, and the default is `normal`. A task that nook made from an issue gets its priority from [the labels of the issue](terminal-ui/issues.md#labels-for-the-priority), until it starts or you set another one. A task takes over the highest priority among the tasks that wait for it, directly or through others, so an urgent task does not wait behind a low one. `nook status` shows the order, and both priorities.

- **An urgent task stops nothing.** It starts when a slot is free and nothing else [holds it back](#what-else-holds-a-task-back).
- **A low task can wait for a long time.** nook shows how long it has waited, but does not raise its priority.
- **`nook task change` changes a Waiting or Queued task:** its priority, what it waits for, and its agent. It keeps its age. If nothing holds it back anymore, it is Queued in the same transaction, and starts if there is a slot.
- **`nook task prompt` changes the text of a task that has not started,** or [adds to its next automatic retry](terminal-ui/prompt.md). The task keeps its place, and the text from before stays in the events.
- **A task behind one that was dropped or cleaned never starts by itself.** It [needs you](terminal-ui/board.md#a-task-that-waits-for-others): `nook task change` removes the dependency or adds another one, and `nook task drop` gives this task up too. If you retry the other task and it passes, this one goes on.
- **Only the priority that you or the labels of the issue gave is recorded,** along with which of the two it was. nook works out the rest from the other tasks each time, so it is never out of date: the priority that a task takes over, its place, and what it is stuck behind.

The model is in [Order.lean](../formal/Nook/Order.lean), with the proofs. The code has it in [queue.rs](../crates/nook-protocol/src/queue.rs).

### What else holds a task back

Even if a slot is free, five more limits can hold the next task back:

| Limit | Set with | Without the setting |
| --- | --- | --- |
| Tasks that run at the same time over all projects | `max_parallel_total` in `~/.nook/nook.toml` | No limit |
| Tasks of the project in Needs review | `max_in_review` in either `nook.toml`. The lower one counts. | No limit |
| Two tasks that may change the same files | `nook run --scope` for both | A task without a scope is not held back, and holds nobody back |
| Free space on the disk | `min_free_disk` in `~/.nook/nook.toml`, such as `"20GB"`. `0` turns it off. | `"5GB"` |
| Free memory | `wait_for_memory` in `~/.nook/nook.toml`. `false` turns it off. | `true` |

[Space and memory](#space-and-memory) has the details of the last two. `nook status` and the card of the task say which limit it is, and which tasks are in the way. In a [stopped project](terminal-ui/projects.md#stopping), nothing starts, whatever the limits are. If nook itself made a task wait and its [pull request was closed](terminal-ui/pull-requests.md#a-pull-request-that-was-closed), the task does not start until you have decided or the pull request is open again. Such a task keeps no other task from starting.

- **A conversation starts at any time,** because you are there. An urgent task does not.
- **The next task that can start goes first.** If a task waits for files, one behind it can start. So a task with a wide scope can wait for a long time while tasks whose scopes are parts of it run one after another.
- **Only a task that runs holds back others with the same files.** One in Needs review does not, so the two can still conflict when they are merged. `nook run --after` waits until the other task is done. A conversation with a scope holds others back too.
- **Two patterns count as the same files if any path could match both,** even if no such file exists. `src/**` and `**/*.rs` do. So do `src/**/*.ts` and `src/**/*.css`, because a pattern also covers a directory with that name. Name directories, such as `src/api/**`, to let two tasks run side by side.
- **The projects take turns.** At `max_parallel_total`, a slot that becomes free goes to the project whose last start was the longest ago. Conversations do not count.
- **A recheck and an update are refused** while a limit holds the task back. They do not wait. The task itself does not count as one in Needs review. An update that nook makes on its own before a push is tried again later. If there is no room for it, nook makes no commit for it, and tries again only when there is.

### Space and memory

A task that starts on a full disk fails in its setup or its gates, for reasons that have nothing to do with the task. So nook checks the machine each time before it starts one.

- **The disk** is short if less than `min_free_disk` is free on a disk that the task writes to. These are the disks of the worktrees and of the temporary files, both in `~/.nook`, and the disk of the repository, whose Git directory grows. The reason names the disk: `the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB`. A size is a whole number with `MB`, `GB`, or `TB`, and 1 GB is 1000 MB.
- **nook makes room first.** If the disk of the worktrees or of the temporary files is short, it first removes [what tasks left behind](security-model.md#what-nook-protects). Then it removes the directories in `reclaim` of `[worktree]` of tasks that nobody is using now, without waiting for the time that they usually stay. It stops as soon as there is enough space. It tries this again after a task has ended, and every 10 minutes. If the project has no `reclaim`, the reason mentions that you can set it.
- **Memory** is short on macOS if the system calls its state critical. A warning is not enough, because a warning can normally last for minutes while something builds. On Linux, memory is short if less than 1 GB is available, or less than a tenth on a machine with less than 10 GB. The limit of a container or of a group (cgroup) counts too, and so does the limit of each group around it. Files that the system keeps in memory only to read them faster do not count as used, because the system gives that memory back when a program needs it.
- **nook never waits for memory that only others use.** If no other task is working, the next task starts even though memory is short, because it might otherwise wait forever. A conversation does not count as working, because it can go on for days, and neither does a task that is itself waiting.
- **A gate also waits for memory,** in the same way as [an exclusive gate waits for its turn](terminal-ui/gates.md#exclusive-gates). It does not wait for disk space, because its task has begun and only the end of the task can give some back.
- **nook looks again every 10 seconds,** but only while something is waiting for this. After a restart of the daemon, the tasks wait as before.
- **The reason is always the current one.** If there is room again and the task still waits, for example for a slot, the reason says that instead.
- **A conversation starts all the same,** and nook tells you if the disk is short.
- **What nook cannot measure counts as enough.** The log of the daemon says so once.

## What nook merges by itself

These rules are for a merge that nook begins by itself, which needs `auto_merge = true` under `[pull_request]` in both settings files: `~/.nook/nook.toml` and the `nook.toml` of the project. Without it, which is the default, nook merges nothing by itself and asks GitHub nothing more. It still records when a person or a [lead](terminal-ui/lead.md) holds a task back, as in rule 2, because you can turn the setting on later.

1. Only the gates lead to such a merge. nook merges the commit on which the gates of the task passed last, and only if the task was never in Needs review. What a person had to look at once is merged by a person, whether they approved it, asked for a fix, or let the gates run again.
2. A task that is held back is not merged until a person ends that. A person can hold any task back. A task is also held back if not all of it is known to be what a person asked for and an agent wrote in a run of nook, see below. Each reason is ended on its own, and the end of one leaves the others.
3. Nothing is merged while the project is stopped or the setting is off.

The second hold of rule 2 is for the following tasks. What a person corrected by hand is one of them: that person merges the task with `m`, or [releases it](terminal-ui/pull-requests.md#let-nook-merge) with `M` or `nook task hold-merge --release`.

- **No person asked for it.** The task is from an issue with a label or from a lead, or from an older nook, which did not record who started it. Or a lead changed the text of a task that waits, started its agent again, typed into its terminal, or opened its pull request with a title of its own. A recheck of the recorded commit by a lead holds nothing.
- **Something in it was written by hand.** What no agent wrote is merged by a person. So nook [compares the files](#how-nook-notices-what-somebody-else-wrote) between its steps. A recheck that takes over [commits by hand](terminal-ui/by-hand.md) counts too, and so does a commit that nook makes when it drops a task with files that are not committed, once the task runs again. nook cannot tell who wrote them: you, a lead, or anybody else.
- **nook could not look.** Git failed, or reading the files took more than a minute, or the agent ran while the setting was off. If the daemon was killed while a step ran, nobody has recorded what the step did, so it can look like something that somebody else did.

nook records each of these reasons with the commit or the names of the files, and keeps them in the order in which they came. If the files changed between the start of a gate and its end, it also records whether the gate was interrupted, because nobody can tell then whether the gate left them. Each reason has a number, also that a person holds the task back and that GitHub refused the merge, and a release ends exactly the numbers that the person was shown. A reason that came later stays, also if it says the same as an earlier one. What changes nothing gives no reason a new number, such as a conversation in which nothing happened.

Some things do not hold a task back: a commit that the setup makes before an agent has run, an agent that rewrites its own commit, what nook itself changes, such as when it takes the base branch in, and [files that macOS writes by itself](#what-nook-commits). nook also does not notice [everything that somebody else can write](security-model.md#what-nook-does-not-protect-against).

### How nook notices what somebody else wrote

nook records what the files of the task are after each step: after the setup, the agent, and each gate, and after it has committed or moved the branch itself. It compares them with that at these moments:

- right before each setup and each start of an agent, after everything that the run waited for,
- when it has staged what it is about to commit, so that nothing gets into the commit after the comparison,
- right after it brought in the changes of an earlier task,
- before each gate, also if the gate waited for its turn or for the start of the project.

The files that Git tracks count, those that it would add, those in submodules, which commit each submodule has checked out, and a merge that somebody began and did not finish. If the files of nook's own commit or merge are not what it wrote, somebody changed them meanwhile, and that counts too.

What is merged is the commit that the gates ran on, because no gate starts if the files differ from it. nook cannot tell a file that changes while a gate runs [from what the gate writes](security-model.md#what-nook-does-not-protect-against). It remembers such a file. If it is still there when a setup, an agent, or a commit of nook comes next, and Git would commit it, a person merges the task, also if the gate wrote it: no agent did.

So if a gate leaves files that Git does not ignore, such as a report or a snapshot, every task of the project that runs a second time is left to a person. To change that, add these files to the `.gitignore`.

nook goes on comparing while the task is held back, and each further change is a reason of its own. Only after it could not look at the files does it compare nothing more, because nobody knows then what they were. The release of that reason is for the files as they are at that moment, and nook records them anew. Any other release is only for what the person was shown, so an edit that nook has not found yet still counts.

Without the setting, nook compares nothing. With it, nook reads all files once, and later only those whose size, rights, or times have changed. In a repository with 2,500 files, each comparison and each new record takes about 25 milliseconds, and about half a second in one with 100,000. There is one of both for each gate. A commit by nook costs about three times as much as a comparison on top, and the record of 100,000 files takes 21 MB for each task until it is cleaned.

The model is in [Merging.lean](../formal/Nook/Merging.lean), with the proofs, and with one that nook does merge a task whose gates passed. In the code, [by_nook.rs](../crates/nook-protocol/src/pull_request/by_nook.rs) decides it. It allows less than the model, because it also asks what GitHub says. A person merges in these cases:

- The task changes the files that say what CI does, or the message of a commit tells GitHub to run no checks.
- A run of GitHub Actions for the commit ended in another way than with a success, neutral, or skipped, for example because it was cancelled before it had a job. A later run of the same workflow does not replace it, because it can have left out the tests. If a workflow always cancels one of its runs, for example with `cancel-in-progress` for two events of the same push, a person merges every task of the project. Run the same one again on GitHub, and its new end counts. The same is true if GitHub says of all checks together that they did not pass.
- The base branch has checks, and none of them ran.
- GitHub once said that the commit conflicts with the base branch. It starts no workflow for a pull request while there is a conflict, and the end of the conflict starts none either. A new commit begins anew.
- The last run used a `nook.toml` from a commit that the default branch on GitHub does not have. So nobody else may have seen the gates that passed.

And nook waits if GitHub would merge more than the changes that the gates and the signals were about.

[merge.rs](../crates/nook-core/src/service/scheduler/follow/merge.rs) does it, at most one pull request of a project at a time:

1. It asks GitHub about the pull request again. What GitHub said before does not count here, also if GitHub has only not decided anew yet.
2. It takes the first way of merging that GitHub offers a person. If that is a rebase and the branch has merge commits, a person merges, because a rebase leaves them out.
3. It reads both settings files again. The one of the project counts as it is in your clone and as it is in the last commit of the default branch on GitHub, also if the tasks go into another branch. A file that cannot be read says no.
4. It records that it begins, if all of this still holds in that moment. Until then, a person can hold the task back or stop the project.
5. It sends the merge with the hash of the commit, and with a message of its own. A merge queue takes no message. So nook looks at the one that GitHub would write, and leaves the merge to a person if it tells GitHub to run no checks.

If the daemon is killed at any of these steps, or if no answer comes, the next round asks GitHub first what became of the pull request, so GitHub gets one merge. The task can be held back also then, by a person or for any other reason, and nook sends nothing more. But GitHub may have the merge already, or the pull request may wait in its merge queue, so the merge can still happen until GitHub says that the pull request is open. Until then, every hold says so. An [update of nook](install.md) waits until the merge is over.

If GitHub refuses, nook does not try it again with this commit, unless a person was shown the refusal and releases the task. Only a clear answer is a refusal. After any other one, such as a fault of GitHub or a limit on the number of requests, nook tries again after 1, 2, 4, and more minutes, at most an hour, and goes on with the other tasks meanwhile. This wait goes on for the same commit, whatever else keeps nook from the merge in between. A limit or a missing connection ends the round for all of them. If the base branch moved at just that moment, the next round tries again. Until it works, the clients of nook hear why, and not only the log has it.

Three things are not seen: the base branch of the pull request being changed on GitHub within the second between the last question and the merge, a check that a service has not announced within two minutes after the push, and what a script does that the workflows call. Use a [`[[protect]]` rule](security-model.md#what-nook-protects) for such a script.

## What is proved and what is tested

| Rule | Proved about the model | Tested in the code |
| --- | --- | --- |
| The table is the same in both | | Yes |
| Single task, 1 to 4 | Yes | Through the table |
| Project, 1: dependencies | Yes | Yes |
| Project, 2: failures | Yes | Yes |
| Project, 3: no circle | Yes | Yes |
| Project, 4: stop | Yes | Yes |
| Project, 5: slots | Yes | Yes |
| Order: exactly one task is next, by priority and then by age | Yes | Yes, against the rules written a second time |
| Order: the next task shares no files with one that runs | Yes | Yes |
| Order: a priority is taken over through others | Yes | Yes |
| Order: a new or an urgent task changes none that runs | Yes | Yes |
| Running again, 1 and 3: automatic retries | Yes | Yes, in [next_start/tests.rs](../crates/nook-core/src/service/scheduler/next_start/tests.rs) |
| Running again, 2 and 4 | Yes | Through the table |
| Running again, 5: a resumed task needs a verdict | Yes | Yes, in [history/tests.rs](../crates/nook-core/src/records/task/history/tests.rs) |
| Running again, 6: a solving agent needs a verdict | Yes | Yes, in [solve.rs](../crates/nook-core/src/service/scheduler/follow/tests/solve.rs) |
| Merging, 1 to 3 | Yes | Yes, in [by_nook/tests.rs](../crates/nook-protocol/src/pull_request/by_nook/tests.rs) and [merge_by_itself.rs](../crates/nook-core/src/service/scheduler/follow/tests/merge_by_itself.rs) |
| One merge, also if the daemon is killed | | Yes, in [killed_while_merging.rs](../crates/nook-core/src/service/scheduler/follow/tests/killed_while_merging.rs) |

The tests of the project are in [rules.rs](../crates/nook-core/src/service/scheduler/rules.rs). They perform random actions and check all five rules after each one. The actions run on the event store, in which the scheduler decides what starts and what waits. The tests of the order are in [queue/tests.rs](../crates/nook-core/src/records/queue/tests.rs).

## What this does not say

The model is proved, and tests show that the code follows the same table. nook itself is not proved. These points are outside the proofs:

- **What a trigger means.** The model takes two things for granted: that `checks_passed` is given only if every gate passed and there is no signal, and that only a person causes an approval. Other tests check the first. For the second, see what [an agent that runs as your user](security-model.md#what-nook-does-not-protect-against) can do.
- **Who releases a task.** The model takes for granted that only a person does.
- **Where a run began.** The table lets every Running task become Passed with `nothing_changed`. The code gives that trigger only to a run that began from Passed and was not resumed. The model has this as a separate condition, and a test in [history/tests.rs](../crates/nook-core/src/records/task/history/tests.rs) checks it for every way to start a run.
- **That the agent is asked only once** to solve [a conflict with the base branch](#a-conflict-with-the-base-branch). The table lets a task go from Verifying to Running and back as often as it likes. The code uses the record to decide whether the agent was asked, and tests check that.
- **The way back without the table.** If nothing happened in a conversation, the task goes back to the state it had before. So does one that nook began to run again by itself, if [a person commits](terminal-ui/by-hand.md#what-starts-by-itself) before its agent starts. `StateChanged::back_to` records this and does not ask the table. If that state is Dropped, nook first removes the worktree that the retry made, as a drop does. The model has this as a separate event, `nothingHappened`.
- **What a recheck is about.** The table lets a recheck start from Needs review, Failed, Error, and Passed. It does not know the commits. The code rechecks a Passed task only if its branch has [other commits than the recorded one](terminal-ui/by-hand.md), and only on those. Like every recheck, it does not take the base branch in, because the commit that is checked would then not be the one that the person saw. Tests check this. They also check that nothing decided before counts for these commits.
- **The limits over all projects, of tasks in Needs review, and of the machine.** The model has one project and only `max_parallel`. Tests check [the others](#what-else-holds-a-task-back).
- **Which rule allows a retry, and when a condition is met.** The model lets a rule set the limit of a task at any time, and lets a condition be met at any time. It does not know why a task failed or how much space there is.
- **What else cleaning leaves alone.** The model gives an upper limit for what cleaning may remove. It knows nothing about the age of a task, or about work that is in no commit.
- **What else keeps a task Waiting.** The model knows only dependencies on tasks. In the code, a task also waits for [an issue that blocks its own](terminal-ui/issues.md#issues-that-block-each-other) and has no task, and for changes that [conflict](#where-a-task-starts). Both can only hold a task back longer. Tests check them.
- **That a task gets its turn.** The rules of a project hold for every order, because the model of a project lets any queued task that may start be the next one. [The order](#which-task-is-next) says which one it is. Neither guarantees that a task ever starts: a low one may never start as long as others come before it.
- **What stops a project.** The model lets a stop happen at any time, for any reason, as a separate event. nook [stops a project by itself](terminal-ui/projects.md#stopping) in one case, and this is the only way in which a task that ends in an Error keeps others from starting. A stop does not change the state of any task.

## Change the table

1. Install [elan](https://github.com/leanprover/elan). It downloads the version of Lean that [lean-toolchain](../formal/lean-toolchain) names.
2. Change `next` in `transition.rs` and `next` in [Table.lean](../formal/Nook/Table.lean). A new state or trigger also goes into `State.all` or `Trigger.all`.
3. Generate the table that the Rust test reads, and check everything:

   ```sh
   cd formal
   lake build
   lake env lean --run WriteTable.lean > table.txt
   bash check.sh
   ```

If a proof fails, the new table breaks a rule. Change the table or, if the rule itself is to change, the theorem and this page.

[table.txt](../formal/table.txt) has one line for each combination of a state and a trigger, including those that the table does not allow. `new` is a task that does not exist yet, and `-` means that the trigger is refused.

The table in Lean can be ahead of the code. The entries that the code does not have yet are in the list `OPEN` in the tests of `transition.rs`. The test fails if there is a difference that is not in the list, or if the list has an entry that the code already has. The list is empty now.

## What CI checks

The job "Lean" runs [check.sh](../formal/check.sh). It fails if a proof fails or has a `sorry`, if a theorem of the rules is missing, if anything rests on an axiom that is not one of the three of Lean itself, or if `table.txt` is not what Lean writes. If a change touches neither `formal/` nor `transition.rs`, the job ends without installing Lean.

A task of nook that changes a file in `formal/` needs review, because a weaker theorem would also pass these checks.
