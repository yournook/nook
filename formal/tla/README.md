# A daemon that dies

[Restart.tla](Restart.tla) is a model in [TLA+](https://lamport.azurewebsites.net/tla/tla.html) of what happens from the moment the daemon dies until the next one is back. TLC, its checker, goes through every order in which the steps can happen, in small sizes.

The model was written by hand from the code. TLC does not read the code, so it finds a fault only where the model does what the code does. It shows that no rule is broken in the sizes that [check.sh](check.sh) names, and nothing about larger ones. nook is not proved.

## What is in it

- **Each step that ends with a record is a step of its own,** and the daemon can be killed between each two of them: the process group, the end that is kept, the state, the commit, the push, the teardown. So are the last look at the worktree, the move that takes its files away, and the moment when Git forgets it.
- **The processes of a step** are its leader and one that the leader started. Either can end before the other, and both go on without a daemon. The ID of a group that is gone is used again, by nook or by another program.
- **The daemon** can also stop in order, and be killed at any point of that.
- **The next daemon** stops what the records name, and settles what was active. The system may not answer in time. Then the daemon looks again, or gives up and says what may still run.
- **nook by itself** retries a failed agent, updates a task that passed after a merge, pushes what passed, and closes a task whose pull request was merged.
- **In sizes of their own,** a process can survive SIGKILL, and the merge of the base branch into the worktree keeps a shutdown waiting.
- **The queue:** a run that a person asked for can wait for a slot, and start long after that. The tasks that have the slots are not in the model.
- **Another program** can make the directory of a worktree again once its files were moved away.
- **With two tasks,** each can get the IDs of the other one's groups. To keep this size small, there is no other program in it, and no queue.
- **A person** starts, stops, rechecks, cleans, and drops tasks, and changes or commits something in a worktree.

## The rules

| In the model | What it says |
| --- | --- |
| `NothingBeside` | No step of a run works, and no result stands, beside what an older run left, unless nook has said so |
| `NothingBesideByItself` | None of what nook does by itself in the model starts a step beside it, unless a person went on with the task after nook had said so: an automatic retry, a start from the queue, an update after a merge, and the teardown of a merged task |
| `SomebodyEndsIt` | The daemon knows every process of a step, or the next one looks for it, or it ends by itself before its command runs, or nook has said that it may still run |
| `OnlyPassedIsPushed` | Every commit that was pushed had passed |
| `NothingIsLost` | No worktree is removed with changes that are in no commit, apart from what is written between the last look and the move |
| `SomebodyCanClose` | A person can close every task that has ended or is queued, whatever a program does with the directory of its worktree |
| `OnlyItsOwnIsStopped` | nook stops no other program that has the ID of a group by now |
| `SomebodyGoesOn` | While a daemon runs, somebody goes on with each active task |
| `EachRunEnds` | Each run ends at some time, if a daemon is started again |
| `EachStopEnds` | A daemon that is to stop ends at some time |

## The corrections

The model has a constant for each of these corrections. check.sh takes out one after the other, and fails if TLC does not find the fault then.

| Constant | Without it |
| --- | --- |
| `LaunchWaits` | The daemon dies after it has started a step and before it has recorded the group. Nobody knows of the processes (issue #580) |
| `KnowsStart` | The next daemon stops another program that got the ID of the group |
| `StepsAwaitShutdown` | The daemon stops, and is killed while a process that ignores SIGTERM has time to end. The task has ended already, so the next daemon does not look for it |
| `UpdateLooks` | A daemon dies during a teardown, and the next one cannot find out in time whether that still runs. nook then updates the task after a merge, and its gates run beside the teardown |
| `CloseLooks` | The same, but the pull request of the task itself is merged. nook then closes the task, and the teardown runs a second time beside the first |
| `WaitsIfTaken` | The shutdown waits until Git has merged the base branch. If that Git cannot be ended, its step waits for the shutdown, and the daemon never stops |
| `KeepsChanges` | A person changes a file while the teardown runs. The worktree goes, and the change is in no commit |
| `LooksBeforeMove` | nook moves the worktree away, looks at it there, and only then removes it. The daemon dies between the move and the look. The next one finds no worktree at its place and removes the rest, and what changed during the teardown is in no commit |
| `ForgetsReplaced` | The worktree was moved away, and a program makes its directory again. Git refuses to remove the worktree, now and at each later try, so nobody can close the task |
| `QueueLooks` | A run waits for a slot, and a person cleans the task. The daemon dies during the teardown, and the next one cannot find out in time whether that still runs. Once a slot is free, nook starts the run beside the teardown |

The Rust tests that follow these traces are in [launch.rs](../../crates/nook-cli/tests/launch.rs), [groups/tests.rs](../../crates/nook-core/src/run/recovery/groups/tests.rs), [recovery.rs](../../crates/nook-cli/tests/recovery.rs), [earlier.rs](../../crates/nook-core/src/service/scheduler/follow/tests/earlier.rs), [teardown.rs](../../crates/nook-core/src/service/scheduler/follow/tests/teardown.rs), [supervisor/tests.rs](../../crates/nook-core/src/system/supervisor/tests.rs), [away/tests.rs](../../crates/nook-core/src/run/worktree/away/tests.rs), [late/tests.rs](../../crates/nook-core/src/run/worktree/late/tests.rs), [clean.rs](../../crates/nook-core/tests/clean.rs), and [queue/tests.rs](../../crates/nook-core/src/service/scheduler/queue/tests.rs).

## What is not in it

- **Git of the daemon itself.** A commit and a push go on after the daemon died, and the model lets them. But they are in no process group, so `SomebodyEndsIt` is not about them.
- **Git in a step.** The worktree is made in one step. Of the merge of the base branch, only the step is there, and not its commit.
- **The rest of the queue:** priorities, limits, and a conversation, which starts from there at any time.
- **How nook merges a task by itself.** In the model, a pull request can be merged at any time after the push. That nook records this before it asks GitHub, and asks again after a crash, is not there.
- **Other things that nook does by itself,** such as starting tasks for issues, and removing build output. That leaves a worktree alone while a teardown may still run there, which [reclaim/tests.rs](../../crates/nook-core/src/service/scheduler/reclaim/tests.rs) tests.
- **A process that left its group,** and the session of a terminal. A process that survives SIGKILL is only in the smaller sizes, and does nothing but stay.
- **A person's teardown beside an older one.** `NothingBeside` is only about runs.
- **The recovery in small steps.** The next daemon stops everything that it finds in one step, so the model has no crash between its SIGTERM and its SIGKILL.
- **A group that is there but cannot be proven.** In the code, such a task is settled at once. In the model, that is the same as a daemon that looks again and gives up.
- **A second look for a teardown.** The code goes on looking for up to 5 minutes, and stops what it can prove. In the model, such a teardown only ends by itself.
- **What the close of a task cannot stop.** In the model, everything of the task ends before the worktree goes, except for what survives SIGKILL. The code stops only what is recorded and proven.
- **Errors of the event store,** a full disk, and a restart of the computer.
- **The first look right after the teardown.** So without `LooksBeforeMove`, the model loses more than the code did, which lost only what changed after that look. The last look and the commit that keeps what it finds are one step.
- **A worktree that cannot be moved away,** and what a program writes that still has a file of it open. [What changes while a task is closed](../../docs/task-model.md#what-changes-while-a-task-is-closed) says what can still be lost.
- **Conversations, limits of a plan, leads, accounts, and dependencies between tasks.**
- **More than two tasks.** TLC can also follow random orders, but with three tasks, 25,000 of them found neither `StepsAwaitShutdown` nor `UpdateLooks`. So that is not done.

## Check it

With Java, and [tla2tools.jar](https://github.com/tlaplus/tlaplus/releases/tag/v1.7.4):

```sh
TLA2TOOLS=/path/to/tla2tools.jar bash formal/tla/check.sh
```

In CI, the job "TLA+" does this if the model or one of the files changed that [ci.sh](ci.sh) names. If only the code changed, TLC says the same as before. Compare the steps of the model with the code then, and change the model first.

If a rule is broken, TLC prints the states that lead there. Write a Rust test that does the same. If it passes, the model is wrong.
