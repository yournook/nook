# The rules of a task

The states of a task and what moves it from one to the other are one table in the code, `next` in [transition.rs](../crates/nook-core/src/transition.rs). The directory [formal](../formal) has the same table in [Lean](https://lean-lang.org), with proofs that a task, and the tasks of a project together, keep the rules below whatever happens to them. A Rust test compares the two tables.

You need Lean only to change the table or the proofs, not to build or test Nook.

## The rules of a single task

1. A task becomes Passed in three ways only:
   - All its gates passed and nothing speaks against the result.
   - A person approved it.
   - A run that began from Passed ended without a change. A person started that run, as a conversation or as a fix.
2. A task that is Failed or Error does not become Passed later unless its gates passed or a person approved it in between. The same goes for a new task.
3. Nothing leaves Cleaned or Merged. A Dropped task comes back only if a person asks for it.
4. A task in Needs review stays there until a person does something, or its pull request is merged.

The proofs are in [Rules.lean](../formal/Nook/Rules.lean), under one heading for each rule.

## The rules of the tasks of a project

Nook has no dependencies between tasks and no stopped projects yet. These rules were proved first, so that the code can follow them.

1. A task does not start before every task that it depends on is Passed or Merged. This applies to its first run, and to every retry and fix.
2. A task that fails, or ends with an error, changes nothing for a task that does not depend on it, directly or through others. The other task keeps its state, and it can start if it could before. It may start sooner, because a slot becomes free.
3. Dependencies never form a circle, whatever is added or removed.
4. While a project is stopped, no agent and no gate starts in it. Only a person starts the project again.
5. At most `max_parallel` tasks that are not conversations are active in a project. A conversation needs no free slot.

The model is in [Project.lean](../formal/Nook/Project.lean) and the proofs are in [ProjectRules.lean](../formal/Nook/ProjectRules.lean), under one heading for each rule.

The proofs hold only with these details:

- **A queued task can lose its turn.** A dependency that was Passed runs again if a person starts a conversation about it or a fix. A task that depends on it and is already Queued must not start then. So the dependencies are looked at when a task starts, not only when it leaves Waiting.
- **A conversation or a recheck does not wait for dependencies.** Both are about a task that was prepared before, when its dependencies were done. A new conversation with dependencies does wait for them.
- **A closed dependency can hold a task forever.** Cleaned does not count as Passed, and nothing leaves it. The task that depends on it waits until a person removes the dependency.
- **A stop also applies to conversations.** Rule 4 is stronger than rule 5: in a stopped project, a conversation is refused.
- **A stop applies between the steps of a run.** The agent of a task that is Preparing does not start, and neither does the next gate of a task that is Verifying. A task whose agent ends may still become Verifying, and its gates wait.
- **A conversation is one until its run ends.** Its gates take no slot either. If they did, they could exceed `max_parallel`, because nobody checks for a free slot when the agent ends. A recheck is no conversation, also if the run before it was one.
- **A lower `max_parallel` stops nothing.** The tasks that run go on, so for a while there may be more than the new limit allows. No other task starts until there are fewer.

## What is proved and what is tested

| Rule | Proved about the model | Tested in the code |
| --- | --- | --- |
| The table is the same in both | | Yes, except for the entries that the test names as open |
| Single task, 1 to 4 | Yes | Through the table |
| Project, 1: dependencies | Yes | No, the scheduler has none yet |
| Project, 2: failures | Yes | For the queue of the event store |
| Project, 3: no circle | Yes | No, the scheduler has no dependencies yet |
| Project, 4: stop | Yes | No, the scheduler has no stop yet |
| Project, 5: slots | Yes | For the queue of the event store, without conversations. It still counts them |

The tests of the project are in [rules.rs](../crates/nook-core/src/scheduler/rules.rs). They do random actions and check all five rules after each one. What they do them to implements the trait `Subject`: now a small model in memory, and the queue of the event store. The change that adds dependencies or stops to the scheduler implements it for the scheduler too, and updates this table.

## What this does not say

The model is proved, and tests show that the code follows the same table. Nook itself is not proved. These points are outside the proofs:

- **What a trigger means.** The model takes it for granted that `checks_passed` is given only if every gate passed and there is no signal, and that only a person causes an approval. Other tests check the first. For the second, see what [an agent that runs as your user](security-model.md#what-nook-does-not-protect-against) can do.
- **Where a run began.** The table lets every Running task become Passed with `nothing_changed`. The code gives that trigger only to a run that began from Passed. The model has this as a condition of its own, and a test in [history.rs](../crates/nook-core/src/task/history.rs) checks it for every way to start a run.
- **The way back without the table.** If nothing happened in a conversation, the task goes back to the state it had before. `StateChanged::back_to` records this and does not ask the table. If that state is Dropped, Nook first removes the worktree that the retry made, as a drop does. The model has it as an event of its own, `nothingHappened`.
- **The order of the queue.** The model lets any queued task that may start be the next one. The order decides which task is next, not whether it may start, so the rules hold for every order. They do not say that a task gets its turn at some point.
- **What stops a project.** The model lets a stop happen at any time, for any reason. If a failure stopped the project, the other tasks could not start anymore, which rule 2 does not allow.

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

The table in Lean can be ahead of the code. The entries that the code does not have yet are in the list `OPEN` in the tests of `transition.rs`. The test fails for a difference that is not in the list, and for an entry of the list that the code has. The state `waiting` and its triggers are there now.

## What CI checks

The job "Lean" runs [check.sh](../formal/check.sh). It fails if a proof fails or has a `sorry`, if a theorem of the rules is missing, if anything rests on an axiom that is not one of the three of Lean itself, or if `table.txt` is not what Lean writes. If a change touches neither `formal/` nor `transition.rs`, the job ends without installing Lean.

A task of Nook that changes a file in `formal/` needs review, because a weaker theorem would also pass these checks.
