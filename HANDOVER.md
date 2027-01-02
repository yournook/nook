# Handover: corrections 1 and 3–9 of the review of #740

On top of `merge-passed-tasks-by-itself` (13a9e7249). Finding 2 is not in here, and no command, key, or screen was added.

## What changed

| Finding | Now | Where |
| --- | --- | --- |
| 1 | nook compares its own files with what the last step left each time before it goes on: before the setup and the agent, **after `git add` and before the commit**, right after it brought in an update, and before each gate. All of them use the same function | `run/by_hand/files.rs`, called from `start.rs`, `commit.rs`, `task_run.rs`, `take_in.rs`, `check.rs` |
| 3 | The files are recorded again after each commit and move by nook (`follow`) and after each gate (`keep`). So neither the base branch, nor what a gate wrote, nor a merge that nook committed holds a task back. What changed while a gate ran is remembered (`by_gates`), and holds the task if a later commit of nook has it unchanged | `files.rs`, `check.rs` |
| 4 | Untracked `.DS_Store` and `._*` are not committed, stop no gate, and go with the worktree. Tracked ones are like any other file | `repository/prepared/made.rs` (`is_left_out`, `FROM_SYSTEM`), `task_git.rs`, `unsaved.rs` |
| 5 | Each reason is recorded once, in the order in which they came. `HoldMerge` has a new field `shown`: a release ends only those reasons. Without it, as from an older client, it ends all | `by_nook.rs`, `protocol.rs`, `hold_merge.rs` |
| 6 | The record has the commit that each submodule has checked out | `task_git/now.rs` |
| 7 | `is_held_too_late` counts every hold, also a stopped project and the setting. `MergeFailed` has a new field `was_held` | `by_nook.rs`, `follow/merge.rs` |
| 8 | The text says that a hold is accepted at any time, and that the merge can still come | `protocol.rs` |
| 9 | While a task is held for a reason that a comparison would give, nook compares and reads nothing. A release records the files anew. The limit of a minute is now around every look at the files | `FilesAt::files`, `files_to_release`, `within_limit` |

The documents say all of it in [task-model.md](docs/task-model.md#how-nook-notices-what-somebody-else-wrote), [what nook commits](docs/task-model.md#what-nook-commits), and [security-model.md](docs/security-model.md#what-nook-does-not-protect-against).

## For whoever makes finding 2

- `Origin::Person` is gone, and `from` of `Merging` is now `others`, a list. `ByNook::Held` is `Held { by: Vec<Held>, may_be_merged }`. Nothing of this was in a release, so no old event has it.
- Show `task.others_in_it()`, and send exactly this list as `shown: Some(…)` with the release. `None` also releases what the person has not seen.

## What I decided

- **The comparison for a commit is after `git add`, not before.** What changes later is not in the commit, so nothing can get between the two.
- **A file that a gate wrote and a later commit of nook has leaves the merge to a person,** also if it really was the gate. No agent wrote it, and nobody can tell. A project whose gates leave files that Git does not ignore sees this on a second run.
- **The order of the reasons:** first what was recorded, in the order in which it came, then the person, the settings, and the stopped project.
- **The same reason is recorded once.** A release of "a lead started it" covers a second start by a lead before the release.
- **A drop compares nothing.** Its commit of what was not committed is not recorded, so the next run finds it and holds the task.
- **A daemon that is killed during a step** can leave a hold that nobody caused. That is the safe side.
- **A release covers the files as they are at that moment,** because nothing was compared meanwhile. If they cannot be read then, the next step holds the task again and says why.

## What I ran

In a Linux container on x86-64, as root. Tests that failed as root ran again as a normal user.

| What | Result |
| --- | --- |
| `cargo fmt --all --check`, also in `gui/` | Clean |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | Clean |
| `nook-core`, unit tests | 2,489 passed and 12 failed as root. These 12 passed as a normal user |
| `nook-core`, `--test all` | 272 passed |
| All other crates of the workspace, before the last small change to `nook-core` | 28 tests failed as root: 20 had no `ssh`, which I then installed, and the others need a normal user. All 28 passed as a normal user with `ssh`; three of them also needed `umask 022` and build files that this user owns |
| `e2e_script -- --include-ignored` | 5 passed, with all 30 cases, as a normal user |
| `gui/` without `nook-app`: clippy and tests | Clippy is clean. Two tests of `nook-app-link` failed as root and passed as a normal user, the rest passed |
| `scripts/mutants.py 13a9e7249` | 164 mutants: 134 caught, **none missed**, 26 do not compile, 4 cannot be tried on this system. The first run missed three: one got a test, and the code of the other two was not needed and is gone |

What each step costs, in milliseconds, for files of about 2.5 kB. Optimized build without LTO, 4 cores, files in the cache of the system:

| Step | 2,500 files | 25,000 | 100,000 |
| --- | --- | --- | --- |
| First record | 34 | 195 | 726 |
| Comparison, such as before a gate | 23 | 128 | 510 |
| Record again, such as after a gate | 23 | 138 | 520 |
| Comparison for a commit | 23 | 131 | 513 |
| Record after a commit by nook | 52 | 373 | 1,528 |
| For comparison, as before: `git add` of a commit | 40 | 347 | 1,370 |
| For comparison, as before: the check before a gate | 29 | 245 | 1,061 |

The record has 0.5, 5, and 21 MB. To read one file of 1 GiB takes 0.7 s. The test that measured this is not in the branch.

## What is missing

- Nothing ran on macOS, on a network disk, or with files that the system has not cached. The app for the Mac was not built.
- `formal/` is unchanged, and I did not build it. Its model has one hold for all reasons of nook, without the list of reasons and what was shown.

## What to look at first

1. `Files::follow` and `Files::compare` in `run/by_hand/files.rs`: what counts as from nook itself, and what from somebody else.
2. `commit()` in `run/commit.rs`: the comparison between `git add` and `git commit`, and that the hold is recorded before the result of the commit.
3. `service/scheduler/follow/tests/between_steps.rs`: one test for each place where time passes.
