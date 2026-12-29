# The rules of a task

The states of a task and what moves it from one to the other are one table in the code, `next` in [transition.rs](../crates/nook-core/src/transition.rs). The directory [formal](../formal) has the same table in [Lean](https://lean-lang.org), with proofs that a task, and the tasks of a project together, keep the rules below whatever happens to them. A Rust test compares the two tables.

You need Lean only to change the table or the proofs, not to build or test Nook.

## The rules of a single task

1. A task becomes Passed in three ways only:
   - All its gates passed and nothing speaks against the result.
   - A person approved it.
   - A run that began from Passed ended without a change. A person started that run, as a conversation or as a fix, or with [a comment on the closed pull request](terminal-ui/closed-pull-requests.md#do-the-task-again-with-a-comment). A [resumed](#tasks-that-run-again) task is not in this case.
2. A task that is Failed or Error does not become Passed later unless its gates passed or a person approved it in between. The same goes for a new task.
3. Nothing leaves Cleaned or Merged. A Dropped task comes back only if a person asks for it.
4. A task in Needs review stays there until a person does something, or its pull request is merged.

The proofs are in [Rules.lean](../formal/Nook/Rules.lean), under one heading for each rule.

A task that does not go on without a person says why, and what helps. `nook status <task-id>` prints that, and [its JSON output](status-json/needs-you.md) lists every cause and every action. [cause.rs](../crates/nook-core/src/cause.rs) decides it for each state and reason, and asks the same rules that accept or refuse a command. So Nook does not name a command that these rules would refuse.

## The rules of the tasks of a project

`nook run --after 12 --after 13 "Write the guide"` starts a task once the tasks 12 and 13 are Passed or Merged. Until then it is Waiting. [A file](task-files.md) can describe several tasks that need each other. `nook project stop` [stops a project](terminal-ui/projects.md#stopping).

1. A task does not start before every task that it depends on is Passed or Merged. This applies to its first run, and to every retry and fix.
2. A task that fails, or ends with an error, changes nothing for a task that does not depend on it, directly or through others. The other task keeps its state, and it can start if it could before. It may start sooner, because a slot becomes free.
3. Dependencies never form a circle, whatever is added or removed.
4. While a project is stopped, no agent and no gate starts in it. Only a person starts the project again.
5. At most `max_parallel` tasks that are not conversations are active in a project. A conversation needs no free slot.

The model is in [Project.lean](../formal/Nook/Project.lean) and the proofs are in [ProjectRules.lean](../formal/Nook/ProjectRules.lean), under one heading for each rule.

The proofs hold only with these details:

- **A queued task can lose its turn.** A dependency that was Passed runs again if a person starts a conversation about it or a fix, or writes `/nook retry` on its closed pull request. A task that depends on it and is already Queued must not start then. So the dependencies are looked at when a task starts, not only when it leaves Waiting.
- **A conversation, a recheck, or an update does not wait for dependencies.** All are about a task that was prepared before, when its dependencies were done. A new conversation with dependencies does wait for them.
- **A closed dependency can hold a task forever.** Cleaned does not count as Passed, and nothing leaves it. The task that depends on it waits until a person removes the dependency. So the tasks behind a Dropped or Cleaned one, also through others, are shown among those that need a person. They stay Waiting: what they need a person for comes from the other task, and it is over once a Dropped one is retried.
- **A stop also applies to conversations.** Rule 4 is stronger than rule 5: in a stopped project, a conversation is refused.
- **A stop applies between the steps of a run.** The agent of a task that is Preparing does not start, and neither does the next gate of a task that is Verifying. A task whose agent ends may still become Verifying, and its gates wait.
- **A conversation is one until its run ends.** Its gates take no slot either. If they did, they could exceed `max_parallel`, because nobody checks for a free slot when the agent ends. A recheck or an update is no conversation, also if the run before it was one.
- **A lower `max_parallel` stops nothing.** The tasks that run go on, so for a while there may be more than the new limit allows. No other task starts until there are fewer.

## Tasks that run again

The table has these triggers for a task that runs again without a person who retries it, or that goes on where it was. So far, Nook gives only `auto_retry` and `auto_retry_at_limit`, for [the automatic retries](resume.md#automatic-retries), `resume` and `resume_at_limit`, which `nook task resume` causes, `condition_met` and `condition_met_at_limit`, but only [after a usage limit](terminal-ui/usage.md#a-task-that-waits-for-its-limit), `checks_restarted`, [after the daemon stopped unexpectedly](resume.md#after-the-daemon-stopped-unexpectedly), `conversation_gone`, and `conflict_to_solve` and `solving_failed`, for [a conflict with the base branch](#a-conflict-with-the-base-branch).

| Trigger | When | From | To |
| --- | --- | --- | --- |
| `auto_retry` | Nook retries the task by itself, because a rule says so | Failed, Error | Preparing |
| `auto_retry_at_limit` | The same without a free slot | Failed, Error | Queued |
| `resume` | A person lets the agent go on in the conversation that it had | Failed, Error, Needs review, Passed, Dropped | Preparing |
| `resume_at_limit` | The same without a free slot | Failed, Error, Needs review, Passed, Dropped | Queued |
| `condition_met` | What kept the agent from its work is over: the limit of the plan, or too little disk space or memory | Error, Queued | Preparing |
| `condition_met_at_limit` | The limit of the plan is over, but there is no free slot | Error | Queued |
| `resources_low` | There is too little disk space or memory to start the task | Queued | Queued, with that as the reason |
| `checks_restarted` | The daemon stopped while the gates ran, and the next one runs them again | Verifying | Verifying |
| `conversation_gone` | A person resumed the task, and its agent cannot go on in the conversation: that is gone, or a variable decides about the login | Preparing, Running | Failed, and a person is asked whether to retry, or to resume again without the variable |
| `conflict_to_solve` | The base branch, or [a task whose pull request merges by itself](#a-task-whose-pull-request-merges-by-itself), conflicts with what the agent made, and Nook asks it once to solve that | Verifying | Running, in the slot that the task has |
| `solving_failed` | That agent failed, but everything is committed | Running | Verifying |

These rules hold for them:

1. Nook retries a task by itself no more often than the limit of that task allows, besides the retries that gave way before their agent started. Without a limit, it never does.
2. A task in Needs review or Passed never moves by itself. Something that a person did to this task moves it, or the merge of its pull request. The one exception is the update of a Passed task [before its pull request opens](#the-pull-request-of-a-later-task), which starts no agent.
3. While a project is stopped, no automatic retry starts in it.
4. While the automatic retries of a project are stopped, none starts until a person allows them again.
5. What cleaning may remove never belongs to a task that runs, that waits for its start or for a decision, or that is in a conversation.
6. A resumed task becomes Passed only if its gates pass or a person approves it, whatever state it had before.
7. The same goes for a task whose agent was asked to solve a conflict before the gates, also in a fix of a Passed task. What the run before made is not checked yet.

The proofs are in [RunAgain.lean](../formal/Nook/RunAgain.lean), for rule 5 in [Cleaning.lean](../formal/Nook/Cleaning.lean), and for rule 7 in [Rules.lean](../formal/Nook/Rules.lean). For each rule there is also a proof that the thing itself does happen: a failed task is retried, a resumed one passes, and cleaning finds something to remove.

The proofs hold only with these details:

- **Only a retry that gave way does not count.** That is one whose agent never started, because [a person committed](terminal-ui/by-hand.md#what-starts-by-itself) meanwhile. Nothing else sets the count back, which is over the whole life of a task. A retry that a person asks for gives Nook no new ones.
- **A task that goes on after the limit of the plan is not retried.** This does not count, and it needs no rule that allows retries. If the run that the limit interrupted was an automatic retry, the next one still is one.
- **An automatic retry in the queue can lose its turn.** If the automatic retries are stopped while it waits, it does not start, and another task can be the next. So Nook looks at this when a task starts, not only when it decides on the retry. If the retry is already Preparing, it goes on.
- **Two stops are two decisions.** Starting a stopped project again does not allow its automatic retries, if those were stopped too.
- **A resumed Passed task gives up its verdict.** If its agent changes nothing, the gates run all the same. A conversation or a fix goes back to Passed then.
- **A lost conversation is no error.** The same goes for one that is still there, but that a variable stands in the way of. The task is Failed, and what was found about it before the resume holds again. A task that a person rejected still counts as rejected. One that had passed or needed a review is Failed too, and nothing lets it pass more easily than before the resume. Nook does not retry the task by itself, because a person is asked.
- **Only a person who resumed the task is asked.** If the conversation is gone in an automatic retry, Nook starts a new one in the same run, and there is no `conversation_gone`. The model does not say who started the run in which a conversation is lost. It allows the trigger in every run, so what is proved holds for the fewer cases in which Nook gives it.
- **An automatic retry is no conversation,** also of a task that was created as one, because nobody may be there. So it needs a slot.
- **Gates that are to run again wait in a stopped project.** The task stays Verifying, as if the daemon had not stopped. They start from the first gate, and no result from before the stop counts. But a gate that had another result on the same commit before the stop is flaky, so the task needs review. The last gate that ended before the stop is not if a signal killed it, because the signal can be what stopped the daemon.
- **Gates run again only so often.** After the third time in the same run, the next stop of the daemon makes the task an Error. The model has no such limit, so what is proved also holds for the fewer cases in which Nook gives the trigger.
- **Cleaning reads the table.** It may touch a closed task, and one that `clean` can move and that has nothing to approve. A person can still clean a task that needs review.

## Where a task starts

A task that needs no other one starts at the default branch here. One that needs others starts with their changes:

| The tasks that it needs | Where it starts |
| --- | --- |
| All are merged, and the default branch here has their changes | At the default branch here |
| All are merged, and the default branch here is behind | At the commit of the default branch that GitHub named when the last of them was merged |
| One is not merged | At the commit of that task that passed |
| Several, and at least one is not merged | At a commit in which Nook merges them, in the order of their numbers |

- **No branch of yours moves.** If the commit from GitHub is not here, Nook fetches that one commit, without a branch. A merge makes only Git objects. If it fails, no branch and no directory is left, and `git gc` removes the objects later.
- **An issue that was closed without a task counts as merged.** A task [whose issue it blocked](terminal-ui/issues.md#issues-that-block-each-other) starts at least at the commit that the default branch had on GitHub when Nook saw that the issue was closed.
- **How GitHub merged does not matter.** After a squash or a rebase, the default branch does not have the commit of the task. The commit that GitHub named has the change in each case.
- **Only the task's own changes count.** The diff, the signals, the risk, and `NOOK_DIFF` compare with the commit where the task started. `nook status <task-id>` and [what was asked](terminal-ui/details.md#what-was-asked) name that commit and the tasks whose changes it has.
- **A daemon that is killed while the task starts loses nothing of this.** Nook records where the task starts before it makes the branch. The next retry or drop finds the worktree and completes the record. If Git was cut off before it had made the whole worktree, both refuse it and say how to remove it, because the missing files would look deleted. If there is a worktree at that path that Nook did not make, a retry ends in Error, and a drop and a clean leave it there.
- **`nook.toml` comes from the default branch here,** as for every task. If an earlier task changes it, that applies after it is merged and the branch here has it.
- **The pull request waits for the merge of the earlier tasks.** It compares with the default branch, so before that it would show their changes too. See [below](#the-pull-request-of-a-later-task).

If the changes conflict, the task does not start. It goes back to Waiting and says which tasks conflict in which files. It starts by itself once one of these tasks has a new commit or is merged, if that solves the conflict. `nook task change --not-after` also takes one of them away.

### When an earlier task changes

An earlier task can get a new commit after it passed, for example from a retry or a fix. What happens to a task that needs it depends on where that one is:

| The later task | What happens |
| --- | --- |
| Has not started | It starts from the new commit |
| Runs | It goes on. When its gates have run, it needs review, with a signal that names the commit that it has and the new one |
| Needs review, Failed, or Passed | Its card and its details name both commits. If it passed, it moves to Needs you, and Nook does not push it |

You have two ways to go on:

- **Bring the new changes in,** with `U` or `nook task update <task-id>`. Nook merges the new commit into the branch of the task and runs the gates again. No agent runs, and nothing is rewritten. From then on the task counts as started from the new commit, so the signal is gone and the diff has only the task's own changes. Nook does this only if you ask, except after a merge, as below.
- **Leave it as it is,** by approving a task that needs review. Then you have looked at this commit, and only a newer one is shown again.

If the new changes conflict with those of the task, its branch stays as it was, and the card says which files conflict. [A fix](terminal-ui/fix.md), with `f` or `nook task fix <task-id>`, lets the agent merge them. The task then counts as started from what it merged.

An agent can also merge a newer commit of an earlier task without being asked. The task counts as started from that commit only if the commit has everything that the task started with. If it does not, for example because the task started at a merge of several tasks, the task still has the signal, and an update corrects it.

### The pull request of a later task

Nook opens it once all the tasks that it needs are merged. Until then the card says which merge it waits for. An earlier task that changed nothing is not waited for. One that you dropped or cleaned is named with its state, because it is not merged unless you retry it or merge its pull request yourself.

- **You can open it sooner,** with `p`, which says that it is too early, or with `nook task pr --early`. It then shows the changes of the earlier tasks too. Nook never opens it against the branch of an earlier task.
- **After a merge commit,** the default branch has the commits of the earlier task. The pull request opens at once and shows only the later task's own changes.
- **After a squash or a rebase,** the default branch does not have those commits. Nook first merges the commit that GitHub named into the later task and runs the gates again. The pull request opens when the task passes. This run needs a free slot. Until there is one, the task stays Passed.
- **The signals are judged again too.** A task that you had approved because of a signal can need review again after such an update.
- **If the update conflicts or fails,** the task stays Passed and moves to Needs you with the reason. Nook does not try again on its own.

A pull request that is open already gets the new commits of its task without waiting, unless an earlier task has changed.

## The base branch before the gates

While an agent works, others merge their changes. So that the gates check what will be merged, Nook merges the base branch into the branch of the task once the agent has ended, if the base branch has moved. This is a commit such as `Merge main for task 21`, and nothing is rewritten. The task then counts as started from the commit that was merged, so the diff, the signals, and `NOOK_DIFF` have only its own changes. The base branch is the one in `base` of `[worktree]`, or the default branch. If the task conflicts with [another one whose pull request merges by itself](#a-task-whose-pull-request-merges-by-itself), Nook takes that one in instead.

- **Each run with an agent does this once,** right before its first gate: the first run, a retry, a resume, a fix, and a conversation that changed something. Gates that run without an agent check the commit that is there, as after a recheck. A task that has changed nothing stays as it is.
- **Only if `origin` is on GitHub.** The commit counts that the branch has there. Nook asks before the gates. It fetches that one commit, and no branch of yours moves. If GitHub does not answer within one minute, the newest commit that it named before counts.
- **In a repository from elsewhere, or without an `origin`,** nothing is taken in by itself. The gates run on the commit of the task, however far the branch here has moved, because the agent can move that branch too. The same holds if Nook cannot find out where `origin` is, and then the log of the daemon says so.
- **If the base branch conflicts,** Nook [asks the agent once](#a-conflict-with-the-base-branch) to solve that. If the conflict is still there after it, or the agent cannot be asked, the gates run all the same, and the task needs review, with a signal that names the files. [A fix](terminal-ui/fix.md) lets the agent merge the base branch then. To leave the task as it is, approve it. A new commit alone does not end the conflict: the task needs review until its branch has the base branch or until you approve it. An update with newer changes of an earlier task is refused until then.
- **No failure holds the task up.** If the base branch cannot be taken in, the gates run on the commit of the task alone, and the log of the daemon says why. The same holds if asking GitHub and making the merge take longer than 90 seconds together. So a slow network costs each run 90 seconds at most, once.
- **Nook does not stop while the branch gets the merge.** Git only has to write files then, which usually takes moments. If you stop the task or the daemon meanwhile, that waits for it. Only if a disk hangs does Nook stop Git, after 10 minutes.
- **If Git was interrupted while it wrote the files,** for example because the computer went down, the task ends in an Error that says why, if Nook still knows it, and names the files that differ. A file that Git ignores and that was there before, such as a `.env`, is not among them, because Git does not write over it. Only in an update with the changes of an earlier task can Git do that, so there it counts if it has changed since. A file of the merge and a change that you made can both be among them, so Nook touches none of them, and nothing runs in the worktree and nothing there is committed or dropped until you decide. The Error has the commands for both ways out: `git reset --hard`, with the new files to delete, or a commit of everything. The same holds for [an update](#when-an-earlier-task-changes) that you stopped while its files were written.
- **Nothing but the merge is committed.** If somebody changes a file in the worktree while the branch gets the merge, no gate runs. The task ends in an Error that names the file. Commit or undo the change, and then recheck the task.
- **The setup does not run again.** So a gate can fail because the base branch now needs another version of a dependency. A recheck alone does not help then, because it does not run the setup either. Install what is missing in the worktree and recheck the task, or let the command of the gate install it, such as `npm ci && npm test`.

Nook does not take the base branch in where that would do harm, or where Git has to do more than write files. For the reasons about the merge, the log of the daemon says which one it was:

- It does not have everything that the task started with: an earlier task is not merged yet, or the task started at commits of the branch here that nobody has pushed.
- The pull request of the task goes into another branch, or Nook does not know yet where it goes.
- The merge would move a submodule, or would write over a file in the worktree that Git ignores.
- The merge would remove or change a line of a `.gitignore`, or add one with `!`. A file that was ignored, such as one with a password, could then be committed.
- The merge would change a file that needs a filter, such as one in Git LFS. The filter can download the file, or hang.
- The merge would change a `.gitattributes`, or a file that does not fit its attributes, such as one with Windows line endings that is marked as `text`. Git would show files as changed that nobody has touched.
- The merge would add a file whose path differs from another one only in upper and lower case, such as `readme.md` beside `README.md`, and the disk does not tell the two apart, as is usual on macOS.
- Somebody else changed or committed something in the worktree after the agent had ended.

To turn all of this off, set `take_in_base = false` under `[worktree]` in the `nook.toml` of the project or in `~/.nook/nook.toml`. This also counts for the next run of a task that has started already.

### A conflict with the base branch

If the merge has a conflict, Nook asks the agent to solve it before any gate runs. The agent goes on in its conversation and gets the same text as [a fix](terminal-ui/fix.md) of that conflict: the commit to merge and the files in conflict. What you [added to the task](terminal-ui/prompt.md) and no agent got yet comes at the end. This is a run of its own with its own logs, and the task keeps its slot for it. The card says `the agent solves the conflict with main`, and [the history of the task](task-history.md) says that Nook asked, why, and what came of it.

- **The agent is asked once.** If the conflict is still there afterwards, the task needs a person. This is recorded together with the question, so a restart of the daemon changes nothing about it. Neither does an [automatic retry](resume.md#automatic-retries) after that agent failed. A run that you begin later may ask again.
- **The base branch is not taken in a second time.** If it moves again meanwhile, the gates run all the same, and the check before the pull request finds it.
- **The commits say whether it is solved,** and never the agent. The branch has to have the commit that was to be merged. What the agent did not commit, Nook commits, also a merge that was left open.
- **A file with conflict markers is not solved.** That is a complete block with `<<<<<<<`, `=======`, and `>>>>>>>`, each at the beginning of a line, that neither side had before. The task then needs review with the names of the files, until somebody changes them or you approve it. A fix asks the agent to solve it there.
- **A file without markers is not solved as long as it is what Git left there.** Git writes none into a picture, into a file that one side deleted, or if only the mode is in conflict. It leaves the version of the task, or that of the base branch if the task deleted the file. If something else is there, somebody decided. To keep that version, stage it with `git add` or commit the merge: nobody can tell otherwise that somebody decided for it. The agent is told so. If you drop the task while the merge is open, Nook commits it and records these files, so they still need somebody after a retry.
- **If the agent throws one side away,** that counts as solved. The gates and the review have to find it.
- **If the agent fails, runs out of time, or reaches the limit of its plan,** the gates run if everything is committed and the branch still has what was there before. Otherwise the task ends in an Error, and what the agent left stays in the worktree. Nook does not wait for the limit of the plan then.
- **If you stop the task or the daemon is killed meanwhile,** that is the same as in every other run of an agent. The task ends in an Error, and its last commit is the one from before the question.
- **While the agent works, it keeps nothing from others.** Nook holds no lock of the project and no turn of an [exclusive gate](terminal-ui/gates.md#exclusive-gates). So two tasks that conflict with each other never wait for each other.

Nook does not ask if the run was a conversation with a person, if the agent cannot go on in its conversation, such as [OpenCode](terminal-ui/agents.md#opencode), if the branch has another commit by then, or if the project is stopped. The gates then run on the commit of the task, or wait in a stopped project, and the signal says why the agent was not asked.

### A task whose pull request merges by itself

Another task can have a pull request that GitHub merges by itself once its checks have passed, because auto-merge is on or it is in the merge queue. If the changes of a task conflict with that one, the conflict is certain to come. So before the gates, Nook asks the agent of the task to merge the commit of that pull request, in the same way as [the base branch](#a-conflict-with-the-base-branch). From then on the task comes after the other one, as with `nook run --after`: its diff and its signals have only its own changes, and [its pull request](#the-pull-request-of-a-later-task) opens against the base branch once the other one is merged. The agent of the other task and its branch have nothing to do with it.

- **Only if the two conflict.** Nook merges the two commits in memory right before. Tasks without a conflict stay independent.
- **Only what passed counts.** The other task is Passed, and its open pull request has exactly the commit that passed, goes into the same branch, and is no draft. A pull request that a person made, one from a fork, and one to which somebody else has pushed are never taken in. Neither is a commit that is not in the repository here.
- **What Nook does not know counts as no.** Whether GitHub merges a pull request by itself is part of the answer that Nook gets about it once a minute anyway. An answer older than three minutes does not count, nor does one from before the daemon started.
- **A task that has an open pull request itself takes none in.** So two tasks with such pull requests never take each other in. The one that is merged later gets the conflict with the base branch.
- **At most one thing is taken in before the gates of a run.** If there are several such tasks, it is the one with the lowest number that conflicts. The base branch is then not taken in. If it moves meanwhile, the check before the pull request finds that.
- **Tasks never wait for each other in a circle.** If the other task needs this one, directly or through others, nothing is taken in. This is checked in the transaction that records that the task comes after the other one.
- **If the agent cannot be asked, nothing is taken in,** and the task does not come after the other one. The conflict is only [shown](terminal-ui/conflicts.md) then. The same holds if the look fails or takes longer than 90 seconds, and the log of the daemon says why. The base branch is taken in then as always.
- **If the agent does not solve it,** the task needs review, with a signal that names the files, and comes after the other one all the same. [A fix](terminal-ui/fix.md) lets the agent try again. A retry does not ask it again by itself. If you solve it by hand, merge the commit that the prompt of the fix names, and not the branch of the other task. That commit can also have what this task started from, and Nook counts the changes of the task from there. If you merged the branch instead, a fix ends the conflict. If you approve the task as it is, its branch does not have the changes of the other one, and the conflict comes back once that is merged.
- **If the daemon is killed,** the task is as before, unless Nook has recorded already that it takes the other one in. Then it is as if the daemon was killed [while the agent solves](#a-conflict-with-the-base-branch).
- **It does not matter how GitHub merges the other one,** nor whether it does so while the agent still works. After a squash or a rebase, Nook brings the task up to date [before its pull request opens](#the-pull-request-of-a-later-task).

The other task can change its mind after that. Nook removes nothing from the branch then, because the agent has built on it. The details say what happened and what you can do:

| The other task | What you can do |
| --- | --- |
| Was dropped | Retry it |
| Was cleaned | Only open the pull request of this task early, because Nook does not follow the other one anymore |
| Its pull request was closed without a merge | Open that again or replace it |
| Its auto-merge was turned off | Merge the pull request yourself |
| Has other commits | Nothing until Nook has them and the task has passed. Then an update of this task [brings them in](#when-an-earlier-task-changes) |

In the first four cases, you can also [open the pull request of this task early](#the-pull-request-of-a-later-task). It then shows the changes of the other one too, if the branch has them.

If the branch does not have them, because the conflict was not solved, and you take the other one away with `nook task change --not-after`, the task does not ask for a fix anymore.

`take_in_base = false` turns this off too.

## What the setup made

`worktree.setup` can leave files that Git does not ignore, such as the `shelf.egg-info/` of `pip install -e .` or a `node_modules`. They are not the work of the agent. When the setup has ended, Nook records every untracked file that Git does not ignore, with its content. As long as such a file is as it was recorded, it is no part of the change: it is not committed, it does not stop a gate, and it goes away with the worktree. Nook [says so with the task](terminal-ui/made-by-setup.md) and names the lines for the `.gitignore`. This is no signal, so no task needs review because of it.

| What happens | What holds |
| --- | --- |
| The agent, a person, or a gate changes such a file | It is the work of whoever changed it, and counts like every other new file. The other files beside it stay out |
| It is written again with the same content, or deleted | It is no change |
| The agent adds a new file beside it | The new file is a part of the change |
| The agent commits it itself, for example with `git add --all` | It stays in that commit |
| It is in the `.gitignore` later | Git ignores it, and nothing else changes |
| The setup changes a file that Git tracks | It is a part of the change, as before |

**A large directory is recorded as a whole.** Nook compares the files before each gate, so it records at most 500 files with 16 MiB in all in directories where Git tracks nothing. A directory that does not fit into what is left of this counts as one, and so does a repository of its own inside the worktree. Then nothing in it is a part of the change, also not what the agent changes or adds there, as if Git ignored it. A file in it that the agent committed counts from then on. Such a directory goes with the worktree when you drop the task. [A rule about a closed pull request](terminal-ui/closed-pull-requests.md#what-only-you-can-solve) leaves the task to you, because nobody can tell what was changed in it, unless Git ignores the directory or it is a repository in which nothing would be lost. Of more than 1,000 such directories and single files, the rest is a part of the change.

**The record belongs to the worktree:**

- **A retry, a fix, a conversation, a recheck, or an update in the same worktree** does not run the setup again, and the record holds, unless Nook [removed build output](security-model.md#what-nook-protects) since: then the setup runs again first, and what it makes is added to the record. What the agent of an earlier run changed is a part of the change.
- **If the preparation runs again,** because the setup failed or was stopped, Nook records again after it. What was there before and is not as the last setup left it is the work of somebody, and a part of the change. If the first setup never came to its end, for example because the daemon crashed, and no agent has run, what is there is from that setup.
- **A dropped task** loses its record with its worktree. A retry gets a new worktree, and Nook records what the setup makes there.
- **A task that needs another one** has a worktree and a record of its own. It starts at a commit, and what the setup made for the earlier task is not in there.

## Which task is next

Each time that a slot is free, Nook starts:

1. Of the tasks that wait for nothing but a slot,
2. the one with the highest priority, `urgent`, `normal`, or `low`,
3. and of these the one that was added first. A retry or a fix counts as added when it was asked for.

`nook run --priority` sets the priority, and the default is `normal`. A task that Nook made from an issue has the priority that [the labels of the issue](terminal-ui/issues.md#labels-for-the-priority) mean, until it starts or you set another one. A task takes over the highest priority among the tasks that wait for it, directly or through others, so an urgent task does not wait behind a low one. `nook status` shows the order, and both priorities.

- **An urgent task stops nothing.** It starts when a slot is free and nothing else [holds it back](#what-else-holds-a-task-back).
- **A low task can wait for a long time.** Nook shows for how long, and does not raise its priority.
- **`nook task change` changes a Waiting or Queued task:** its priority, what it waits for, and its agent. It keeps its age. If nothing holds it back anymore, it is Queued in the same transaction, and starts if there is a slot.
- **`nook task prompt` changes the text of a task that has not started,** or [adds to its next automatic retry](terminal-ui/prompt.md). The task keeps its place, and the text from before stays in the events.
- **A task behind one that was dropped or cleaned never starts by itself.** `nook task behind` changes [all the tasks behind it](stuck-tasks.md) in one transaction, or none: they do not wait for it anymore, wait for another task instead, or are dropped too. It touches only Waiting tasks, and refuses a circle, a closed task, and a task that is stuck itself.
- **Only the priority that you or the labels of the issue gave is recorded,** and which of the two it was. What a task takes over, its place, and what it is stuck behind come from the other tasks each time, so they are never out of date.

The model is in [Order.lean](../formal/Nook/Order.lean), with the proofs. The code has it in [queue.rs](../crates/nook-core/src/queue.rs).

### What else holds a task back

A free slot is not always a good reason to start the next task. Five more limits can hold it back:

| Limit | Set with | Without the setting |
| --- | --- | --- |
| Tasks that run at the same time over all projects | `max_parallel_total` in `~/.nook/nook.toml` | No limit |
| Tasks of the project in Needs review | `max_in_review` in either `nook.toml`. The lower one counts. | No limit |
| Two tasks that may change the same files | `nook run --scope` for both | A task without a scope is not held back, and holds nobody back |
| Free space on the disk | `min_free_disk` in `~/.nook/nook.toml`, such as `"20GB"`. `0` turns it off. | `"5GB"` |
| Free memory | `wait_for_memory` in `~/.nook/nook.toml`. `false` turns it off. | `true` |

[Space and memory](#space-and-memory) has the details of the last two. `nook status` and the card of the task say which limit it is, and which tasks are in the way. In a [stopped project](terminal-ui/projects.md#stopping), nothing starts, whatever the limits are. While [the automatic retries of a project are stopped](terminal-ui/stopped-retries.md), a retry that Nook planned by itself does not start, and keeps no other task from starting. A task that Nook itself let wait for a slot and whose pull request was closed does not start before GitHub has answered whether [a rule asks for its drop](terminal-ui/closed-pull-requests.md). If GitHub answers but cannot say how the issue was closed, a task that waits because of [a comment](terminal-ui/closed-pull-requests.md#while-it-waits) waits on, and one that Nook resumes or retries by itself starts. Such a task keeps no other task from starting.

- **A conversation starts at any time,** because you are there. An urgent task does not.
- **The next task that can start goes first.** If a task waits for files, one behind it can start. So a task with a wide scope can wait for a long time while others with parts of it follow each other.
- **Only a task that runs holds back others with the same files.** One in Needs review does not, so the two can still conflict when they are merged. `nook run --after` waits until the other one is done. A conversation with a scope holds others back too.
- **Two patterns count as the same files if any path could match both,** also if no such file exists. `src/**` and `**/*.rs` do. So do `src/**/*.ts` and `src/**/*.css`, because a pattern also covers a directory with that name. Name directories, such as `src/api/**`, to let two tasks run side by side.
- **The projects take turns.** At `max_parallel_total`, the free slot goes to the project whose last start is the longest ago. Conversations do not count.
- **A recheck and an update are refused** while a limit holds the task back, instead of waiting. The task itself does not count as one in Needs review. An update that Nook makes on its own before a push is tried again later. If there is no room for it, Nook makes no commit for it, and tries it again only when there is.

### Space and memory

A task that starts on a full disk fails in its setup or its gates, for reasons that have nothing to do with it. So Nook looks at the machine each time before it starts one.

- **The disk** is short if less than `min_free_disk` is free on a disk that the task writes to: that of the worktrees, that of its temporary files, both in `~/.nook`, or that of the repository, whose Git directory grows. The reason names the disk: `the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB`. A size is a whole number with `MB`, `GB`, or `TB`, and 1 GB is 1000 MB.
- **Nook makes room first.** If the disk of the worktrees or of the temporary files is short, it removes [what tasks left behind](security-model.md#what-nook-protects), and then the directories in `reclaim` of `[worktree]` of tasks that nobody uses now, without waiting for the time that they usually stay. It stops as soon as there is enough. It tries this again after a task has ended, and every 10 minutes. If the project has no `reclaim`, the reason says that this is possible.
- **Memory** is short on macOS if the system calls its state critical. A warning is not enough, because it is normal for minutes while something builds. On Linux, it is short if less than 1 GB is available, or less than a tenth on a machine with less than 10 GB. The limit of a container or of a group (cgroup) counts too, and that of each group around it. Files that the system only keeps in memory to read them faster do not count as used, because it gives that memory back when a program needs it.
- **Nook never waits for memory that only others use.** If no other task and no trial of the gates works, the next task starts although memory is short, because it might wait forever. A conversation does not count, because it can go on for days, nor does a task that waits itself.
- **A gate also waits for memory,** in the same way as [an exclusive one for its turn](terminal-ui/gates.md#exclusive-gates). It does not wait for space, because its task has begun and only its end can give some back. A gate that runs [before the agent ends](terminal-ui/gates.md#gates-before-the-agent-ends) waits for neither, because it is part of an agent that works already.
- **Nook looks again every 10 seconds,** but only while something waits for this. After a restart of the daemon, the tasks wait as before.
- **The reason is that of now.** If there is room again and the task still waits, for a slot for example, it says that instead.
- **A conversation starts all the same,** and Nook tells you if the disk is short.
- **What Nook cannot measure counts as enough.** The log of the daemon says so once.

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
| Running again, 1 and 3: automatic retries | Yes | Yes, in [next_start/tests.rs](../crates/nook-core/src/scheduler/next_start/tests.rs) |
| Running again, 4: stopped retries | Yes | Yes, in [next_start/tests/retry_stop.rs](../crates/nook-core/src/scheduler/next_start/tests/retry_stop.rs) |
| Running again, 2 and 5 | Yes | Through the table. Nook does not clean by itself yet |
| Running again, 6: a resumed task needs a verdict | Yes | Yes, in [history.rs](../crates/nook-core/src/task/history.rs) |
| Running again, 7: a solving agent needs a verdict | Yes | Yes, in [solve.rs](../crates/nook-core/src/scheduler/follow/tests/solve.rs) |

The tests of the project are in [rules.rs](../crates/nook-core/src/scheduler/rules.rs). They do random actions and check all five rules after each one. What they do them to implements the trait `Subject`: a small model in memory, and the event store, in which the scheduler decides what starts and what waits. The tests of the order are in [queue/tests.rs](../crates/nook-core/src/queue/tests.rs).

## What this does not say

The model is proved, and tests show that the code follows the same table. Nook itself is not proved. These points are outside the proofs:

- **What a trigger means.** The model takes it for granted that `checks_passed` is given only if every gate passed and there is no signal, and that only a person causes an approval. Other tests check the first. For the second, see what [an agent that runs as your user](security-model.md#what-nook-does-not-protect-against) can do.
- **Where a run began.** The table lets every Running task become Passed with `nothing_changed`. The code gives that trigger only to a run that began from Passed and was not resumed. The model has this as a condition of its own, and a test in [history.rs](../crates/nook-core/src/task/history.rs) checks it for every way to start a run.
- **That the agent is asked only once** to solve [a conflict with the base branch](#a-conflict-with-the-base-branch). The table lets a task go from Verifying to Running and back as often as it likes. The code decides from what is recorded whether the agent was asked, and tests check that.
- **The way back without the table.** If nothing happened in a conversation, the task goes back to the state it had before. So does one that Nook began to run again by itself, if [a person commits](terminal-ui/by-hand.md#what-starts-by-itself) before its agent starts. `StateChanged::back_to` records this and does not ask the table. If that state is Dropped, Nook first removes the worktree that the retry made, as a drop does. A task that was Passed or in Needs review does not go back if [another repository changed](terminal-ui/reach.md#if-another-repository-changed) meanwhile, or if Nook cannot find that out: its gates run, however the conversation ended, so that a person sees it. If Nook itself or the whole project is being stopped, no gate can start, and the task is an Error. The model has it as an event of its own, `nothingHappened`.
- **What a recheck is about.** The table lets a recheck start from Needs review, Failed, Error, and Passed. It does not know the commits. The code rechecks a Passed task only if its branch has [other commits than the recorded one](terminal-ui/by-hand.md), and only on those. A [push by hand](terminal-ui/by-hand.md#push-your-commits) starts the same recheck by itself, until the gates have begun on that commit once. It needs no trigger of its own. Like every recheck, it does not take the base branch in, because the commit that is checked would then not be the pushed one. Tests check this, and that nothing decided before counts for them.
- **The limits over all projects, of tasks in Needs review, and of the machine.** The model has one project and only `max_parallel`. Tests check [the others](#what-else-holds-a-task-back).
- **Which rule allows a retry, and when a condition is met.** The model lets a rule set the limit of a task at any time, and lets a condition be met at any time. It does not know why a task failed, nor how much space there is.
- **What else cleaning leaves alone.** The model says what cleaning may remove at most. It knows nothing about the age of a task, or about work that is in no commit.
- **What else keeps a task Waiting.** The model knows only dependencies on tasks. In the code, a task also waits for [an issue that blocks its own](terminal-ui/issues.md#issues-that-block-each-other) and has no task, and for changes that [conflict](#where-a-task-starts). Both can only hold a task back longer. Tests check them.
- **That a task gets its turn.** The rules of a project hold for every order, because the model of a project lets any queued task that may start be the next one. [The order](#which-task-is-next) says which one it is. Neither says that a task starts at some point: a low one may never start as long as others come before it.
- **What stops a project.** The model lets a stop happen at any time, for any reason, as an event of its own. Nook [does it by itself](terminal-ui/projects.md#stopping) in one case, and this is the only way in which a task that ends in an Error keeps others from starting. A stop changes the state of no task.

## Change the table

1. Install [elan](https://github.com/leanprover/elan). It gets the version of Lean that [lean-toolchain](../formal/lean-toolchain) names.
2. Change `next` in `transition.rs` and `next` in [Table.lean](../formal/Nook/Table.lean). A new state or trigger also goes into `State.all` or `Trigger.all`.
3. Write the table that the Rust test reads, and check everything:

   ```sh
   cd formal
   lake build
   lake env lean --run WriteTable.lean > table.txt
   bash check.sh
   ```

If a proof fails, the new table breaks a rule. Change the table or, if the rule itself is to change, the theorem and this page.

[table.txt](../formal/table.txt) has one line for each state together with each trigger, also for those that the table does not allow. `new` is a task that does not exist yet, and `-` says that the trigger is refused.

The table in Lean can be ahead of the code. The entries that the code does not have yet are in the list `OPEN` in the tests of `transition.rs`. The test fails for a difference that is not in the list, and for an entry of the list that the code has. The list is empty now.

## What CI checks

The job "Lean" runs [check.sh](../formal/check.sh). It fails if a proof fails or has a `sorry`, if a theorem of the rules is missing, if anything rests on an axiom that is not one of the three of Lean itself, or if `table.txt` is not what Lean writes. If a change touches neither `formal/` nor `transition.rs`, the job ends without installing Lean.

A task of Nook that changes a file in `formal/` needs review, because a weaker theorem would also pass these checks.
