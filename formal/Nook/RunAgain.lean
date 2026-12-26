import Nook.ProjectRules

/-!
The rules for tasks that run again: Nook retries them by itself, or a person resumes them.

Every rule here is about `Step` and `step`, and so about the table. After a rule there is a
theorem that the thing itself does happen, so that the rule does not hold because nothing can.
-/

namespace Nook

instance {project : Project} {dependencies : List Nat} {talks : Bool} {before : Option State}
    {after : State} : Decidable (project.mayEnter dependencies talks before after) := by
  unfold Project.mayEnter; infer_instance

instance {project : Project} {entry : Entry} {event : Event} {after : State} :
    Decidable (project.mayRetry entry event after) := by
  unfold Project.mayRetry; infer_instance

/-! ## Rule 1: the limit of the automatic retries -/

/-- Whether Nook retries the task `id` by itself with this event. -/
def ProjectEvent.retries (id : Nat) : ProjectEvent → Bool
  | .task other event => other = id && event.isAutoRetry
  | _ => false

/-- What the project counted for the task `id`, and 0 if there is no such task yet. -/
def Project.retriesOf (project : Project) (id : Nat) : Nat :=
  (project.tasks[id]?).elim 0 (·.autoRetries)

def Project.retryLimitOf (project : Project) (id : Nat) : Nat :=
  (project.tasks[id]?).elim 0 (·.retryLimit)

theorem retriesOf_step {before after : Project} {event : ProjectEvent}
    (happens : Step before event after) (id : Nat) :
    after.retriesOf id = before.retriesOf id + (event.retries id).toNat := by
  cases event with
  | create _ _ _ =>
    obtain ⟨_, _, _, _, rfl⟩ := happens
    simp only [Project.retriesOf, ProjectEvent.retries, List.getElem?_append]
    split
    · simp
    · rename_i outside
      rw [List.getElem?_eq_none (Nat.le_of_not_lt outside)]
      cases id - before.tasks.length <;> simp
  | task changed _ =>
    obtain ⟨_, _, there, _, _, _, rfl⟩ := happens
    simp only [Project.retriesOf, ProjectEvent.retries, Project.get_put there]
    split
    · rename_i same
      subst same
      simp [there, Entry.move]
    · rename_i differs
      simp [differs]
  | addDependency changed _ =>
    obtain ⟨_, there, _, _, _, rfl⟩ := happens
    simp only [Project.retriesOf, ProjectEvent.retries, Project.get_put there]
    split <;> simp_all
  | removeDependency changed _ =>
    obtain ⟨_, there, rfl⟩ := happens
    simp only [Project.retriesOf, ProjectEvent.retries, Project.get_put there]
    split <;> simp_all
  | setRetryLimit changed _ =>
    obtain ⟨_, there, rfl⟩ := happens
    simp only [Project.retriesOf, ProjectEvent.retries, Project.get_put there]
    split <;> simp_all
  | gateStarts _ => obtain ⟨_, _, _, _, rfl⟩ := happens; rfl
  | remove _ => obtain ⟨_, _, _, rfl⟩ := happens; rfl
  | stop | resume | setLimit _ | stopRetries | allowRetries => obtain rfl := happens; rfl

/-- The project counts every automatic retry, and nothing else. -/
theorem retries_are_counted {limit : Nat} {events : List ProjectEvent} {project : Project}
    (happen : Steps (.empty limit) events project) (id : Nat) :
    project.retriesOf id = events.countP (·.retries id) := by
  suffices ∀ {start : Project}, Steps start events project →
      project.retriesOf id = start.retriesOf id + events.countP (·.retries id) by
    simpa [Project.retriesOf, Project.empty] using this happen
  clear happen
  intro start happen
  induction events generalizing start with
  | nil => obtain rfl := happen; simp
  | cons event events rest =>
    obtain ⟨between, first, others⟩ := happen
    rw [rest others, retriesOf_step first, List.countP_cons]
    cases event.retries id <;> simp <;> omega

/-- When Nook retries a task by itself, it has done so less often than the limit of that task
allows. -/
theorem retry_is_below_limit {limit : Nat} {events : List ProjectEvent} {before after : Project}
    {event : ProjectEvent} {id : Nat} (happen : Steps (.empty limit) events before)
    (happens : Step before event after) (retries : event.retries id = true) :
    events.countP (·.retries id) < before.retryLimitOf id := by
  rw [← retries_are_counted happen id]
  cases event with
  | task changed change =>
    simp only [ProjectEvent.retries, Bool.and_eq_true, decide_eq_true_eq] at retries
    obtain ⟨rfl, automatic⟩ := retries
    obtain ⟨_, _, there, _, _, may, _⟩ := happens
    simpa [Project.retriesOf, Project.retryLimitOf, there] using (may.1 automatic).2.2.2
  | _ => simp [ProjectEvent.retries] at retries

theorem retryLimitOf_step {before after : Project} {event : ProjectEvent} {id : Nat}
    (happens : Step before event after) :
    after.retryLimitOf id = before.retryLimitOf id
    ∨ event = .setRetryLimit id (after.retryLimitOf id) := by
  cases is : after.tasks[id]? with
  | none =>
    by_cases found : before.retryLimitOf id = 0
    · exact .inl (by simp [Project.retryLimitOf, is] at found ⊢; exact found.symm)
    · exfalso
      have there : id < before.tasks.length := by
        apply Classical.byContradiction
        intro outside
        exact found (by
          simp [Project.retryLimitOf, List.getElem?_eq_none (Nat.le_of_not_lt outside)])
      have gone := List.getElem?_eq_none_iff.mp is
      have grows : before.tasks.length ≤ after.tasks.length := by
        cases event <;> simp only [Step] at happens <;> grind [Project.put]
      omega
  | some entry =>
    rcases entry_before happens is with
      ⟨old, there, _, _, _, _, _, same | rfl⟩ | ⟨old, _, _, _, there, _, _, _, rfl⟩
        | ⟨there, _, _, _, _, _, zero, _⟩
    · exact .inl (by simp [Project.retryLimitOf, is, there, same])
    · exact .inr (by simp [Project.retryLimitOf, is])
    · exact .inl (by simp [Project.retryLimitOf, is, there, Entry.move])
    · exact .inl (by simp [Project.retryLimitOf, is, there, zero])

/-- Whatever happens in a project, Nook retries a task by itself no more often than the highest
limit that a rule ever set for it. What a person does gives it no further retries. -/
theorem retries_within_limit {limit most : Nat} {events : List ProjectEvent} {project : Project}
    {id : Nat} (happen : Steps (.empty limit) events project)
    (limits : ∀ allowed, .setRetryLimit id allowed ∈ events → allowed ≤ most) :
    events.countP (·.retries id) ≤ most := by
  suffices ∀ {start : Project}, Steps start events project →
      start.retriesOf id ≤ most → start.retryLimitOf id ≤ most → project.retriesOf id ≤ most from
    retries_are_counted happen id ▸ this happen (by simp [Project.retriesOf, Project.empty])
      (by simp [Project.retryLimitOf, Project.empty])
  clear happen
  intro start happen counted allowed
  induction events generalizing start with
  | nil => obtain rfl := happen; exact counted
  | cons event events rest =>
    obtain ⟨between, first, others⟩ := happen
    refine rest (fun allowed among => limits allowed (List.mem_cons_of_mem _ among)) others ?_ ?_
    · rw [retriesOf_step first]
      cases retries : event.retries id with
      | false => simpa using counted
      | true =>
        cases event with
        | task changed change =>
          simp only [ProjectEvent.retries, Bool.and_eq_true, decide_eq_true_eq] at retries
          obtain ⟨rfl, automatic⟩ := retries
          obtain ⟨_, _, there, _, _, may, _⟩ := first
          have below := (may.1 automatic).2.2.2
          simp only [Project.retryLimitOf, there, Option.elim_some] at allowed
          simp only [Project.retriesOf, there, Option.elim_some, Bool.toNat_true]
          omega
        | _ => simp [ProjectEvent.retries] at retries
    · rcases retryLimitOf_step (id := id) first with same | rfl
      · exact same ▸ allowed
      · exact limits _ List.mem_cons_self

/-- A task whose first run failed, and that a rule allows one retry. -/
def failedOnce : List ProjectEvent :=
  [.create .run false [], .setRetryLimit 0 1, .task 0 (.trigger .preparationSucceeded),
    .task 0 (.trigger .agentSucceeded), .task 0 (.trigger .checkFailed)]

/-- One that failed, or that ended in Error, is retried without a person, with and without a free
slot, and after the last retry that its limit allows there is none. -/
theorem failed_task_is_retried : ∃ failed again once,
    Steps (.empty 1) failedOnce failed
    ∧ Step failed (.task 0 (.trigger .autoRetry)) again
    ∧ (again.tasks[0]?).map (·.task.state) = some .preparing
    ∧ (∃ queued, Step failed (.task 0 (.trigger .autoRetryAtLimit)) queued
      ∧ (queued.tasks[0]?).map (·.task.state) = some .queued)
    ∧ Step again (.task 0 (.trigger .preparationFailed)) once
    ∧ (once.tasks[0]?).map (·.task.state) = some .error
    ∧ (∀ after, ¬ Step once (.task 0 (.trigger .autoRetry)) after)
    ∧ (∃ allowed after, Step once (.setRetryLimit 0 2) allowed
      ∧ Step allowed (.task 0 (.trigger .autoRetry)) after) := by
  refine ⟨_, _, _, ⟨_, ⟨_, rfl, by simp, ?_, rfl⟩, _, ⟨_, rfl, rfl⟩,
      _, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, _, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩,
      _, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, rfl⟩,
    ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, rfl, ⟨_, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, rfl⟩,
    ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, rfl, ?_,
    ⟨_, _, ⟨_, rfl, rfl⟩, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩⟩⟩
  case refine_14 =>
    rintro after ⟨entry, _, is, _, _, may, _⟩
    obtain rfl := Option.some.inj is
    exact absurd (may.1 rfl).2.2.2 (by decide)
  all_goals decide

/-- A task that goes on when the limit of the plan is over uses up no retry, and needs none: it
does so without a rule that allows any. -/
theorem going_on_is_no_retry {before after : Project} {id : Nat} {trigger : Trigger}
    (happens : Step before (.task id (.trigger trigger)) after)
    (condition : trigger = .conditionMet ∨ trigger = .conditionMetAtLimit) :
    after.retriesOf id = before.retriesOf id := by
  rw [retriesOf_step happens]
  rcases condition with rfl | rfl <;> simp [ProjectEvent.retries, Event.isAutoRetry]

theorem interrupted_task_goes_on : ∃ project after,
    Steps (.empty 1) [.create .run false [], .task 0 (.trigger .preparationSucceeded),
      .task 0 (.trigger .agentFailed)] project
    ∧ (project.tasks[0]?).map (·.task.state) = some .error ∧ project.retryLimitOf 0 = 0
    ∧ Step project (.task 0 (.trigger .conditionMet)) after
    ∧ (after.tasks[0]?).map (·.task.state) = some .preparing
    ∧ ∃ queued, Step project (.task 0 (.trigger .conditionMetAtLimit)) queued
      ∧ (queued.tasks[0]?).map (·.task.state) = some .queued := by
  refine ⟨_, _, ⟨_, ⟨_, rfl, by simp, ?_, rfl⟩, _, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩,
      _, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, rfl⟩, rfl, rfl,
    ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, rfl, _, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, rfl⟩ <;> decide

/-! ## Rule 2: Needs review and Passed wait for a person -/

/-- What changes a task in Needs review or Passed is something that a person did to that very task,
or that its pull request was merged. `Trigger.isByPerson` names the only exception: Nook updates a
Passed task before it pushes it, which starts no agent. So no retry, no limit that is over, and no
restart of the daemon moves it, and nothing that happens to another task or to the project. -/
theorem reviewed_and_passed_wait_for_person {before after : Project} {event : ProjectEvent}
    {id : Nat} {old new : Entry} (happens : Step before event after)
    (was : before.tasks[id]? = some old) (is : after.tasks[id]? = some new)
    (waits : old.task.state = .needsReview ∨ old.task.state = .passed)
    (moved : new.task ≠ old.task) :
    ∃ trigger, event = .task id (.trigger trigger)
      ∧ (trigger.isByPerson = true ∨ trigger = .merge) := by
  rcases entry_before happens is with
    ⟨found, there, same, _⟩ | ⟨found, change, task, rfl, there, happened, _, _, rfl⟩
      | ⟨none, _⟩
  · obtain rfl := Option.some.inj (was.symm.trans there)
    exact absurd same moved
  · obtain rfl := Option.some.inj (was.symm.trans there)
    obtain ⟨⟨state, began, resumed⟩, _, _, _, _, _, _, _, _⟩ := old
    cases change with
    | nothingHappened | neverStarted => rcases waits with waits | waits <;> simp_all [step]
    | trigger trigger =>
      refine ⟨trigger, rfl, ?_⟩
      rcases waits with waits | waits <;> cases trigger <;>
        simp_all [step, next, Trigger.isByPerson]
  · rw [was] at none; contradiction

/-! ## Rules 3 and 4: automatic retries that do not start -/

/-- Whether an automatic retry of the task `id` starts: Nook decides on one, also if it then waits
in the queue, or one that waited is prepared. -/
def retryStarts (before : Project) (event : ProjectEvent) (after : Project) (id : Nat) : Prop :=
  event.retries id = true
  ∨ ∃ entry, after.tasks[id]? = some entry ∧ entry.automatic = true
    ∧ entry.task.state = .preparing
    ∧ ∀ old, before.tasks[id]? = some old → old.task.state ≠ .preparing

theorem no_retry_step {before after : Project} {event : ProjectEvent} {id : Nat}
    (happens : Step before event after)
    (halted : before.stopped = true ∨ before.retriesStopped = true) :
    ¬ retryStarts before event after id := by
  rintro (retries | ⟨entry, is, automatic, prepares, new⟩)
  · cases event with
    | task changed change =>
      simp only [ProjectEvent.retries, Bool.and_eq_true] at retries
      obtain ⟨_, _, _, _, _, may, _⟩ := happens
      have ⟨runs, allowed, _⟩ := may.1 retries.2
      rcases halted with halted | halted <;> simp_all
    | _ => simp [ProjectEvent.retries] at retries
  · rcases entry_before happens is with
      ⟨old, there, same, _⟩ | ⟨old, change, task, _, _, _, enter, retry, rfl⟩
        | ⟨_, _, _, _, _, _, _, first, _⟩
    · exact new old there (same ▸ prepares)
    · have runs := enter.2.1 (.inl prepares)
      have allowed := retry.2 automatic prepares
      rcases halted with halted | halted <;> simp_all
    · rw [first] at automatic; contradiction

/-- As long as no person starts a stopped project again, no automatic retry starts in it. -/
theorem no_retry_while_stopped {before between after : Project} {earlier : List ProjectEvent}
    {event : ProjectEvent} (stopped : before.stopped = true)
    (happen : Steps before earlier between) (nobody : .resume ∉ earlier)
    (happens : Step between event after) (id : Nat) : ¬ retryStarts between event after id :=
  no_retry_step happens (.inl (nothing_starts_while_stopped happen stopped nobody).1)

theorem retriesStopped_step {before after : Project} {event : ProjectEvent}
    (happens : Step before event after) (stopped : before.retriesStopped = true)
    (other : event ≠ .allowRetries) : after.retriesStopped = true := by
  cases event <;> simp only [Step] at happens <;> grind [Project.put]

/-- As long as no person allows the automatic retries of a project again, none starts, also none
that already waited in the queue. Starting the project again does not allow them. -/
theorem no_retry_until_allowed {before between after : Project} {earlier : List ProjectEvent}
    {event : ProjectEvent} (stopped : before.retriesStopped = true)
    (happen : Steps before earlier between) (nobody : .allowRetries ∉ earlier)
    (happens : Step between event after) (id : Nat) : ¬ retryStarts between event after id := by
  refine no_retry_step happens (.inr ?_)
  clear happens
  induction earlier generalizing before with
  | nil => obtain rfl := happen; exact stopped
  | cons first earlier rest =>
    obtain ⟨_, now, others⟩ := happen
    simp only [List.mem_cons, not_or] at nobody
    exact rest (retriesStopped_step now stopped (Ne.symm nobody.1)) others nobody.2

/-- An automatic retry that waits in the queue does not start while the retries are stopped, also
if a slot is free, and starts once a person allows them again. -/
theorem queued_retry_waits_for_person : ∃ queued halted allowed after,
    Steps (.empty 1) (failedOnce ++ [.task 0 (.trigger .autoRetryAtLimit)]) queued
    ∧ Step queued .stopRetries halted
    ∧ (∀ after, ¬ Step halted (.task 0 (.trigger .slotFreed)) after)
    ∧ Step halted .allowRetries allowed
    ∧ Step allowed (.task 0 (.trigger .slotFreed)) after
    ∧ retryStarts allowed (.task 0 (.trigger .slotFreed)) after 0 := by
  refine ⟨_, _, _, _, ⟨_, ⟨_, rfl, by simp, ?_, rfl⟩, _, ⟨_, rfl, rfl⟩,
      _, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, _, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩,
      _, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, _, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, rfl⟩,
    rfl, ?_, rfl, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, .inr ⟨_, rfl, rfl, rfl, ?_⟩⟩
  case refine_10 =>
    rintro after ⟨entry, task, is, moves, _, may, _⟩
    obtain rfl := Option.some.inj is
    obtain rfl := Option.some.inj moves
    exact absurd (may.2 rfl rfl) (by decide)
  case refine_13 =>
    intro old is
    obtain rfl := Option.some.inj is
    decide
  all_goals decide

/-! ## Rule 6: a resumed task needs a verdict -/

/-- A run that resumed a Passed task keeps to that until there is a verdict or its agent never
started. Once it has ended in another way, the task needs a verdict. -/
def Task.resumesOrNeedsVerdict (task : Task) : Prop :=
  task.state ≠ .passed ∧ (task.state.ended = false → task.began ≠ some .passed)

theorem resumesOrNeedsVerdict_step {task after : Task} {event : Event}
    (holds : task.resumesOrNeedsVerdict) (happens : step task event = some after)
    (other : event.isVerdict = false) (started : event ≠ .neverStarted) :
    after.resumesOrNeedsVerdict := by
  obtain ⟨state, began, resumed⟩ := task
  obtain ⟨notPassed, notBegan⟩ := holds
  cases event with
  | nothingHappened =>
    cases state <;> simp_all [step, Task.move, Task.resumesOrNeedsVerdict, State.ended] <;> grind
  | neverStarted => exact absurd rfl started
  | trigger trigger =>
    cases state <;> cases trigger <;>
      simp_all [step, next, Task.move, Task.resume, Task.resumesOrNeedsVerdict, State.ended,
        Event.isVerdict] <;> grind

/-- A task that was resumed is Passed later only if its gates passed or a person approved it in
between, or if its agent never started, see `only_passed_goes_back_to_passed`. That is so from
whichever state it was resumed, and also if it was Passed then and nothing changed. -/
theorem resumed_needs_verdict {task resumed after : Task} {trigger : Trigger}
    {events : List Event} (resumes : trigger = .resume ∨ trigger = .resumeAtLimit)
    (happens : step task (.trigger trigger) = some resumed)
    (happen : steps resumed events = some after) (passed : after.state = .passed) :
    ∃ event ∈ events, event.isVerdict = true ∨ event = .neverStarted := by
  have holds : resumed.resumesOrNeedsVerdict := by
    obtain ⟨state, began, before⟩ := task
    rcases resumes with rfl | rfl <;> cases state <;>
      simp_all [step, next, Task.resume, Task.resumesOrNeedsVerdict] <;> grind
  clear happens
  induction events generalizing resumed with
  | nil =>
    simp only [steps, Option.some.injEq] at happen
    exact absurd (happen ▸ passed) holds.1
  | cons event events rest =>
    simp only [steps, Option.bind_eq_some_iff] at happen
    obtain ⟨between, first, others⟩ := happen
    by_cases ends : event.isVerdict = true ∨ event = .neverStarted
    · exact ⟨event, List.mem_cons_self, ends⟩
    · simp only [not_or, Bool.not_eq_true] at ends
      obtain ⟨found, among, is⟩ :=
        rest others (resumesOrNeedsVerdict_step holds first ends.1 ends.2)
      exact ⟨found, List.mem_cons_of_mem _ among, is⟩

/-- Only a task that was Passed when it was resumed is Passed again because its agent never
started. Any other one needs a verdict. -/
theorem only_passed_goes_back_to_passed {task resumed after : Task} {trigger : Trigger}
    {events : List Event} (resumes : trigger = .resume ∨ trigger = .resumeAtLimit)
    (other : task.state ≠ .passed) (happens : step task (.trigger trigger) = some resumed)
    (happen : steps resumed events = some after) (passed : after.state = .passed) :
    ∃ event ∈ events, event.isVerdict = true := by
  refine needsVerdict_steps ?_ happen passed
  obtain ⟨state, began, before⟩ := task
  rcases resumes with rfl | rfl <;> cases state <;>
    simp_all [step, next, Task.resume, Task.needsVerdict] <;> grind

/-- A resumed Passed task whose agent never started does go back, and one whose agent started and
did nothing does not. -/
theorem passed_goes_back_if_never_started :
    (steps { state := .passed, began := none } [.trigger .resume, .trigger .preparationSucceeded,
      .neverStarted]).map (·.state) = some .passed
    ∧ steps { state := .passed, began := none } [.trigger .resume, .trigger .preparationSucceeded,
      .nothingHappened] = none := by
  decide

/-- The states from which a task can be resumed, with and without a free slot. -/
theorem resumes_from {state : State} {began : Option State} :
    ((step { state, began } (.trigger .resume)).map (·.state) = some .preparing
      ↔ state ∈ [.failed, .error, .needsReview, .passed, .dropped])
    ∧ ((step { state, began } (.trigger .resumeAtLimit)).map (·.state) = some .queued
      ↔ state ∈ [.failed, .error, .needsReview, .passed, .dropped]) := by
  cases state <;> simp [step, next, Task.resume]

/-- A resumed task does become Passed, by its gates or by a person. -/
theorem resumed_can_pass :
    (steps { state := .passed, began := none } [.trigger .resume, .trigger .preparationSucceeded,
      .trigger .agentSucceeded, .trigger .checksPassed]).map (·.state) = some .passed
    ∧ (steps { state := .dropped, began := none } [.trigger .resumeAtLimit, .trigger .slotFreed,
      .trigger .preparationSucceeded, .trigger .agentSucceeded, .trigger .signalsFound,
      .trigger .approve]).map (·.state) = some .passed := by
  decide

/-! ## A conversation that is gone -/

/-- If the conversation to go on with is gone, the task is Failed and not in Error, and a person is
asked. Nook does not answer for them: it does not retry the task by itself. -/
theorem gone_conversation_asks {before after later : Project} {id : Nat} {event : ProjectEvent}
    (gone : Step before (.task id (.trigger .conversationGone)) after)
    (happens : Step after event later) :
    (∃ entry, after.tasks[id]? = some entry ∧ entry.task.state = .failed ∧ entry.asks = true)
    ∧ event.retries id = false := by
  obtain ⟨old, task, there, moved, _, _, rfl⟩ := gone
  have failed : task.state = .failed := by
    obtain ⟨⟨state, began, resumed⟩, _, _, _, _, _, _, _, _⟩ := old
    cases state <;> simp_all [step, next] <;> grind [Task.move]
  have is : (before.put id (old.move (.trigger .conversationGone) task)).tasks[id]?
      = some (old.move (.trigger .conversationGone) task) := by
    rw [Project.get_put there, ite_eq_left rfl]
  refine ⟨⟨_, is, failed, by simp [Entry.move]⟩, ?_⟩
  cases retries : event.retries id with
  | false => rfl
  | true =>
    cases event with
    | task changed change =>
      simp only [ProjectEvent.retries, Bool.and_eq_true, decide_eq_true_eq] at retries
      obtain ⟨rfl, automatic⟩ := retries
      obtain ⟨entry, _, found, _, _, may, _⟩ := happens
      obtain rfl := Option.some.inj (is.symm.trans found)
      have := (may.1 automatic).2.2.1
      simp [Entry.move] at this
    | _ => simp [ProjectEvent.retries] at retries

/-- The person can retry it, as any Failed task, or leave it. -/
theorem gone_conversation_can_be_retried (began : Option State) :
    (steps { state := .preparing, began } [.trigger .conversationGone, .trigger .retry]).map
      (·.state) = some .preparing
    ∧ (steps { state := .running, began } [.trigger .conversationGone, .trigger .drop]).map
      (·.state) = some .dropped := by
  constructor <;> rfl

end Nook
