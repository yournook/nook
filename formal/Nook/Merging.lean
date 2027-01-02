import Nook.ProjectRules

/-!
Which tasks Nook merges by itself, if the person turned that on.

The model of a project does not know who merges: `Trigger.merge` says what GitHub says. So this one
adds what Nook does before, as `Task::merge_by_nook` in `by_nook.rs` of the code. What GitHub says,
such as about the checks, is not here, and neither is what the changes of the task are. The code
asks for both on top of what `MergingStep` asks for, so the rules hold all the more.
-/

namespace Nook

/-- Why a task is held back. Each of them is a hold of its own. -/
inductive Hold where
  | person
  /-- No person started the task, or gave it what it was asked last, or not only its agent wrote
  it. -/
  | nobody
  deriving DecidableEq

/-- A project, with what is known about the merge of each task. -/
structure Merging where
  project : Project
  /-- Whether both files ask for it. -/
  isOn : Bool
  /-- Whether the task was ever in Needs review. -/
  needed : Nat → Bool
  held : Hold → Nat → Bool
  /-- The last commit that Nook recorded for the task. Its number has no meaning. -/
  commit : Nat → Nat
  /-- What `commit` was when the gates of the task passed last. -/
  gated : Nat → Option Nat

inductive MergingEvent where
  /-- Anything that happens to the project. `byPerson` says whether a person asked for it. It
  matters only if it creates a task. -/
  | project (event : ProjectEvent) (byPerson : Bool)
  | turn (isOn : Bool)
  /-- Nook records the commit of a run before its gates. -/
  | commits (id commit : Nat)
  | hold (why : Hold) (id : Nat)
  /-- A person ends this hold of the task. Nothing else causes this event. -/
  | release (why : Hold) (id : Nat)
  /-- Nook asks GitHub to merge this commit of the task. -/
  | nookMerges (id commit : Nat)

def ProjectEvent.creates : ProjectEvent → Bool
  | .create _ _ _ => true
  | _ => false

def Project.inReview (project : Project) (id : Nat) : Bool :=
  (project.tasks[id]?).any (·.task.state = .needsReview)

def Merging.empty (limit : Nat) : Merging where
  project := .empty limit
  isOn := false
  needed := fun _ => false
  held := fun _ _ => false
  commit := fun _ => 0
  gated := fun _ => none

/-- Whether the event may happen, and makes `after` of it. -/
def MergingStep (before : Merging) (event : MergingEvent) (after : Merging) : Prop :=
  match event with
  | .project event byPerson => ∃ project,
      Step before.project event project
      ∧ after = { before with
          project
          needed := fun id => before.needed id || project.inReview id
          held := fun why id => before.held why id
            || (why = .nobody && event.creates && !byPerson && id = before.project.tasks.length)
          gated := fun id =>
            if event = .task id (.trigger .checksPassed) then some (before.commit id)
            else before.gated id }
  | .turn isOn => after = { before with isOn }
  | .commits id commit => ∃ entry,
      before.project.tasks[id]? = some entry
      ∧ entry.task.state = .verifying
      ∧ after = { before with
          commit := fun other => if other = id then commit else before.commit other }
  | .hold why id => after = { before with
      held := fun reason other => (reason = why && other = id) || before.held reason other }
  | .release why id => after = { before with
      held := fun reason other => !(reason = why && other = id) && before.held reason other }
  | .nookMerges id commit => ∃ entry,
      before.project.tasks[id]? = some entry
      ∧ entry.task.state = .passed
      ∧ before.commit id = commit
      ∧ before.isOn = true
      ∧ before.needed id = false
      ∧ (∀ why, before.held why id = false)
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

/-! ## Rule 1: what Nook merges has passed the gates, and never needed a person -/

/-- The gates of the task passed, and nothing spoke against the result. -/
def MergingEvent.gatesPass (event : MergingEvent) (id : Nat) : Prop :=
  ∃ byPerson, event = .project (.task id (.trigger .checksPassed)) byPerson

/-- The task becomes Passed only by a verdict that is still to come. -/
def Task.owesVerdict (task : Task) : Prop := task.state = .verifying ∨ task.needsVerdict

theorem owesVerdict_step {task after : Task} {event : Event} (owes : task.owesVerdict)
    (happens : step task event = some after) (other : event.isVerdict = false) :
    after.owesVerdict := by
  rcases owes with verifying | needs
  · obtain ⟨state, began⟩ := task
    obtain rfl := verifying
    cases event with
    | nothingHappened => simp [step, State.beforeGates] at happens
    | trigger trigger =>
      cases trigger <;>
        simp_all [step, next, Task.move, Task.owesVerdict, Task.needsVerdict, State.ended,
          Event.isVerdict] <;> grind
  · exact .inr (needsVerdict_step needs happens other)

/-- What holds for every task, whatever has happened: one in Needs review needed a person. And
each one needed a person, or owes a verdict, or its gates passed on the commit that it has. -/
def Merging.sound (merging : Merging) : Prop :=
  ∀ id entry, merging.project.tasks[id]? = some entry →
    (entry.task.state = .needsReview → merging.needed id = true)
    ∧ (merging.needed id = true ∨ entry.task.owesVerdict
      ∨ merging.gated id = some (merging.commit id))

theorem sound_step {before after : Merging} {event : MergingEvent} (sound : before.sound)
    (happens : MergingStep before event after) : after.sound := by
  intro id entry is
  cases event with
  | turn _ => obtain rfl := happens; exact sound id entry is
  | hold _ _ => obtain rfl := happens; exact sound id entry is
  | release _ _ => obtain rfl := happens; exact sound id entry is
  | nookMerges _ _ => obtain ⟨_, _, _, _, _, _, _, _, rfl⟩ := happens; exact sound id entry is
  | commits changed commit =>
    obtain ⟨found, there, verifying, rfl⟩ := happens
    obtain ⟨review, others⟩ := sound id entry is
    refine ⟨review, ?_⟩
    by_cases same : id = changed
    · obtain rfl := same
      obtain rfl : found = entry := by simpa [there] using is
      exact .inr (.inl (.inl verifying))
    · simpa [same] using others
  | project change byPerson =>
    obtain ⟨project, step, rfl⟩ := happens
    have review : entry.task.state = .needsReview →
        (before.needed id || project.inReview id) = true := by
      intro state
      simp only at is
      simp [Project.inReview, is, state]
    refine ⟨review, ?_⟩
    rcases entry_before step is with
      ⟨old, there, same, _⟩ | ⟨old, event, task, rfl, there, moved, _, _, rfl⟩
      | ⟨_, trigger, created, _⟩
    · rcases (sound id old there).2 with was | owes | gated
      · exact .inl (by simp [was])
      · exact .inr (.inl (same ▸ owes))
      · refine .inr (.inr ?_)
        simp only
        split <;> simp_all
    · by_cases passes : event = .trigger .checksPassed
      · exact .inr (.inr (by simp [passes]))
      rcases (sound id old there).2 with was | owes | gated
      · exact .inl (by simp [was])
      · cases verdict : event.isVerdict with
        | false => exact .inr (.inl (owesVerdict_step owes moved verdict))
        | true =>
          -- A person approved it, so it was in Needs review.
          cases event with
          | nothingHappened => simp [Event.isVerdict] at verdict
          | trigger trigger =>
            cases trigger <;> simp [Event.isVerdict] at verdict passes
            have state : old.task.state = .needsReview := by
              cases is : old.task.state <;> simp_all [Nook.step, next]
            exact .inl (by simp [(sound id old there).1 state])
      · exact .inr (.inr (by simpa [passes] using gated))
    · refine .inr (.inl (.inr ⟨not_created_passed created, fun _ => ?_⟩))
      simp only [create, Option.map_eq_some_iff] at created
      obtain ⟨_, _, same⟩ := created
      simp [← same]

theorem sound_steps {before after : Merging} {events : List MergingEvent} (sound : before.sound)
    (happen : MergingSteps before events after) : after.sound := by
  induction events generalizing before with
  | nil => obtain rfl := happen; exact sound
  | cons event events rest =>
    obtain ⟨between, first, others⟩ := happen
    exact rest (sound_step sound first) others

theorem empty_sound (limit : Nat) : (Merging.empty limit).sound := by
  intro _ _ there
  simp [Merging.empty, Project.empty] at there

/-- `gated` is what it is said to be: the commit that the task had when its gates passed last. -/
theorem gated_by_last_pass {before after : Merging} {events : List MergingEvent} {id commit : Nat}
    (happen : MergingSteps before events after) (gated : after.gated id = some commit) :
    (before.gated id = some commit ∧ ∀ event ∈ events, ¬ event.gatesPass id)
    ∨ ∃ one pass two between, events = one ++ pass :: two ∧ pass.gatesPass id
      ∧ MergingSteps before one between ∧ between.commit id = commit
      ∧ ∀ event ∈ two, ¬ event.gatesPass id := by
  induction events generalizing before with
  | nil => obtain rfl := happen; exact .inl ⟨gated, by simp⟩
  | cons event events rest =>
    obtain ⟨next, first, others⟩ := happen
    rcases rest others with ⟨was, none⟩ | ⟨one, pass, two, between, rfl, passes, steps, has, none⟩
    · by_cases passes : event.gatesPass id
      · refine .inr ⟨[], event, events, before, rfl, passes, rfl, ?_, none⟩
        obtain ⟨_, rfl⟩ := passes
        obtain ⟨_, _, rfl⟩ := first
        simpa using was
      · refine .inl ⟨?_, by simpa [passes] using none⟩
        cases event with
        | project change byPerson =>
          obtain ⟨_, _, rfl⟩ := first
          have other : change ≠ .task id (.trigger .checksPassed) :=
            fun same => passes ⟨byPerson, by rw [same]⟩
          simpa [other] using was
        | turn _ => obtain rfl := first; exact was
        | hold _ _ => obtain rfl := first; exact was
        | release _ _ => obtain rfl := first; exact was
        | commits _ _ => obtain ⟨_, _, _, rfl⟩ := first; exact was
        | nookMerges _ _ => obtain ⟨_, _, _, _, _, _, _, _, rfl⟩ := first; exact was
    · exact .inr ⟨event :: one, pass, two, between, rfl, passes, ⟨next, first, steps⟩, has, none⟩

/-- Nook merges only the commit on which the gates of the task passed the last time that they
passed. -/
theorem nook_merges_only_what_the_gates_passed {limit : Nat} {events later : List MergingEvent}
    {id commit : Nat} {after : Merging}
    (happen : MergingSteps (.empty limit) (events ++ .nookMerges id commit :: later) after) :
    ∃ one pass two between, events = one ++ pass :: two ∧ pass.gatesPass id
      ∧ MergingSteps (.empty limit) one between ∧ between.commit id = commit
      ∧ ∀ event ∈ two, ¬ event.gatesPass id := by
  obtain ⟨before, steps, _, ⟨entry, is, passed, same, _, free, _⟩, _⟩ := MergingSteps.split happen
  rcases (sound_steps (empty_sound limit) steps id entry is).2 with was | owes | gated
  · simp [was] at free
  · rcases owes with verifying | needs
    · simp [passed] at verifying
    · exact absurd passed needs.1
  · rcases gated_by_last_pass steps (same ▸ gated) with ⟨impossible, _⟩ | found
    · simp [Merging.empty] at impossible
    · exact found

theorem needed_steps {before after : Merging} {events : List MergingEvent} {id : Nat}
    (happen : MergingSteps before events after) (needed : before.needed id = true) :
    after.needed id = true := by
  induction events generalizing before with
  | nil => obtain rfl := happen; exact needed
  | cons event events rest =>
    obtain ⟨between, first, others⟩ := happen
    refine rest others ?_
    cases event with
    | project _ _ => obtain ⟨_, _, rfl⟩ := first; simp [needed]
    | turn _ => obtain rfl := first; exact needed
    | hold _ _ => obtain rfl := first; exact needed
    | release _ _ => obtain rfl := first; exact needed
    | commits _ _ => obtain ⟨_, _, _, rfl⟩ := first; exact needed
    | nookMerges _ _ => obtain ⟨_, _, _, _, _, _, _, _, rfl⟩ := first; exact needed

/-- A task that Nook merges was in Needs review at no time before, whatever the person did then. -/
theorem nook_merges_nothing_that_needed_a_person {limit : Nat}
    {one two later : List MergingEvent} {id commit : Nat} {between after : Merging} {entry : Entry}
    (first : MergingSteps (.empty limit) one between)
    (happen : MergingSteps between (two ++ .nookMerges id commit :: later) after)
    (is : between.project.tasks[id]? = some entry) : entry.task.state ≠ .needsReview := by
  intro review
  have needed := (sound_steps (empty_sound limit) first id entry is).1 review
  obtain ⟨_, steps, _, ⟨_, _, _, _, _, free, _⟩, _⟩ := MergingSteps.split happen
  simp [needed_steps steps needed] at free

/-! ## Rule 2: what is held back waits for a person -/

theorem held_step {before after : Merging} {event : MergingEvent} {why : Hold} {id : Nat}
    (happens : MergingStep before event after) (held : before.held why id = true)
    (other : event ≠ .release why id) :
    after.held why id = true ∧ ∀ commit, event ≠ .nookMerges id commit := by
  cases event with
  | project _ _ => obtain ⟨_, _, rfl⟩ := happens; simp [held]
  | turn _ => obtain rfl := happens; simp [held]
  | hold _ _ => obtain rfl := happens; simp [held]
  | commits _ _ => obtain ⟨_, _, _, rfl⟩ := happens; simp [held]
  | release reason released =>
    obtain rfl := happens
    have : why ≠ reason ∨ id ≠ released := by
      by_cases same : why = reason
      · exact .inr fun one => other (by rw [same, one])
      · exact .inl same
    simpa [held] using this
  | nookMerges merged _ =>
    obtain ⟨_, _, _, _, _, _, free, _, rfl⟩ := happens
    refine ⟨held, fun _ same => ?_⟩
    obtain ⟨rfl, _⟩ := MergingEvent.nookMerges.inj same
    simp [free why] at held

/-- Nook does not merge a task that is held back until a person ends that hold, whatever an agent, a
lead, or the settings do. The end of the other hold is not enough. -/
theorem held_until_person {before after : Merging} {events : List MergingEvent} {why : Hold}
    {id : Nat} (happen : MergingSteps before events after) (held : before.held why id = true)
    (nobody : .release why id ∉ events) :
    after.held why id = true ∧ ∀ commit, .nookMerges id commit ∉ events := by
  induction events generalizing before with
  | nil => obtain rfl := happen; exact ⟨held, by simp⟩
  | cons event events rest =>
    obtain ⟨between, first, others⟩ := happen
    simp only [List.mem_cons, not_or] at nobody ⊢
    obtain ⟨still, notNow⟩ := held_step first held (Ne.symm nobody.1)
    obtain ⟨last, notLater⟩ := rest others still nobody.2
    exact ⟨last, fun commit => ⟨(notNow commit).symm, notLater commit⟩⟩

/-- A task that no person started is held back from the start. -/
theorem nobody_started_is_held {before after : Merging} {trigger : Trigger} {talks : Bool}
    {dependencies : List Nat}
    (happens : MergingStep before (.project (.create trigger talks dependencies) false) after) :
    after.held .nobody before.project.tasks.length = true := by
  obtain ⟨_, _, rfl⟩ := happens
  simp [ProjectEvent.creates]

/-! ## Rule 3: nothing is merged while the project is stopped or the setting is off -/

theorem no_merge_while_stopped_or_off {before after : Merging} {id commit : Nat}
    (happens : MergingStep before (.nookMerges id commit) after) :
    before.project.stopped = false ∧ before.isOn = true := by
  obtain ⟨_, _, _, _, isOn, _, _, goes, _⟩ := happens
  exact ⟨goes, isOn⟩

/-! ## The thing itself does happen -/

/-- Nook merges a task whose gates passed. -/
theorem nook_merges_what_passed : ∃ after, MergingSteps (.empty 1)
    [.turn true, .project (.create .run false []) true,
      .project (.task 0 (.trigger .preparationSucceeded)) false,
      .project (.task 0 (.trigger .agentSucceeded)) false,
      .commits 0 7,
      .project (.task 0 (.trigger .checksPassed)) false,
      .nookMerges 0 7] after := by
  refine ⟨_, _, rfl, _, ⟨_, ⟨_, rfl, by simp, ?_, rfl⟩, rfl⟩, _,
    ⟨_, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, rfl⟩, _, ⟨_, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, rfl⟩, _,
    ⟨_, rfl, rfl, rfl⟩, _, ⟨_, ⟨_, _, rfl, rfl, ?_, ?_, rfl⟩, rfl⟩, _,
    ⟨_, rfl, rfl, rfl, rfl, rfl, ?_, rfl, rfl⟩, rfl⟩ <;>
    simp [Project.mayEnter, Project.mayRetry, Event.isAutoRetry, Project.met, Project.empty,
      Merging.empty, Project.slotsTaken, State.active, Entry.move, Task.move, Project.put,
      State.ended, ProjectEvent.creates]

end Nook
