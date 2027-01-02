import Lean

/-!
Checks what `lake build` does not: that the rules are there, and that nothing in `Nook/` is, or
rests on, an axiom of our own. A `sorry` is such an axiom too. Reads every file in `Nook/`, also
one that no other file imports.
-/

open Lean

/-- The theorems of the four rules of a task, of the five rules of a project, of the order in which
its tasks start, of tasks that run again, of cleaning, and of what Nook merges by itself. -/
def rules : List Name :=
  [`Nook.passed_in_three_ways, `Nook.not_created_passed,
    `Nook.began_passed_by_talk_fix_update_or_recheck,
    `Nook.failed_or_error_needs_verdict, `Nook.new_needs_verdict,
    `Nook.solving_needs_verdict, `Nook.solving_can_pass,
    `Nook.cleaned_and_merged_stay, `Nook.dropped_stays_until_person,
    `Nook.needsReview_stays_until_person_or_merge,
    `Nook.prepares_only_after_dependencies, `Nook.no_run_without_preparation,
    `Nook.waiting_task_starts,
    `Nook.others_do_not_notice, `Nook.failure_takes_no_start_away,
    `Nook.no_circle,
    `Nook.nothing_starts_while_stopped,
    `Nook.at_most_limit_active, `Nook.conversation_needs_no_slot,
    `Nook.new_conversation_needs_no_slot,
    `Nook.next_waits_for_nothing, `Nook.next_shares_no_files,
    `Nook.next_is_highest_then_oldest, `Nook.exactly_one_is_next,
    `Nook.effective_exists, `Nook.effective_unique, `Nook.taken_over_through_two,
    `Nook.nothing_lower_goes_first, `Nook.urgent_stops_nothing,
    `Nook.retries_are_counted, `Nook.retry_is_below_limit, `Nook.retries_within_limit,
    `Nook.failed_task_is_retried, `Nook.going_on_is_no_retry, `Nook.interrupted_task_goes_on,
    `Nook.reviewed_and_passed_wait_for_person,
    `Nook.no_retry_while_stopped, `Nook.queued_retry_gives_way,
    `Nook.resumed_needs_verdict, `Nook.resumes_from, `Nook.resumed_can_pass,
    `Nook.gone_conversation_asks, `Nook.gone_conversation_can_be_retried,
    `Nook.removed_belongs_to_nobody, `Nook.removable_states,
    `Nook.nook_merges_only_what_the_gates_passed,
    `Nook.nook_merges_nothing_that_needed_a_person,
    `Nook.held_until_person, `Nook.nobody_started_is_held,
    `Nook.no_merge_while_stopped_or_off, `Nook.nook_merges_what_passed]

/-- The axioms of Lean itself. -/
def standard : List Name := [``propext, ``Classical.choice, ``Quot.sound]

/-- The modules in the directory. -/
partial def modulesIn (directory : System.FilePath) (parent : Name) : IO (Array Name) := do
  let mut modules := #[]
  for entry in ← directory.readDir do
    if ← entry.path.isDir then
      modules := modules ++ (← modulesIn entry.path (.str parent entry.fileName))
    else if entry.path.extension = some "lean" then
      modules := modules.push (.str parent (entry.path.fileStem.getD ""))
  return modules

instance : MonadEnv (StateM Environment) := ⟨get, modify⟩

def problems (env : Environment) (modules : Array Name) : Array String := Id.run do
  let mut found := #[]
  for rule in rules do
    unless (env.find? rule matches some (.thmInfo _)) do
      found := found.push s!"there is no theorem {rule}"
  for (module, data) in env.header.moduleNames.zip env.header.moduleData do
    if modules.contains module then
      for name in data.constNames do
        for used in ((collectAxioms name : StateM Environment _).run' env).run do
          unless standard.contains used do
            found := found.push s!"{name} rests on the axiom {used}"
  return found

def main : IO UInt32 := do
  initSearchPath (← findSysroot)
  let modules ← modulesIn "Nook" `Nook
  let env ← importModules (modules.map ({ module := · })) {}
  let found := problems env modules
  for problem in found do
    IO.eprintln problem
  if found.isEmpty then
    IO.println s!"{rules.length} theorems and all of {modules} rest on no axiom of our own"
  return if found.isEmpty then 0 else 1
