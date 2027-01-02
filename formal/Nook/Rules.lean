import Nook.Table

/-!
The rules that a single task keeps, whatever happens to it.

The table alone does not say from which state a run of a task began, but two changes depend on
it. So a `Task` here has that state too, and `step` is what the table and the code around it
allow together. Where the code is stricter than `step`, the rules hold all the more.
-/

namespace Nook

/-- Whether a task has ended, as `TaskState::is_finished` in the code. -/
def State.ended : State → Bool
  | .waiting | .queued | .preparing | .running | .verifying => false
  | .needsReview | .passed | .failed | .error | .cleaned | .dropped | .merged => true

/-- Whether a run goes on, or waits for its start, whose gates have not begun. -/
def State.beforeGates : State → Bool
  | .waiting | .queued | .preparing | .running => true
  | .verifying | .needsReview | .passed | .failed | .error | .cleaned | .dropped | .merged => false

structure Task where
  state : State
  /-- The state from which the run that goes on began: that of a task that had ended, and that a
  person or Nook ran again. `none` in the first run, if nothing runs, and in a run that resumes a
  Passed task, because that one needs a new verdict and never goes back to Passed without it. -/
  began : Option State
  deriving DecidableEq, Repr

inductive Event where
  /-- A change that goes through the table. -/
  | trigger (trigger : Trigger)
  /-- A run with an agent on a terminal ended, and the user sent no message and nothing changed.
  Or Nook began a run by itself, and a person committed to the branch before its agent started.
  The task goes back to where the run began. This is `StateChanged::back_to` in the code, which
  does not go through the table. -/
  | nothingHappened
  deriving DecidableEq, Repr

/-- The task after it moved to the state `to`. -/
def Task.move (task : Task) (to : State) : Task where
  state := to
  began :=
    if to.ended then none
    else if task.state.ended then some task.state
    else task.began

/-- The task after a person resumed it, which moved it to the state `to`. -/
def Task.resume (task : Task) (to : State) : Task where
  state := to
  began := if task.state = .passed then none else some task.state

/-- A new task, if the trigger creates one. -/
def create (trigger : Trigger) : Option Task :=
  (next none trigger).map fun state => { state, began := none }

/-- The task after the event, or `none` if the event cannot happen to it. -/
def step (task : Task) : Event → Option Task
  -- `if_unchanged` in `crates/nook-core/src/records/task/history.rs` gives this trigger only to a run
  -- that began from Passed.
  | .trigger .nothingChanged =>
    if task.began = some .passed then
      (next (some task.state) .nothingChanged).map task.move
    else none
  -- `History` in the same file does the same for a run that `StateChanged::resumes` names.
  | .trigger .resume => (next (some task.state) .resume).map task.resume
  | .trigger .resumeAtLimit => (next (some task.state) .resumeAtLimit).map task.resume
  -- The run before has made changes, so this one never goes back to where that began.
  | .trigger .conflictToSolve =>
    (next (some task.state) .conflictToSolve).map fun state => { state, began := none }
  | .trigger trigger => (next (some task.state) trigger).map task.move
  | .nothingHappened => if task.state.beforeGates then task.began.map task.move else none

/-- The task after all the events, one after the other. -/
def steps (task : Task) : List Event → Option Task
  | [] => some task
  | event :: events => (step task event).bind (steps · events)

/-- The gates passed and nothing speaks against the result, or a person approved it. -/
def Event.isVerdict : Event → Bool
  | .trigger .checksPassed | .trigger .approve => true
  | _ => false

/-- What happens only because a person asked for it. `interrupted` is not in it, because the
daemon also interrupts tasks when it stops. `update` is in it although Nook also updates a task
before it pushes it, or if its pull request has to be up to date, because it does so only with a
Passed one and starts no agent for it. -/
def Trigger.isByPerson : Trigger → Bool
  | .run | .runAtLimit | .runWaiting | .cancel | .approve | .reject | .clean | .drop | .recheck
  | .retry | .retryAtLimit | .talk | .fix | .fixAtLimit | .update | .resume | .resumeAtLimit => true
  | _ => false

/-! ## Rule 1: how a task becomes Passed -/

/-- A task becomes Passed in three ways only: its gates passed and nothing speaks against the
result, a person approved it, or a run that began from Passed ended without a change. -/
theorem passed_in_three_ways {task after : Task} {event : Event}
    (happens : step task event = some after) (passed : after.state = .passed) :
    (task.state = .verifying ∧ event = .trigger .checksPassed)
    ∨ (task.state = .needsReview ∧ event = .trigger .approve)
    ∨ (task.state.beforeGates = true ∧ task.began = some .passed
      ∧ (event = .trigger .nothingChanged ∨ event = .nothingHappened)) := by
  obtain ⟨state, began⟩ := task
  cases event with
  | nothingHappened => cases state <;> simp_all [step, Task.move, State.beforeGates] <;> grind
  | trigger trigger =>
    cases state <;> cases trigger <;>
      simp_all [step, next, Task.move, Task.resume, State.beforeGates] <;> grind

/-- No task is Passed when it is created. -/
theorem not_created_passed {trigger : Trigger} {task : Task}
    (created : create trigger = some task) : task.state ≠ .passed := by
  cases trigger <;> simp_all [create, next] <;> grind

/-- What the third way means: a run began from Passed only if the task was Passed and then a
person started a conversation or a fix, or it was updated, or a person let its checks run on the
commits that they had added. An update and a recheck start no agent, so they go to Verifying and
never end in the third way. -/
theorem began_passed_by_talk_fix_update_or_recheck {task after : Task} {event : Event}
    (happens : step task event = some after) (began : after.began = some .passed) :
    task.began = some .passed
    ∨ (task.state = .passed
      ∧ (event = .trigger .talk ∨ event = .trigger .fix ∨ event = .trigger .fixAtLimit
        ∨ event = .trigger .update ∨ event = .trigger .recheck)) := by
  obtain ⟨state, origin⟩ := task
  cases event with
  | nothingHappened =>
    cases state <;> simp_all [step, Task.move, State.beforeGates] <;> grind [State.ended]
  | trigger trigger =>
    cases state <;> cases trigger <;> simp_all [step, next, Task.move, Task.resume, State.ended] <;>
      grind

/-- Why the third way is not about a conversation alone: a fix that changed nothing brings a
Passed task back too. -/
theorem fix_without_change_passes :
    steps { state := .passed, began := none }
      [.trigger .fix, .trigger .preparationSucceeded, .trigger .nothingChanged]
      = some { state := .passed, began := none } := by
  decide

/-! ## Rule 2: Failed and Error need a verdict -/

/-- The task is not Passed and does not go back to it when its run ends without a change. -/
def Task.needsVerdict (task : Task) : Prop :=
  task.state ≠ .passed ∧ (task.state.ended = false → task.began ≠ some .passed)

theorem needsVerdict_step {task after : Task} {event : Event}
    (needs : task.needsVerdict) (happens : step task event = some after)
    (other : event.isVerdict = false) : after.needsVerdict := by
  obtain ⟨state, began⟩ := task
  obtain ⟨notPassed, notBegan⟩ := needs
  cases event with
  | nothingHappened =>
    cases state <;>
      simp_all [step, Task.move, Task.needsVerdict, State.ended, State.beforeGates] <;> grind
  | trigger trigger =>
    cases state <;> cases trigger <;>
      simp_all [step, next, Task.move, Task.resume, Task.needsVerdict, State.ended,
        Event.isVerdict] <;> grind

theorem needsVerdict_steps {task after : Task} {events : List Event}
    (needs : task.needsVerdict) (happen : steps task events = some after)
    (passed : after.state = .passed) : ∃ event ∈ events, event.isVerdict = true := by
  induction events generalizing task with
  | nil =>
    simp only [steps, Option.some.injEq] at happen
    exact absurd (happen ▸ passed) needs.1
  | cons event events rest =>
    simp only [steps, Option.bind_eq_some_iff] at happen
    obtain ⟨between, first, others⟩ := happen
    cases verdict : event.isVerdict with
    | true => exact ⟨event, List.mem_cons_self, verdict⟩
    | false =>
      obtain ⟨found, among, is⟩ := rest (needsVerdict_step needs first verdict) others
      exact ⟨found, List.mem_cons_of_mem _ among, is⟩

/-- Whatever happens to a task that is Failed or Error: if it is Passed later, its gates passed
or a person approved it in between. -/
theorem failed_or_error_needs_verdict {task after : Task} {events : List Event}
    (stopped : task.state = .failed ∨ task.state = .error)
    (happen : steps task events = some after) (passed : after.state = .passed) :
    ∃ event ∈ events, event.isVerdict = true := by
  refine needsVerdict_steps ⟨?_, ?_⟩ happen passed <;>
    rcases stopped with state | state <;> simp [state, State.ended]

/-- The same for a new task, so no task is Passed without a verdict. -/
theorem new_needs_verdict {trigger : Trigger} {task after : Task} {events : List Event}
    (created : create trigger = some task)
    (happen : steps task events = some after) (passed : after.state = .passed) :
    ∃ event ∈ events, event.isVerdict = true := by
  refine needsVerdict_steps ⟨not_created_passed created, fun _ => ?_⟩ happen passed
  simp only [create, Option.map_eq_some_iff] at created
  obtain ⟨_, _, rfl⟩ := created
  simp

/-- Once the agent of a task was asked to solve a conflict before the gates, the task needs a
verdict, also if the run before began from Passed. What that run made is not checked yet. -/
theorem solving_needs_verdict {task asked after : Task} {events : List Event}
    (asks : step task (.trigger .conflictToSolve) = some asked)
    (happen : steps asked events = some after) (passed : after.state = .passed) :
    ∃ event ∈ events, event.isVerdict = true := by
  obtain ⟨state, began⟩ := task
  refine needsVerdict_steps ?_ happen passed
  cases state <;> simp_all [step, next, Task.needsVerdict] <;> grind

/-- And the thing itself does happen, in a fix of a Passed task: whether the agent solves the
conflict or fails, the gates run after it and can pass. -/
theorem solving_can_pass :
    ∀ trigger ∈ [Trigger.agentSucceeded, .solvingFailed],
      steps { state := .verifying, began := some .passed }
        [.trigger .conflictToSolve, .trigger trigger, .trigger .checksPassed]
        = some { state := .passed, began := none } := by
  decide

/-! ## Rule 3: what is over stays over -/

/-- Nothing leaves Cleaned or Merged. -/
theorem cleaned_and_merged_stay {task : Task} (event : Event)
    (closed : task.state = .cleaned ∨ task.state = .merged) : step task event = none := by
  obtain ⟨state, began⟩ := task
  cases event with
  | nothingHappened => rcases closed with closed | closed <;> simp_all [step, State.beforeGates]
  | trigger trigger =>
    rcases closed with closed | closed <;> cases trigger <;> simp_all [step, next]

/-- A Dropped task comes back only if a person asks for it. -/
theorem dropped_stays_until_person {task after : Task} {event : Event}
    (dropped : task.state = .dropped) (happens : step task event = some after) :
    ∃ trigger, event = .trigger trigger ∧ trigger.isByPerson = true := by
  obtain ⟨state, began⟩ := task
  cases event with
  | nothingHappened => simp_all [step, State.beforeGates]
  | trigger trigger => cases trigger <;> simp_all [step, next, Trigger.isByPerson]

/-! ## Rule 4: Needs review waits for a person -/

/-- A task in Needs review stays there until a person does something, or its pull request is
merged. -/
theorem needsReview_stays_until_person_or_merge {task after : Task} {event : Event}
    (review : task.state = .needsReview) (happens : step task event = some after) :
    ∃ trigger, event = .trigger trigger ∧ (trigger.isByPerson = true ∨ trigger = .merge) := by
  obtain ⟨state, began⟩ := task
  cases event with
  | nothingHappened => simp_all [step, State.beforeGates]
  | trigger trigger => cases trigger <;> simp_all [step, next, Trigger.isByPerson]

end Nook
