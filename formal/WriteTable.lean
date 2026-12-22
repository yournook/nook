import Nook.Table

/-!
Prints the transition table for `table.txt`: one line for every state together with every
trigger, with the state that follows, or `-` if the table does not allow it. `new` is a task
that does not exist yet. The names are those of the Rust code.
-/

open Nook

/-- `Nook.State.needsReview` as `needs_review`. -/
def snakeCase (constructor : String) : String :=
  let name := (constructor.splitOn ".").getLast!
  String.join (name.toList.map fun char =>
    if char.isUpper then s!"_{char.toLower}" else char.toString)

def State.name (state : State) : String := snakeCase (reprStr state)

def Trigger.name (trigger : Trigger) : String := snakeCase (reprStr trigger)

def main : IO Unit := do
  for origin in none :: State.all.map some do
    for trigger in Trigger.all do
      let start := (origin.map State.name).getD "new"
      let after := ((next origin trigger).map State.name).getD "-"
      IO.println s!"{start} {Trigger.name trigger} {after}"
