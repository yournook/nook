import Nook.Rules

/-!
The tasks of a project together: which one depends on which, how many run at once, and whether
the project is stopped.

`Step` says what may happen to a project. What happens to one of its tasks goes through `step`,
and `Project.mayEnter` is all that the project adds to it. The order of the queue is not here
but in `Order.lean`: any queued task that may start can be the next one. Where the code is
stricter than `Step`, the rules hold all the more.
-/

namespace Nook

/-- Whether something runs in a task, as `TaskState::is_active` in the code. -/
def State.active : State → Bool
  | .preparing | .running | .verifying => true
  | _ => false

/-- Whether a task that depends on one in this state may start. -/
def State.meetsDependency : State → Bool
  | .passed | .merged => true
  | _ => false

/-- A task in its project. Its place in the list of tasks is its ID. -/
structure Entry where
  task : Task
  /-- The tasks that it depends on. -/
  dependencies : List Nat
  /-- Whether a person talks to the agent in the first run and in a retry. -/
  createdToTalk : Bool
  /-- Whether the last run is a conversation. It is one until it ends, so also while its gates
  run. -/
  talks : Bool
  /-- Whether the task has ever been Preparing. Only the proofs need it. -/
  started : Bool
  deriving DecidableEq, Repr

structure Project where
  tasks : List Entry
  stopped : Bool
  /-- `max_parallel` in `nook.toml`. -/
  limit : Nat
  deriving DecidableEq, Repr

inductive ProjectEvent where
  /-- A person asks for a new task. -/
  | create (trigger : Trigger) (talks : Bool) (dependencies : List Nat)
  /-- Something happens to the task `id`. -/
  | task (id : Nat) (event : Event)
  /-- One of the gates of the task `id` starts, which does not change its state. -/
  | gateStarts (id : Nat)
  | addDependency (id on : Nat)
  | removeDependency (id on : Nat)
  /-- The project is stopped, by a person or by Nook. -/
  | stop
  /-- A person starts the project again. Nothing else causes this event. -/
  | resume
  /-- `max_parallel` changed. -/
  | setLimit (limit : Nat)
  deriving DecidableEq, Repr

def Project.empty (limit : Nat) : Project := { tasks := [], stopped := false, limit }

/-- Whether every one of these tasks is Passed or Merged. -/
def Project.met (project : Project) (dependencies : List Nat) : Bool :=
  dependencies.all fun id => (project.tasks[id]?).any (·.task.state.meetsDependency)

/-- Whether the task takes a slot: something runs in it, and it is not a conversation. -/
def Entry.takesSlot (entry : Entry) : Bool := entry.task.state.active && !entry.talks

def Project.slotsTaken (project : Project) : Nat := project.tasks.countP Entry.takesSlot

/-- `project.DependsOn a b` says that the task `a` depends on `b`, directly or through others. -/
inductive Project.DependsOn (project : Project) : Nat → Nat → Prop where
  | direct {id on : Nat} {entry : Entry} (is : project.tasks[id]? = some entry)
      (among : on ∈ entry.dependencies) : project.DependsOn id on
  | through {id on last : Nat} {entry : Entry} (is : project.tasks[id]? = some entry)
      (among : on ∈ entry.dependencies) (rest : project.DependsOn on last) :
      project.DependsOn id last

/-- Whether a task with these dependencies may go from one state to the other, where `none` is a
new task. `talks` says whether the run that it is in then is a conversation. -/
def Project.mayEnter (project : Project) (dependencies : List Nat) (talks : Bool)
    (before : Option State) (after : State) : Prop :=
  -- It leaves Waiting for the queue, and starts, only after its dependencies.
  (after = .preparing ∨ (before = some .waiting ∧ after = .queued) →
    project.met dependencies = true)
  -- No preparation, agent, or recheck starts while the project is stopped. What an agent that
  -- has ended did may still be committed, and its gates wait.
  ∧ (after = .preparing ∨ after = .running ∨ (after = .verifying ∧ before ≠ some .running) →
    project.stopped = false)
  -- What starts needs a free slot, unless it is a conversation.
  ∧ (after.active = true → before.any State.active = false →
    talks = true ∨ project.slotsTaken < project.limit)

/-- Whether the run that the task is in after the event is a conversation. A recheck and an
update have no agent, so they are none, also after a conversation. -/
def Entry.talksAfter (entry : Entry) : Event → Bool
  | .trigger .talk => true
  | .trigger .retry | .trigger .retryAtLimit => entry.createdToTalk
  | .trigger .fix | .trigger .fixAtLimit | .trigger .recheck | .trigger .update => false
  | _ => entry.talks

/-- The entry after `event` made `after` of its task. -/
def Entry.move (entry : Entry) (event : Event) (after : Task) : Entry :=
  { entry with
    task := after
    talks := entry.talksAfter event
    started := entry.started || after.state = .preparing }

def Project.put (project : Project) (id : Nat) (entry : Entry) : Project :=
  { project with tasks := project.tasks.set id entry }

/-- Whether the event may happen to the project `before`, and makes `after` of it. -/
def Step (before : Project) (event : ProjectEvent) (after : Project) : Prop :=
  match event with
  | .create trigger talks dependencies => ∃ task,
      create trigger = some task
      ∧ (∀ id ∈ dependencies, id < before.tasks.length)
      ∧ before.mayEnter dependencies talks none task.state
      ∧ after = { before with
          tasks := before.tasks ++ [{
            task, dependencies, talks
            createdToTalk := talks
            started := task.state = .preparing }] }
  | .task id event => ∃ entry task,
      before.tasks[id]? = some entry
      ∧ step entry.task event = some task
      ∧ before.mayEnter entry.dependencies (entry.talksAfter event) (some entry.task.state)
          task.state
      ∧ after = before.put id (entry.move event task)
  | .gateStarts id => ∃ entry,
      before.tasks[id]? = some entry
      ∧ entry.task.state = .verifying
      ∧ before.stopped = false
      ∧ after = before
  | .addDependency id on => ∃ entry,
      before.tasks[id]? = some entry
      ∧ on < before.tasks.length
      ∧ on ≠ id
      ∧ ¬ before.DependsOn on id
      ∧ after = before.put id { entry with dependencies := on :: entry.dependencies }
  | .removeDependency id on => ∃ entry,
      before.tasks[id]? = some entry
      ∧ after = before.put id
          { entry with dependencies := entry.dependencies.filter (· ≠ on) }
  | .stop => after = { before with stopped := true }
  | .resume => after = { before with stopped := false }
  | .setLimit limit => after = { before with limit }

/-- Whether the events may happen one after the other, and make `after` of the project. -/
def Steps (before : Project) : List ProjectEvent → Project → Prop
  | [], after => after = before
  | event :: events, after => ∃ between, Step before event between ∧ Steps between events after

end Nook
