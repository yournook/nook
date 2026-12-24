import Nook.Project

/-!
What cleaning may remove. The table says which tasks it may touch: `Entry.mayBeRemoved` looks at
its rows for `clean` and `approve`. The rule here names the states, so a row that lets cleaning
touch a wrong one breaks it.
-/

namespace Nook

/-- Whether the task waits for something that only a person can decide. -/
def Entry.waitsForDecision (entry : Entry) : Bool :=
  entry.task.state = .needsReview || entry.asks

/-- Whether the task is in a conversation. That is so until the run ends, also before its agent
started and while its gates run. -/
def Entry.inConversation (entry : Entry) : Bool := entry.talks && !entry.task.state.ended

/-- What cleaning removes belongs to no task that runs, that waits for its start, that waits for a
decision, or that is in a conversation. -/
theorem removed_belongs_to_nobody {before after : Project} {id : Nat}
    (happens : Step before (.remove id) after) :
    ∃ entry, before.tasks[id]? = some entry
      ∧ entry.task.state.active = false
      ∧ entry.task.state ≠ .waiting ∧ entry.task.state ≠ .queued
      ∧ entry.waitsForDecision = false
      ∧ entry.inConversation = false := by
  obtain ⟨entry, there, may, _⟩ := happens
  refine ⟨entry, there, ?_⟩
  obtain ⟨⟨state, began⟩, _, _, _, _, _, _, _, _⟩ := entry
  cases state <;>
    simp_all [Entry.mayBeRemoved, State.closed, State.active, State.ended, next,
      Entry.waitsForDecision, Entry.inConversation]

/-- Cleaning does find something to remove: whatever belongs to a task in one of these states, and
to no other, unless a person is asked about it. -/
theorem removable_states {entry : Entry} (nothingAsked : entry.asks = false) :
    entry.mayBeRemoved = true
      ↔ entry.task.state ∈ [.passed, .failed, .error, .cleaned, .dropped, .merged] := by
  obtain ⟨⟨state, began⟩, _, _, _, _, _, _, _, _⟩ := entry
  cases state <;> simp_all [Entry.mayBeRemoved, State.closed, next]

end Nook
