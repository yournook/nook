import Nook.Project

/-!
The rules that the tasks of a project keep together, whatever happens to them.
-/

namespace Nook

/-! ## What an event changes -/

theorem Project.get_put {project : Project} {id other : Nat} {entry new : Entry}
    (is : project.tasks[id]? = some entry) :
    (project.put id new).tasks[other]? = if id = other then some new else project.tasks[other]? := by
  have inside : id < project.tasks.length := (List.getElem?_eq_some_iff.mp is).1
  simp [Project.put, List.getElem?_set, inside]

/-- What a change of the dependencies or of the limit of the retries leaves as it was. -/
def Entry.sameRun (entry old : Entry) : Prop :=
  entry.autoRetries = old.autoRetries ∧ entry.automatic = old.automatic ∧ entry.asks = old.asks

/-- What the entry of a task was before an event: the same but for its dependencies and the limit
of its retries, or what the event moved, or nothing because the event created the task. -/
theorem entry_before {before after : Project} {event : ProjectEvent} {id : Nat} {entry : Entry}
    (happens : Step before event after) (is : after.tasks[id]? = some entry) :
    (∃ old, before.tasks[id]? = some old ∧ entry.task = old.task ∧ entry.talks = old.talks
      ∧ entry.started = old.started ∧ entry.sameRun old ∧ (∀ change, event ≠ .task id change)
      ∧ (entry.retryLimit = old.retryLimit ∨ event = .setRetryLimit id entry.retryLimit))
    ∨ (∃ old change task, event = .task id change ∧ before.tasks[id]? = some old
      ∧ step old.task change = some task
      ∧ before.mayEnter old.dependencies (old.talksAfter change) (some old.task.state) task.state
      ∧ before.mayRetry old change task.state
      ∧ entry = old.move change task)
    ∨ (before.tasks[id]? = none ∧ ∃ trigger, create trigger = some entry.task
      ∧ before.mayEnter entry.dependencies entry.talks none entry.task.state
      ∧ entry.started = decide (entry.task.state = .preparing)
      ∧ entry.autoRetries = 0 ∧ entry.retryLimit = 0 ∧ entry.automatic = false
      ∧ entry.asks = false) := by
  have untouched : ∀ {old : Entry}, before.tasks[id]? = some old →
      (∀ change, event ≠ .task id change) →
      ∃ was, before.tasks[id]? = some was ∧ old.task = was.task ∧ old.talks = was.talks
        ∧ old.started = was.started ∧ old.sameRun was ∧ (∀ change, event ≠ .task id change)
        ∧ (old.retryLimit = was.retryLimit ∨ event = .setRetryLimit id old.retryLimit) :=
    fun there other => ⟨_, there, rfl, rfl, rfl, ⟨rfl, rfl, rfl⟩, other, .inl rfl⟩
  cases event with
  | create trigger talks dependencies =>
    obtain ⟨task, created, _, may, rfl⟩ := happens
    simp only [List.getElem?_append] at is
    split at is
    · exact .inl (untouched is nofun)
    · rename_i outside
      have : entry = { task, dependencies, talks, createdToTalk := talks,
                       started := decide (task.state = .preparing) } := by
        cases place : id - before.tasks.length <;> simp_all
      subst this
      exact .inr (.inr ⟨by simp; omega, trigger, created, may, rfl, rfl, rfl, rfl, rfl⟩)
  | task changed change =>
    obtain ⟨old, task, there, moved, may, retry, rfl⟩ := happens
    rw [Project.get_put there] at is
    split at is
    · rename_i same
      subst same
      exact .inr (.inl ⟨old, change, task, rfl, there, moved, may, retry, by simpa using is.symm⟩)
    · rename_i differs
      exact .inl (untouched is fun _ same => differs (ProjectEvent.task.inj same).1)
  | gateStarts _ => obtain ⟨_, _, _, _, rfl⟩ := happens; exact .inl (untouched is nofun)
  | addDependency changed on =>
    obtain ⟨old, there, _, _, _, rfl⟩ := happens
    rw [Project.get_put there] at is
    split at is
    · rename_i same
      subst same
      obtain rfl := Option.some.inj is
      exact .inl ⟨old, there, rfl, rfl, rfl, ⟨rfl, rfl, rfl⟩, nofun, .inl rfl⟩
    · exact .inl (untouched is nofun)
  | removeDependency changed on =>
    obtain ⟨old, there, rfl⟩ := happens
    rw [Project.get_put there] at is
    split at is
    · rename_i same
      subst same
      obtain rfl := Option.some.inj is
      exact .inl ⟨old, there, rfl, rfl, rfl, ⟨rfl, rfl, rfl⟩, nofun, .inl rfl⟩
    · exact .inl (untouched is nofun)
  | setRetryLimit changed limit =>
    obtain ⟨old, there, rfl⟩ := happens
    rw [Project.get_put there] at is
    split at is
    · rename_i same
      subst same
      obtain rfl := Option.some.inj is
      exact .inl ⟨old, there, rfl, rfl, rfl, ⟨rfl, rfl, rfl⟩, nofun, .inr rfl⟩
    · exact .inl (untouched is nofun)
  | stop => obtain rfl := happens; exact .inl (untouched is nofun)
  | resume => obtain rfl := happens; exact .inl (untouched is nofun)
  | setLimit _ => obtain rfl := happens; exact .inl (untouched is nofun)
  | stopRetries => obtain rfl := happens; exact .inl (untouched is nofun)
  | allowRetries => obtain rfl := happens; exact .inl (untouched is nofun)
  | remove _ => obtain ⟨_, _, _, rfl⟩ := happens; exact .inl (untouched is nofun)

/-! ## Rule 1: a task starts after its dependencies -/

/-- A run of an agent, the first as well as a retry or a fix, is prepared only if every task that
its task depends on is Passed or Merged. -/
theorem prepares_only_after_dependencies {before after : Project} {event : ProjectEvent}
    {id : Nat} {entry : Entry} (happens : Step before event after)
    (is : after.tasks[id]? = some entry) (prepares : entry.task.state = .preparing)
    (new : ∀ old, before.tasks[id]? = some old → old.task.state ≠ .preparing) :
    before.met entry.dependencies = true := by
  rcases entry_before happens is with
    ⟨old, there, same, _⟩ | ⟨old, change, task, _, _, _, may, _, rfl⟩ | ⟨_, _, _, may, _⟩
  · exact absurd (same ▸ prepares) (new old there)
  · exact may.1 (.inl prepares)
  · exact may.1 (.inl prepares)

/-- Whether a task in this state has been worked on, and not only waited. A Cleaned or Dropped
task may have waited until then. -/
def State.hasRun : State → Bool
  | .waiting | .queued | .cleaned | .dropped => false
  | _ => true

/-- The same for the task, which can also go back to where its run began. -/
def Task.hasRun (task : Task) : Bool := task.state.hasRun || task.began.any State.hasRun

theorem hasRun_step {task after : Task} {event : Event} (happens : step task event = some after)
    (ran : after.hasRun = true) : task.hasRun = true ∨ after.state = .preparing := by
  obtain ⟨state, began⟩ := task
  cases event with
  | nothingHappened =>
    cases state <;> cases began <;>
      simp_all [step, Task.move, Task.hasRun, State.hasRun, State.beforeGates] <;>
      grind [State.hasRun]
  | trigger trigger =>
    cases state <;> cases trigger <;>
      simp_all [step, next, Task.move, Task.resume, Task.hasRun, State.hasRun, State.ended] <;>
      grind [State.hasRun, State.ended]

theorem hasRun_started_step {before after : Project} {event : ProjectEvent}
    (happens : Step before event after)
    (holds : ∀ {id : Nat} {entry : Entry}, before.tasks[id]? = some entry →
      entry.task.hasRun = true → entry.started = true)
    {id : Nat} {entry : Entry} (is : after.tasks[id]? = some entry)
    (ran : entry.task.hasRun = true) : entry.started = true := by
  rcases entry_before happens is with
    ⟨old, there, same, _, started, _⟩ | ⟨old, change, task, _, there, moved, _, _, rfl⟩
      | ⟨_, trigger, created, _, started, _⟩
  · exact started ▸ holds there (same ▸ ran)
  · rcases hasRun_step moved ran with ran | prepares
    · simp [Entry.move, holds there ran]
    · simp [Entry.move, prepares]
  · rw [started]
    cases trigger <;> simp_all [create, next] <;> grind [State.hasRun, Task.hasRun]

/-- No task gets around the preparation: one in which something runs, or that has a result, was
Preparing before. So a conversation or a recheck is never the first start of a task. -/
theorem no_run_without_preparation {limit : Nat} {events : List ProjectEvent} {project : Project}
    (happen : Steps (.empty limit) events project) {id : Nat} {entry : Entry}
    (is : project.tasks[id]? = some entry) (ran : entry.task.state.hasRun = true) :
    entry.started = true := by
  suffices ∀ {start : Project}, Steps start events project →
      (∀ {id : Nat} {entry : Entry}, start.tasks[id]? = some entry →
        entry.task.hasRun = true → entry.started = true) → entry.started = true from
    this happen (by simp [Project.empty])
  clear happen
  intro start happen holds
  induction events generalizing start with
  | nil => obtain rfl := happen; exact holds is (by simp [Task.hasRun, ran])
  | cons event events rest =>
    obtain ⟨between, first, others⟩ := happen
    exact rest others (hasRun_started_step first holds)

/-- The rule does not hold because nothing ever starts: with one slot, a task that waits for
another starts once that one is Passed. -/
theorem waiting_task_starts : ∃ project, Steps (.empty 1)
    [.create .run false [], .create .runWaiting false [0],
      .task 0 (.trigger .preparationSucceeded), .task 0 (.trigger .agentSucceeded), .gateStarts 0,
      .task 0 (.trigger .checksPassed), .task 1 (.trigger .dependenciesMet),
      .task 1 (.trigger .slotFreed)] project
    ∧ (project.tasks[1]?).map (·.task.state) = some .preparing := by
  refine ⟨_, ⟨_, ⟨_, rfl, by simp, ?_, rfl⟩, _, ⟨_, rfl, by decide, ?_, rfl⟩,
    _, ⟨_, _, rfl, rfl, ?_, idle, rfl⟩, _, ⟨_, _, rfl, rfl, ?_, idle, rfl⟩,
    _, ⟨_, rfl, rfl, rfl, rfl⟩,
    _, ⟨_, _, rfl, rfl, ?_, idle, rfl⟩, _, ⟨_, _, rfl, rfl, ?_, idle, rfl⟩,
    _, ⟨_, _, rfl, rfl, ?_, idle, rfl⟩,
    rfl⟩, rfl⟩ <;> exact ⟨by decide, by decide, by decide⟩
where
  idle {project : Project} {entry : Entry} {event : Event} {after : State}
      (none : entry.automaticAfter event = false := by rfl) :
      project.mayRetry entry event after := by
    simp only [Entry.automaticAfter, Bool.or_eq_false_iff] at none
    simp [Project.mayRetry, Entry.automaticAfter, none]

/-! ## Rule 2: a failure stays with the tasks that depend on it -/

/-- Whether only a slot is missing for the task to start, once it is in the queue. -/
def Project.ready (project : Project) (id : Nat) : Bool :=
  !project.stopped && (project.tasks[id]?).any fun entry =>
    project.met entry.dependencies && !(entry.automatic && project.retriesStopped)

/-- Whether the task may start now from the queue. -/
def Project.mayStart (project : Project) (id : Nat) : Prop :=
  ∃ after, Step project (.task id (.trigger .slotFreed)) after

theorem met_same {project other : Project} {dependencies : List Nat}
    (same : ∀ id ∈ dependencies, other.tasks[id]? = project.tasks[id]?) :
    other.met dependencies = project.met dependencies := by
  induction dependencies with
  | nil => rfl
  | cons id rest hold =>
    simp only [Project.met, List.all_cons] at hold ⊢
    rw [same id List.mem_cons_self, hold fun id among => same id (List.mem_cons_of_mem _ among)]

/-- Whatever happens to a task and to those that depend on it: another task stays as it is, and
what it waits for does too. -/
theorem others_do_not_notice {before after : Project} {events : List ProjectEvent} {id other : Nat}
    (happen : Steps before events after)
    (about : ∀ event ∈ events, ∃ changed change, event = .task changed change
      ∧ (changed = id ∨ before.DependsOn changed id))
    (differs : other ≠ id) (independent : ¬ before.DependsOn other id) :
    after.tasks[other]? = before.tasks[other]? ∧ after.ready other = before.ready other := by
  suffices ∀ {now : Project}, Steps now events after →
      now.stopped = before.stopped ∧ now.retriesStopped = before.retriesStopped →
      (∀ task, task ≠ id → ¬ before.DependsOn task id → now.tasks[task]? = before.tasks[task]?) →
      (after.stopped = before.stopped ∧ after.retriesStopped = before.retriesStopped)
      ∧ ∀ task, task ≠ id → ¬ before.DependsOn task id →
        after.tasks[task]? = before.tasks[task]? by
    obtain ⟨⟨stopped, retries⟩, same⟩ := this happen ⟨rfl, rfl⟩ fun _ _ _ => rfl
    refine ⟨same other differs independent, ?_⟩
    simp only [Project.ready, stopped, retries, same other differs independent]
    cases is : before.tasks[other]? with
    | none => rfl
    | some entry =>
      simp only [Option.any_some]
      rw [met_same fun on among => same on
        (fun equal => independent (.direct is (equal ▸ among)))
        (fun rest => independent (.through is among rest))]
  clear happen
  intro now happen stopped same
  induction events generalizing now with
  | nil => obtain rfl := happen; exact ⟨stopped, same⟩
  | cons event events rest =>
    obtain ⟨between, first, others⟩ := happen
    obtain ⟨changed, change, rfl, cone⟩ := about event List.mem_cons_self
    obtain ⟨old, task, there, _, _, _, rfl⟩ := first
    refine rest (fun event among => about event (List.mem_cons_of_mem _ among)) others stopped ?_
    intro task differs independent
    rw [Project.get_put there, ite_eq_right, same task differs independent]
    rintro rfl
    exact cone.elim differs independent

theorem slotsTaken_put {project : Project} {id : Nat} {entry new : Entry}
    (is : project.tasks[id]? = some entry) :
    (project.put id new).slotsTaken + entry.takesSlot.toNat
      = project.slotsTaken + new.takesSlot.toNat := by
  obtain ⟨inside, there⟩ := List.getElem?_eq_some_iff.mp is
  have counted : entry.takesSlot = true → 0 < project.tasks.countP Entry.takesSlot := fun takes =>
    List.countP_pos_iff.mpr ⟨entry, there ▸ List.getElem_mem inside, takes⟩
  simp only [Project.slotsTaken, Project.put, List.countP_set inside, there]
  cases old : entry.takesSlot <;> cases now : new.takesSlot <;> simp_all <;> omega

/-- When a task fails or ends with an error, another task that does not depend on it and could
start before can still start. It may even start sooner, because a slot becomes free. -/
theorem failure_takes_no_start_away {before after : Project} {id other : Nat} {event : Event}
    {failed : Entry} (happens : Step before (.task id event) after)
    (is : after.tasks[id]? = some failed)
    (fails : failed.task.state = .failed ∨ failed.task.state = .error)
    (differs : other ≠ id) (independent : ¬ before.DependsOn other id)
    (could : before.mayStart other) : after.mayStart other := by
  obtain ⟨_, waiting, started, there, moves, may, retry, rfl⟩ := could
  have same := others_do_not_notice (events := [.task id event]) (after := after)
    ⟨after, happens, rfl⟩ (by simp) differs independent
  obtain ⟨old, task, was, _, _, _, rfl⟩ := happens
  rw [Project.get_put was, ite_eq_left rfl] at is
  obtain rfl := Option.some.inj is
  have slots := slotsTaken_put (new := old.move event task) was
  have free : (old.move event task).takesSlot = false := by
    rcases fails with state | state <;> simp [Entry.takesSlot, state, State.active]
  rw [free] at slots
  have still := same.1.trans there
  refine ⟨_, waiting, started, still, moves, ⟨fun starts => ?_, may.2.1, fun active idle => ?_⟩,
    retry, rfl⟩
  · rw [← may.1 starts]
    exact met_same fun on among => by
      rw [Project.get_put was, ite_eq_right]
      rintro rfl
      exact independent (.direct there among)
  · refine (may.2.2 active idle).imp_right fun slot => ?_
    simp only [Bool.toNat_false, Nat.add_zero] at slots
    show (before.put id (old.move event task)).slotsTaken < before.limit
    omega

/-! ## Rule 3: dependencies form no circle -/

/-- No task depends on itself, directly or through others. -/
def Project.acyclic (project : Project) : Prop := ∀ id, ¬ project.DependsOn id id

/-- Every dependency is a task of the project. -/
def Project.closed (project : Project) : Prop :=
  ∀ {id on : Nat} {entry : Entry}, project.tasks[id]? = some entry → on ∈ entry.dependencies →
    on < project.tasks.length

theorem Project.DependsOn.trans {project : Project} {id on last : Nat}
    (first : project.DependsOn id on) (rest : project.DependsOn on last) :
    project.DependsOn id last := by
  induction first with
  | direct is among => exact .through is among rest
  | through is among _ hold => exact .through is among (hold rest)

/-- If every dependency was there before, so was every path. -/
theorem Project.DependsOn.mono {project other : Project}
    (fewer : ∀ {id on : Nat} {entry : Entry}, other.tasks[id]? = some entry →
      on ∈ entry.dependencies → ∃ old, project.tasks[id]? = some old ∧ on ∈ old.dependencies)
    {id on : Nat} (depends : other.DependsOn id on) : project.DependsOn id on := by
  induction depends with
  | direct is among => obtain ⟨_, is, among⟩ := fewer is among; exact .direct is among
  | through is among _ hold =>
    obtain ⟨_, is, among⟩ := fewer is among
    exact .through is among hold

theorem Project.acyclic.same_tasks {project other : Project} (acyclic : project.acyclic)
    (same : other.tasks = project.tasks) : other.acyclic := fun id circle =>
  acyclic id (.mono (fun is among => ⟨_, same ▸ is, among⟩) circle)

theorem acyclic_step {before after : Project} {event : ProjectEvent}
    (happens : Step before event after) (closed : before.closed) (acyclic : before.acyclic) :
    after.closed ∧ after.acyclic := by
  have same_dependencies : ∀ {changed : Nat} {old new : Entry},
      before.tasks[changed]? = some old → new.dependencies = old.dependencies →
      (before.put changed new).closed ∧ (before.put changed new).acyclic := by
    intro changed old new there same
    have fewer : ∀ {id on : Nat} {entry : Entry},
        (before.put changed new).tasks[id]? = some entry → on ∈ entry.dependencies →
        ∃ was, before.tasks[id]? = some was ∧ on ∈ was.dependencies := by
      intro id on entry is among
      rw [Project.get_put there] at is
      split at is
      · rename_i equal
        subst equal
        obtain rfl := Option.some.inj is
        exact ⟨old, there, same ▸ among⟩
      · exact ⟨entry, is, among⟩
    refine ⟨fun is among => ?_, fun id circle => acyclic id (.mono fewer circle)⟩
    obtain ⟨_, is, among⟩ := fewer is among
    simpa [Project.put] using closed is among
  cases event with
  | create trigger talks dependencies =>
    obtain ⟨task, _, known, _, rfl⟩ := happens
    have split : ∀ {id on : Nat} {entry : Entry},
        (before.tasks ++ [{ task, dependencies, talks, createdToTalk := talks,
                            started := decide (task.state = .preparing) }])[id]?
          = some entry → on ∈ entry.dependencies →
        on < before.tasks.length
        ∧ (id < before.tasks.length → before.tasks[id]? = some entry) := by
      intro id on entry is among
      rw [List.getElem?_append] at is
      split at is
      · exact ⟨closed is among, fun _ => is⟩
      · refine ⟨?_, fun inside => absurd inside ‹_›⟩
        cases place : id - before.tasks.length <;> simp_all
        exact known _ (by simpa [← is] using among)
    refine ⟨fun is among => ?_, fun id circle => ?_⟩
    · have := (split is among).1
      simp only [List.length_append, List.length_singleton]
      omega
    · -- Nothing depends on the new task, so a path stays among the others once it left it.
      have old : ∀ {id last : Nat}, Project.DependsOn { before with
          tasks := before.tasks ++
            [{ task, dependencies, talks, createdToTalk := talks,
               started := decide (task.state = .preparing) }] } id last →
          last < before.tasks.length ∧ (id < before.tasks.length → before.DependsOn id last) := by
        intro id last depends
        induction depends with
        | direct is among =>
          exact ⟨(split is among).1, fun inside => .direct ((split is among).2 inside) among⟩
        | through is among _ hold =>
          exact ⟨hold.1, fun inside =>
            .through ((split is among).2 inside) among (hold.2 (split is among).1)⟩
      exact acyclic id ((old circle).2 (old circle).1)
  | task changed change =>
    obtain ⟨old, task, there, _, _, _, rfl⟩ := happens
    exact same_dependencies there rfl
  | gateStarts _ => obtain ⟨_, _, _, _, rfl⟩ := happens; exact ⟨closed, acyclic⟩
  | addDependency changed added =>
    obtain ⟨old, there, inside, differs, free, rfl⟩ := happens
    have edges : ∀ {id on : Nat} {entry : Entry},
        (before.put changed { old with dependencies := added :: old.dependencies }).tasks[id]?
          = some entry → on ∈ entry.dependencies →
        (id = changed ∧ on = added)
        ∨ ∃ was, before.tasks[id]? = some was ∧ on ∈ was.dependencies := by
      intro id on entry is among
      rw [Project.get_put there] at is
      split at is
      · rename_i same
        subst same
        obtain rfl := Option.some.inj is
        rcases List.mem_cons.mp among with new | among
        · exact .inl ⟨rfl, new⟩
        · exact .inr ⟨old, there, among⟩
      · exact .inr ⟨entry, is, among⟩
    refine ⟨fun is among => ?_, fun id circle => ?_⟩
    · simp only [Project.put, List.length_set]
      rcases edges is among with ⟨_, rfl⟩ | ⟨_, is, among⟩
      · exact inside
      · exact closed is among
    · -- A path that is new goes over the new dependency.
      have paths : ∀ {id last : Nat},
          (before.put changed { old with dependencies := added :: old.dependencies }).DependsOn
            id last →
          before.DependsOn id last
          ∨ ((id = changed ∨ before.DependsOn id changed)
            ∧ (last = added ∨ before.DependsOn added last)) := by
        intro id last depends
        induction depends with
        | direct is among =>
          rcases edges is among with ⟨rfl, rfl⟩ | ⟨_, is, among⟩
          · exact .inr ⟨.inl rfl, .inl rfl⟩
          · exact .inl (.direct is among)
        | through is among _ hold =>
          rcases edges is among with ⟨rfl, rfl⟩ | ⟨_, was, among⟩
          · rcases hold with rest | ⟨_, rest⟩
            · exact .inr ⟨.inl rfl, .inr rest⟩
            · exact .inr ⟨.inl rfl, rest⟩
          · rcases hold with rest | ⟨to, rest⟩
            · exact .inl (.through was among rest)
            · refine .inr ⟨.inr ?_, rest⟩
              rcases to with same | to
              · exact .direct was (same ▸ among)
              · exact .through was among to
      rcases paths circle with circle | ⟨rfl | to, same | rest⟩
      · exact acyclic id circle
      · exact differs same.symm
      · exact free rest
      · exact free (same ▸ to)
      · exact free (rest.trans to)
  | removeDependency changed removed =>
    obtain ⟨old, there, rfl⟩ := happens
    have fewer : ∀ {id on : Nat} {entry : Entry},
        (before.put changed { old with
          dependencies := old.dependencies.filter (· ≠ removed) }).tasks[id]? = some entry →
        on ∈ entry.dependencies →
        ∃ was, before.tasks[id]? = some was ∧ on ∈ was.dependencies := by
      intro id on entry is among
      rw [Project.get_put there] at is
      split at is
      · rename_i same
        subst same
        obtain rfl := Option.some.inj is
        exact ⟨old, there, (List.mem_filter.mp among).1⟩
      · exact ⟨entry, is, among⟩
    refine ⟨fun is among => ?_, fun id circle => acyclic id (.mono fewer circle)⟩
    obtain ⟨_, is, among⟩ := fewer is among
    simpa [Project.put] using closed is among
  | stop => obtain rfl := happens; exact ⟨closed, acyclic.same_tasks rfl⟩
  | resume => obtain rfl := happens; exact ⟨closed, acyclic.same_tasks rfl⟩
  | setLimit _ => obtain rfl := happens; exact ⟨closed, acyclic.same_tasks rfl⟩
  | setRetryLimit _ _ => obtain ⟨_, there, rfl⟩ := happens; exact same_dependencies there rfl
  | stopRetries => obtain rfl := happens; exact ⟨closed, acyclic.same_tasks rfl⟩
  | allowRetries => obtain rfl := happens; exact ⟨closed, acyclic.same_tasks rfl⟩
  | remove _ => obtain ⟨_, _, _, rfl⟩ := happens; exact ⟨closed, acyclic⟩

/-- Whatever is added or removed, no task ever depends on itself. -/
theorem no_circle {limit : Nat} {events : List ProjectEvent} {project : Project}
    (happen : Steps (.empty limit) events project) : project.acyclic := by
  suffices ∀ {start : Project}, Steps start events project → start.closed → start.acyclic →
      project.acyclic by
    refine this happen (by simp [Project.closed, Project.empty]) fun id circle => ?_
    cases circle <;> simp_all [Project.empty]
  clear happen
  intro start happen closed acyclic
  induction events generalizing start with
  | nil => obtain rfl := happen; exact acyclic
  | cons event events rest =>
    obtain ⟨between, first, others⟩ := happen
    obtain ⟨closed, acyclic⟩ := acyclic_step first closed acyclic
    exact rest others closed acyclic

/-! ## Rule 4: nothing starts in a stopped project -/

/-- Whether an agent starts in the task `id`: it is Running, and was not before. -/
def agentStarts (before after : Project) (id : Nat) : Prop :=
  (after.tasks[id]?).any (·.task.state = .running)
  ∧ ¬ (before.tasks[id]?).any (·.task.state = .running)

theorem stopped_step {before after : Project} {event : ProjectEvent}
    (happens : Step before event after) (stopped : before.stopped = true)
    (other : event ≠ .resume) :
    after.stopped = true ∧ (∀ id, event ≠ .gateStarts id) ∧ ∀ id, ¬ agentStarts before after id := by
  refine ⟨?_, ?_, ?_⟩
  · cases event with
    | create _ _ _ => obtain ⟨_, _, _, _, rfl⟩ := happens; exact stopped
    | task _ _ => obtain ⟨_, _, _, _, _, _, rfl⟩ := happens; exact stopped
    | gateStarts _ => obtain ⟨_, _, _, _, rfl⟩ := happens; exact stopped
    | addDependency _ _ => obtain ⟨_, _, _, _, _, rfl⟩ := happens; exact stopped
    | removeDependency _ _ => obtain ⟨_, _, rfl⟩ := happens; exact stopped
    | stop => obtain rfl := happens; rfl
    | resume => exact absurd rfl other
    | setLimit _ => obtain rfl := happens; exact stopped
    | setRetryLimit _ _ => obtain ⟨_, _, rfl⟩ := happens; exact stopped
    | stopRetries => obtain rfl := happens; exact stopped
    | allowRetries => obtain rfl := happens; exact stopped
    | remove _ => obtain ⟨_, _, _, rfl⟩ := happens; exact stopped
  · rintro id rfl
    obtain ⟨_, _, _, runs, _⟩ := happens
    simp [stopped] at runs
  · rintro id ⟨runs, new⟩
    cases is : after.tasks[id]? with
    | none => simp [is] at runs
    | some entry =>
      simp only [is, Option.any_some, decide_eq_true_eq] at runs
      rcases entry_before happens is with
        ⟨old, there, same, _⟩ | ⟨old, change, task, _, _, _, may, _, rfl⟩ | ⟨_, _, _, may, _⟩
      · simp [there, ← same, runs] at new
      · simp [may.2.1 (.inr (.inl runs))] at stopped
      · simp [may.2.1 (.inr (.inl runs))] at stopped

/-- Once a project is stopped, and as long as no person starts it again, it stays stopped, and no
event starts a gate or an agent, also not that of a conversation. -/
theorem nothing_starts_while_stopped {before after : Project} {events : List ProjectEvent}
    (happen : Steps before events after) (stopped : before.stopped = true)
    (nobody : .resume ∉ events) :
    after.stopped = true ∧ ∀ earlier event later, events = earlier ++ event :: later →
      (∀ id, event ≠ .gateStarts id)
      ∧ ∃ one two, Steps before earlier one ∧ Step one event two ∧ Steps two later after
        ∧ ∀ id, ¬ agentStarts one two id := by
  induction events generalizing before with
  | nil => obtain rfl := happen; exact ⟨stopped, by simp⟩
  | cons event events rest =>
    obtain ⟨between, first, others⟩ := happen
    simp only [List.mem_cons, not_or] at nobody
    obtain ⟨still, noGate, noAgent⟩ := stopped_step first stopped (Ne.symm nobody.1)
    obtain ⟨last, hold⟩ := rest others still nobody.2
    refine ⟨last, fun earlier found later split => ?_⟩
    cases earlier with
    | nil =>
      obtain ⟨rfl, rfl⟩ := List.cons.inj split
      exact ⟨noGate, before, between, rfl, first, others, noAgent⟩
    | cons head earlier =>
      obtain ⟨rfl, rfl⟩ := List.cons.inj split
      obtain ⟨noGate, one, two, lead, now, trail, noAgent⟩ := hold earlier found later rfl
      exact ⟨noGate, one, two, ⟨between, first, lead⟩, now, trail, noAgent⟩

/-! ## Rule 5: the slots -/

/-- A run stays a conversation, or stays none, until it ends. -/
theorem talks_stays {entry : Entry} {event : Event} {after : Task}
    (happens : step entry.task event = some after) (active : entry.task.state.active = true) :
    entry.talksAfter event = entry.talks := by
  obtain ⟨⟨state, began⟩, _, _, _, _, _, _, _, _⟩ := entry
  cases event with
  | nothingHappened => rfl
  | trigger trigger =>
    cases state <;> cases trigger <;> simp_all [step, next, State.active, Entry.talksAfter]

/-- No event takes a slot that is not free. -/
theorem slot_is_free {before after : Project} {event : ProjectEvent}
    (happens : Step before event after) :
    after.slotsTaken ≤ before.slotsTaken
    ∨ (after.slotsTaken ≤ before.limit ∧ after.limit = before.limit) := by
  cases event with
  | create trigger talks dependencies =>
    obtain ⟨task, _, _, may, rfl⟩ := happens
    simp only [Project.slotsTaken, List.countP_append, List.countP_singleton]
    split
    · rename_i takes
      simp only [Entry.takesSlot, Bool.and_eq_true, Bool.not_eq_true'] at takes
      have := may.2.2 takes.1 rfl
      simp only [takes.2, Bool.false_eq_true, false_or, Project.slotsTaken] at this
      exact .inr ⟨this, trivial⟩
    · exact .inl (Nat.le_refl _)
  | task id change =>
    obtain ⟨old, task, there, moved, may, _, rfl⟩ := happens
    have slots := slotsTaken_put (new := old.move change task) there
    cases now : (old.move change task).takesSlot with
    | false => simp only [now, Bool.toNat_false] at slots; exact .inl (by omega)
    | true =>
      simp only [Entry.takesSlot, Entry.move, Bool.and_eq_true, Bool.not_eq_true'] at now
      cases active : old.task.state.active with
      | true =>
        have takes : old.takesSlot = true := by
          simp [Entry.takesSlot, active, ← talks_stays moved active, now.2]
        rw [takes] at slots
        have := Bool.toNat_le (old.move change task).takesSlot
        simp only [Bool.toNat_true] at slots
        exact .inl (by omega)
      | false =>
        have := may.2.2 now.1 (by simpa using active)
        simp only [now.2, Bool.false_eq_true, false_or] at this
        have := Bool.toNat_le (old.move change task).takesSlot
        exact .inr ⟨by omega, rfl⟩
  | gateStarts _ => obtain ⟨_, _, _, _, rfl⟩ := happens; exact .inl (Nat.le_refl _)
  | addDependency id on =>
    obtain ⟨old, there, _, _, _, rfl⟩ := happens
    have slots := slotsTaken_put
      (new := { old with dependencies := on :: old.dependencies }) there
    simp only [Entry.takesSlot] at slots
    exact .inl (by omega)
  | removeDependency id on =>
    obtain ⟨old, there, rfl⟩ := happens
    have slots := slotsTaken_put
      (new := { old with dependencies := old.dependencies.filter (· ≠ on) }) there
    simp only [Entry.takesSlot] at slots
    exact .inl (by omega)
  | stop => obtain rfl := happens; exact .inl (Nat.le_refl _)
  | resume => obtain rfl := happens; exact .inl (Nat.le_refl _)
  | setLimit _ => obtain rfl := happens; exact .inl (Nat.le_refl _)
  | setRetryLimit id limit =>
    obtain ⟨old, there, rfl⟩ := happens
    have slots := slotsTaken_put (new := { old with retryLimit := limit }) there
    simp only [Entry.takesSlot] at slots
    exact .inl (by omega)
  | stopRetries => obtain rfl := happens; exact .inl (Nat.le_refl _)
  | allowRetries => obtain rfl := happens; exact .inl (Nat.le_refl _)
  | remove _ => obtain ⟨_, _, _, rfl⟩ := happens; exact .inl (Nat.le_refl _)

/-- At most as many tasks that are no conversation are active as `max_parallel` ever allowed. If
nobody lowers it, that is `max_parallel` now. Lowering it stops no task that runs. -/
theorem at_most_limit_active {limit most : Nat} {events : List ProjectEvent} {project : Project}
    (happen : Steps (.empty limit) events project) (first : limit ≤ most)
    (changed : ∀ limit, .setLimit limit ∈ events → limit ≤ most) : project.slotsTaken ≤ most := by
  suffices ∀ {start : Project}, Steps start events project → start.limit ≤ most →
      start.slotsTaken ≤ most → project.slotsTaken ≤ most from
    this happen first (by simp [Project.empty, Project.slotsTaken])
  clear happen first
  intro start happen allowed within
  induction events generalizing start with
  | nil => obtain rfl := happen; exact within
  | cons event events rest =>
    obtain ⟨between, first, others⟩ := happen
    refine rest (fun limit among => changed limit (List.mem_cons_of_mem _ among)) others ?_ ?_
    · cases event with
      | create _ _ _ => obtain ⟨_, _, _, _, rfl⟩ := first; exact allowed
      | task _ _ => obtain ⟨_, _, _, _, _, _, rfl⟩ := first; exact allowed
      | gateStarts _ => obtain ⟨_, _, _, _, rfl⟩ := first; exact allowed
      | addDependency _ _ => obtain ⟨_, _, _, _, _, rfl⟩ := first; exact allowed
      | removeDependency _ _ => obtain ⟨_, _, rfl⟩ := first; exact allowed
      | stop => obtain rfl := first; exact allowed
      | resume => obtain rfl := first; exact allowed
      | setLimit limit => obtain rfl := first; exact changed limit List.mem_cons_self
      | setRetryLimit _ _ => obtain ⟨_, _, rfl⟩ := first; exact allowed
      | stopRetries => obtain rfl := first; exact allowed
      | allowRetries => obtain rfl := first; exact allowed
      | remove _ => obtain ⟨_, _, _, rfl⟩ := first; exact allowed
    · rcases slot_is_free first with fewer | ⟨free, _⟩ <;> omega

/-- However many tasks are active, a conversation about a task that has ended may start, unless
the project is stopped. -/
theorem conversation_needs_no_slot {project : Project} {id : Nat} {entry : Entry}
    (is : project.tasks[id]? = some entry)
    (ended : entry.task.state = .needsReview ∨ entry.task.state = .passed
      ∨ entry.task.state = .failed ∨ entry.task.state = .error)
    (goes : project.stopped = false) :
    ∃ after, Step project (.task id (.trigger .talk)) after := by
  have moves : step entry.task (.trigger .talk) = some (entry.task.move .running) := by
    rcases ended with state | state | state | state <;> simp [step, next, state]
  refine ⟨_, entry, _, is, moves, ⟨?_, fun _ => goes, fun _ _ => .inl rfl⟩, ⟨nofun, ?_⟩, rfl⟩ <;>
    simp [Task.move]

/-- The same for a new conversation, once the tasks that it depends on are done. -/
theorem new_conversation_needs_no_slot {project : Project} {dependencies : List Nat}
    (known : ∀ id ∈ dependencies, id < project.tasks.length)
    (met : project.met dependencies = true) (goes : project.stopped = false) :
    ∃ after, Step project (.create .run true dependencies) after :=
  ⟨_, _, rfl, known, ⟨fun _ => met, fun _ => goes, fun _ _ => .inl rfl⟩, rfl⟩

end Nook
