# Handover: the eight findings about #749

The branch starts from `origin/start-tasks-from-the-newest-base` (7e46765c, pull request #749). Each finding of `REVIEW.md` on `origin/claude/nook-review-nztfa9` is corrected.

## What changed

**1, 4, and 6: `B` (`run/update_base.rs` and the modules below it, `system/below.rs`)**

- `system/below.rs` opens each part of a path on its own and never follows a symbolic link. Every look at a file of the person, and every write, rename, and delete, goes through it.
- `need.rs` looks before the first change whether the disks have room for the copies, the new files, and one file beside an old one. If not, `B` refuses with the numbers.
- `before.rs` copies each file that the update changes, and the index, to `~/.nook/projects/<project>/update-base/copies`. `record.rs` writes down what the update is about to do, and `put-back.txt` with a command for each file. Git runs only after that, in a process group that is in the record too.
- If Git fails, each file is put back on its own: copied beside the old one, compared once more with what was seen, then renamed. An error for one goes on with the next. What is left is named, with the list and the first command, and the copies stay until the next `B` or the next start finds nothing left.
- `by_git.rs` takes a file as written by Git if it is the beginning of the blob without filters, if the filters make the blob from it, or if it is the beginning of what the filters print. A filter that hangs gets a minute for all files together.
- A killed nook: the next daemon (`Scheduler::finish_updates`) and every `B` first stop the Git of the record, if it is proven to be that one, and then put the files back. If the branch has moved, the update was complete. If another commit or branch is checked out, nothing is written, and the files that Git still shows as changed are named.

**2, 3, 5, and 7: the stop for the gates (`records/gates.rs`, `records/github_base.rs`, `repository/remote.rs`, `nook-protocol/src/stop.rs`)**

- A stop has a list of differences: the address without a login, the names of the settings, the default branch, and the `nook.toml`, each with what it was and is. Starting the project agrees to exactly these.
- What cannot be read is unknown, and everything that counts later differs from it.
- A `nook.toml` that counted and was never on GitHub must not stop counting unnoticed.
- Logins are left out of the comparison.

**8: looks (`service/scheduler/base/look.rs`, `repository/kept.rs`)**

- One loop for each project tells all clients. After errors the pause grows from 2 s to 1 min.
- The caches have 16 answers for each repository instead of 64 for all. "No default branch" and a `nook.toml` that is not valid are kept too, and alternates are read by nook itself.

`BaseStatus` has the new field `unfinished`, and `WhyNotUpdated` the new variants `no_room` and `earlier_unfinished`; `unfinished` has `list` and `command` in addition. All clients get the sentences from `nook-protocol`.

## What I decided

- **A file that nook cannot prove to be from Git stays.** Also if only its permissions differ.
- **If somebody staged other files meanwhile, nothing is put back,** as before. All files are named and the copies stay.
- **A lock of the index is deleted only by the nook that has just killed that Git.** The next nook cannot tell it from the lock of a Git of the person, so it names the lock with the command.
- **If the worktree is gone, and Git doesn't list it anymore, the copies go.** If Git still lists it, such as on a disk that is not there, they stay.
- **What a hook leaves running is not stopped** after an update that ended, as before. After a kill of nook, everything in the group of that Git is stopped.
- **A record that cannot be read** makes `B` refuse with its path, and nothing is deleted.
- **After errors, a client can see an old state for up to a minute.** Every change through nook leads to a look at once.
- **Stops that can surprise once:** an `http.extraHeader` that is emptied; gates of your own that were squash-merged while a task ran; a `github-base.json` that cannot be read; a first commit in an empty repository that a lead made.
- If nook cannot write `github-base.json` for a lead, only the log says so.

## What I ran

On Linux x86-64, in a container as root. `nook-cli`, `gui/`, and the small crates ran before the last commit of code, which adds tests and moves a log line. What needs a normal user ran as another user, `tester`, with a umask of 022 where a test compares modes.

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: clean.
- `nook-core`, unit tests, as `tester`, at the last change of the code: 2680 passed, 3 ignored. In the first run, `merge_by_itself::without_a_connection_a_round_looks_at_the_base_branch_for_one_task_only` failed. It fails on 7e46765c too: since #749, a round fetches once more, for the next task, and the test did not count that. I corrected its two numbers.
- `nook-core`, other tests, as `tester`: 276 passed, 2 failed, only because Git refuses a repository of another user. As root, both pass.
- `nook-cli`, all tests, as `tester`: 709 passed, 56 failed, 8 ignored. Each of the 56 passed afterwards: two after I corrected the golden files of `nook status --json`, which lacked the new field `unfinished`, and the others unchanged, once `ssh` was installed and the tests ran as the owner of the built program (root, and three of `update` as `tester`, because they need a directory that cannot be written to or a umask of 022).
- End-to-end (`e2e_script -- --include-ignored`), as root with `ssh`: 5 passed.
- `nook-tui`: 1447 passed. `nook-protocol`: 275 passed. `nook-words`: all passed. `nook-client`, as `tester`: 211 passed.
- `gui/` without `nook-app`: format and clippy are clean, and all tests passed. Two of `nook-app-link` (`tests::store`) fail as root, because root can write everywhere, and pass as `tester`.
- Mutants of the changed lines (`scripts/mutants.py build 7e46765c`, then `reach`, `try`, and `report` as `tester`): with all 6109 tests, 295 of 307 were caught. For the other 12 I added tests, or took out the function. After that I built the mutants again and tried them only with the 113 tests of the update, of `scheduler::base`, and of the supervisor: none in these files is left. I did not repeat the run with all tests. The script leaves out 7 in `begins_with` (`by_git.rs`), because it cannot try functions that return an unnamed type.

## What is missing

- **Nothing here ran on a Mac.** `system/below.rs` type-checks for `aarch64-apple-darwin`; the rest and the app (`gui/apps/desktop`) were not built. Try there:
  - an update that fails (a `reference-transaction` hook that exits with 1), with files that have a resource fork and extended attributes, such as tags of the Finder;
  - the same with two files that differ only in case, on a disk that ignores case;
  - killing the daemon while such a hook runs: the next daemon has to stop that Git and put the files back;
  - how long the copies take for an update with many or large files. They are not clones of APFS.
- ACLs and file flags (`chflags`) of a file are not kept when it is put back. The standard library kept them before, by path. To do it on open files needs `fcopyfile`, which needs `unsafe`. Git does not keep them in an update either.
- A Git that is killed with `SIGKILL` while it moves the branch can leave `HEAD.lock` or the lock of the branch. Git names that file with its next command; nook does not delete it.
- With refs in the `reftable` format, a look still starts Git, because nook cannot read these files.
- Without an index file in the clone, a failed update can leave the one that Git wrote, because there is no old one to put back. I found this by reading and did not try it.
- The texts in ja, es, fr, and de are mine, and no native speaker has read them.

## Look at first

1. `run/update_base/before.rs`: `Restore::run` and `put_back`, the only code that writes files of a person.
2. `Update::finish_earlier` in `run/update_base.rs`: when the copies are deleted.
3. `records/gates.rs`: `change` and `is_from_github`.
4. The sentences in `nook-protocol/src/base.rs` and `stop.rs`.
