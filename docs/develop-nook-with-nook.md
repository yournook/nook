# Develop Nook with Nook

This page takes a change to this repository from an issue to a merged pull request. You can do it in [the terminal UI](terminal-ui.md), which `nook` opens in your clone, or with commands, and change between them at any time. The [nook.toml](../nook.toml) has the agent, the gates, and the rules.

## Before the first task

1. Install Claude Code and log in. Do the same with the [GitHub CLI](https://cli.github.com) (`gh auth login`), which Nook uses to read issues and to open pull requests.
2. Install `cargo-mutants`, in the version that `CARGO_MUTANTS_VERSION` names in [ci.yml](../.github/workflows/ci.yml), and `cargo-nextest`. Without them, the gate "mutants" does not pass, and every task needs review.

   ```sh
   cargo install cargo-mutants --version "=<version>" --locked
   cargo install cargo-nextest --version "=0.9.154" --locked
   ```

3. Build `nook` from `main` and install it. Tasks do not replace this copy, because each one builds in its own worktree.

   ```sh
   cargo install --path crates/nook-cli --locked
   ```

4. In your clone, run `nook init`. It keeps the `nook.toml` that is there.

The daemon reads your login shell when it starts. If you change your `PATH` or your Rust toolchain, run `nook daemon stop`. The next command starts the daemon again.

## Run a task

1. Update your local `main`. Nook fetches nothing: a task starts from the local branch and uses the `nook.toml` that is committed there.
2. Start the task, in one of the two ways below. Name the files that you expect to change as the scope. Nook names the branch after the issue.
3. Follow the task on the board, or with `nook status <task-id>`.

A change does not write a changelog, so do not add a `CHANGELOG.md`. The subject of each commit says what changed for a user, because the notes of a release are written from it. The commit that Nook makes gets the title of the task as its subject.

### From the terminal UI

Press `n`, and then `ctrl+t` to [choose the issue](terminal-ui.md#tasks-from-an-issue). Its title and text become the prompt, and its title the [name of the branch](terminal-ui.md#tasks-from-an-issue). The agent cannot read GitHub, so add what else it needs, such as a comment of the issue. `tab` goes to the branch and the scope, and `enter` starts the task.

To talk to the agent instead, turn on [`Talk with the agent`](terminal-ui.md#talking-with-the-agent) in the same dialog.

### From the commands

```sh
nook run --issue 123 \
    --scope "crates/nook-cli/**" --scope docs/status-json.md \
    "Do not change the output without the flag."
```

Read the issue on GitHub first. [Its title and text](terminal-ui.md#tasks-from-an-issue) become the prompt, followed by what you write in the command, which you can leave out. The agent cannot read GitHub, so add what else it needs, such as a comment of the issue. `--branch` gives the branch another name.

The title of the issue also becomes the title of the pull request and the subject of each commit that Nook makes. A later run adds its number, as in `Add --example to nook status (run 2)`. If the title of the issue does not say what changes for a user, give a better one with `--title`. Without `--issue` and `--title`, the first line of the prompt is used, which is written for the agent. Commits that the agent makes itself keep their own subjects.

To find the commits that Nook made for a task, search for the line that ends each of them, for example with `git log --grep '^Nook-Task: 12$'`.

To talk to the agent instead, add `--interactive`.

## Decide

Read the change, also if the task passed: in [the details of the task](terminal-ui.md#the-details-of-a-task), which `enter` opens on the board, or with `nook task diff <task-id>`.

| State | In the terminal UI | With commands |
| --- | --- | --- |
| Passed | Review the pull request that Nook opened. `O` opens it. | Review the pull request that Nook opened. Its address is in `nook status <task-id>`. |
| Needs review | Read each signal in the details. Then approve with `a`, or reject with `r`. | Read each signal in `nook status <task-id>`. Then run `nook task approve <task-id>`, or `nook task reject <task-id> --reason "..."`. |
| Failed | Read the output of the gate in the details. Then press `t` to let the agent fix it, or `t` twice to run the task again with a text that you add. | Read the output with `nook task log <task-id> <gate>`. Then run `nook task retry <task-id> --prompt "..."`. The agent also gets the first prompt, so write only what to add. |
| Error | Read the reason in the details. Repair the cause, and press `t`. | Read the reason in `nook status <task-id>`. Repair the cause, and run `nook task retry <task-id>`. |

[What you can do with a task](terminal-ui.md#what-you-can-do-with-a-task) lists the keys and the commands that do the same. In the terminal UI, you can also press `i` to [talk with the agent](terminal-ui.md#a-conversation-about-a-task-that-has-stopped) about a task in any of these states.

If a task ran more than once, `nook task log <task-id> <gate>` prints the log of the latest run that has the gate. Add `--run 1` for the log of the first run. It works for `agent` and `setup` too.

If the gate "mutants" did not pass, its output lists the changes to the code that no test noticed. It is in the details, and in `nook task log <task-id> mutants`. Retry the task with a prompt that asks for the missing tests, or approve it if a test is not worth it. To retry a task that needs review, reject it first.

The gate tries each change to the code in up to two passes. The first one runs only the tests of the crate that was changed, and the output says how many changes they caught in each crate. The second one runs the tests of all crates that make up `nook`, on what is left, and only its list counts. It gives them at least 15 minutes for each change, so that a change that no test notices is listed as missed, not as timed out, also on a busy machine. The line `Timed out:` at the end says how many changes ran out of time in each pass. The output of the first pass is in `first-pass.log`, next to the results. It is printed only if the first pass failed, for example because a test fails on the unchanged code.

On four changes of `main`, the two passes took between 8 % and 59 % less time than one pass with all tests, with the same result: 151 s instead of 259 s for 33 changes in `nook-core`, and 297 s instead of 731 s for 31 changes in `nook-tui`, where one pass with all tests also ran out of time on 8 changes. With many more, it can run past its timeout, and then the list is not complete, or missing if the first pass did not end.

In this gate, a single test fails after 5 minutes, so a change that makes a test run forever counts as noticed. If the gate fails before it tries any change, look for such a test in its output. At its end, and also when Nook stops it, the gate stops every process that its tests left and deletes their temporary files. Those are in a directory `/tmp/nkm.…` of its own, so other gates can run at the same time. If something kills the script itself without asking it to stop first, that directory stays, and you can delete it.

## Follow the pull request

Nook pushes a task that passed or that you approved, and opens its pull request, whichever way you started it. [Pull requests](terminal-ui.md#pull-requests) has the details, what this needs, and how to turn it off.

1. Find the pull request in the details of the task, or in `nook status <task-id>`. If Nook could not push the task or open the pull request, the reason is there too. Repair the cause, and press `p` in the terminal UI, or run `nook task pr <task-id>`. If you turned the automatic push off, do the same for each task that passed.

   ```sh
   nook task pr 12
   ```

   The command prints what it pushes where, does not ask, and ends with the address of the pull request. `--title` replaces the title of the task, and `--draft` opens the pull request as a draft. `p` does the same after a dialog.

2. Complete its description on GitHub. The text begins with `Closes #123.` if you started the task from the issue, in the terminal UI or with `nook run --issue`. Otherwise, add that yourself. Say what changed and why.
3. If CI or the review asks for a change, let the agent make it. When the task has passed again, Nook pushes the new commit to the same pull request. If that is turned off or failed, `p` or `nook task pr <task-id>` does it. Nook does not push what you commit to the branch yourself, because the gates did not run on that.
   - In the terminal UI, press `i` and talk to the agent. Nook [tells it](terminal-ui.md#after-the-pull-request-is-open) what is wrong.
   - With commands, drop the task and retry it, because a task that passed cannot be retried directly. Its branch stays, and the agent goes on from there. Put what is wrong into the prompt.

     ```sh
     nook task drop <task-id>
     nook task retry <task-id> --prompt "..."
     ```

4. Merge the pull request with `m` in the terminal UI, with `nook task merge <task-id> --pr <number>`, or on GitHub. After the merge, Nook closes the task on its own and removes its worktree, which holds several gigabytes of build output. It deletes the local branch too, unless the branch has something that was not merged. Then the reason in `nook status <task-id>` says why the branch is still there. Update your local `main`.
