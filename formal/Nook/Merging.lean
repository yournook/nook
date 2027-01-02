import Nook.ProjectRules

/-!
Which tasks Nook merges by itself, if the person turned that on.

The model of a project does not know who merges: `Trigger.merge` says what GitHub says. So this one
adds what Nook does before, as `Task::merge_by_nook` in `by_nook.rs` of the code. What GitHub says,
such as about the checks, is not here. The code merges less than `MergingStep` allows, so the rules
hold all the more.
-/

namespace Nook

/-- A project, with what is known about the merge of each task. -/
structure Merging where
  project : Project
  /-- Whether both files ask for it. -/
  isOn : Bool
  /-- Whether a person has ever approved or rejected the task. -/
  decided : Nat → Bool
  /-- Whether the task is held back, by a person, or because no person started it. -/
  held : Nat → Bool

inductive MergingEvent where
  /-- Anything that happens to the project. `byPerson` says whether a person asked for it. It
  matters only if it creates a task. -/
  | project (event : ProjectEvent) (byPerson : Bool)
  | turn (isOn : Bool)
  /-- Somebody holds the task back. -/
  | hold (id : Nat)
  /-- A person lets Nook merge the task. Nothing else causes this event. -/
  | release (id : Nat)
  /-- Nook asks GitHub to merge the task. -/
  | nookMerges (id : Nat)

/-- Whether the event is a decision of a person about the task. -/
def ProjectEvent.decides (event : ProjectEvent) (id : Nat) : Bool :=
  match event with
  | .task changed (.trigger trigger) =>
    changed = id && (trigger = .approve || trigger = .reject)
  | _ => false

def ProjectEvent.creates : ProjectEvent → Bool
  | .create _ _ _ => true
  | _ => false

def Merging.empty (limit : Nat) : Merging where
  project := .empty limit
  isOn := false
  decided := fun _ => false
  held := fun _ => false

/-- Whether the event may happen, and makes `after` of it. -/
def MergingStep (before : Merging) (event : MergingEvent) (after : Merging) : Prop :=
  match event with
  | .project event byPerson => ∃ project,
      Step before.project event project
      ∧ after = { before with
          project
          decided := fun id => before.decided id || event.decides id
          held := fun id => before.held id
            || (event.creates && !byPerson && id = before.project.tasks.length) }
  | .turn isOn => after = { before with isOn }
  | .hold id => after = { before with held := fun other => other = id || before.held other }
  | .release id => after = { before with held := fun other => other ≠ id && before.held other }
  | .nookMerges id => ∃ entry,
      before.project.tasks[id]? = some entry
      ∧ entry.task.state = .passed
      ∧ before.isOn = true
      ∧ before.decided id = false
      ∧ before.held id = false
      ∧ before.project.stopped = false
      ∧ after = before

def MergingSteps (before : Merging) : List MergingEvent → Merging → Prop
  | [], after => after = before
  | event :: events, after =>
    ∃ between, MergingStep before event between ∧ MergingSteps between events after

theorem MergingSteps.split {before after : Merging} {one two : List MergingEvent}
    (happen : MergingSteps before (one ++ two) after) :
    ∃ between, MergingSteps before one between ∧ MergingSteps between two after := by
  induction one generalizing before with
  | nil => exact ⟨before, rfl, happen⟩
  | cons event one rest =>
    obtain ⟨next, first, others⟩ := happen
    obtain ⟨between, left, right⟩ := rest others
    exact ⟨between, ⟨next, first, left⟩, right⟩

/-! ## Rule 1: only the gates let Nook merge a task -/

/-- The gates of the task passed, and nothing spoke against the result. -/
def MergingEvent.gatesPass (event : MergingEvent) (id : Nat) : Prop :=
  ∃ byPerson, event = .project (.task id (.trigger .checksPassed)) byPerson

def MergingEvent.decides (event : MergingEvent) (id : Nat) : Prop :=
  ∃ change byPerson, event = .project change byPerson ∧ change.decides id = true

/-- Whether the gates of each task that is Passed, or goes back to it, have passed since `events`
began, unless a person decided about it. -/
def Merging.explained (merging : Merging) (events : List MergingEvent) : Prop :=
  ∀ id entry, merging.project.tasks[id]? = some entry →
    entry.task.needsVerdict ∨ merging.decided id = true ∨ ∃ event ∈ events, event.gatesPass id

theorem explained_step {before after : Merging} {event : MergingEvent}
    {events : List MergingEvent} (explained : before.explained events)
    (happens : MergingStep before event after) : after.explained (events ++ [event]) := by
  intro id entry is
  have keep : ∀ {old : Entry}, before.project.tasks[id]? = some old → old.task = entry.task →
      (before.decided id = true → after.decided id = true) →
      entry.task.needsVerdict ∨ after.decided id = true
        ∨ ∃ event' ∈ events ++ [event], event'.gatesPass id := by
    intro old there same decided
    rcases explained id old there with needs | was | ⟨found, among, passes⟩
    · exact .inl (same ▸ needs)
    · exact .inr (.inl (decided was))
    · exact .inr (.inr ⟨found, List.mem_append_left _ among, passes⟩)
  cases event with
  | turn _ => obtain rfl := happens; exact keep is rfl (fun was => was)
  | hold _ => obtain rfl := happens; exact keep is rfl (fun was => was)
  | release _ => obtain rfl := happens; exact keep is rfl (fun was => was)
  | nookMerges _ => obtain ⟨_, _, _, _, _, _, _, rfl⟩ := happens; exact keep is rfl (fun was => was)
  | project change byPerson =>
    obtain ⟨project, step, rfl⟩ := happens
    rcases entry_before step is with
      ⟨old, there, same, _⟩ | ⟨old, event, task, rfl, there, moved, _, _, rfl⟩
      | ⟨_, trigger, created, _⟩
    · exact keep there same.symm (by simp_all)
    · rcases explained id old there with needs | was | ⟨found, among, passes⟩
      · cases verdict : event.isVerdict with
        | false => exact .inl (needsVerdict_step needs moved verdict)
        | true =>
          cases event with
          | nothingHappened => simp [Event.isVerdict] at verdict
          | trigger trigger =>
            cases trigger <;> simp [Event.isVerdict] at verdict
            · exact .inr (.inr ⟨_, List.mem_append_right _ (List.mem_singleton.mpr rfl), _, rfl⟩)
            · exact .inr (.inl (by simp [ProjectEvent.decides]))
      · exact .inr (.inl (by simp [was]))
      · exact .inr (.inr ⟨found, List.mem_append_left _ among, passes⟩)
    · refine .inl ⟨not_created_passed created, fun _ => ?_⟩
      simp only [create, Option.map_eq_some_iff] at created
      obtain ⟨_, _, same⟩ := created
      simp [← same]

theorem explained_steps {before after : Merging} {earlier events : List MergingEvent}
    (explained : before.explained earlier) (happen : MergingSteps before events after) :
    after.explained (earlier ++ events) := by
  induction events generalizing before earlier with
  | nil => obtain rfl := happen; simpa using explained
  | cons event events rest =>
    obtain ⟨between, first, others⟩ := happen
    simpa using rest (explained_step explained first) others

/-- Nothing takes back that a person decided. -/
theorem decided_stays {before after : Merging} {event : MergingEvent} {id : Nat}
    (happens : MergingStep before event after) :
    (before.decided id = true ∨ event.decides id) → after.decided id = true := by
  intro decided
  cases event with
  | project change byPerson =>
    obtain ⟨_, _, rfl⟩ := happens
    rcases decided with was | ⟨_, _, same, decides⟩
    · simp [was]
    · obtain ⟨rfl, _⟩ := MergingEvent.project.inj same
      simp [decides]
  | turn _ => obtain rfl := happens; simpa [MergingEvent.decides] using decided
  | hold _ => obtain rfl := happens; simpa [MergingEvent.decides] using decided
  | release _ => obtain rfl := happens; simpa [MergingEvent.decides] using decided
  | nookMerges _ =>
    obtain ⟨_, _, _, _, _, _, _, rfl⟩ := happens; simpa [MergingEvent.decides] using decided

theorem decided_steps {before after : Merging} {events : List MergingEvent} {id : Nat}
    (happen : MergingSteps before events after)
    (decided : before.decided id = true ∨ ∃ event ∈ events, event.decides id) :
    after.decided id = true := by
  induction events generalizing before with
  | nil => obtain rfl := happen; simpa using decided
  | cons event events rest =>
    obtain ⟨between, first, others⟩ := happen
    refine rest others ?_
    rcases decided with was | ⟨found, among, decides⟩
    · exact .inl (decided_stays first (.inl was))
    · rcases List.mem_cons.mp among with rfl | among
      · exact .inl (decided_stays first (.inr decides))
      · exact .inr ⟨found, among, decides⟩

/-- Nook merges a task only if it is Passed, its gates passed before, and no person ever had to
decide about it. -/
theorem nook_merges_only_by_gates {limit : Nat} {events later : List MergingEvent} {id : Nat}
    {after : Merging}
    (happen : MergingSteps (.empty limit) (events ++ .nookMerges id :: later) after) :
    (∃ event ∈ events, event.gatesPass id) ∧ ∀ event ∈ events, ¬ event.decides id := by
  obtain ⟨between, before, _, ⟨entry, is, passed, _, free, _⟩, _⟩ := MergingSteps.split happen
  have none : ∀ event ∈ events, ¬ event.decides id := fun event among decides => by
    simp [decided_steps before (.inr ⟨event, among, decides⟩)] at free
  refine ⟨?_, none⟩
  have start : (Merging.empty limit).explained [] := by
    intro _ _ there
    simp [Merging.empty, Project.empty] at there
  rcases explained_steps start before id entry is with needs | was | found
  · exact absurd passed needs.1
  · simp [was] at free
  · simpa using found

/-! ## Rule 2: what is held back waits for a person -/

theorem held_step {before after : Merging} {event : MergingEvent} {id : Nat}
    (happens : MergingStep before event after) (held : before.held id = true)
    (other : event ≠ .release id) : after.held id = true ∧ event ≠ .nookMerges id := by
  cases event with
  | project _ _ => obtain ⟨_, _, rfl⟩ := happens; simp [held]
  | turn _ => obtain rfl := happens; simp [held]
  | hold _ => obtain rfl := happens; simp [held]
  | release released =>
    obtain rfl := happens
    have : id ≠ released := fun same => other (same ▸ rfl)
    simp [held, this]
  | nookMerges merged =>
    obtain ⟨_, _, _, _, _, free, _, rfl⟩ := happens
    refine ⟨held, fun same => ?_⟩
    obtain rfl := MergingEvent.nookMerges.inj same
    simp [held] at free

/-- Nook does not merge a task that is held back until a person releases it, whatever an agent, a
lead, or the settings do. -/
theorem held_until_person {before after : Merging} {events : List MergingEvent} {id : Nat}
    (happen : MergingSteps before events after) (held : before.held id = true)
    (nobody : .release id ∉ events) : after.held id = true ∧ .nookMerges id ∉ events := by
  induction events generalizing before with
  | nil => obtain rfl := happen; exact ⟨held, by simp⟩
  | cons event events rest =>
    obtain ⟨between, first, others⟩ := happen
    simp only [List.mem_cons, not_or] at nobody ⊢
    obtain ⟨still, notNow⟩ := held_step first held (Ne.symm nobody.1)
    obtain ⟨last, notLater⟩ := rest others still nobody.2
    exact ⟨last, notNow.symm, notLater⟩

/-- A task that no person started is held back from the start. -/
theorem nobody_started_is_held {before after : Merging} {trigger : Trigger} {talks : Bool}
    {dependencies : List Nat}
    (happens : MergingStep before (.project (.create trigger talks dependencies) false) after) :
    after.held before.project.tasks.length = true := by
  obtain ⟨_, _, rfl⟩ := happens
  simp [ProjectEvent.creates]

/-! ## Rule 3: nothing is merged while the project is stopped or the setting is off -/

theorem no_merge_while_stopped_or_off {before after : Merging} {id : Nat}
    (happens : MergingStep before (.nookMerges id) after) :
    before.project.stopped = false ∧ before.isOn = true := by
  obtain ⟨_, _, _, isOn, _, _, goes, _⟩ := happens
  exact ⟨goes, isOn⟩

/-! ## The thing itself does happen -/

/-- Nook merges a task whose gates passed. -/
theorem nook_merges_what_passed : ∃ after, MergingSteps (.empty 1)
    [.turn true, .project (.create .run false []) true,
      .project (.task 0 (.trigger .preparationSucceeded)) false,
      .project (.task 0 (.trigger .agentSucceeded)) false,
      .project (.task 0 (.trigger .checksPassed)) false,
      .nookMerges 0] after := by
  refine ⟨_, _, rfl, _, ⟨_, ⟨_, rfl, by simp, ?_, rfl⟩, rfl⟩, _,
    ⟨_, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, rfl⟩, _, ⟨_, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, rfl⟩, _,
    ⟨_, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, rfl⟩, _,
    ⟨_, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩, rfl⟩ <;>
    simp [Project.mayEnter, Project.mayRetry, Event.isAutoRetry, Project.met, Project.empty,
      Merging.empty, Project.slotsTaken, State.active, Entry.move, Task.move, Project.put,
      State.ended]

end Nook
