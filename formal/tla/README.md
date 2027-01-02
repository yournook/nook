# A daemon that dies

[Restart.tla](Restart.tla) is a model in [TLA+](https://lamport.azurewebsites.net/tla/tla.html) of what happens from the moment the daemon dies until the next one is back. TLC, its checker, goes through every order in which the steps can happen, in small sizes.

The model was written by hand from the code. TLC does not read the code, so it finds a fault only where the model does what the code does. It shows that no rule is broken in the sizes that [check.sh](check.sh) names, and nothing about larger ones. nook is not proved.

## What is in it

- **Each step that ends with a record is a step of its own,** and the daemon can be killed between each two of them: the process group, the end that is kept, the state, the commit, the push, the teardown.
- **The processes of a step** are its leader and one that the leader started. Either can end before the other, and both go on without a daemon. The ID of a group that is gone is used again, by nook or by another program.
- **The daemon** can also stop in order, and be killed at any point of that.
- **The next daemon** stops what the records name, and settles what was active. The system may not answer in time. Then the daemon looks again, or gives up and says what may still run.
- **nook by itself** retries a failed agent, updates a task that passed after a merge, and pushes what passed.
- **A person** starts, stops, rechecks, cleans, and drops tasks, and changes or commits something in a worktree.

## The rules

| In the model | What it says |
| --- | --- |
| `NothingBeside` | No step of a run works, and no result stands, beside what an older run left, unless nook has said so |
| `NothingBesideByItself` | nook starts nothing by itself beside it, unless a person went on with the task after nook had said so |
| `SomebodyEndsIt` | The daemon knows every process of a step, or the next one looks for it, or it ends by itself before its command runs, or nook has said that it may still run |
| `OnlyPassedIsPushed` | Every commit that was pushed had passed |
| `NothingIsLost` | No worktree is removed with changes that are in no commit |
| `OnlyItsOwnIsStopped` | nook stops no other program that has the ID of a group by now |
| `SomebodyGoesOn` | While a daemon runs, somebody goes on with each active task |
| `EachRunEnds` | Each run ends at some time, if a daemon is started again |

## The corrections

The model has a constant for each of these corrections. check.sh takes out one after the other, and fails if TLC does not find the fault then.

| Constant | Without it |
| --- | --- |
| `LaunchWaits` | The daemon dies after it has started a step and before it has recorded the group. Nobody knows of the processes (issue #580) |
| `KnowsStart` | The next daemon stops another program that got the ID of the group |
| `StepsAwaitShutdown` | The daemon stops, and is killed while a process that ignores SIGTERM has time to end. The task has ended already, so the next daemon does not look for it |
| `UpdateLooks` | A daemon dies during a teardown, and the next one cannot find out in time whether that still runs. nook then updates the task after a merge, and its gates run beside the teardown |

The Rust tests that follow these traces are in [launch.rs](../../crates/nook-cli/tests/launch.rs), [groups/tests.rs](../../crates/nook-core/src/run/recovery/groups/tests.rs), [recovery.rs](../../crates/nook-cli/tests/recovery.rs), and [earlier.rs](../../crates/nook-core/src/service/scheduler/follow/tests/earlier.rs).

## What is not in it

- **Git of the daemon itself.** A commit and a push go on after the daemon died, and the model lets them. But they are in no process group, so `SomebodyEndsIt` is not about them.
- **Git in a step.** The worktree is made in one step, and taking in the base branch is not there.
- **A process that left its group,** the session of a terminal, and a process that survives SIGKILL.
- **Errors of the event store,** a full disk, and a restart of the computer.
- **Changes at the very moment of the removal.** The last look for changes and the removal are one step, so `NothingIsLost` says little more than that there is such a look.
- **Conversations, limits of a plan, leads, accounts, and dependencies between tasks.**
- **More than two tasks.** TLC can also follow random orders, but with three tasks, 25,000 of them found neither of the last two faults above. So that is not done.

## Check it

With Java, and [tla2tools.jar](https://github.com/tlaplus/tlaplus/releases/tag/v1.7.4):

```sh
TLA2TOOLS=/path/to/tla2tools.jar bash formal/tla/check.sh
```

In CI, the job "TLA+" does this if the model or one of the files changed that [ci.sh](ci.sh) names. If only the code changed, TLC says the same as before. Compare the steps of the model with the code then, and change the model first.

If a rule is broken, TLC prints the states that lead there. Write a Rust test that does the same. If it passes, the model is wrong.
