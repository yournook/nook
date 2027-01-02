# Review of `start-from-the-newest-base`

Early version: the work goes on.

**Verdict: after corrections.** Findings 1 to 4 should be corrected first.

1. An update that Git begins and cannot finish leaves the files of the new commit in the clone, and the next `B` calls them changes of the person (`crates/nook-core/src/run/update_base.rs:48`). Ran it, with a required filter that fails, as Git LFS does offline.
2. `docs/task-model.md:93` names `base` under `[pull_request]`. The key is under `[worktree]`. With the documented one, `nook.toml` is not valid, and every task ends in an Error. Ran it.
3. If GitHub's `nook.toml` turns `take_in_base` off while the clone is behind, GitHub is never asked again, and the gates stay those of that commit. Ran it.
4. If the newest `nook.toml` names another base branch, the first task starts from the old one here and says that GitHub has no such branch. Ran it.
