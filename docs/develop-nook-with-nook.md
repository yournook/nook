# Develop nook with nook

This page takes a change to this repository from an issue to a merged pull request. For a project of your own, read [The first task in your own project](first-task.md) instead. You can work in [the terminal UI](terminal-ui.md), which `nook` opens in your clone, or with commands, and switch between them at any time. The [nook.toml](../nook.toml) defines the agent, the gates, and the rules.

## Before the first task

1. Prepare [what every project needs](first-task.md#what-has-to-be-there). The agent here is Claude Code.
2. [Install the last release of nook](install.md). Tasks do not replace this copy, because each one builds in its own worktree. What they build cannot reach your tasks either, see [below](#try-a-build).

3. Install [cargo-nextest](https://nexte.st), which runs the tests of the gate `test`, in the version that `CARGO_NEXTEST_VERSION` names in [ci.yml](../.github/workflows/ci.yml). Without it, the gate fails and prints this command. If a task changes only the code of `nook-cli`, `nook-client`, or `nook-tui`, the gate skips the unit tests of `nook-core`, because such a change cannot affect them. CI always runs every test.

   ```sh
   cargo install cargo-nextest@<version> --locked
   ```

4. In your clone, run `nook init`. It keeps the existing `nook.toml`.

The [nook.toml](../nook.toml) also turns on [one automatic retry](resume.md#automatic-retries), the [removal of the build output](security-model.md#what-nook-protects) of tasks that nobody uses, and the [tasks from the label `nook`](terminal-ui/issues.md#tasks-from-a-label), whose [state nook writes into the issue](terminal-ui/issues.md#the-state-of-a-task-on-its-issue). A task needs about 10 GB while it builds, and 3 of them run at once. So require more free space than the default before a task starts: set `min_free_disk = "12GB"` in your own `~/.nook/nook.toml`.

The daemon reads your login shell when it starts. If you change your `PATH` or your Rust toolchain, run `nook daemon stop`. The next command starts the daemon again.

## Run a task

1. Start the task in one of the two ways below. As the scope, name the files you expect to change. nook names the branch after the issue. The task starts from `main` on GitHub and uses the `nook.toml` there, unless your local `main` has commits of its own.
2. Follow the task on the board, or with `nook status <task-id>`.

This repository has no changelog, so do not add a `CHANGELOG.md`. Release notes are written from the subjects of the commits, so each subject has to say what changed for a user. The commit that nook makes gets the title of the task as its subject.

### From the terminal UI

Press `n`, and then `ctrl+t` to [choose the issue](terminal-ui/issues.md). Its title and text become the prompt, and its title also becomes the [name of the branch](terminal-ui/issues.md). The agent cannot read GitHub, so add anything else it needs, such as a comment on the issue. `tab` moves to the branch and the scope, and `enter` starts the task.

To talk to the agent instead, turn on [`Talk with the agent`](terminal-ui/talking.md) in the same dialog.

### From the commands

```sh
nook run --issue 123 \
    --scope "crates/nook-cli/**" --scope docs/status-json.md \
    "Do not change the output without the flag."
```

Read the issue on GitHub first. [Its title and text](terminal-ui/issues.md) become the prompt, followed by the text you give in the command, which is optional. The agent cannot read GitHub, so add anything else it needs, such as a comment on the issue. `--branch` gives the branch another name.

The title of the issue also becomes the title of the pull request and the subject of each commit that nook makes. A later run adds its number, as in `Add --example to nook status (run 2)`. If the issue's title does not say what changes for a user, give a better one with `--title`. Without `--issue` and `--title`, nook uses the first line of the prompt, which is written for the agent. Commits that the agent makes itself keep their own subjects.

To find the commits that nook made for a task, search for the line that ends each of them, for example with `git log --grep '^Nook-Task: 12$'`.

To talk to the agent instead, add `--interactive`.

## Decide

[Read the result](first-task.md#read-the-result) explains the four states and what to do in each of them. You can also do the following:

- **Add a text when you run a failed task again,** with `T` in the terminal UI, or with `nook task retry <task-id> --prompt "..."`. The agent also gets the first prompt, so write only what you want to add.
- **Let the agent continue the same conversation** after an interruption or for a small correction, with `t` in the terminal UI, or with [`nook task resume <task-id> "..."`](resume.md).
- **After the error `usage limit`,** you don't have to do anything: nook [resumes the task](terminal-ui/usage.md#a-task-that-waits-for-its-limit) once the limit is over. If it does not, `nook status` says why.
- **Talk with the agent** about a task in any of these states: open its details [in the terminal UI](terminal-ui/talking.md#a-conversation-about-a-task-that-has-stopped) and press `i`.
- **Read the log of an earlier run** with `nook task log <task-id> <gate> --run 1`. Without `--run`, you get the log of the latest run that has the gate. The command works for `agent` and `setup` too.

## Follow the pull request

nook opens [the pull request](first-task.md#the-pull-request) on its own. [Pull requests](terminal-ui/pull-requests.md) has the details, including how to turn this off.

1. Find the pull request in the details of the task, or in `nook status <task-id>`. If nook could not push the task or open the pull request, you find the reason there too. If the reason says that nook tries again, you don't have to do anything. Otherwise, fix the cause, and press `p` in the terminal UI or run `nook task pr <task-id>`. If you turned the automatic push off, do the same for each task that passed.

   ```sh
   nook task pr 12
   ```

   The command prints what it pushes and where, does not ask for confirmation, and ends with the address of the pull request. `--title` replaces the title of the task, and `--draft` opens the pull request as a draft. `p` does the same after a dialog.

2. Complete the description on GitHub. The text begins with `Closes #123.` if you started the task from the issue, in the terminal UI or with `nook run --issue`. Otherwise, add that yourself. Say what changed and why.
3. If CI or the review asks for a change, let the agent make it. When the task has passed again, nook pushes the new commit to the same pull request. If automatic pushing is turned off or failed, use `p` or `nook task pr <task-id>`. nook does not push commits that you make on the branch yourself, because the gates did not run on them.
   - In the terminal UI, press `i` in the details and talk to the agent. nook [tells it](terminal-ui/pull-requests.md#after-the-pull-request-is-open) what is wrong.
   - On the command line, let the agent [fix what is wrong](terminal-ui/fix.md#from-the-command-line). nook gives it the logs of the failed checks, the commit to merge if there is a conflict, and the comments of a review that requests changes. `--prompt "..."` adds a text.

     ```sh
     nook task fix <task-id>
     ```

   - If the command says that there is nothing to fix, for example because a review only comments, drop the task and then retry it. A task that passed cannot be retried directly. Its branch stays, and the agent continues from there. Describe what is wrong in the prompt.

     ```sh
     nook task drop <task-id>
     nook task retry <task-id> --prompt "..."
     ```

   If the check "Mutants" failed, see [The mutation tests](#the-mutation-tests).

4. Merge the pull request with `m` in the terminal UI, with `nook task merge <task-id> --pr <number>`, or on GitHub. After the merge, nook closes the task on its own and removes its worktree, which holds several gigabytes of build output. It deletes the local branch too, unless the branch has something that was not merged. In that case, the reason in `nook status <task-id>` says why the branch is still there. `B` or `nook project update-base` updates your local `main`.

## Try a build

Only the release workflow makes a release. Everything else is a build for developers, including what `cargo install` puts into `~/.cargo/bin`. Such a build says so, and names its commit:

```console
$ target/debug/nook --version
nook 0.1.0 (build for developers, 97b85869aa1c)
```

It doesn't update itself, and doesn't ask for a newer version. Build it again instead.

It does not open your own `~/.nook` by itself, so that it changes neither the tasks nor the database of the nook that you work with. Give it a directory of its own:

```sh
export NOOK_DATA_DIR=/tmp/nook-dev
target/debug/nook daemon start
target/debug/nook daemon stop
```

- **Set the variable for one command or one shell,** and never in the profile of your login shell. Every build takes the directory that it names as meant, so each one would open the same tasks. Your installed nook would use it too.
- **The path must be absolute and short.** The daemon has its socket there, and the path of a socket is limited to about 100 bytes. A `nook.toml` can't set the variable.
- **With `nook --host`,** it counts only on your machine. On the other one, its own environment decides.
- **The agents keep your logins,** which they would not with another `HOME`. With another `HOME`, you don't need the variable, because its `.nook` is another one. The tests and the scripts do that.
- **The agents of this daemon get the variable too.** So don't set it to your `~/.nook` while you work on nook: that says that you mean it, and then every build that an agent starts opens your own tasks.
- **Stop the daemon before you start another build in the same directory.** Between two releases, the database and the protocol can change [without a new version](releases.md#raise-the-versions-of-the-formats), so an old daemon would not notice that it is out of date, and a build may not read the tasks of an earlier one. If it says so, delete the directory.

## The check from end to end

The script [e2e.sh](../scripts/e2e.sh) checks that the parts of nook work together. Each case has its own daemon and its own repositories, so they all run at the same time and do not touch your tasks. The agents and GitHub are fake, so a run costs nothing. CI runs all cases, but no gate does.

The script needs `git` and `jq`. The cases of the lead, whose names begin with `lead`, also need `script`, which gives them a terminal. The case `ssh` needs `script` too, and OpenSSH with its server. It starts the server on its own port with its own keys. It does not use your `~/.ssh`, and you don't have to turn on the SSH server of your machine.

```sh
scripts/e2e.sh                     # all cases, with the code as it is in your clone
scripts/e2e.sh --list              # the names of the cases
scripts/e2e.sh given-up issues     # only these cases
scripts/e2e.sh --claude            # only the case `push`, with the real Claude Code
```

`--claude` uses your login and your tokens. CI never does that, so run it before a release or after an update of Claude Code.

If a case fails, the script prints what it expected, the output of the case, and the end of the daemon's log. At the end, it stops every process that it started and deletes its files. With `--keep`, the files of a failed run stay. The script fails if a case left a process behind.

If your machine lacks something that only some cases need, the script prints `LEFT OUT` and the reason for each of them, and they do not count as passed. With `--all`, which CI uses, the script fails instead.

## The nightly run

Every night, CI runs all tests on `main`, including on macOS and with the oldest Git, which no pull request does. If a job fails, CI opens an issue, "The nightly run of CI failed", with the jobs, the steps, and the tests. While the issue is open, CI adds each further failure as a comment. The author of the issue is `github-actions[bot]`, so [nook asks you before it makes a task of it](terminal-ui/issues.md). Close the issue once the cause is fixed.

## The mutation tests

For each pull request, CI makes small changes to the lines of code that the pull request changes, such as `<` to `>`. Each such change is a mutant, and the tests of all packages have to notice it. No gate does this, because it would slow down every task on your machine.

The check "Mutants" has the result. Its summary counts the mutants and lists each one that no test noticed, with its file and line. The check fails if a mutant was missed or not tried, or if a test did not pass without a mutant. It passes if the change has no mutants, such as one that touches only documentation.

A missed mutant doesn't always mean that a test is missing. For each one, let the agent ask these questions in order:

1. **Is the code needed?** If nothing needs it, such as a condition that can never be true, remove it. Code that guards against a rare failure is needed, even if no test reaches it yet.
2. **Does the mutant change what the program does?** If not, no test can notice it. Simplify the code so that the mutant is gone. If that makes the code worse, leave it, and say in the pull request why nothing changes.
3. **Otherwise a test is missing.** Write one that checks the behavior, not how the code is written.

The workflow has no way to exclude a mutant that no test can notice, or whose test is not worth writing. The check stays red, and the owner of the repository decides what to do.

These are left out on purpose:

- **Code that only shows something,** such as `nook-tui` and the texts of `nook status`. Its golden files are compared instead. `scripts/mutants.py` names these files. Every other file is tried, including new ones.
- **Another text, no text, another sum, and a field that is left out.** Among the 54,106 mutants that the pull requests of Phase 4 tried, these were missed again and again and never revealed a fault. So a limit, such as a number of retries or a size, needs a test right at the limit.
- **What cannot be tried.** There are three kinds:
  - Code that Linux does not compile, because CI tries the mutants there. Such code is in a file of its own, such as `system/left/macos.rs`, which `scripts/mutants.py` names.
  - Four mutants in `supervisor.rs` that make a test kill every process of the user, and so the run itself. The tests do notice them, as a manual try in a container showed. A test compares the script with this list, so that nothing is added unseen.
  - Mutants in a `const fn`, which the compiler runs, and in a few functions that return `impl Trait`. The summary lists them under "Left out".

`scripts/mutants.py` works in three steps, each with its own jobs in CI. The more mutants there are, the more jobs try them, from 6 to 14:

1. **Build.** All mutants go into one build of the tests. Each one is an arm of a `match` in its function, and a number that a test gets when it starts selects the active one. So the code is built once instead of once per mutant. [`cargo-mutants`](https://mutants.rs) only lists the mutants. Those that do not compile are left out and counted as "Unviable".
2. **Reach.** Each test runs once without a mutant and notes which places with mutants it reaches. A place is a function, or the statements, the arm of a `match`, or the part of a condition in it that has the mutant. A test that fails here would seem to notice every mutant, so in that case "Mutants" fails, whatever the other tests found. These are also the tests of the pull request, so "Check (ubuntu-latest)" fails too. The log of the job "Test the change" has the output of the failed test.
3. **Try.** Each mutant runs with the tests that reach its place, in this order:
   - tests whose names include the mutant's module, or the module around it
   - tests that noticed another mutant of the file
   - the fastest tests, alternating with those that reach the most of the file

   This goes on until the tests have taken four minutes together, and longer while the job has not taken four minutes yet. The first test that fails twice in a row has noticed the mutant, and the log of "Try mutants" names it. A test that takes 20 seconds and 10 times longer than without a mutant is stopped, and that also counts as noticing the mutant.

To run them on your own machine:

1. Install the tool, in the version that `CARGO_MUTANTS_VERSION` names in [ci.yml](../.github/workflows/ci.yml).

   ```sh
   cargo install cargo-mutants@<version> --locked
   ```

2. Run the script on the branch, and name the branch it started from.

   ```sh
   scripts/mutants.py main --jobs 4
   ```

The script works in a copy of the code, in `target/mutants`, so you can keep working. It also tries your uncommitted changes, but a new file only after `git add`. When it ends or you stop it, the script stops every process that the tests left behind and deletes their temporary files. If something kills the script itself, a directory `/tmp/nkm.…` stays, and you can delete it.

A test that fails now and then costs a run of CI later. `scripts/new-tests.sh main` runs only the tests that are new on the branch, three times each.
