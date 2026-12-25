import Nook.ProjectRules

/-!
Which task of a project starts next, as `queue.rs` in the code: of those that wait for nothing
but a slot, the one with the highest priority, and of these the one that was added first. A task
takes over the highest priority among those that wait for it. A task that may change the same files
as one that runs waits for more than a slot, so another one can be the next.

`Step` does not know this order. It lets any task start that may, so the rules of a project hold
for every order, and this one only says which task it is.
-/

namespace Nook

inductive Priority where
  | low | normal | urgent
  deriving DecidableEq, Repr

def Priority.rank : Priority → Nat
  | .low => 0
  | .normal => 1
  | .urgent => 2

/-- What is known about each task besides its state: the priority that the user gave it, when its
run was asked for, and with which others it shares files. -/
structure Wishes where
  priority : Nat → Priority
  added : Nat → Nat
  /-- Whether the scopes of two tasks can match the same file. A task without a scope overlaps
  with none. -/
  overlaps : Nat → Nat → Prop

/-- `project.WaitsFor a b` says that the task `a` waits for `b`, directly or through others that
wait too. -/
inductive Project.WaitsFor (project : Project) : Nat → Nat → Prop where
  | direct {id on : Nat} {entry : Entry} (is : project.tasks[id]? = some entry)
      (waits : entry.task.state = .waiting) (among : on ∈ entry.dependencies) :
      project.WaitsFor id on
  | through {id on last : Nat} {entry : Entry} (is : project.tasks[id]? = some entry)
      (waits : entry.task.state = .waiting) (among : on ∈ entry.dependencies)
      (rest : project.WaitsFor on last) : project.WaitsFor id last

/-- Whether the priority of `other` counts for the task `id`: it is the task itself, or it waits
for it. -/
def Project.Counts (project : Project) (id other : Nat) : Prop :=
  other = id ∨ project.WaitsFor other id

/-- Whether `priority` is the one that decides when the task starts: the highest that counts. -/
def Project.Effective (project : Project) (wishes : Wishes) (id : Nat) (priority : Priority) :
    Prop :=
  (∃ other, project.Counts id other ∧ wishes.priority other = priority)
  ∧ ∀ other, project.Counts id other → (wishes.priority other).rank ≤ priority.rank

/-- Whether no task runs that may change the same files as the task `id`. -/
def Project.FilesAreFree (project : Project) (wishes : Wishes) (id : Nat) : Prop :=
  ∀ other running, project.tasks[other]? = some running → running.task.state.active = true →
    ¬ wishes.overlaps id other

/-- Whether the task waits for nothing but a slot. A conversation does not wait for files, and an
automatic retry waits while those of the project are stopped. -/
def Project.WaitsForSlot (project : Project) (wishes : Wishes) (id : Nat) : Prop := ∃ entry,
  project.tasks[id]? = some entry ∧ entry.task.state = .queued
  ∧ project.met entry.dependencies = true
  ∧ (entry.automatic = true → project.retriesStopped = false)
  ∧ (entry.talks = true ∨ project.FilesAreFree wishes id)

/-- Whether the task `id` starts before `other` if both wait for nothing but a slot. -/
def Project.GoesBefore (project : Project) (wishes : Wishes) (id other : Nat) : Prop :=
  ∀ own its, project.Effective wishes id own → project.Effective wishes other its →
    its.rank < own.rank ∨ (its = own ∧ wishes.added id < wishes.added other)

/-- Whether the task is the one that starts when a slot is free. -/
def Project.Next (project : Project) (wishes : Wishes) (id : Nat) : Prop :=
  project.WaitsForSlot wishes id
  ∧ ∀ other, project.WaitsForSlot wishes other → other ≠ id → project.GoesBefore wishes id other

/-! ## The priority that a task takes over -/

theorem Priority.eq_of_rank {one other : Priority} (same : one.rank = other.rank) :
    one = other := by
  cases one <;> cases other <;> simp_all [Priority.rank]

theorem effective_exists (project : Project) (wishes : Wishes) (id : Nat) :
    ∃ priority, project.Effective wishes id priority := by
  by_cases urgent : ∃ other, project.Counts id other ∧ wishes.priority other = .urgent
  · exact ⟨.urgent, urgent, fun other _ => by cases wishes.priority other <;> decide⟩
  by_cases normal : ∃ other, project.Counts id other ∧ wishes.priority other = .normal
  · refine ⟨.normal, normal, fun other counts => ?_⟩
    cases is : wishes.priority other with
    | urgent => exact absurd ⟨other, counts, is⟩ urgent
    | normal => decide
    | low => decide
  · have low : ∀ other, project.Counts id other → wishes.priority other = .low := by
      intro other counts
      cases is : wishes.priority other with
      | urgent => exact absurd ⟨other, counts, is⟩ urgent
      | normal => exact absurd ⟨other, counts, is⟩ normal
      | low => rfl
    exact ⟨.low, ⟨id, .inl rfl, low id (.inl rfl)⟩, fun other counts => by
      rw [low other counts]; exact Nat.le_refl _⟩

theorem effective_unique {project : Project} {wishes : Wishes} {id : Nat} {one other : Priority}
    (first : project.Effective wishes id one) (second : project.Effective wishes id other) :
    one = other := by
  obtain ⟨⟨a, countsA, isA⟩, highestA⟩ := first
  obtain ⟨⟨b, countsB, isB⟩, highestB⟩ := second
  have up := highestB a countsA
  have down := highestA b countsB
  rw [isA] at up
  rw [isB] at down
  exact Priority.eq_of_rank (Nat.le_antisymm up down)

/-- An urgent task makes the ones urgent that it waits for, also through another task. -/
theorem taken_over_through_two {project : Project} {wishes : Wishes} {first second last : Nat}
    {middle waiter : Entry}
    (isMiddle : project.tasks[second]? = some middle) (middleWaits : middle.task.state = .waiting)
    (needsFirst : first ∈ middle.dependencies)
    (isWaiter : project.tasks[last]? = some waiter) (waiterWaits : waiter.task.state = .waiting)
    (needsSecond : second ∈ waiter.dependencies) (urgent : wishes.priority last = .urgent) :
    project.Effective wishes first .urgent ∧ project.Effective wishes second .urgent := by
  have highest : ∀ other, (wishes.priority other).rank ≤ Priority.urgent.rank := fun other => by
    cases wishes.priority other <;> decide
  have waits : project.WaitsFor last first :=
    .through isWaiter waiterWaits needsSecond (.direct isMiddle middleWaits needsFirst)
  exact ⟨⟨⟨last, .inr waits, urgent⟩, fun other _ => highest other⟩,
    ⟨⟨last, .inr (.direct isWaiter waiterWaits needsSecond), urgent⟩, fun other _ => highest other⟩⟩

/-! ## The next task -/

theorem next_waits_for_nothing {project : Project} {wishes : Wishes} {id : Nat}
    (next : project.Next wishes id) :
    ∃ entry, project.tasks[id]? = some entry ∧ project.met entry.dependencies = true :=
  let ⟨entry, is, _, met, _⟩ := next.1
  ⟨entry, is, met⟩

/-- While a task runs, none starts that may change the same files, unless it is a conversation. -/
theorem next_shares_no_files {project : Project} {wishes : Wishes} {id other : Nat}
    {entry running : Entry} (next : project.Next wishes id)
    (is : project.tasks[id]? = some entry) (works : entry.talks = false)
    (isOther : project.tasks[other]? = some running)
    (runs : running.task.state.active = true) : ¬ wishes.overlaps id other := by
  obtain ⟨found, isFound, _, _, _, free⟩ := next.1
  obtain rfl : found = entry := Option.some.inj (isFound.symm.trans is)
  rcases free with talks | free
  · rw [works] at talks; contradiction
  · exact free other running isOther runs

/-- No other task that could start has a higher priority. If one has the same, it was added
later. -/
theorem next_is_highest_then_oldest {project : Project} {wishes : Wishes} {id other : Nat}
    {own its : Priority} (next : project.Next wishes id)
    (could : project.WaitsForSlot wishes other)
    (another : other ≠ id) (isOwn : project.Effective wishes id own)
    (isIts : project.Effective wishes other its) :
    its.rank ≤ own.rank ∧ (its = own → wishes.added id < wishes.added other) := by
  rcases next.2 other could another own its isOwn isIts with lower | ⟨same, older⟩
  · exact ⟨Nat.le_of_lt lower, fun same => by subst same; exact absurd lower (Nat.lt_irrefl _)⟩
  · exact ⟨by subst same; exact Nat.le_refl _, fun _ => older⟩

/-- A task does not wait behind one with a lower priority: if what it waits for could start, the
next task counts at least as much as the one that waits. -/
theorem nothing_lower_goes_first {project : Project} {wishes : Wishes} {id on waiter : Nat}
    {own : Priority} (next : project.Next wishes id) (isOwn : project.Effective wishes id own)
    (could : project.WaitsForSlot wishes on) (waits : project.WaitsFor waiter on) :
    (wishes.priority waiter).rank ≤ own.rank := by
  by_cases same : on = id
  · subst same
    exact isOwn.2 waiter (.inr waits)
  · obtain ⟨its, isIts⟩ := effective_exists project wishes on
    exact Nat.le_trans (isIts.2 waiter (.inr waits))
      (next_is_highest_then_oldest next could same isOwn isIts).1

theorem goesBefore_total {project : Project} {wishes : Wishes} {one other : Nat}
    (apart : wishes.added one ≠ wishes.added other) :
    project.GoesBefore wishes one other ∨ project.GoesBefore wishes other one := by
  obtain ⟨p, isP⟩ := effective_exists project wishes one
  obtain ⟨q, isQ⟩ := effective_exists project wishes other
  have either : (q.rank < p.rank ∨ (q = p ∧ wishes.added one < wishes.added other))
      ∨ (p.rank < q.rank ∨ (p = q ∧ wishes.added other < wishes.added one)) := by
    rcases Nat.lt_trichotomy q.rank p.rank with lower | same | higher
    · exact .inl (.inl lower)
    · have same := Priority.eq_of_rank same
      rcases Nat.lt_or_gt_of_ne apart with older | newer
      · exact .inl (.inr ⟨same, older⟩)
      · exact .inr (.inr ⟨same.symm, newer⟩)
    · exact .inr (.inl higher)
  rcases either with goes | goes
  · exact .inl fun _ _ a b => effective_unique isP a ▸ effective_unique isQ b ▸ goes
  · exact .inr fun _ _ a b => effective_unique isQ a ▸ effective_unique isP b ▸ goes

theorem goesBefore_trans {project : Project} {wishes : Wishes} {one two three : Nat}
    (first : project.GoesBefore wishes one two) (second : project.GoesBefore wishes two three) :
    project.GoesBefore wishes one three := by
  intro p r isP isR
  obtain ⟨q, isQ⟩ := effective_exists project wishes two
  rcases first p q isP isQ with lower | ⟨same, older⟩ <;>
    rcases second q r isQ isR with lower' | ⟨same', older'⟩
  · exact .inl (Nat.lt_trans lower' lower)
  · subst same'; exact .inl lower
  · subst same; exact .inl lower'
  · subst same; subst same'; exact .inr ⟨rfl, Nat.lt_trans older older'⟩

/-- One of the numbers below `size` that are in `could` goes before all the others. -/
theorem first_below (could : Nat → Prop) (goes : Nat → Nat → Prop)
    (total : ∀ one other, one ≠ other → goes one other ∨ goes other one)
    (trans : ∀ one two three, goes one two → goes two three → goes one three) (size : Nat)
    (some : ∃ id, id < size ∧ could id) :
    ∃ id, could id ∧ ∀ other, other < size → could other → other ≠ id → goes id other := by
  induction size with
  | zero => obtain ⟨_, below, _⟩ := some; exact absurd below (Nat.not_lt_zero _)
  | succ size smaller =>
    by_cases below : ∃ id, id < size ∧ could id
    · obtain ⟨best, isBest, first⟩ := smaller below
      by_cases last : could size ∧ best ≠ size
      · rcases total best size last.2 with before | after
        · refine ⟨best, isBest, fun other inside is another => ?_⟩
          rcases Nat.lt_succ_iff_lt_or_eq.mp inside with inside | same
          · exact first other inside is another
          · exact same ▸ before
        · refine ⟨size, last.1, fun other inside is another => ?_⟩
          have inside : other < size := by omega
          by_cases same : other = best
          · exact same ▸ after
          · exact trans _ _ _ after (first other inside is same)
      · refine ⟨best, isBest, fun other inside is another => ?_⟩
        rcases Nat.lt_succ_iff_lt_or_eq.mp inside with inside | same
        · exact first other inside is another
        · subst same; exact absurd ⟨is, another.symm⟩ last
    · obtain ⟨id, inside, is⟩ := some
      refine ⟨id, is, fun other inside' is' another => ?_⟩
      have notBelow : ¬ id < size := fun less => below ⟨id, less, is⟩
      have notBelow' : ¬ other < size := fun less => below ⟨other, less, is'⟩
      exact absurd (by omega) another

/-- If any task could start, exactly one is the next. -/
theorem exactly_one_is_next {project : Project} {wishes : Wishes}
    (apart : ∀ one other, one ≠ other → wishes.added one ≠ wishes.added other)
    (some : ∃ id, project.WaitsForSlot wishes id) :
    ∃ id, project.Next wishes id ∧ ∀ other, project.Next wishes other → other = id := by
  have inside : ∀ {id}, project.WaitsForSlot wishes id → id < project.tasks.length :=
    fun ⟨_, is, _⟩ => (List.getElem?_eq_some_iff.mp is).1
  obtain ⟨id, could, first⟩ := first_below (project.WaitsForSlot wishes)
    (project.GoesBefore wishes)
    (fun one other another => goesBefore_total (apart one other another))
    (fun _ _ _ => goesBefore_trans) project.tasks.length
    (let ⟨id, could⟩ := some; ⟨id, inside could, could⟩)
  refine ⟨id, ⟨could, fun other is => first other (inside is) is⟩, fun other next => ?_⟩
  by_cases same : other = id
  · exact same
  obtain ⟨p, isP⟩ := effective_exists project wishes id
  obtain ⟨q, isQ⟩ := effective_exists project wishes other
  have one := first other (inside next.1) next.1 same p q isP isQ
  have two := next.2 id could (Ne.symm same) q p isQ isP
  rcases one with lower | ⟨_, older⟩ <;> rcases two with lower' | ⟨_, older'⟩ <;>
    first | omega | (subst_vars; omega)

/-! ## A task that runs goes on -/

/-- A new task, and whatever happens to a task, changes no other task. So an urgent one that is
added or starts stops none that runs. -/
theorem urgent_stops_nothing {before after : Project} {event : ProjectEvent} {other : Nat}
    {entry : Entry} (happens : Step before event after) (is : before.tasks[other]? = some entry)
    (elsewhere : (∃ trigger talks dependencies, event = .create trigger talks dependencies)
      ∨ ∃ id change, event = .task id change ∧ id ≠ other) :
    after.tasks[other]? = some entry := by
  rcases elsewhere with ⟨trigger, talks, dependencies, rfl⟩ | ⟨id, change, rfl, another⟩
  · obtain ⟨_, _, _, _, rfl⟩ := happens
    have inside := (List.getElem?_eq_some_iff.mp is).1
    simpa [List.getElem?_append, inside] using is
  · obtain ⟨_, _, found, _, _, _, rfl⟩ := happens
    rw [Project.get_put found, ite_eq_right another]
    exact is

end Nook
