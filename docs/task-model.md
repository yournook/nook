# The rules of a task

The states of a task and what moves it from one to the other are one table in the code, `next` in [transition.rs](../crates/nook-core/src/transition.rs). The directory [formal](../formal) has the same table in [Lean](https://lean-lang.org), with proofs that a task keeps the rules below whatever happens to it. A Rust test compares the two tables.

You need Lean only to change the table or the proofs, not to build or test Nook.

## What is proved

1. A task becomes Passed in three ways only:
   - All its gates passed and nothing speaks against the result.
   - A person approved it.
   - A run that began from Passed ended without a change. A person started that run, as a conversation or as a fix.
2. A task that is Failed or Error does not become Passed later unless its gates passed or a person approved it in between. The same goes for a new task.
3. Nothing leaves Cleaned or Merged. A Dropped task comes back only if a person asks for it.
4. A task in Needs review stays there until a person does something, or its pull request is merged.

The proofs are in [Rules.lean](../formal/Nook/Rules.lean), under one heading for each rule.

## What this does not say

The model is proved, and tests show that the code follows the same table. Nook itself is not proved. These points are outside the proofs:

- **What a trigger means.** The model takes it for granted that `checks_passed` is given only if every gate passed and there is no signal, and that only a person causes an approval. Other tests check the first. For the second, see what [an agent that runs as your user](security-model.md#what-nook-does-not-protect-against) can do.
- **Where a run began.** The table lets every Running task become Passed with `nothing_changed`. The code gives that trigger only to a run that began from Passed. The model has this as a condition of its own, and a test in [history.rs](../crates/nook-core/src/task/history.rs) checks it for every way to start a run.
- **The way back without the table.** If nothing happened in a conversation, the task goes back to the state it had before. `StateChanged::back_to` records this and does not ask the table. If that state is Dropped, Nook first removes the worktree that the retry made, as a drop does. The model has it as an event of its own, `nothingHappened`.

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

## What CI checks

The job "Lean" runs [check.sh](../formal/check.sh). It fails if a proof fails or has a `sorry`, if a theorem of the rules is missing, if anything rests on an axiom that is not one of the three of Lean itself, or if `table.txt` is not what Lean writes. If a change touches neither `formal/` nor `transition.rs`, the job ends without installing Lean.

A task of Nook that changes a file in `formal/` needs review, because a weaker theorem would also pass these checks.
