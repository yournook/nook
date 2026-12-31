# Develop nook with nook

For a project of your own, read [The first task in your own project](first-task.md). This page takes a change to this repository from an issue to a merged pull request. You can do it in [the terminal UI](terminal-ui.md), which `nook` opens in your clone, or with commands, and change between them at any time. The [nook.toml](../nook.toml) has the agent, the gates, and the rules.

## Before the first task

1. Prepare [what every project needs](first-task.md#what-has-to-be-there). The agent here is Claude Code.
2. Build `nook` from `main` and install it. Tasks do not replace this copy, because each one builds in its own worktree.

   ```sh
   cargo install --path crates/nook-cli --locked
   ```

3. Install [cargo-nextest](https://nexte.st), which runs the tests of the gate `test`, in the version that `CARGO_NEXTEST_VERSION` names in [ci.yml](../.github/workflows/ci.yml). Without it, the gate fails and prints this command. If a task changes only the code of `nook-cli`, `nook-client`, or `nook-tui`, the gate leaves out the unit tests of `nook-core`, which that cannot affect. CI always runs every test.

   ```sh
   cargo install cargo-nextest@<version> --locked
   ```

4. In your clone, run `nook init`. It keeps the `nook.toml` that is there.

The [nook.toml](../nook.toml) also turns on [one automatic retry](resume.md#automatic-retries), the [removal of the build output](security-model.md#what-nook-protects) of tasks that nobody uses, and the [tasks from the label `nook`](terminal-ui/issues.md#tasks-from-a-label), whose [state nook writes into the issue](terminal-ui/issues.md#the-state-of-a-task-on-its-issue). A task needs about 10 GB while it builds, and 3 of them run at once. So ask for more free space than the default before a task starts, with `min_free_disk = "12GB"` in your own `~/.nook/nook.toml`.

The daemon reads your login shell when it starts. If you change your `PATH` or your Rust toolchain, run `nook daemon stop`. The next command starts the daemon again. Do the same before you install another build from `main`: between two releases, the database and the protocol can change [without a new version](releases.md#raise-the-versions-of-the-formats), so an old daemon would not notice that it is out of date.

## Run a task

1. Update your local `main`. nook fetches nothing: a task starts from the local branch and uses the `nook.toml` that is committed there.
2. Start the task, in one of the two ways below. Name the files that you expect to change as the scope. nook names the branch after the issue.
3. Follow the task on the board, or with `nook status <task-id>`.

A change does not write a changelog, so do not add a `CHANGELOG.md`. The subject of each commit says what changed for a user, because the notes of a release are written from it. The commit that nook makes gets the title of the task as its subject.

### From the terminal UI

Press `n`, and then `ctrl+t` to [choose the issue](terminal-ui/issues.md). Its title and text become the prompt, and its title the [name of the branch](terminal-ui/issues.md). The agent cannot read GitHub, so add what else it needs, such as a comment of the issue. `tab` goes to the branch and the scope, and `enter` starts the task.

To talk to the agent instead, turn on [`Talk with the agent`](terminal-ui/talking.md) in the same dialog.

### From the commands

```sh
nook run --issue 123 \
    --scope "crates/nook-cli/**" --scope docs/status-json.md \
    "Do not change the output without the flag."
```

Read the issue on GitHub first. [Its title and text](terminal-ui/issues.md) become the prompt, followed by what you write in the command, which you can leave out. The agent cannot read GitHub, so add what else it needs, such as a comment of the issue. `--branch` gives the branch another name.

The title of the issue also becomes the title of the pull request and the subject of each commit that nook makes. A later run adds its number, as in `Add --example to nook status (run 2)`. If the title of the issue does not say what changes for a user, give a better one with `--title`. Without `--issue` and `--title`, the first line of the prompt is used, which is written for the agent. Commits that the agent makes itself keep their own subjects.

To find the commits that nook made for a task, search for the line that ends each of them, for example with `git log --grep '^Nook-Task: 12$'`.

To talk to the agent instead, add `--interactive`.

## Decide

[Read the result](first-task.md#read-the-result) says what the four states mean and what to do in each of them. There is more that you can do:

- **Add a text when you run a failed task again,** with `T` in the terminal UI, or with `nook task retry <task-id> --prompt "..."`. The agent also gets the first prompt, so write only what to add.
- **Let the agent go on in the same conversation** after an interruption or for a small correction, with `t` in the terminal UI, or with [`nook task resume <task-id> "..."`](resume.md).
- **After the error `usage limit`,** you need not do anything: nook [resumes the task](terminal-ui/usage.md#a-task-that-waits-for-its-limit) once the limit is over. If it does not, `nook status` says why.
- **Talk with the agent** about a task in any of these states: open its details [in the terminal UI](terminal-ui/talking.md#a-conversation-about-a-task-that-has-stopped) and press `i`.
- **Read the log of an earlier run** with `nook task log <task-id> <gate> --run 1`. Without `--run`, it is the log of the latest run that has the gate. It works for `agent` and `setup` too.

## Follow the pull request

nook opens [the pull request](first-task.md#the-pull-request) on its own. [Pull requests](terminal-ui/pull-requests.md) has the details, and says how to turn it off.

1. Find the pull request in the details of the task, or in `nook status <task-id>`. If nook could not push the task or open the pull request, the reason is there too. If it says that nook tries again, you need not do anything. Otherwise, repair the cause, and press `p` in the terminal UI, or run `nook task pr <task-id>`. If you turned the automatic push off, do the same for each task that passed.

   ```sh
   nook task pr 12
   ```

   The command prints what it pushes where, does not ask, and ends with the address of the pull request. `--title` replaces the title of the task, and `--draft` opens the pull request as a draft. `p` does the same after a dialog.

2. Complete its description on GitHub. The text begins with `Closes #123.` if you started the task from the issue, in the terminal UI or with `nook run --issue`. Otherwise, add that yourself. Say what changed and why.
3. If CI or the review asks for a change, let the agent make it. When the task has passed again, nook pushes the new commit to the same pull request. If that is turned off or failed, `p` or `nook task pr <task-id>` does it. nook does not push what you commit to the branch yourself, because the gates did not run on that.
   - In the terminal UI, press `i` in the details and talk to the agent. nook [tells it](terminal-ui/pull-requests.md#after-the-pull-request-is-open) what is wrong.
   - With a command, let the agent [fix what is wrong](terminal-ui/fix.md#from-the-command-line). nook gives it the logs of the failed checks, the commit to merge if there is a conflict, and the comments of a review that requests changes. `--prompt "..."` adds a text.

     ```sh
     nook task fix <task-id>
     ```

   - If the command says that there is nothing to fix, for example because a review only comments, drop the task and retry it, because a task that passed cannot be retried directly. Its branch stays, and the agent goes on from there. Put what is wrong into the prompt.

     ```sh
     nook task drop <task-id>
     nook task retry <task-id> --prompt "..."
     ```

   If the check "Mutants" failed, see [The mutation tests](#the-mutation-tests).

4. Merge the pull request with `m` in the terminal UI, with `nook task merge <task-id> --pr <number>`, or on GitHub. After the merge, nook closes the task on its own and removes its worktree, which holds several gigabytes of build output. It deletes the local branch too, unless the branch has something that was not merged. Then the reason in `nook status <task-id>` says why the branch is still there. Update your local `main`.

## The check from end to end

The script [e2e.sh](../scripts/e2e.sh) checks that the parts of nook work together. Each of its cases has its own daemon and its own repositories, so they all run at the same time and do not touch your tasks. The agents and GitHub are fake, so a run costs nothing. CI runs all cases, but no gate does. The script needs `git` and `jq`. The cases of the lead, whose names begin with `lead`, also need `script`, which gives them a terminal. The case `ssh` needs that too, and OpenSSH with its server, which it starts on a port of its own, with keys of its own. It does not use your `~/.ssh`, and you need not turn on the SSH server of your machine.

```sh
scripts/e2e.sh                     # all cases, with the code as it is in your clone
scripts/e2e.sh --list              # the names of the cases
scripts/e2e.sh given-up issues     # only these cases
scripts/e2e.sh --claude            # only the case `push`, with the real Claude Code
```

`--claude` uses your login and your tokens. CI never does that, so run it before a release or after an update of Claude Code.

If a case fails, the script prints what it expected, the output of the case, and the end of the log of the daemon. At the end, it stops every process that it started and deletes its files. With `--keep`, the files of a failed run stay. The script fails if a case left a process behind.

If your machine lacks something that only some cases need, the script says `LEFT OUT` for each of them with the reason, and they do not count as passed. With `--all`, as in CI, the script fails then.

## The nightly run

Every night, CI runs all tests on `main`, also on macOS and with the oldest Git, which no pull request does. If a job fails, CI opens an issue, "The nightly run of CI failed", with the jobs, the steps, and the tests. While it is open, each further failure is a comment on it. Its author is `github-actions[bot]`, so [nook asks you before it makes a task of it](terminal-ui/issues.md). Close the issue once the cause is corrected.

## The mutation tests

For each pull request, CI changes the code in small ways, such as `<` to `>`, in the lines that the pull request changes. Each such change is a mutant. The tests of all packages have to notice it. No gate does this, because it would slow down every task on your machine.

The check "Mutants" has the result. Its summary counts the mutants and lists each one that no test noticed, with its file and line. The check fails if a mutant was missed or was not tried, or if a test did not pass without a mutant. It passes if the change has no mutants, as one of the documentation alone.

If a mutant was missed, a test is not always what is missing. Let the agent ask for each one, in this order:

1. **Is the code needed?** If nothing needs it, such as a condition that can never be true, remove it. Code against a rare failure is needed, also if no test reaches it yet.
2. **Does the mutant change what the program does?** If not, no test can notice it. Write the code more simply, so that the mutant is gone. If that makes the code worse, leave it, and say in the pull request why nothing changes.
3. **Otherwise a test is missing.** Write one that checks the behavior, and not how the code is written.

Nothing in the workflow leaves out a mutant that no test can notice, or whose test is not worth it. The check stays red, and the owner of the repository decides about that.

These are left out on purpose:

- **Code that only shows something,** such as `nook-tui` and the texts of `nook status`. Its golden files are compared instead. `scripts/mutants.py` names these files, and every other file is tried, also a new one.
- **Another text, no text, another sum, and a field that is left out.** Of 54,106 mutants that the pull requests of Phase 4 tried, these were missed again and again and never showed a fault. So a limit, such as a number of retries or a size, needs a test right at the limit.
- **What cannot be tried.** The first is code that Linux does not compile, because CI tries the mutants there. Such code is in a file of its own, such as `system/left/macos.rs`, which `scripts/mutants.py` names. The second is four mutants in `supervisor.rs` that make a test kill every process of the user, and so the run itself. The tests notice them, which was tried by hand in a container. A test compares the script with this list, so that nothing is added unseen. The third is a mutant in a `const fn`, which the compiler runs, and in a few functions that return `impl Trait`. The summary lists them under "Left out".

`scripts/mutants.py` does this in three steps, and each step has its jobs in CI. The more mutants there are, the more jobs try them, from 6 to 14:

1. **Build.** All mutants go into one build of the tests. Each one is an arm of a `match` in its function, and a number that a test gets when it starts says which one is on. So the code is built once, and not once for each mutant. [`cargo-mutants`](https://mutants.rs) only lists the mutants. Those that do not compile are left out and counted as "Unviable".
2. **Reach.** Each test runs once without a mutant and notes which places with mutants it gets to. A place is a function, or the statements, the arm of a `match`, or the part of a condition in it that has the mutant. A test that fails here would seem to notice every mutant, so "Mutants" fails then, whatever the others found. The log of the job "Test without a mutant" has its output.
3. **Try.** Each mutant runs with the tests that get to its place: first those of its own module and the ones outside with the name of a module around it, then those that noticed another mutant of the file, and then the fastest ones in turn with those that get to the most of the file, until they have taken four minutes together, and longer while the job has not. The first test that fails has noticed it, and the log of "Try mutants" names it. If that test has nothing to do with the mutant, it failed by chance, and then perhaps no test notices the mutant. A test that takes 20 seconds and 10 times longer than without a mutant is stopped, and has noticed the mutant too.

To run them on your own machine:

1. Install the tool, in the version that `CARGO_MUTANTS_VERSION` names in [ci.yml](../.github/workflows/ci.yml).

   ```sh
   cargo install cargo-mutants@<version> --locked
   ```

2. Run the script on the branch, with the branch that it started from.

   ```sh
   scripts/mutants.py main --jobs 4
   ```

It works in a copy of the code, in `target/mutants`, so you can go on working. It also tries what you have not committed, but a new file only after `git add`. When it ends or you stop it, the script stops every process that the tests left and deletes their temporary files. If something kills the script itself, a directory `/tmp/nkm.…` stays, and you can delete it.

A test that fails now and then costs a run of CI later. `scripts/new-tests.sh main` runs only the tests that are new on the branch, three times each.
