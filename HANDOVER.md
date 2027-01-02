# Handover: TLA+ for a daemon that dies

This is the second version, after the review in `claude/nook-change-review-hwej1x`.

## The answer

The model finds #580 again once its correction is taken out, after 5 states. Besides #580, the work found faults that are in the code of today. Five are corrected here, one of them my own, and each has a Rust test that fails without the correction. **Two are not corrected, and need a decision of yours.**

To be honest about the credit: most of them were found by reading, by the reviewer or by me, and TLC then confirmed them with the shortest trace. TLC itself led to two: the line about a teardown that was dropped (5 below), and, because I had to compare the model with the code for that, the lost change (A below). The first version of the model hid A, as it assumed a look that the code does not do.

This is no proof. TLC checked a model that was written by hand, in the small sizes below.

## Not corrected: please decide

**A. nook deletes what somebody changes in a worktree while its teardown runs.** I ran this with a clean, a drop, and the close of a merged task. Each time the changed file was gone, no commit had it, and nothing was said.

1. A project has a teardown, which can take minutes. Everything that is not committed is committed or refused before it starts.
2. Somebody changes a file in the worktree while it runs. An agent that may still run can do that too.
3. After the teardown, nook looks again only for commits and submodules (`tear_down` in `run/worktree/teardown.rs`), and removes the worktree by force.

This breaks the rule that no work is removed without having been recorded. It is not small: nook cannot tell such a change from what the teardown left. nook could compare the files with those from before the teardown and keep what differs in a commit, or refuse. Either would also catch teardowns that change files on purpose. In the model it is `LooksAgain`, which TLC breaks after 14 states, and the README says that nook does not keep this rule.

**B. nook starts a retry from the queue beside a teardown that may still run.** I ran this: the group of the teardown was alive, a slot became free, and the task was Preparing.

1. A retry waits in the queue. A person cleans or drops the task, and the daemon is killed during the teardown.
2. The next daemon gets no answer in time, and records that the teardown may still run.
3. A slot is free, and `start_next` in `records/store.rs` starts the task. Nobody asks `ensure_over`.

The store chooses the task in one transaction and must not wait for the system there. So this needs a reason that holds the task back, like the others in `records/hold.rs`, with its text in five languages. The queue is not in the model.

## Where nook starts something by itself

I followed every loop that `Daemon::run` starts, and every caller of a run and of a teardown.

| What | Does it ask what may still run? |
| --- | --- |
| Automatic retry, resume after a limit (`next_start.rs`) | Yes, as before |
| Update after a merge (`push.rs`) | Yes, since this branch |
| Close of a merged task (`follow.rs`) | Yes, since this branch |
| Checks that run again after a crash (`recovery/left.rs`) | Yes, as before: they do not start if something may still run |
| A lead (`lead.rs`) | Yes, as before, for its own earlier program |
| **Start from the queue (`share.rs`)** | **No, see B** |
| Removing build output that nobody uses (`reclaim.rs`) | No. It starts nothing in the worktree but Git, and moves only the directories in `reclaim`. Beside a teardown that still runs, they would go while it works. From reading |
| The push of a task that passed (`push.rs`) | No. It pushes a commit that passed, and does not touch the worktree. From reading |
| Tasks for issues (`follow.rs`) | No need: the task is new |

## Corrected

1. **A daemon that stops, and is killed during that, left a process that nobody looked for** (`StepsAwaitShutdown`, 12 states). The task had ended although a process that ignores SIGTERM still had its 5 seconds. Now the step waits for the shutdown.
2. **That correction could make a daemon wait for ever** (finding 1, `WaitsIfTaken`, 32 states). See the decisions.
3. **nook updated a task beside a teardown that may still run** (`UpdateLooks`, 40 states). It now leaves the task alone and looks again in the next round (finding 3), instead of leaving it to the user for good.
4. **nook closed a merged task beside such a teardown** (finding 2, `CloseLooks`, 42 states). It now tries again later, as after other failures. A clean by a person does not wait.
5. **A clean that was refused after the teardown did not say that the teardown had failed.** That includes that nobody could stop it, and then the next run or clean started beside it.
6. **The model and its scripts:** a failed agent is retried also after a stop of the daemon, closing by itself, a stop that can fail, and the guard of `not_cut_off` are in it. `ci.sh` names the six files of finding 6, and `scheduler.rs` and `away.rs`, which the corrections use.

## Decisions

- **Finding 1 goes further than the proposal.** To wait only if the stop was `Ok` leaves one way to hang: under the guard, `stop` ends the group itself and returns `Ok`, and then the step waited for a list of the processes that may never come. So the step waits only if the shutdown has taken over its group, which it cannot have done under the guard. There is a test for each of the two, and the second fails with the proposal alone.
- **The test of finding 4 waits one second,** as you asked, although the rules say no fixed waits. There is nothing to wait for: it has to show that something is not recorded.
- **Nothing on the card for an update that waits.** The details already say what may still run.
- **`LooksAgain` is a switch for something that the code does not do,** so that CI shows the fault and the other rules stay useful. Every size below except that one is checked as if nook kept the worktree. Remove the switch once A is decided.
- **Survivors of SIGKILL and the merge step are in smaller sizes of their own.** Otherwise CI would take much longer. Such a process does nothing in the model but stay.
- **Two tasks, not three.** Three are too many states for CI. Random orders with three tasks are no replacement: 25,000 of them found neither `StepsAwaitShutdown` nor `UpdateLooks`. That was with the first version of the model.
- **The job also runs if only the modelled code changed.** TLC does not read the code, so it says the same as before, and the job prints that the two have to be compared. With `scheduler.rs` in the list, that will be more often.
- **The author of the new commits** is the one that `origin/main` shows, as you asked. The older commits are as they were.

## What was checked

| Tasks | Group IDs | Runs of each | Stops or crashes | Changes by a person | Different states |
| --- | --- | --- | --- | --- | --- |
| 1 | 2 | 3 | 1 | 1 | 2,087,411 |
| 1 | 2 | 2 | 2 | 1 | 2,237,958 |
| 2 | 2 | 1 | 1 | 0 | 6,692,717 |
| 1, that each run and stop ends | 2 | 2 | 1 | 0 | 236,220 |
| 1, with survivors and the merge | 2 | 2 | 1 | 0 | 427,068 |
| 1, the same, that each run and stop ends | 2 | 1 | 1 | 0 | 76,417 |

At most two tasks run at once, each with its agent. No rule is broken in these sizes, except for `NothingIsLost` in the way that A says.

## What I ran

All of it on Linux x86-64, with 4 cores, as root unless it says otherwise.

| What | Result |
| --- | --- |
| `formal/tla/check.sh` | Passes, in 4 min 51 s, while the computer also built and tested. TLC finds each of the seven faults |
| `formal/tla/ci.sh` after a change of each of the eight new files, without the download | Starts the check each time. It ends at once after a change of only a test, and with `HEAD` as the base |
| The tests of the corrections, without them or with the proposal of finding 1 alone | Each fails in at least one of these runs, and for the reason that it is there for |
| `cargo fmt --all --check`, and clippy for the workspace | Clean |
| `cargo test -p nook-core --locked` | 2399 pass and 11 fail in the library, 271 pass in `tests/all` |
| `cargo test -p nook-cli --locked --no-fail-fast` | 58 pass and 1 fails in the program, 749 pass and 4 fail in `tests/all` |
| The end-to-end cases, `e2e_script -- --include-ignored` | 5 pass |

All 16 failures are tests that need a normal user, because root may read and write everything. Run as another user, all 16 pass.

In this round I did not run the download in `ci.sh` again. It worked in the first round, and that part is as it was. I did not run the tests of the other crates and of `gui/`, which did not change, nor the proofs in Lean.

## What is missing

- A and B above.
- The job "TLA+" has not run on GitHub.
- `main` has changed `ci.yml` since this branch began. The branch is not brought up to date with it. The job "TLA+" copies how the job for Lean finds its `BASE`, and `main` has changed that line, so please copy the new one.
- On macOS nothing was run.
- Git that the daemon starts outside of a step is in no process group. After a crash it goes on until it ends by itself. This is from reading.
- The README lists what is not in the model, among it every point of finding 5 that I did not put in.
- The SHA-256 of TLC was computed from my download, and the reviewer's is the same. Neither of us could compare it with one that the project publishes.

## Look at this first

1. `stop_also_in_shutdown` in `system/supervisor.rs`, and its two tests.
2. `ensure_nothing_left` in `service/scheduler.rs`, and its callers in `push.rs` and `follow.rs`.
3. In `Restart.tla`, `StopGroup`, `TakeOver`, `CloseByItself`, and `RemoveWorktree`, against `supervisor.rs`, `follow.rs`, and `teardown.rs`. If the model is wrong there, its answer is worth nothing.

## Is it worth more?

By your measure yes, for this part: it found faults of the kind of #580. But the review found as much as the checker did, and the first version of the model was wrong in two places that hid something. The price is a model that somebody has to keep in step with the code by hand, and about 5 minutes of CI for each change of these files. I would keep this one, and write another only for a part with crashes or several actors.
