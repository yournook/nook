# Handover: the findings 1, 4, 6, and 8 of the review of #714

This branch starts from `claude/nook-solo-work-qbirad`, where the findings 2, 3, 5, and 7 were done, and has `origin/main` merged into it.

## What changed

**An update of the base branch loses nothing (1, 4, 6).** `crates/nook-core/src/run/update_base.rs` and the files below it.

- Before Git starts, nook compares the files with and without filters, looks whether the disks have room, copies each file that the update changes to `~/.nook/projects/<project>/update-base/copies`, and writes down what it is about to do.
- If Git fails, is killed, or takes too long, nook puts every file back. It goes on after an error and names each file that is left.
- If the daemon is killed, the next one finds the record and does the same. It waits until a Git that still runs has ended.
- `crates/nook-core/src/system/below.rs` opens each part of a path by itself and never follows a symbolic link. It writes beside the file and renames.
- `unfinished` is new in the status of a project (additive). The board of the terminal UI and of the app says that files are left. `nook status` names each one with the command that brings it back.

**One look at the base branch for all clients (8).** `crates/nook-core/src/service/scheduler/base/look.rs` and `crates/nook-core/src/repository/recent.rs`.

- All clients of a project share one look every 2 seconds. After an error the pause doubles, up to a minute.
- The cache keeps 4 answers for each repository, for any number of repositories. A look where nothing changed starts no Git, also with alternates and without a default branch.

**The test that failed on main.** In one round, a remote that did not answer is not asked again (`crates/nook-core/src/service/scheduler/follow/fetches.rs`). "Connection refused" now gives 1 try, as the test wanted. For "Permission denied" the number in the test went from 2 to 3: that is an answer, so the question for the tasks that start next (new in #714) and each of the two tasks that could be merged ask once.

## What I decided

- **The copies are not forced to the disk, the record is.** After a loss of power a copy can be incomplete. nook never uses one whose size differs from the record, and the content is also in Git, because an update is refused where a file differs from its commit.
- **A Git that the killed daemon left is not killed.** Git and its hooks hold a lock on `update-base/said`. Until it is free, nook puts nothing back, and `B` says that Git still works. A program that a hook leaves running and that keeps its stderr holds this lock too.
- **Who goes on by hand wins.** If the branch is at another commit, something else is checked out, or the worktree is gone, nook deletes the record and the copies.
- **To keep another version of a file that is left, commit it.** Otherwise `B` tries again to put the old one back.
- **`index.lock` is removed only if** nook killed that Git, the file is the beginning of nook's own copy of the index, or it is older than the last file that Git wrote.
- **No command is offered** for a path with characters that a screen would show otherwise.
- **A record that nobody can read stays,** with its copies. The update is refused with an error that names it.
- **The look for room** counts files as Git stores them. What a filter makes of them, such as Git LFS, and what a partial clone has not fetched is not known before. If the disk gets full then, the files are put back.
- **A new client joins a look that runs,** so what it sees first can be 2 seconds old, or up to a minute after errors. What nook itself changes is told at once.

## What I ran

On Linux x86-64 in a container, as a normal user unless it says otherwise.

| What | Result |
| --- | --- |
| `cargo fmt --all --check` | passed |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | passed |
| `cargo nextest run --workspace --locked`, all 6134 tests | 6111 passed and 23 failed: 21 because the container had no `ssh`, 2 because recorded output had no `unfinished` yet. All 23 pass now, with `ssh` installed and the output recorded again. I did not repeat the whole run after that: only tests and recorded output changed. |
| `cargo test -p nook-cli --test all --locked e2e_script -- --include-ignored` | passed, every case |
| `gui/` without `nook-app`, `cargo test --workspace --exclude nook-app --locked` | passed. As root, two tests of `nook-app-link` fail, because root can write into a read-only directory. |
| `scripts/mutants.py origin/main` | still running when this was written |
| By hand as root, a clone on a disk of 12 MB | No room: refused, nothing changed. Full in the middle: one file could not be put back, was named with its command, and was put back by the next `update-base` once there was room. |

Two tests failed once and passed each time after that:

- `status::the_tasks_of_each_release_are_the_same_after_an_update` showed once, in the full run, that GitHub did not answer (`Permission denied (os error 13)`), and passed 7 times alone. It seems that the daemon sometimes asks before the status is read. I did not look further.
- `tests::revoking::a_revoked_device_is_cut_off_in_the_middle_of_a_subscription` of `nook-app-link` failed in 1 of 3 runs. This branch does not change that crate.

## What is missing

- The app for the Mac is not built: `gui/apps/desktop/src/screens/board.rs` now calls `about_base`.
- To try on a Mac:
  - `cargo test -p nook-core --lib -- update_base below base::` and `cargo test -p nook-cli --test all -- update_base`. The second one kills the real daemon in a hook of Git.
  - An update that renames `Code` to `code` on a disk that ignores case, and one that fails after it.
  - A file with extended attributes and one with a resource fork, in an update that fails. They are copied as far as the system allows, and an error there is ignored.
  - Large files: a copy is a full one now, not a clone of APFS, so it takes time and room.

## What to look at first

1. `run/update_base/before.rs`: the order of copies, record, and Git, and when the record is deleted.
2. `run/update_base/touched.rs`: what nook puts back, and when it leaves a file alone.
3. `run/update_base/index.rs`: when `index.lock` is removed.
4. `system/below.rs`: no access through a symbolic link.
5. `service/scheduler/base/look.rs`: the end of a look while a new client joins.
