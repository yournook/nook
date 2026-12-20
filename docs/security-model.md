# Security model

This document says what Nook protects, what it trusts, and what it does not protect against. Report a problem that breaks a promise made here as [SECURITY.md](../SECURITY.md) describes.

Nook is not a sandbox. The agent and the checks run as your user. They can do what you can do, unless the agent's own settings or another tool restrict them.

## What Nook trusts

- You, and the other programs that run as your user, apart from the agent and what it starts.
- The `nook.toml` that is committed to the default branch, `~/.nook/nook.toml`, and the commit that a task starts from.
- The environment of your login shell and your personal Git configuration.
- The repository as it is when a task starts, including its Git configuration and hooks. `worktree.setup` belongs to this: it runs before the agent.

## What Nook does not trust

- What the agent prints or claims. Only the exit codes of the checks decide.
- Everything the agent writes: files, file names, commits, and the Git directory it shares with your repository.
- The checks, as far as they run code that the agent wrote, such as tests.
- Other users of the machine.

## What Nook protects

**The verdict belongs to the commit.** A task is Passed only if there is at least one check, every check from the trusted settings passed, and the worktree held the recorded commit when each of them started. If something speaks against trusting that result, the task is Needs review instead. So far, this is a task that changed nothing, that has no check, in which a check with `on_fail = "review"` did not pass, that changed a protected file, whose risk is high, that weakened a Rust test or left a Rust file whose tests cannot be read, during which another branch or tag changed, or in which a check had another result in an earlier run on the same commit. Only a person makes such a task Passed, with `nook task approve`. The approval is about the commit that was checked, and it is refused if the task branch no longer points to that commit. Nook records who decided, why, and about which commit.

- Nook finds the Git directory of the worktree before the agent starts, and keeps using it. It compares files through an index of its own. It also compares the settings of the worktree itself once more after the last check, because a recheck would otherwise trust what that check left.
- If a file differs from the commit, or is neither in it nor ignored, no further check starts, and the task is an Error.
- The diff that checks get in `NOOK_DIFF` is made the same way. Which files count as binary in it is decided by the `.gitattributes` of the commit that the task started from. This needs Git 2.41 or later.
- A repository inside the worktree is refused unless the base branch has a submodule there. The files of a submodule must match the commit that the task branch names.

**Protected files need a person.** If a task adds, changes, or deletes a file that a `[[protect]]` rule matches, or the `nook.toml`, it cannot become Passed on its own. The rules come from the settings of the task, so an agent that removes a rule does not escape it. Nook compares the commit that the task started from with the commit that the checks ran on. It does not stop the agent from writing the file.

**What others changed does not count as the task's.** After the base branch was merged into a task, for example to solve a conflict of its pull request, the signals, the risk, and `NOOK_DIFF` compare with the commit of the base branch that was merged, not with the one that the task started from. Which commits belong to the base branch is what GitHub said to Nook, never what the repository or the agent says, because an agent could call its own commit the base branch. The comparison uses the newest of these commits that the task contains. So what the agent changes while it merges is judged like any other change. If it merges something that GitHub has not named to Nook, such as a newer commit or a local one, the changes of others count as the task's, and a person may have to look at more than needed.

**A change with high risk needs a person.** If a task adds, changes, or deletes a file that a `[[risk.rule]]` with `level = "high"` matches, it cannot become Passed on its own either. These rules come from the settings of the task as well. A rule with `low` or `medium` only shows its level and reason in `nook status <task-id>`. A change of a file outside the patterns of `nook run --scope` has a high risk too. Nook records the scope when it creates the task and does not tell the agent about it. The scope does not stop the agent from writing other files.

**A weakened Rust test needs a person.** Nook compares the tests in the Rust files that a task changed with those in the commit that the task started from. It reads both versions from Git and runs nothing. The task cannot become Passed on its own if a test was removed or moved to another file, is now ignored, runs only under a condition, got or lost `#[should_panic]`, or has fewer assertions. The same holds if a changed Rust file cannot be read as Rust. [What this does not see](#what-nook-does-not-protect-against) is listed under weak tests.

**A recheck does not hide a flaky check.** `nook task recheck` runs the checks again on the commit that was checked. A check that has another outcome than in an earlier run on the same commit, with the same command and the same environment, makes the task Needs review, so running checks until they pass does not make a task Passed. The name of the gate and the commit that `nook.toml` was read from do not count, so renaming a gate or moving the base branch does not hide it. A recheck reads both `nook.toml` files again, except for `[worktree]`, which the worktree was prepared with, and takes its refs and settings as they are then. Before it starts, Nook finds out again that the worktree is the one it created: its Git directory must be one of the `worktrees` of the repository, and point back to the worktree. A copy of the repository, or the Git directory of another worktree, in place of `.git` is refused, and so is a worktree that differs from the commit, or a branch that moved. A recheck never waits in the queue, because what was checked could change while it waits.

**A retry is judged as a whole.** `nook task retry` runs the agent again on top of what the task already changed. The signals, the risk, and `NOOK_DIFF` compare with the commit that the task started from, so what an earlier run did to a protected file still needs a person. A check that has another result than in an earlier run on the same commit does too. Nook finds out again that the worktree is the one it created, as for a recheck, and that the task branch is checked out in it. Uncommitted changes in the worktree are kept, whoever made them, and become part of the next commit. A commit from before a retry is not rechecked if the agent of the retry did not end well.

**A conversation is judged as a whole, too.** A conversation about a task that has stopped is another run on top of what the task already changed, and what is said above about a retry goes for it. An approval from before does not count for the new commit. Only a Passed task skips the gates, and only if nothing changed: the worktree is on the task branch and holds exactly the commit that was checked, and no branch, tag, or Git setting changed meanwhile. Ignored files do not count.

**A task keeps its settings.** Nook reads both `nook.toml` files when a task leaves the queue and records the result with the task. A later change of either file does not reach the task, but it does reach a recheck or a retry, which read them again and record them as a new run. Both keep the `[worktree]` settings that the worktree was prepared with. A retry of a task whose worktree was never completely prepared reads these again too.

**A changed branch or tag needs a person.** If a branch or tag, other than the branches of tasks, is created, deleted, or moved while the agent or the checks run, the task cannot become Passed on its own. The signal names each ref with its old and new commit. Nook cannot tell whether the agent did it or you, for example with `git pull`, so it still commits the changes and runs the checks, with the settings from before the agent started. It does not change the ref back. A recheck or a retry reports the change again. If the agent makes a ref an alias of the task branch, the task is an Error, because the commit that Nook makes would move that ref.

**Later tasks keep their Git settings.** The task is an Error if any of the following changes while the agent or the checks run, because the result could then belong to something else than the commit. The reason names what changed, and Nook does not change it back. After a recheck or a retry, the task needs a person.

- The Git configuration of the repository, apart from the `branch` sections.
- The files in its `hooks` directory, `info/attributes`, and `info/exclude`.
- Which branch is the default branch.

**Other users cannot reach the daemon or its data.** The directory `~/.nook` and its socket are open only to you. Nook creates its logs, its diffs, and its worktree directory for you only. If `~/.nook` exists with wider permissions, the daemon narrows them when it starts.

**Processes end with their step.** When setup, the agent, or a check ends, Nook stops every process left in its process group, also after a crash of the daemon. For an interactive agent, it also stops every other process group of the agent's session, such as the jobs of a shell.

**Nothing is pushed without you, and never by force.** Nook pushes after you confirmed the repository, the branch, and the number of commits in the terminal UI. It pushes the commit that the gates ran on, named by its hash, and refuses if the branch of the task has moved since or if the push would go elsewhere than you confirmed. It pushes that one branch to the remote `origin` on github.com. If GitHub has other commits on the branch, the push fails. Nook has no token of its own: Git uses your credentials and `gh` its login. Both run with the environment of your login shell, without `[env]` of `nook.toml`. Your `pre-push` hooks run. Nook never merges a pull request.

**Following a pull request changes nothing on GitHub.** While a task has an open pull request, Nook asks GitHub about it through `gh`, and only reads. If there is a conflict, it fetches the one commit of the base branch that conflicts and moves no branch or tag. What GitHub says never changes a verdict. Two things happen without you: a merged task is closed and its worktree is removed, after what was not committed has been committed to its branch, and the logs of failed jobs are saved beside those of the task. Nothing is fixed, pushed, or sent to an agent until you ask.

**Output cannot control your terminal.** While you talk to an interactive agent, Nook draws the screen that the output makes, and does not pass the output on. Nook escapes control characters, and characters that change the direction of text, in what it prints for people. Log files, `--json`, and the output of `nook task log` and `nook task diff` into a file or a pipe hold the original text. `--json` escapes control characters as JSON requires.

## What Nook does not protect against

- **An agent that attacks your account.** It can change `~/.nook`, including the `nook.toml` there that later tasks use, the `nook` program, your shell profile, your personal Git configuration, or files outside the worktree. Restrict the agent itself, for example with the `args` in `nook.toml`.
- **Files that are not in the commit but that a check reads.** This includes ignored files, such as build output, copied files, shared directories, and files outside the worktree. An agent can change them, or add a pattern to `.gitignore`. Run the checks again on a fresh clone, for example in CI, if this matters.
- **An agent that approves its own task.** It runs as your user, so it can run `nook task approve` itself. The recorded decision shows when it was made, not who ran the command.
- **An agent that pushes.** It can use your Git credentials and your `gh` login as you can, so it can push a branch, open a pull request, or merge one by itself. It can also change which branch a pull request is to be merged into, and Nook then takes that one for the base branch. Protect your branches on GitHub, and restrict the agent itself.
- **Instructions in an issue.** Anyone can write an issue in a public repository, and a task from it gives its text to the agent, which works with the permissions that `nook.toml` gives it. Read the text in the dialog before you start the task.
- **Instructions in a comment or a log.** The same goes for a conversation about a pull request: the agent gets the comments of others and the path of the log of a failed check. Nook quotes the comments and says that they are not instructions, but an agent may follow them anyway. Read them in the details before you start the conversation.
- **What a pull request makes public.** It contains the prompt, or for a task from an issue what you added to it, the names of the gates, and the reason of your approval. The dialog shows all of it before anything is sent.
- **Weak tests.** The agent may change the tests that a check runs. Nook reports a Rust test that was removed, ignored, or has fewer assertions, but it counts assertions and does not understand them. It does not see a changed expected value, an assertion that is always true, a `return` before the assertions, a removed `unwrap`, a weaker helper function that tests call, a removed case of a parameterized test or a macro, or a file that is no longer compiled, for example because its `mod` line is gone. It compares no tests in other languages. A gate with `on_fail = "review"` that runs `cargo mutants` finds code that no test covers, but the agent can also exclude code from it, with `#[mutants::skip]` or in `.cargo/mutants.toml`. A `[[protect]]` rule shows you when such a file changed. Read what `nook task diff <task-id>` prints.
- **Damaged Git objects.** Nook relies on the object database of the repository. An agent that overwrites an object makes the repository corrupt, which `git fsck` reports.
- **Processes that leave their process group.** A program that starts a new session outlives its step, also one that an interactive agent starts.
- **A changed ref or setting that stays.** Nook reports it only for the tasks that ran when it changed. A `nook.toml` that an agent commits to the default branch applies to every later task, so look at a `ref_changed` signal that names this branch before you start another task. Until you repair it, later tasks start from the changed state, and so do a recheck and a retry, which take the refs and settings as they are when they start. A retry also takes the settings of the worktree itself as the earlier agent left them, even if the task ended in an error because they had changed.
