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

/-- Whether a person is done with the task, as `TaskState::is_closed` in the code. -/
def State.closed : State → Bool
  | .cleaned | .dropped | .merged => true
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
  /-- How often Nook has retried the task by itself. Only a retry that gave way to the commits of a
  person does not count. Nothing else sets it back. -/
  autoRetries : Nat := 0
  /-- How often Nook may do so. It is 0 until a rule says something else. -/
  retryLimit : Nat := 0
  /-- Whether the last run is an automatic retry, also while it waits for its start. -/
  automatic : Bool := false
  /-- Whether a person is asked whether to retry the task, because the conversation that it was to
  go on with is gone. -/
  asks : Bool := false
  deriving DecidableEq, Repr

structure Project where
  tasks : List Entry
  stopped : Bool
  /-- `max_parallel` in `nook.toml`. -/
  limit : Nat
  /-- Whether the automatic retries are stopped, while everything else goes on. -/
  retriesStopped : Bool := false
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
  /-- A rule says how often Nook may retry the task `id` by itself. -/
  | setRetryLimit (id limit : Nat)
  /-- The automatic retries of the project are stopped, by a person or by Nook. -/
  | stopRetries
  /-- A person allows them again. Nothing else causes this event. -/
  | allowRetries
  /-- Cleaning removes what the task `id` has on the disk. If the task is not closed, it also
  becomes Cleaned, which is an event of its own. -/
  | remove (id : Nat)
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
  -- has ended did may still be committed, and its gates wait. So do those that a restarted daemon
  -- is to run again.
  ∧ (after = .preparing ∨ after = .running
      ∨ (after = .verifying ∧ before ≠ some .running ∧ before ≠ some .verifying) →
    project.stopped = false)
  -- What starts needs a free slot, unless it is a conversation.
  ∧ (after.active = true → before.any State.active = false →
    talks = true ∨ project.slotsTaken < project.limit)

/-- Whether the run that the task is in after the event is a conversation. A recheck and an
update have no agent, so they are none, also after a conversation. If Nook lets a task that has
ended run again by itself, there may be nobody to talk to. -/
def Entry.talksAfter (entry : Entry) : Event → Bool
  | .trigger .talk => true
  | .trigger .retry | .trigger .retryAtLimit | .trigger .resume | .trigger .resumeAtLimit =>
    entry.createdToTalk
  | .trigger .fix | .trigger .fixAtLimit | .trigger .recheck | .trigger .update
  | .trigger .autoRetry | .trigger .autoRetryAtLimit | .trigger .conditionMetAtLimit => false
  | .trigger .conditionMet => entry.talks && !entry.task.state.ended
  | _ => entry.talks

/-- Whether Nook retries a task by itself. A task that goes on when the limit of the plan is over
is none that is retried. -/
def Event.isAutoRetry : Event → Bool
  | .trigger .autoRetry | .trigger .autoRetryAtLimit => true
  | _ => false

/-- Whether the run that the task is in after the event is an automatic retry. The limit of the
plan only interrupts a run, so the one after it is what that one was. -/
def Entry.automaticAfter (entry : Entry) (event : Event) : Bool :=
  event.isAutoRetry
  || (entry.automatic
    && (!entry.task.state.ended || event = .trigger .conditionMet
      || event = .trigger .conditionMetAtLimit))

/-- Whether an automatic retry ends with this event as if it had never begun, because a person
committed before its agent started. -/
def Entry.givesWay (entry : Entry) (event : Event) : Bool :=
  entry.automatic && event = .nothingHappened

/-- The entry after `event` made `after` of its task. -/
def Entry.move (entry : Entry) (event : Event) (after : Task) : Entry :=
  { entry with
    task := after
    talks := entry.talksAfter event
    started := entry.started || after.state = .preparing
    autoRetries := entry.autoRetries + event.isAutoRetry.toNat - (entry.givesWay event).toNat
    automatic := entry.automaticAfter event
    asks := event = .trigger .conversationGone }

/-- What Nook looks at before it retries the task by itself, and once more before such a retry
starts from the queue. `after` is the state that the task gets. -/
def Project.mayRetry (project : Project) (entry : Entry) (event : Event) (after : State) : Prop :=
  (event.isAutoRetry = true →
    project.stopped = false ∧ project.retriesStopped = false ∧ entry.asks = false
    ∧ entry.autoRetries < entry.retryLimit)
  ∧ (entry.automaticAfter event = true → after = .preparing → project.retriesStopped = false)

/-- Whether cleaning may remove what the task has on the disk. The table says it: the task is
closed, or it may be cleaned and there is nothing to approve. -/
def Entry.mayBeRemoved (entry : Entry) : Bool :=
  (entry.task.state.closed
    || ((next (some entry.task.state) .clean).isSome
      && (next (some entry.task.state) .approve).isNone))
  && !entry.asks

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
      ∧ before.mayRetry entry event task.state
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
  | .setRetryLimit id limit => ∃ entry,
      before.tasks[id]? = some entry
      ∧ after = before.put id { entry with retryLimit := limit }
  | .stopRetries => after = { before with retriesStopped := true }
  | .allowRetries => after = { before with retriesStopped := false }
  | .remove id => ∃ entry,
      before.tasks[id]? = some entry
      ∧ entry.mayBeRemoved = true
      ∧ after = before

/-- Whether the events may happen one after the other, and make `after` of the project. -/
def Steps (before : Project) : List ProjectEvent → Project → Prop
  | [], after => after = before
  | event :: events, after => ∃ between, Step before event between ∧ Steps between events after

end Nook
