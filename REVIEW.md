# Review of `start-from-the-newest-base`

**Verdict: it can go in after corrections.** Starting from GitHub works, and I found no case in which a person's work is lost. Correct at least 1 to 4 first.

The branch also adds "merge a task by itself" (`58d8f454`, 52 files), which `main` does not have and the description does not mention. I did not review that.

"Ran": seen in a small test of my own. "Read": only read.

## Findings

**1. An update that fails halfway changes files, and nook then blames the person.** `crates/nook-core/src/run/update_base.rs:47`, `docs/task-model.md:130`. Ran.
- GitHub changes `code` and a file with a required smudge filter, and the filter fails, as Git LFS can when it is offline. Press `B`.
- nook says "Git refused it", but `code` now has GitHub's text and is staged, while `main` has not moved.
- With the filter repaired, `B` says "your changes are in the way: code. Commit them". Whoever does that gets a commit of their own on `main`.
- A `reference-transaction` hook that refuses leaves the same state. The document promises that nothing changes.
- Proposal: if the branch has not moved, compare the files with those before. Name what Git left and how to restore it. Add both cases as tests.

**2. The document names the wrong table for `base`.** `docs/task-model.md:93`. Ran.
- It says `base` under `[pull_request]`. The key is in `[worktree]`.
- With the documented form, every task ends in an Error: "pull_request.base: unknown key".

**3. `take_in_base = false` on GitHub freezes the settings.** `crates/nook-core/src/service/scheduler/base.rs:45`, `crates/nook-core/src/records/config.rs:114`. Ran.
- The clone is behind. GitHub's `nook.toml` turns the setting off, and one task asks.
- From then on, nook never asks. Tasks start at the old code here with GitHub's gates of that moment. I pushed a stricter gate, and the next task passed without it. Only `B` or a pull ends this.
- Proposal: let one file decide both whether to ask and which commit counts.

**4. A base branch that GitHub newly names is not asked for.** `crates/nook-core/src/service/scheduler/base.rs:90`. Ran.
- `nook.toml` on GitHub gets `base = "develop"`, and `develop` here is behind.
- The question is made from the old settings, so it covers only `main`. The first task starts at the old `develop` here and says "GitHub has no such branch", which is false.
- If `develop` is missing here, every task ends in an Error, although GitHub has it.
- Proposal: read the settings again after the answer, and ask once more if the base is another one.

**5. A clock that was ahead makes nook ignore GitHub.** `crates/nook-core/src/records/github_base.rs:128`. Ran, with a stored time one day ahead.
- Every later answer counts as older and is dropped. The task said "the same on GitHub", and `B` said "main has everything that GitHub has". Both were false.
- Proposal: ignore a stored time that is in the future.

**6. Two updates at once: one reports a failure.** `crates/nook-core/src/service/scheduler/base.rs:201`. Ran, with a slow filter.
- The second says "Unable to create index.lock", although the branch was updated.
- Proposal: one lock for each project around `move_base`.

**7. The update waits for what a hook leaves running.** `crates/nook-core/src/run/update_base.rs:75`. Ran with 6 seconds; the end is read.
- A `post-merge` hook that starts a process in the background holds the output open, so nook waits for it. After 10 minutes it returns an error before line 56 looks whether the branch moved.
- Proposal: look at the branch also after a timeout.

**8. The details show a commit that does not fit the sentence.** `crates/nook-protocol/src/status.rs:321`. Ran.
- If the base moves while the agent works, nook takes it in. The details then say "Started at main, which is the same on GitHub" above the commit that was taken in later.
- Proposal: keep the first commit next to `base`.

**9. On the board of a group, one diverged project blocks `B` for the others.** `crates/nook-tui/src/update_base.rs:73`. Read.
- The first project that is behind *or diverged* is chosen, and a diverged one is always refused.
- Proposal: prefer projects with `can_update()`.

**10. Smaller things.** Read, except the count.
- `update_base.rs:35`: if the person switches branches between the list of worktrees and the merge, the other branch moves forward. Check `HEAD` right before.
- `subscription.rs:144`: each look starts 3 Git processes if the branch is behind (counted), every second for each client while a task runs. Nothing wakes it after a `git pull` in an idle project, so the line stays wrong.

**11. Corrections without a unit test.** Ran. I took these out, and no unit test of `nook-core` failed because of it:
- the wake-up of a subscription (`subscription.rs:179`)
- known commits after a crash (`recovery/left.rs:184`)
- GitHub's commit in an update of a task (`scheduler/update.rs:52`)
- `newest` in `start.rs:193`

## Checked and found right

- The other rows of the table, `develop` as default branch, one shared question, and the limit of 10 seconds.
- Changed, staged, untracked, and ignored files, also ignored directories, stay. So does a rebase.
- Updates in a shallow clone, with partial-clone settings, and with Git protocol 0 (simulated).
- Taking out `--no-autostash`, `--no-overwrite-ignore`, the order of answers, or the shared question makes tests fail.
- The board and the rounds do not wait for GitHub. New fields are optional in old records.
- The new texts exist in all languages; I read most of them.
- Tests: those of the protocol, the terminal UI, and the app's model pass. Other failures come from this container (no ssh, root); those I repeated on `main` fail there too.

## Not looked at

Trust and gates, the app for the Mac (it does not build on Linux), real GitHub and real LFS, submodules, file systems that ignore case, a fork with `upstream`, a merge or bisect that is going on, and a real kill in the middle.
