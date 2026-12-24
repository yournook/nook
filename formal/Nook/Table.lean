/-!
The states of a task, what can happen to it, and the transition table.

This is `next` in `crates/nook-core/src/transition.rs`, which also says what each state and
each trigger means. `WriteTable.lean` writes the table into `table.txt`, and a Rust test
compares that file with the code.
-/

namespace Nook

inductive State where
  /-- Waits for the tasks that it depends on. It is not in the queue for a slot. -/
  | waiting
  | queued
  | preparing
  | running
  | verifying
  | needsReview
  | passed
  | failed
  | error
  | cleaned
  | dropped
  | merged
  deriving DecidableEq, Repr

inductive Trigger where
  | run
  | runAtLimit
  | slotFreed
  | cancel
  | preparationSucceeded
  | preparationFailed
  | agentSucceeded
  | agentFailed
  | agentTimedOut
  | interrupted
  | settingsChanged
  | commitFailed
  | checksPassed
  | signalsFound
  | checkFailed
  | checkNotStarted
  | approve
  | reject
  | clean
  | drop
  | merge
  | daemonCrashed
  | recheck
  | retry
  | retryAtLimit
  | talk
  | nothingChanged
  | fix
  | fixAtLimit
  | nothingFixed
  /-- `run` for a task that depends on one that is not Passed or Merged. -/
  | runWaiting
  /-- Every task that a waiting task depends on is Passed or Merged. -/
  | dependenciesMet
  /-- A queued task depends on one that is not Passed or Merged: it got another dependency, a
  person asked for another run of it, or a dependency that was Passed runs again. -/
  | dependencyOpen
  /-- The changes of the tasks that it depends on conflict, so it has nowhere to start. -/
  | changesConflict
  /-- The present commits of the tasks that it depends on are brought in, and it is checked
  again. -/
  | update
  deriving DecidableEq, Repr

/-- The state that a trigger moves a task to, or `none` if the table does not allow it. The
task is in the given state, where `none` is a task that does not exist yet. -/
def next : Option State → Trigger → Option State
  | none, .run => some .preparing
  | none, .runAtLimit => some .queued
  | none, .runWaiting => some .waiting

  | some .waiting, .dependenciesMet => some .queued
  | some .waiting, .cancel => some .cleaned
  | some .waiting, .drop => some .dropped

  | some .queued, .slotFreed => some .preparing
  | some .queued, .cancel => some .cleaned
  | some .queued, .drop => some .dropped
  | some .queued, .dependencyOpen => some .waiting

  | some .preparing, .preparationSucceeded => some .running
  | some .preparing, .preparationFailed => some .error
  | some .preparing, .changesConflict => some .waiting
  | some .preparing, .interrupted => some .error
  | some .preparing, .daemonCrashed => some .error

  | some .running, .agentSucceeded => some .verifying
  | some .running, .agentFailed => some .error
  | some .running, .agentTimedOut => some .error
  | some .running, .interrupted => some .error
  | some .running, .daemonCrashed => some .error
  | some .running, .nothingChanged => some .passed
  | some .running, .nothingFixed => some .failed

  | some .verifying, .settingsChanged => some .error
  | some .verifying, .commitFailed => some .error
  | some .verifying, .checksPassed => some .passed
  | some .verifying, .signalsFound => some .needsReview
  | some .verifying, .checkFailed => some .failed
  | some .verifying, .checkNotStarted => some .error
  | some .verifying, .interrupted => some .error
  | some .verifying, .daemonCrashed => some .error

  | some .needsReview, .approve => some .passed
  | some .needsReview, .reject => some .failed
  | some .needsReview, .clean => some .cleaned
  | some .needsReview, .drop => some .dropped
  | some .needsReview, .merge => some .merged
  | some .needsReview, .recheck => some .verifying
  | some .needsReview, .talk => some .running
  | some .needsReview, .fix => some .preparing
  | some .needsReview, .fixAtLimit => some .queued
  | some .needsReview, .update => some .verifying

  | some .passed, .clean => some .cleaned
  | some .passed, .drop => some .dropped
  | some .passed, .merge => some .merged
  | some .passed, .talk => some .running
  | some .passed, .fix => some .preparing
  | some .passed, .fixAtLimit => some .queued
  | some .passed, .update => some .verifying

  | some .failed, .clean => some .cleaned
  | some .failed, .drop => some .dropped
  | some .failed, .merge => some .merged
  | some .failed, .recheck => some .verifying
  | some .failed, .retry => some .preparing
  | some .failed, .retryAtLimit => some .queued
  | some .failed, .talk => some .running
  | some .failed, .fix => some .preparing
  | some .failed, .fixAtLimit => some .queued
  | some .failed, .update => some .verifying

  | some .error, .clean => some .cleaned
  | some .error, .drop => some .dropped
  | some .error, .recheck => some .verifying
  | some .error, .retry => some .preparing
  | some .error, .retryAtLimit => some .queued
  | some .error, .talk => some .running

  | some .dropped, .retry => some .preparing
  | some .dropped, .retryAtLimit => some .queued

  | _, _ => none

def State.all : List State :=
  [.waiting, .queued, .preparing, .running, .verifying, .needsReview, .passed, .failed, .error,
    .cleaned, .dropped, .merged]

def Trigger.all : List Trigger :=
  [.run, .runAtLimit, .slotFreed, .cancel, .preparationSucceeded, .preparationFailed,
    .agentSucceeded, .agentFailed, .agentTimedOut, .interrupted, .settingsChanged, .commitFailed,
    .checksPassed, .signalsFound, .checkFailed, .checkNotStarted, .approve, .reject, .clean, .drop,
    .merge, .daemonCrashed, .recheck, .retry, .retryAtLimit, .talk, .nothingChanged, .fix,
    .fixAtLimit, .nothingFixed, .runWaiting, .dependenciesMet, .dependencyOpen,
    .changesConflict, .update]

/-- So `table.txt` leaves out no state. -/
theorem State.mem_all (state : State) : state ∈ State.all := by
  cases state <;> decide

/-- So `table.txt` leaves out no trigger. -/
theorem Trigger.mem_all (trigger : Trigger) : trigger ∈ Trigger.all := by
  cases trigger <;> decide

end Nook
