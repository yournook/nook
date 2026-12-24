# Develop Nook with Nook

This page takes a change to this repository from an issue to a merged pull request. You can do it in [the terminal UI](terminal-ui.md), which `nook` opens in your clone, or with commands, and change between them at any time. The [nook.toml](../nook.toml) has the agent, the gates, and the rules.

## Before the first task

1. Install Claude Code and log in. Do the same with the [GitHub CLI](https://cli.github.com) (`gh auth login`), which Nook uses to read issues and to open pull requests.
2. Build `nook` from `main` and install it. Tasks do not replace this copy, because each one builds in its own worktree.

   ```sh
   cargo install --path crates/nook-cli --locked
   ```

3. In your clone, run `nook init`. It keeps the `nook.toml` that is there.

The daemon reads your login shell when it starts. If you change your `PATH` or your Rust toolchain, run `nook daemon stop`. The next command starts the daemon again. Do the same before you install another build from `main`: between two releases, the database and the protocol can change [without a new version](releases.md#raise-the-versions-of-the-formats), so an old daemon would not notice that it is out of date.

## Run a task

1. Update your local `main`. Nook fetches nothing: a task starts from the local branch and uses the `nook.toml` that is committed there.
2. Start the task, in one of the two ways below. Name the files that you expect to change as the scope. Nook names the branch after the issue.
3. Follow the task on the board, or with `nook status <task-id>`.

A change does not write a changelog, so do not add a `CHANGELOG.md`. The subject of each commit says what changed for a user, because the notes of a release are written from it. The commit that Nook makes gets the title of the task as its subject.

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

The title of the issue also becomes the title of the pull request and the subject of each commit that Nook makes. A later run adds its number, as in `Add --example to nook status (run 2)`. If the title of the issue does not say what changes for a user, give a better one with `--title`. Without `--issue` and `--title`, the first line of the prompt is used, which is written for the agent. Commits that the agent makes itself keep their own subjects.

To find the commits that Nook made for a task, search for the line that ends each of them, for example with `git log --grep '^Nook-Task: 12$'`.

To talk to the agent instead, add `--interactive`.

## Decide

Read the change, also if the task passed: in [the details of the task](terminal-ui/details.md), which `enter` opens on the board, or with `nook task diff <task-id>`.

| State | In the terminal UI | With commands |
| --- | --- | --- |
| Passed | Review the pull request that Nook opened. `O` opens it. | Review the pull request that Nook opened. Its address is in `nook status <task-id>`. |
| Needs review | Read each signal in the details. Then approve with `a`, or reject with `r`. | Read each signal in `nook status <task-id>`. Then run `nook task approve <task-id>`, or `nook task reject <task-id> --reason "..."`. |
| Failed | Read the output of the gate in the details. Then press `t` to let the agent fix it, or `t` twice to run the task again with a text that you add. | Read the output with `nook task log <task-id> <gate>`. Then run `nook task fix <task-id>` to let the agent fix it, or `nook task retry <task-id> --prompt "..."` to run the task again with a text that you add. The agent also gets the first prompt, so write only what to add. |
| Error | Read the reason in the details. Repair the cause, and press `t`. For `usage limit`, [wait until it ends](terminal-ui/usage.md#when-a-limit-is-reached). | Read the reason in `nook status <task-id>`. Repair the cause, and run `nook task retry <task-id>`. |

[What you can do with a task](terminal-ui/actions.md) lists the keys and the commands that do the same. In the terminal UI, you can also press `i` to [talk with the agent](terminal-ui/talking.md#a-conversation-about-a-task-that-has-stopped) about a task in any of these states.

If a task ran more than once, `nook task log <task-id> <gate>` prints the log of the latest run that has the gate. Add `--run 1` for the log of the first run. It works for `agent` and `setup` too.

## Follow the pull request

Nook pushes a task that passed or that you approved, and opens its pull request, whichever way you started it. [Pull requests](terminal-ui/pull-requests.md) has the details, what this needs, and how to turn it off.

1. Find the pull request in the details of the task, or in `nook status <task-id>`. If Nook could not push the task or open the pull request, the reason is there too. Repair the cause, and press `p` in the terminal UI, or run `nook task pr <task-id>`. If you turned the automatic push off, do the same for each task that passed.

   ```sh
   nook task pr 12
   ```

   The command prints what it pushes where, does not ask, and ends with the address of the pull request. `--title` replaces the title of the task, and `--draft` opens the pull request as a draft. `p` does the same after a dialog.

2. Complete its description on GitHub. The text begins with `Closes #123.` if you started the task from the issue, in the terminal UI or with `nook run --issue`. Otherwise, add that yourself. Say what changed and why.
3. If CI or the review asks for a change, let the agent make it. When the task has passed again, Nook pushes the new commit to the same pull request. If that is turned off or failed, `p` or `nook task pr <task-id>` does it. Nook does not push what you commit to the branch yourself, because the gates did not run on that.
   - In the terminal UI, press `i` and talk to the agent. Nook [tells it](terminal-ui/pull-requests.md#after-the-pull-request-is-open) what is wrong.
   - With a command, let the agent [fix what is wrong](terminal-ui/fix.md#from-the-command-line). Nook gives it the logs of the failed checks, the commit to merge if there is a conflict, and the comments of a review that requests changes. `--prompt "..."` adds a text.

     ```sh
     nook task fix <task-id>
     ```

   - If the command says that there is nothing to fix, for example because a review only comments, drop the task and retry it, because a task that passed cannot be retried directly. Its branch stays, and the agent goes on from there. Put what is wrong into the prompt.

     ```sh
     nook task drop <task-id>
     nook task retry <task-id> --prompt "..."
     ```

   If the check "Mutants" failed, see [The mutation tests](#the-mutation-tests).

4. Merge the pull request with `m` in the terminal UI, with `nook task merge <task-id> --pr <number>`, or on GitHub. After the merge, Nook closes the task on its own and removes its worktree, which holds several gigabytes of build output. It deletes the local branch too, unless the branch has something that was not merged. Then the reason in `nook status <task-id>` says why the branch is still there. Update your local `main`.

## The check from end to end

The script [e2e.sh](../scripts/e2e.sh) checks that the parts of Nook work together. Each of its cases has its own daemon and its own repositories, so they all run at the same time and do not touch your tasks. The agents and GitHub are fake, so a run costs nothing. CI runs all cases, but no gate does. The script needs `git`, `jq`, and `perl`.

```sh
scripts/e2e.sh                     # all cases, with the code as it is in your clone
scripts/e2e.sh --list              # the names of the cases
scripts/e2e.sh task-file issues    # only these cases
scripts/e2e.sh --claude            # only the case `push`, with the real Claude Code
```

`--claude` uses your login and your tokens. CI never does that, so run it before a release or after an update of Claude Code.

If a case fails, the script prints what it expected, the output of the case, and the end of the log of the daemon. At the end, it stops every process that it started and deletes its files. With `--keep`, the files of a failed run stay. The script fails if a case left a process behind.

## The mutation tests

For each pull request, CI changes the code in small ways, such as `<` to `>`, in the lines that the pull request changes. Each such change is a mutant. The tests of the packages that make up `nook` have to notice it. No gate does this, because it would slow down every task on your machine.

The check "Mutants" has the result. Its summary counts the mutants and lists each one that no test noticed, with its file and line. The check fails if a mutant was missed, ran out of time, or was not tried. It passes if the change has no mutants, as one of the documentation alone.

If it failed, let the agent write the missing tests, as for any other check. Nothing in the workflow leaves out a mutant whose test is not worth it. The owner of the repository decides about that.

Up to ten jobs, "Try mutants", share the mutants. The log of each one has the output of [`cargo-mutants`](https://mutants.rs). If such a job fails before it tries a mutant, look there for a test that fails on the unchanged code. A single test fails after 5 minutes, so a mutant that makes a test run forever counts as noticed.

To run them on your own machine:

1. Install the tools, in the versions that `CARGO_MUTANTS_VERSION` and `CARGO_NEXTEST_VERSION` name in [ci.yml](../.github/workflows/ci.yml).

   ```sh
   cargo install cargo-mutants@<version> cargo-nextest@<version> --locked
   ```

2. Run the script on the branch, with the branch that it started from.

   ```sh
   scripts/mutants.sh main --jobs 2
   ```

It also tries what you have not committed, but a new file only after `git add`. The lists are in `mutants.out`. Other arguments go to `cargo mutants`, such as `--list`, which only prints the mutants. When it ends or you stop it, the script stops every process that the tests left and deletes their temporary files. If something kills the script itself, a directory `/tmp/nkm.…` stays, and you can delete it.
