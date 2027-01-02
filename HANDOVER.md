# Handover: TLA+ for a daemon that dies

## The answer

The model finds #580 again once its correction is taken out, after 5 states. Besides #580 it found **two faults that are in the code of today**. Both are corrected here, each with a Rust test that follows the trace and failed before the correction.

To be honest about the credit: I suspected both while I read the code for the model, before TLC ran. TLC confirmed them, gave the shortest traces, and showed that nothing else breaks in the same sizes once they are corrected. I think the work of writing the model found them as much as the checker did.

This is no proof. TLC checked a model that was written by hand, in the small sizes below.

## The two faults

**1. A daemon that stops in order, and is killed during that, leaves a process that nobody looks for** (`StepsAwaitShutdown` in the model, 12 states).

1. A step runs. One of its processes ignores SIGTERM.
2. The daemon gets SIGTERM. The shutdown takes over the group, and its leader ends at once.
3. `Supervisor::stop` returned at once, because the group is left to the shutdown. So the task was recorded as an Error while the other process still had its 5 seconds.
4. The daemon is killed in these seconds.
5. The next daemon looks only for the group of an active task, or of a teardown. It neither stopped the process nor said anything. A retry by a person ran beside it.

Correction: `run/step.rs` waits with `left_to_shutdown`, as the leads did already. Until then the task is active, and the kept stop says what becomes of it.
Tests: `what_a_stopping_daemon_had_no_time_to_end_is_ended_by_the_next_one` (`nook-cli/tests/recovery.rs`, with real daemons) and `a_step_ends_only_once_a_shutdown_has_ended_all_of_its_group` (`run/step/tests.rs`).

**2. nook updates a task by itself beside a teardown that may still run** (`UpdateLooks`, 40 states).

1. A task passed. A person cleans it, and the daemon is killed during the teardown.
2. The system is too busy to tell the next daemon in time what runs. So the teardown is recorded as something that may still run, and looked at again later.
3. An earlier task is merged with a squash. nook brings the changes in and runs the gates beside the teardown. An automatic retry asks `ensure_over` first, this did not.

Correction: `update_unasked` in `service/scheduler/push.rs` asks too. If something may run, the update is left to the user, with the reason on the card, like any other update that fails.
Test: `an_update_after_the_merge_does_not_start_beside_what_an_earlier_daemon_left` (`follow/tests/earlier.rs`).

The second one needs a slow system at the wrong moment, so it is rare. The first needs only a process that ignores SIGTERM and a kill within 5 seconds.

## What changed

- The two corrections, their tests, and a sentence each in `docs/resume.md`, `docs/task-model.md`, and `docs/platform-behavior.md` (section 22).
- `formal/tla/`: the model `Restart.tla`, `check.sh`, `ci.sh`, and a README with the rules and what is left out.
- The job "TLA+" in `ci.yml`, and its command in `repository_config.rs`. `formal/ci.sh` leaves `formal/tla` out, so that Lean does not run for it.
- A line in `CONTRIBUTING.md`.

## What was checked

| Tasks | Group IDs | Runs of each | Stops or crashes | Changes by a person | Different states |
| --- | --- | --- | --- | --- | --- |
| 1 | 2 | 3 | 1 | 1 | 2,217,808 |
| 1 | 2 | 2 | 2 | 1 | 2,317,447 |
| 2 | 2 | 1 | 1 | 0 | 5,811,376 |
| 1, that each run ends | 2 | 2 | 1 | 0 | 245,588 |

At most two tasks run at once, each with its agent. No rule is broken in these sizes.

## Decisions

- **Two tasks, not three.** Three are too many states for CI. Random orders with three tasks are no replacement: 25,000 of them found neither of the two faults, so they would only look like a check.
- **check.sh takes out each correction** and fails if TLC does not find the fault. So the model cannot lose what it is for without anybody seeing it.
- **The job also runs if only the modelled code changed,** as asked. But TLC does not read the code, so it says the same as before. The job prints that the two have to be compared. `ci.sh` fails if a file that it names is gone.
- **What nook has said may still run** is no fault if a person goes on with the task. That is documented. It is one if nook starts something by itself.
- TLC 1.7.4, with its SHA-256 in `ci.sh`. I computed that from the download, and could not compare it with one that the project publishes.

## What I ran

All of it on Linux x86-64, with 4 cores, as root unless it says otherwise.

| What | Result |
| --- | --- |
| The three new Rust tests without the corrections | All three failed, each with the fault of its trace |
| The same with the corrections | Pass. The one with real daemons also 6 times in a row |
| `bash formal/tla/ci.sh 52b09789`, which downloads TLC and runs `check.sh` | Passes. Each of the four corrections is missed when it is taken out |
| `bash formal/tla/ci.sh HEAD` and `bash formal/ci.sh HEAD` | End at once, because nothing changed |
| `cargo fmt --all --check` and clippy for the workspace, as in the gates | Clean |
| `cargo test -p nook-core --locked` | 2395 pass and 11 fail in the library, 271 pass in `tests/all` |
| `cargo test -p nook-cli --locked --no-fail-fast` | 58 pass and 1 fails in the program, 728 pass and 25 fail in `tests/all` |
| The end-to-end cases, `e2e_script -- --include-ignored` | 5 pass, with every case without a real agent |

None of the failures is from this change:

- 16 need a normal user, because root may read and write everything: the 11 of nook-core, the one of the program, and 4 of `tests/all` (`tell` and `update`). They pass as another user.
- 21 were 19 of `host` and 2 of `e2e_script`, because the machine had no `ssh`. With OpenSSH and `/run/sshd`, all 22 of `host` and both others pass.

I did not run the tests of the other crates and of `gui/`, which did not change, nor the proofs in Lean. `formal/ci.sh` changed, so the job "Lean" runs for this branch. Here it stopped because it could not download Lean.

## What is missing

- The job itself has not run on GitHub.
- On macOS nothing was run. The first correction also waits there for the list of the processes.
- Git that the daemon starts outside of a step, for the commit and the push, is in no process group. After a crash it goes on until it ends by itself, and nobody would stop it if a filter hangs. This is from reading, not from a trace, and I did not write a test. In the model it can go on, and no rule broke because of it.
- The README lists what else is not in the model. `NothingIsLost` is weak, because the last look for changes and the removal are one step in the model.

## Look at this first

1. `run/step.rs`: every step now waits for the shutdown. If the shutdown cannot end a process, the step does not end, the daemon gives up after its 5 seconds as before, and the next one settles the task.
2. `push.rs`: an update that is refused this way is not tried again by itself. I kept it like the other failures of an update.
3. In `Restart.tla`, `SettleTask`, `LooksFor`, and `StopGroup` against `left.rs`, `teardown.rs`, and `supervisor.rs`. If the model is wrong there, its answer is worth nothing.

## Is it worth more?

It did find faults of the kind of #580, so by your measure yes, for this part. The price is a model that somebody has to keep in step with the code by hand, and some minutes of CI for each change of these files (about 6 here, beside other builds and tests). I would keep this one, and write another only for a part with crashes or several actors.
