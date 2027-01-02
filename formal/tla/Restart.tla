------------------------------- MODULE Restart -------------------------------
(* What happens from the moment the daemon dies until it is back: README.md says
   what this leaves out, and check.sh which sizes are checked.

   A step that ends with a record in the event store is one action here, so a crash
   is possible between each two of them. The names of the Rust functions are in the
   comments. *)
EXTENDS Naturals, FiniteSets, TLC

CONSTANTS
    Tasks,
    Groups,        \* The IDs that process groups can have. They are used again.
    MaxRuns,       \* Of each task.
    MaxCrashes,
    MaxEdits,      \* How often a person changes or commits something.
    MaxActive,     \* `max_parallel`: how many tasks run at once, each with one agent.
    Sticks,        \* Whether a process can survive SIGKILL.
    Merges,        \* Whether the base branch is merged, which a shutdown does not cut off.
    Others,        \* Whether there are programs and tasks that are not here. A program can get the ID
                   \* of a group that is gone, or make the directory of a worktree again. Tasks can
                   \* have every slot.
    \* What was corrected, each FALSE as it was before. See check.sh.
    LaunchWaits,   \* A command runs only once its group is recorded (#580).
    KnowsStart,    \* A group is stopped only if its leader started when the record says.
    StepsAwaitShutdown, \* A step ends only once a shutdown has ended its group.
    UpdateLooks,   \* An update that nobody asked for looks for what may still run.
    CloseLooks,    \* The same for the close of a merged task.
    WaitsIfTaken,  \* A step waits for a shutdown only if that has taken over its group.
    KeepsChanges,  \* What changed during the teardown is in a commit before the worktree goes.
    LooksBeforeMove, \* The last look for that comes before the worktree is moved away.
    ForgetsReplaced, \* Git forgets a worktree also if something else is in its place.
    QueueLooks     \* A queued task starts only once an earlier teardown of it is over.

None == "none"
Other == "other"   \* A program that is not of nook.

Nobody == [task |-> None, step |-> None, leader |-> FALSE, member |-> FALSE,
           waits |-> FALSE, stuck |-> FALSE, told |-> "no"]
NoGroup == [id |-> None, same |-> FALSE]
Nowhere == [step |-> None, phase |-> None]

VARIABLES
    \* The computer. It outlives the daemon.
    proc,      \* What runs in each group: its leader, and another process that it started.
    branch,    \* The newest commit of each task, as a number. The task starts from 1.
    dirty,     \* Who has changes in the worktree that are not committed.
    worktree,
    away,      \* Whether nook has moved its files away, and something else is there again.
    kept,      \* Which of the changes are in a commit of `late::keep`.
    remote,    \* The newest commit that was pushed.
    committing, \* A git that commits, and one that pushes. They are in no group of a step.
    pushing,
    \* The event store. It outlives the daemon too.
    state, run, byNook,
    group,     \* `History::process_group`
    last,      \* `teardown::last_group`
    commit,    \* `CommitRecorded` of the run, or 0.
    retries,   \* Whether an automatic retry follows.
    keptEnd, keptStop, \* `store::kept`
    \* The memory of the daemon.
    daemon,
    pc,        \* Where the run of each task is, or its clean.
    hold,      \* The group of the step that runs.
    known,     \* The groups of the supervisor.
    result, sawStop, \* How the step ended, and whether the daemon was stopping then.
    made,      \* The commit that is not recorded yet.
    open,      \* `Unsaid`: the tasks for which the system gave no answer in time.
    todo,      \* The tasks that the recovery has yet to settle.
    \* For the rules only.
    passed,    \* The commits that passed.
    lost,      \* Whether somebody's work was removed.
    hurt,      \* Whether nook stopped a program that is not its own.
    crashes, edits

computer == <<proc, branch, dirty, worktree, away, kept, remote, committing, pushing>>
store == <<state, run, byNook, group, last, commit, retries, keptEnd, keptStop>>
memory == <<daemon, pc, hold, known, result, sawStop, made, open, todo>>
rules == <<passed, lost, hurt, crashes, edits>>
vars == <<computer, store, memory, rules>>

Active == {"preparing", "running", "verifying"}
Ended == {"passed", "failed", "error"}

Runs(g) == proc[g].leader \/ proc[g].member
IsOfNook(g) == Runs(g) /\ proc[g].task \in Tasks
\* Everything of a command that waits is the leader, and that only ends.
Works(g) == IsOfNook(g) /\ ~proc[g].waits
At(t, step, phase) == pc[t] = [step |-> step, phase |-> phase]
Goto(t, step, phase) == pc' = [pc EXCEPT ![t] = [step |-> step, phase |-> phase]]
HasRoom == Cardinality({t \in Tasks : state[t] \in Active}) < MaxActive
\* What is left of a group after SIGKILL.
Killed(g) == IF proc[g].stuck THEN proc[g] ELSE Nobody
IsFree(t) == pc[t] = Nowhere /\ t \notin open
\* `ensure_matches` and `ensure_at`
Matches(t) ==
    /\ worktree[t] /\ away[t] = "no"
    /\ commit[t] # 0
    /\ branch[t] = commit[t]
    /\ dirty[t] = {}
\* `ensure_over`
IsOver(t) == ~(group[t].same /\ Runs(group[t].id))

Init ==
    /\ proc = [g \in Groups |-> Nobody]
    /\ branch = [t \in Tasks |-> 1]
    /\ dirty = [t \in Tasks |-> {}]
    /\ worktree = [t \in Tasks |-> FALSE]
    /\ away = [t \in Tasks |-> "no"]
    /\ kept = [t \in Tasks |-> {}]
    /\ remote = [t \in Tasks |-> 0]
    /\ committing = {}
    /\ pushing = [t \in Tasks |-> 0]
    /\ state = [t \in Tasks |-> "new"]
    /\ run = [t \in Tasks |-> 0]
    /\ byNook = [t \in Tasks |-> FALSE]
    /\ group = [t \in Tasks |-> NoGroup]
    /\ last = [t \in Tasks |-> NoGroup]
    /\ commit = [t \in Tasks |-> 0]
    /\ retries = [t \in Tasks |-> FALSE]
    /\ keptEnd = [t \in Tasks |-> None]
    /\ keptStop = [t \in Tasks |-> None]
    /\ daemon = "up"
    /\ pc = [t \in Tasks |-> Nowhere]
    /\ hold = [t \in Tasks |-> None]
    /\ known = {}
    /\ result = [t \in Tasks |-> None]
    /\ sawStop = [t \in Tasks |-> FALSE]
    /\ made = [t \in Tasks |-> 0]
    /\ open = {}
    /\ todo = {}
    /\ passed = [t \in Tasks |-> {}]
    /\ lost = FALSE
    /\ hurt = FALSE
    /\ crashes = 0
    /\ edits = 0

-------------------------------------------------------------------------------
(* The state of a task, with what the histories make of each change. *)

\* What is kept is forgotten once the task is not active.
Forget(t, to) ==
    IF to \in Active
    THEN UNCHANGED keptStop /\ keptEnd' = [keptEnd EXCEPT ![t] = None]
    ELSE /\ keptStop' = [keptStop EXCEPT ![t] = None]
         /\ keptEnd' = [keptEnd EXCEPT ![t] = None]

\* `StateChanged` of an active task.
Change(t, to, again) ==
    /\ state' = [state EXCEPT ![t] = to]
    /\ retries' = [retries EXCEPT ![t] = again]
    /\ group' = IF to = "error" THEN group ELSE [group EXCEPT ![t] = NoGroup]
    /\ last' = [last EXCEPT ![t] = NoGroup]
    /\ Forget(t, to)

\* A person goes on with a task for which it says what may still run.
Accept(t) ==
    proc' = [g \in Groups |-> IF proc[g].task = t /\ proc[g].told = "told"
                             THEN [proc[g] EXCEPT !.told = "accepted"] ELSE proc[g]]

\* The reason of the task says that nobody could stop its step.
Tell(t) ==
    proc' = [g \in Groups |->
        IF proc[g].task = t /\ proc[g].stuck /\ proc[g].told = "no" /\ result[t] = "stuck"
        THEN [proc[g] EXCEPT !.told = "told"] ELSE proc[g]]

\* A new run of a task that is not active.
Begin(t, to, nook) ==
    /\ run[t] < MaxRuns
    /\ to \in Active => HasRoom
    /\ state' = [state EXCEPT ![t] = to]
    /\ run' = [run EXCEPT ![t] = @ + 1]
    /\ byNook' = [byNook EXCEPT ![t] = nook]
    /\ retries' = [retries EXCEPT ![t] = FALSE]
    \* `note_teardown`: of a queued task, this is about a teardown only.
    /\ group' = IF to = "queued" /\ group[t].same /\ proc[group[t].id].step = "teardown"
                THEN group ELSE [group EXCEPT ![t] = NoGroup]
    /\ UNCHANGED <<last, keptEnd, keptStop>>

-------------------------------------------------------------------------------
(* Processes. None of this needs a daemon. *)

Leave(g, p) == proc' = [proc EXCEPT ![g] = IF p.leader \/ p.member THEN p ELSE Nobody]

LeaderEnds(g) ==
    /\ Works(g) /\ proc[g].leader
    /\ Leave(g, [proc[g] EXCEPT !.leader = FALSE])
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, store, memory, rules>>

MemberStarts(g) ==
    /\ Works(g) /\ proc[g].leader /\ ~proc[g].member
    /\ proc' = [proc EXCEPT ![g].member = TRUE]
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, store, memory, rules>>

MemberEnds(g) ==
    /\ Works(g) /\ proc[g].member
    /\ Leave(g, [proc[g] EXCEPT !.member = FALSE])
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, store, memory, rules>>

\* For example because it waits for a disk that is away, so it does nothing meanwhile. It can end
\* once the disk is back.
GetsStuck(g) ==
    /\ Sticks /\ Works(g) /\ \A h \in Groups : ~proc[h].stuck
    /\ proc' = [proc EXCEPT ![g].stuck = TRUE]
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, store, memory, rules>>

\* `launch::wait`: the other end of its socket is closed.
WaiterEnds(g) ==
    /\ IsOfNook(g) /\ proc[g].waits /\ g \notin known
    /\ proc' = [proc EXCEPT ![g] = Nobody]
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, store, memory, rules>>

AgentWrites(g) ==
    /\ Works(g) /\ proc[g].step = "agent" /\ ~proc[g].stuck
    /\ worktree[proc[g].task]
    /\ dirty' = [dirty EXCEPT ![proc[g].task] = @ \cup {"agent"}]
    /\ kept' = [kept EXCEPT ![proc[g].task] = @ \ {"agent"}]
    /\ UNCHANGED <<proc, branch, worktree, away, remote, committing, pushing, store, memory, rules>>

\* Every record of a group with this ID is now about one that is gone.
Reuse(g) ==
    LET old(at) == [t \in Tasks |-> IF at[t].id = g THEN [at[t] EXCEPT !.same = FALSE] ELSE at[t]]
    IN group' = old(group) /\ last' = old(last)

OtherStarts(g) ==
    /\ Others /\ ~Runs(g) /\ g \notin known
    \* Otherwise nothing here depends on it.
    /\ \E t \in Tasks : g \in {group[t].id, last[t].id}
    /\ proc' = [proc EXCEPT ![g] = [Nobody EXCEPT !.task = Other, !.leader = TRUE]]
    /\ Reuse(g)
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing>>
    /\ UNCHANGED <<state, run, byNook, commit, retries, keptEnd, keptStop, memory, rules>>

OtherEnds(g) ==
    /\ Runs(g) /\ proc[g].task = Other
    /\ proc' = [proc EXCEPT ![g] = Nobody]
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, store, memory, rules>>

-------------------------------------------------------------------------------
(* One step of a task: `step::run`. *)

\* What is looked at just before.
MayStart(t) ==
    /\ daemon = "up"
    /\ keptStop[t] = None
    /\ pc[t].step = "check" => Matches(t)

Spawn(t) ==
    /\ pc[t].phase = "spawn" /\ daemon \in {"up", "closing", "taken", "killed"}
    /\ IF MayStart(t)
       THEN \E g \in Groups :
            /\ ~Runs(g) /\ g \notin known
            /\ proc' = [proc EXCEPT ![g] = [task |-> t, step |-> pc[t].step, leader |-> TRUE,
                        member |-> FALSE, waits |-> LaunchWaits, stuck |-> FALSE,
                        told |-> "no"]]
            /\ Reuse(g)
            /\ known' = known \cup {g}
            /\ hold' = [hold EXCEPT ![t] = g]
            /\ Goto(t, pc[t].step, "record")
            /\ UNCHANGED <<result, sawStop>>
       ELSE /\ result' = [result EXCEPT ![t] = "cut"]
            /\ sawStop' = [sawStop EXCEPT ![t] = daemon # "up"]
            /\ Goto(t, pc[t].step, "end")
            /\ UNCHANGED <<proc, group, last, known, hold>>
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing>>
    /\ UNCHANGED <<state, run, byNook, commit, retries, keptEnd, keptStop>>
    /\ UNCHANGED <<daemon, made, open, todo, rules>>

\* `record_process_group`
Record(t) ==
    /\ pc[t].phase = "record"
    /\ LET started == [id |-> hold[t], same |-> TRUE]
       IN group' = [group EXCEPT ![t] = started] /\ last' = [last EXCEPT ![t] = started]
    /\ Goto(t, pc[t].step, "go")
    /\ UNCHANGED <<computer, state, run, byNook, commit, retries, keptEnd, keptStop>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, made, open, todo, rules>>

\* `Launch::let_go`. The shutdown can have ended what waits.
LetGo(t) ==
    /\ pc[t].phase = "go"
    /\ proc' = IF proc[hold[t]].task = t
               THEN [proc EXCEPT ![hold[t]].waits = FALSE] ELSE proc
    /\ Goto(t, pc[t].step, "run")
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, store>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, made, open, todo, rules>>

\* The leader has ended, or a person or a timeout ends the step.
Over(t) ==
    /\ pc[t].phase = "run"
    /\ \E how \in {"ok", "bad", "cut"} :
        /\ how = "ok" => ~proc[hold[t]].leader
        /\ how = "cut" => keptStop[t] = "user" /\ pc[t].step # "merge"
        /\ result' = [result EXCEPT ![t] = how]
    /\ sawStop' = [sawStop EXCEPT ![t] = daemon # "up"]
    /\ Goto(t, pc[t].step, "stop")
    /\ UNCHANGED <<computer, store, daemon, hold, known, made, open, todo, rules>>

\* `Supervisor::stop_also_in_shutdown`. A group that a shutdown has taken over is left to it.
StopGroup(t) ==
    /\ pc[t].phase = "stop"
    /\ LET g == hold[t]
           isTaken == daemon \in {"taken", "killed"}
           fails == ~isTaken /\ proc[g].stuck
       IN /\ isTaken /\ StepsAwaitShutdown => ~IsOfNook(g)
          /\ IF isTaken \/ fails THEN UNCHANGED <<proc, known>>
             ELSE proc' = [proc EXCEPT ![g] = Nobody] /\ known' = known \ {g}
          /\ result' = IF fails THEN [result EXCEPT ![t] = "stuck"] ELSE result
          /\ IF fails /\ daemon = "closing" /\ ~WaitsIfTaken
             THEN Goto(t, pc[t].step, "await") /\ UNCHANGED hold
             ELSE Goto(t, pc[t].step, "end") /\ hold' = [hold EXCEPT ![t] = None]
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, store>>
    /\ UNCHANGED <<daemon, sawStop, made, open, todo, rules>>

\* `left_to_shutdown` as it was.
Await(t) ==
    /\ pc[t].phase = "await" /\ ~IsOfNook(hold[t])
    /\ hold' = [hold EXCEPT ![t] = None]
    /\ Goto(t, pc[t].step, "end")
    /\ UNCHANGED <<computer, store, daemon, known, result, sawStop, made, open, todo, rules>>

-------------------------------------------------------------------------------
(* The run of a task: `TaskRun::run`. *)

EndRun(t, to, again) ==
    /\ Change(t, to, again)
    /\ pc' = [pc EXCEPT ![t] = Nowhere]
    /\ result' = [result EXCEPT ![t] = None]
    /\ sawStop' = [sawStop EXCEPT ![t] = FALSE]

\* `git worktree add`, which is in the group of a step of its own in Rust. A daemon that died while it
\* closed the task can have left a worktree without its files: only closing the task helps then.
OpenWorktree(t) ==
    /\ At(t, "open", "do")
    /\ IF away[t] = "no"
       THEN /\ worktree' = [worktree EXCEPT ![t] = TRUE]
            /\ Goto(t, "setup", "spawn")
            /\ UNCHANGED <<state, retries, group, last, keptEnd, keptStop, result, sawStop>>
       ELSE EndRun(t, "error", FALSE) /\ UNCHANGED worktree
    /\ UNCHANGED <<proc, branch, dirty, away, kept, remote, committing, pushing, run, byNook, commit>>
    /\ UNCHANGED <<daemon, hold, known, made, open, todo, rules>>

GoOn(t, to, step, phase) ==
    /\ Change(t, to, FALSE)
    /\ Goto(t, step, phase)
    /\ result' = [result EXCEPT ![t] = None]
    /\ sawStop' = [sawStop EXCEPT ![t] = FALSE]

SetupEnds(t) ==
    /\ At(t, "setup", "end")
    /\ IF result[t] = "ok" THEN GoOn(t, "running", "agent", "spawn")
       ELSE EndRun(t, "error", FALSE)
    /\ Tell(t)
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, run, byNook, commit>>
    /\ UNCHANGED <<daemon, hold, known, made, open, todo, rules>>

\* `keep_end`, before the settings are compared.
KeepEnd(t) ==
    /\ At(t, "agent", "end")
    /\ keptEnd' = [keptEnd EXCEPT ![t] =
        IF sawStop[t] \/ result[t] \in {"cut", "stuck"} THEN "stopped" ELSE result[t]]
    /\ Goto(t, "agent", "kept")
    /\ UNCHANGED <<computer, state, run, byNook, group, last, commit, retries, keptStop>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, made, open, todo, rules>>

AgentEnds(t) ==
    /\ At(t, "agent", "kept")
    /\ IF keptEnd[t] = "ok" THEN GoOn(t, "verifying", "commit", "do")
       ELSE EndRun(t, "error", keptEnd[t] = "bad")
    /\ Tell(t)
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, run, byNook, commit>>
    /\ UNCHANGED <<daemon, hold, known, made, open, todo, rules>>

CommitStarts(t) ==
    /\ At(t, "commit", "do")
    \* Git takes the lock of an earlier one that still commits for one of somebody else.
    /\ t \notin committing
    /\ committing' = committing \cup {t}
    /\ Goto(t, "commit", "wait")
    /\ UNCHANGED <<proc, branch, dirty, worktree, away, kept, remote, pushing, store>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, made, open, todo, rules>>

\* Also without a daemon.
GitCommits(t) ==
    /\ t \in committing
    /\ committing' = committing \ {t}
    /\ IF worktree[t] /\ away[t] = "no" /\ dirty[t] # {}
       THEN /\ branch' = [branch EXCEPT ![t] = @ + 1]
            /\ dirty' = [dirty EXCEPT ![t] = {}]
            /\ kept' = [kept EXCEPT ![t] = {}]
       ELSE UNCHANGED <<branch, dirty, kept>>
    /\ IF At(t, "commit", "wait")
       THEN /\ made' = [made EXCEPT ![t] = branch'[t]]
            /\ Goto(t, "commit", "note")
       ELSE UNCHANGED <<made, pc>>
    /\ UNCHANGED <<proc, worktree, away, remote, pushing, store>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, open, todo, rules>>

\* `record_result`
RecordCommit(t) ==
    /\ At(t, "commit", "note")
    /\ commit' = [commit EXCEPT ![t] = made[t]]
    /\ made' = [made EXCEPT ![t] = 0]
    /\ Goto(t, IF Merges THEN "merge" ELSE "check", "spawn")
    /\ UNCHANGED <<computer, state, run, byNook, group, last, retries, keptEnd, keptStop>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, open, todo, rules>>

\* `move_branch`. Only its guard is here, not the commit that it makes: without one, the gates run on
\* the commit as it is.
MergeEnds(t) ==
    /\ At(t, "merge", "end")
    /\ IF sawStop[t] \/ result[t] \in {"cut", "stuck"}
       THEN EndRun(t, "error", FALSE)
       ELSE /\ Goto(t, "check", "spawn")
            /\ result' = [result EXCEPT ![t] = None]
            /\ UNCHANGED <<state, retries, group, last, keptEnd, keptStop, sawStop>>
    /\ Tell(t)
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, run, byNook, commit>>
    /\ UNCHANGED <<daemon, hold, known, made, open, todo, rules>>

CheckEnds(t) ==
    /\ At(t, "check", "end")
    /\ LET to == IF sawStop[t] \/ result[t] \in {"cut", "stuck"} \/ ~Matches(t) THEN "error"
                 ELSE IF result[t] = "ok" THEN "passed" ELSE "failed"
       IN /\ EndRun(t, to, FALSE)
          /\ passed' = IF to = "passed" THEN [passed EXCEPT ![t] = @ \cup {commit[t]}] ELSE passed
    /\ Tell(t)
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, run, byNook, commit>>
    /\ UNCHANGED <<daemon, hold, known, made, open, todo, lost, hurt, crashes, edits>>

\* `push_passed_tasks`: exactly the commit that passed, while the branch is there. Git refuses what
\* does not go on from what the remote has.
PushStarts(t) ==
    /\ daemon = "up" /\ state[t] = "passed" /\ pc[t] = Nowhere
    /\ branch[t] = commit[t] /\ remote[t] # commit[t] /\ pushing[t] = 0
    /\ pushing' = [pushing EXCEPT ![t] = commit[t]]
    /\ UNCHANGED <<proc, branch, dirty, worktree, away, kept, remote, committing, store, memory, rules>>

GitPushes(t) ==
    /\ pushing[t] # 0
    /\ remote' = [remote EXCEPT ![t] = IF @ < pushing[t] THEN pushing[t] ELSE @]
    /\ pushing' = [pushing EXCEPT ![t] = 0]
    /\ UNCHANGED <<proc, branch, dirty, worktree, away, kept, committing, store, memory, rules>>

\* `run_again_if_over`: an automatic retry looks for what is left of the run before.
RetryByItself(t) ==
    /\ daemon = "up" /\ IsFree(t) /\ state[t] = "error" /\ retries[t] /\ IsOver(t)
    /\ Begin(t, "preparing", TRUE)
    /\ commit' = [commit EXCEPT ![t] = 0]
    /\ Goto(t, "open", "do")
    /\ Accept(t)
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, made, open, todo, rules>>

\* `start_next`, at any time after the person asked, who may be gone by then.
StartQueued(t) ==
    /\ daemon = "up" /\ IsFree(t) /\ state[t] = "queued" /\ HasRoom
    /\ QueueLooks => IsOver(t)
    /\ state' = [state EXCEPT ![t] = "preparing"]
    /\ byNook' = [byNook EXCEPT ![t] = TRUE]
    /\ group' = [group EXCEPT ![t] = NoGroup]
    /\ Goto(t, "open", "do")
    /\ UNCHANGED <<computer, run, last, commit, retries, keptEnd, keptStop>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, made, open, todo, rules>>

\* `run_again_by_itself`: the base branch has moved, and the gates run on the merge with it.
UpdateByItself(t) ==
    /\ daemon = "up" /\ IsFree(t) /\ state[t] = "passed" /\ Matches(t)
    /\ UpdateLooks => IsOver(t)
    /\ Begin(t, "verifying", TRUE)
    /\ branch' = [branch EXCEPT ![t] = @ + 1]
    /\ commit' = [commit EXCEPT ![t] = branch[t] + 1]
    /\ Goto(t, "check", "spawn")
    /\ UNCHANGED <<proc, dirty, worktree, away, kept, remote, committing, pushing>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, made, open, todo, rules>>

\* Every way to close a task, after what is not committed was.
TearDown(t, nook) ==
    \* Git does not remove a worktree if something else is in its place.
    /\ away[t] = "replaced" => ForgetsReplaced
    /\ IF ~worktree[t] THEN Goto(t, "close", "note") /\ UNCHANGED <<branch, dirty, kept>>
       \* `There::OnlyInGit` and `forget_if_replaced`: an earlier daemon had moved the files away.
       ELSE IF away[t] # "no" THEN Goto(t, "teardown", "remove") /\ UNCHANGED <<branch, dirty, kept>>
       ELSE /\ Goto(t, "teardown", "spawn")
            /\ IF dirty[t] = {} THEN UNCHANGED <<branch, dirty, kept>>
               ELSE /\ dirty' = [dirty EXCEPT ![t] = {}]
                    /\ kept' = [kept EXCEPT ![t] = {}]
                    /\ branch' = [branch EXCEPT ![t] = @ + 1]
    /\ byNook' = [byNook EXCEPT ![t] = nook]
    /\ UNCHANGED <<worktree, away, remote, committing, pushing>>
    /\ UNCHANGED <<state, run, group, last, commit, retries, keptEnd, keptStop>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, made, open, todo, rules>>

\* `Round::close`: somebody, or nook, has merged the pull request at any time after the push.
CloseByItself(t) ==
    /\ daemon = "up" /\ IsFree(t) /\ state[t] = "passed" /\ remote[t] = commit[t]
    /\ CloseLooks => IsOver(t)
    /\ TearDown(t, TRUE)
    /\ UNCHANGED proc

-------------------------------------------------------------------------------
(* A person. *)

Start(t) ==
    /\ daemon = "up" /\ IsFree(t) /\ state[t] \in {"new", "failed", "error"}
    /\ Begin(t, "preparing", FALSE)
    /\ commit' = [commit EXCEPT ![t] = 0]
    /\ Goto(t, "open", "do")
    /\ Accept(t)
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, made, open, todo, rules>>

\* Other tasks, which are not here, can have every slot.
Queue(t) ==
    /\ Others /\ daemon = "up" /\ IsFree(t) /\ state[t] \in {"new", "failed", "error"}
    /\ Begin(t, "queued", FALSE)
    /\ commit' = [commit EXCEPT ![t] = 0]
    /\ Accept(t)
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing>>
    /\ UNCHANGED <<daemon, pc, hold, known, result, sawStop, made, open, todo, rules>>

Recheck(t) ==
    /\ daemon = "up" /\ IsFree(t) /\ state[t] \in Ended /\ Matches(t)
    /\ Begin(t, "verifying", FALSE)
    /\ Goto(t, "check", "spawn")
    /\ Accept(t)
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, commit>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, made, open, todo, rules>>

\* `interrupt`: the stop is kept before anything gets a signal.
Interrupt(t) ==
    /\ daemon = "up" /\ state[t] \in Active /\ keptStop[t] = None
    /\ keptStop' = [keptStop EXCEPT ![t] = "user"]
    /\ UNCHANGED <<computer, state, run, byNook, group, last, commit, retries, keptEnd, memory, rules>>

\* Once the files were moved away, only a program that had them open writes there. What is written
\* after the last look is lost, and docs/task-model.md says so.
Edit(t) ==
    /\ edits < MaxEdits /\ worktree[t] /\ away[t] = "no"
    /\ edits' = edits + 1
    /\ \/ LET who == IF LooksBeforeMove /\ At(t, "teardown", "move") THEN "late" ELSE "person"
          IN /\ dirty' = [dirty EXCEPT ![t] = @ \cup {who}]
             /\ kept' = [kept EXCEPT ![t] = @ \ {who}]
             /\ UNCHANGED branch
       \/ /\ dirty[t] # {}
          /\ dirty' = [dirty EXCEPT ![t] = {}]
          /\ kept' = [kept EXCEPT ![t] = {}]
          /\ branch' = [branch EXCEPT ![t] = @ + 1]
    /\ UNCHANGED <<proc, worktree, away, remote, committing, pushing, store, memory>>
    /\ UNCHANGED <<passed, lost, hurt, crashes>>

\* A program makes the directory of the worktree again, such as a watcher.
Replace(t) ==
    /\ Others /\ away[t] = "moved"
    /\ away' = [away EXCEPT ![t] = "replaced"]
    /\ UNCHANGED <<proc, branch, dirty, worktree, kept, remote, committing, pushing>>
    /\ UNCHANGED <<store, memory, rules>>

\* `clean`, and `drop_task`, which commits first.
Close(t) ==
    /\ daemon = "up" /\ IsFree(t) /\ state[t] \in Ended \cup {"queued"}
    /\ TearDown(t, FALSE)
    /\ Accept(t)

\* What `late::keep` puts into a commit.
Seen(t) == IF KeepsChanges THEN dirty[t] ELSE {}

\* `stop_left`, and the last look. A commit cannot have every change, and then the worktree stays: a
\* person hears why, and that the teardown could not be stopped.
EndTeardown(t) ==
    /\ At(t, "teardown", "end")
    /\ IF sawStop[t] THEN pc' = [pc EXCEPT ![t] = Nowhere] /\ UNCHANGED <<proc, kept>>
       ELSE \E stays \in {FALSE, LooksBeforeMove /\ Seen(t) # {}} :
            /\ proc' = [g \in Groups |-> IF proc[g].task # t THEN proc[g]
                ELSE IF proc[g].stuck /\ stays
                THEN [proc[g] EXCEPT !.told = IF @ = "no" THEN "told" ELSE @] ELSE Killed(g)]
            /\ IF stays THEN pc' = [pc EXCEPT ![t] = Nowhere] /\ UNCHANGED kept
               ELSE /\ Goto(t, "teardown", "move")
                    /\ kept' = IF LooksBeforeMove THEN [kept EXCEPT ![t] = Seen(t)] ELSE kept
    \* What the close says of the teardown is recorded with it.
    /\ result' = [result EXCEPT ![t] = IF pc'[t].phase = "move" /\ @ = "stuck" THEN @ ELSE None]
    /\ sawStop' = [sawStop EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<branch, dirty, worktree, away, remote, committing, pushing, store>>
    /\ UNCHANGED <<daemon, hold, known, made, open, todo, rules>>

\* `task_dir::take_in`
MoveWorktree(t) ==
    /\ At(t, "teardown", "move")
    /\ away' = [away EXCEPT ![t] = "moved"]
    /\ Goto(t, "teardown", IF LooksBeforeMove THEN "remove" ELSE "look")
    /\ UNCHANGED <<proc, branch, dirty, worktree, kept, remote, committing, pushing, store>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, made, open, todo, rules>>

\* The last look as it was.
LookAtMoved(t) ==
    /\ At(t, "teardown", "look")
    /\ kept' = [kept EXCEPT ![t] = Seen(t)]
    /\ Goto(t, "teardown", "remove")
    /\ UNCHANGED <<proc, branch, dirty, worktree, away, remote, committing, pushing, store>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, made, open, todo, rules>>

\* `away::forget`, and the files go.
RemoveWorktree(t) ==
    /\ At(t, "teardown", "remove")
    /\ IF away[t] = "replaced" /\ ~ForgetsReplaced
       THEN /\ pc' = [pc EXCEPT ![t] = Nowhere]
            /\ result' = [result EXCEPT ![t] = None]
            /\ UNCHANGED <<worktree, away, kept, dirty, lost>>
       ELSE /\ worktree' = [worktree EXCEPT ![t] = FALSE]
            /\ away' = [away EXCEPT ![t] = "no"]
            /\ lost' = (lost \/ dirty[t] \ (kept[t] \cup {"late"}) # {})
            /\ dirty' = [dirty EXCEPT ![t] = {}]
            /\ kept' = [kept EXCEPT ![t] = {}]
            /\ Goto(t, "close", "note")
            /\ UNCHANGED result
    /\ UNCHANGED <<proc, branch, remote, committing, pushing, store>>
    /\ UNCHANGED <<daemon, hold, known, sawStop, made, open, todo, passed, hurt, crashes, edits>>

RecordClosed(t) ==
    /\ At(t, "close", "note")
    /\ state' = [state EXCEPT ![t] = "closed"]
    /\ retries' = [retries EXCEPT ![t] = FALSE]
    /\ group' = [group EXCEPT ![t] = NoGroup]
    /\ last' = [last EXCEPT ![t] = NoGroup]
    /\ pc' = [pc EXCEPT ![t] = Nowhere]
    /\ Tell(t)
    /\ result' = [result EXCEPT ![t] = None]
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing>>
    /\ UNCHANGED <<run, byNook, commit, keptEnd, keptStop>>
    /\ UNCHANGED <<daemon, hold, known, sawStop, made, open, todo, rules>>

-------------------------------------------------------------------------------
(* The end of a daemon: `Daemon::run` after SIGTERM, and a crash. *)

GoneMemory ==
    /\ daemon' = "down"
    /\ pc' = [t \in Tasks |-> Nowhere]
    /\ hold' = [t \in Tasks |-> None]
    /\ known' = {}
    /\ result' = [t \in Tasks |-> None]
    /\ sawStop' = [t \in Tasks |-> FALSE]
    /\ made' = [t \in Tasks |-> 0]
    /\ open' = {}
    /\ todo' = {}

Crash ==
    /\ daemon # "down" /\ crashes < MaxCrashes
    /\ crashes' = crashes + 1
    /\ GoneMemory
    /\ UNCHANGED <<computer, store, passed, lost, hurt, edits>>

\* It counts as a crash, so that a daemon does not stop again and again.
Terminate ==
    /\ daemon = "up" /\ crashes < MaxCrashes
    /\ daemon' = "closing"
    /\ UNCHANGED <<computer, store, pc, hold, known, result, sawStop, made, open, todo, rules>>

\* `not_cut_off`
IsNotCutOff(t) == pc[t].step = "merge" /\ pc[t].phase # "end"

\* `keep_that_the_daemon_stops`, and the supervisor takes over every group.
TakeOver ==
    /\ daemon = "closing" /\ \A t \in Tasks : ~IsNotCutOff(t)
    /\ keptStop' = [t \in Tasks |->
        IF state[t] \in Active /\ keptStop[t] = None THEN "daemon" ELSE keptStop[t]]
    /\ daemon' = "taken"
    /\ UNCHANGED <<computer, state, run, byNook, group, last, commit, retries, keptEnd>>
    /\ UNCHANGED <<pc, hold, known, result, sawStop, made, open, todo, rules>>

\* SIGKILL, for what ignores SIGTERM.
KillAll ==
    /\ daemon = "taken"
    /\ proc' = [g \in Groups |-> IF g \in known THEN Killed(g) ELSE proc[g]]
    /\ daemon' = "killed"
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, store>>
    /\ UNCHANGED <<pc, hold, known, result, sawStop, made, open, todo, rules>>

\* It waits only for a while until the runs have recorded their ends.
Exit ==
    /\ daemon = "killed"
    /\ crashes' = crashes + 1
    /\ GoneMemory
    /\ UNCHANGED <<computer, store, passed, lost, hurt, edits>>

-------------------------------------------------------------------------------
(* The next daemon: `recover_with`. *)

LooksFor(t) ==
    IF state[t] \in Active THEN group[t]
    ELSE IF state[t] = "closed" THEN NoGroup ELSE last[t]

\* `find_orphans` and `groups::stop`. `silent` are those for which no answer came in time, and those
\* that did not end.
Look ==
    /\ daemon = "down"
    /\ LET found == {t \in Tasks : LooksFor(t).id # None /\ Runs(LooksFor(t).id)}
           right == {t \in found : LooksFor(t).same}
           stay == {t \in right : proc[LooksFor(t).id].stuck}
       IN \E silent \in {some \in SUBSET right : stay \subseteq some} :
            LET stopped == {LooksFor(t).id : t \in (IF KnowsStart THEN right ELSE found) \ silent}
            IN /\ proc' = [g \in Groups |-> IF g \in stopped THEN Nobody ELSE proc[g]]
               /\ hurt' = (hurt \/ \E g \in stopped : proc[g].task = Other)
               /\ open' = silent
    /\ todo' = {t \in Tasks : state[t] \in Active} \ open'
    /\ daemon' = "left"
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, store>>
    /\ UNCHANGED <<pc, hold, known, result, sawStop, made, passed, lost, crashes, edits>>

\* `record_once` for the teardowns without an answer. A person sees it from then on.
RecordLeft ==
    /\ daemon = "left"
    /\ LET over == {t \in open : state[t] \notin Active}
           ids == {last[t].id : t \in over}
       IN /\ proc' = [g \in Groups |-> IF g \in ids THEN [proc[g] EXCEPT !.told = IF Runs(g) THEN "told" ELSE "no"] ELSE proc[g]]
          /\ last' = [t \in Tasks |-> IF t \in over THEN NoGroup ELSE last[t]]
          /\ open' = open \ over
    /\ daemon' = "settling"
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing>>
    /\ UNCHANGED <<state, run, byNook, group, commit, retries, keptEnd, keptStop>>
    /\ UNCHANGED <<pc, hold, known, result, sawStop, made, todo, rules>>

\* `Left::settle`
SettleTask(t, stillRuns) ==
    LET mayCheck == keptStop[t] = None /\ ~stillRuns /\ commit[t] # 0
                    /\ branch[t] = commit[t] /\ worktree[t]
        \* An agent that had failed before the daemon stopped is retried all the same.
        again == /\ state[t] = "running" /\ ~stillRuns
                 /\ \/ keptStop[t] = None /\ keptEnd[t] # "stopped"
                    \/ keptStop[t] = "daemon" /\ keptEnd[t] = "bad"
    IN IF state[t] = "verifying" /\ mayCheck
       THEN Change(t, "verifying", FALSE) /\ Goto(t, "check", "spawn")
       ELSE Change(t, "error", again) /\ UNCHANGED pc

Settle(t) ==
    /\ daemon = "settling" /\ t \in todo
    /\ SettleTask(t, FALSE)
    /\ todo' = todo \ {t}
    /\ UNCHANGED <<computer, run, byNook, commit>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, made, open, rules>>

Ready ==
    /\ daemon = "settling" /\ todo = {}
    /\ daemon' = "up"
    /\ UNCHANGED <<computer, store, pc, hold, known, result, sawStop, made, open, todo, rules>>

\* `look_again`: an answer comes, or nobody waits for it any longer. Then that is recorded.
LookAgain(t) ==
    /\ daemon = "up" /\ t \in open
    /\ \E stillRuns \in BOOLEAN :
        LET g == group[t].id
            there == group[t].same /\ IsOfNook(g)
        IN /\ stillRuns => there
           /\ there /\ proc[g].stuck => stillRuns
           /\ proc' = IF ~there THEN proc
                      ELSE [proc EXCEPT ![g] = IF stillRuns THEN [@ EXCEPT !.told = "told"] ELSE Nobody]
           /\ SettleTask(t, stillRuns)
    /\ open' = open \ {t}
    /\ UNCHANGED <<branch, dirty, worktree, away, kept, remote, committing, pushing, run, byNook, commit>>
    /\ UNCHANGED <<daemon, hold, known, result, sawStop, made, todo, rules>>

-------------------------------------------------------------------------------
OfDaemon(t) ==
    \/ Spawn(t) \/ Record(t) \/ LetGo(t) \/ Over(t) \/ StopGroup(t) \/ Await(t)
    \/ OpenWorktree(t) \/ SetupEnds(t) \/ KeepEnd(t) \/ AgentEnds(t)
    \/ CommitStarts(t) \/ GitCommits(t) \/ RecordCommit(t) \/ MergeEnds(t) \/ CheckEnds(t)
    \/ PushStarts(t) \/ GitPushes(t)
    \/ EndTeardown(t) \/ MoveWorktree(t) \/ LookAtMoved(t) \/ RemoveWorktree(t) \/ RecordClosed(t)
    \/ Settle(t) \/ LookAgain(t)

OfAll == TakeOver \/ KillAll \/ Exit \/ Look \/ RecordLeft \/ Ready

Next ==
    \/ \E t \in Tasks :
        \/ OfDaemon(t)
        \/ RetryByItself(t) \/ StartQueued(t) \/ UpdateByItself(t) \/ CloseByItself(t)
        \/ Start(t) \/ Queue(t) \/ Recheck(t) \/ Interrupt(t) \/ Edit(t) \/ Close(t)
        \/ Replace(t)
    \/ \E g \in Groups :
        \/ LeaderEnds(g) \/ MemberStarts(g) \/ MemberEnds(g) \/ WaiterEnds(g) \/ GetsStuck(g)
        \/ AgentWrites(g) \/ OtherStarts(g) \/ OtherEnds(g)
    \/ OfAll
    \/ Crash \/ Terminate

Spec == Init /\ [][Next]_vars

\* A daemon is started again, and every step of it comes to its end, if only by its timeout.
FairSpec ==
    /\ Spec
    /\ WF_vars(OfAll)
    /\ \A t \in Tasks : WF_vars(OfDaemon(t))
    /\ \A g \in Groups : WF_vars(OtherEnds(g) \/ WaiterEnds(g))

-------------------------------------------------------------------------------
(* The rules. *)

Steps == {None, "setup", "agent", "merge", "check", "teardown"}
Phases == {None, "do", "wait", "spawn", "record", "go", "run", "stop", "await", "end", "kept",
           "note", "move", "look", "remove"}
Records == [id : Groups \cup {None}, same : BOOLEAN]

TypeOK ==
    /\ proc \in [Groups -> [task : Tasks \cup {None, Other}, step : Steps, leader : BOOLEAN,
                            member : BOOLEAN, waits : BOOLEAN, stuck : BOOLEAN,
                            told : {"no", "told", "accepted"}]]
    /\ \A t \in Tasks : dirty[t] \subseteq {"agent", "person", "late"} /\ kept[t] \subseteq dirty[t]
    /\ away \in [Tasks -> {"no", "moved", "replaced"}]
    /\ state \in [Tasks -> Active \cup Ended \cup {"new", "queued", "closed"}]
    /\ group \in [Tasks -> Records] /\ last \in [Tasks -> Records]
    /\ daemon \in {"up", "closing", "taken", "killed", "down", "left", "settling"}
    /\ \A t \in Tasks : pc[t].phase \in Phases
    /\ hold \in [Tasks -> Groups \cup {None}]
    /\ known \subseteq Groups /\ open \subseteq Tasks /\ todo \subseteq Tasks

\* What of a task works beside one of the `steps`, or beside a result that stands.
Beside(t, steps) ==
    {g \in Groups :
        /\ Works(g) /\ proc[g].task = t /\ g # hold[t]
        /\ \/ pc[t].step \in steps /\ pc[t].phase = "run"
           \/ state[t] = "passed" /\ proc[g].step = "agent"}

OfRun == {"setup", "agent", "merge", "check"}

\* No run works, is checked, or has passed beside what an older one left, unless that was said
\* before. README.md says why the teardowns are not among these steps.
NothingBeside == \A t \in Tasks : \A g \in Beside(t, OfRun) : proc[g].told # "no"

\* If nook starts a run or a teardown by itself, that is not enough, for nobody may have read it. A
\* person who went on with the task since has.
NothingBesideByItself ==
    \A t \in Tasks : byNook[t] /\ pc[t].phase = "run" =>
        \A g \in Beside(t, OfRun \cup {"teardown"}) : proc[g].told = "accepted"

\* Every process of nook is known to this daemon, or the next one looks for it, or it ends by
\* itself because it only waits, or a person was told.
SomebodyEndsIt ==
    \A g \in Groups : IsOfNook(g) =>
        \/ g \in known
        \/ proc[g].waits
        \/ proc[g].told # "no"
        \/ \E t \in Tasks : LooksFor(t) = [id |-> g, same |-> TRUE]

OnlyPassedIsPushed == \A t \in Tasks : remote[t] \in passed[t] \cup {0}

NothingIsLost == ~lost

\* Whatever a program does with the directory of the worktree, a person can close the task.
SomebodyCanClose ==
    \A t \in Tasks : daemon = "up" /\ IsFree(t) /\ state[t] \in Ended \cup {"queued"} =>
        ENABLED Close(t)

OnlyItsOwnIsStopped == ~hurt

\* While a daemon runs, somebody goes on with each active task.
SomebodyGoesOn ==
    daemon = "up" => \A t \in Tasks : state[t] \in Active => pc[t] # Nowhere \/ t \in open

\* Each run comes to an end, after which a person or a retry can go on.
EachRunEnds == \A t \in Tasks : state[t] \in Active ~> state[t] \notin Active

\* A daemon that is to stop comes to its end, whatever its steps do.
EachStopEnds == daemon = "closing" ~> daemon = "down"

Symmetry == Permutations(Groups) \cup Permutations(Tasks)
===============================================================================
