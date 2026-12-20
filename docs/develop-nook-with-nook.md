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
2. Start the task, in one of the two ways below. Name the branch after the issue, and name the files that you expect to change as the scope.
3. Follow the task on the board, or with `nook status <task-id>`.

### From the terminal UI

Press `n`, and then `shift+tab` to [choose the issue](terminal-ui.md#tasks-from-an-issue). Its title and text become the prompt. The agent cannot read GitHub, so add what else it needs, such as a comment of the issue. `tab` goes to the branch and the scope, and `enter` starts the task.

To talk to the agent instead, turn on [`Talk with the agent`](terminal-ui.md#talking-with-the-agent) in the same dialog.

### From the commands

```sh
nook run --branch add-a-flag --scope "crates/nook-cli/**" --scope CHANGELOG.md \
    "Add the flag --example to nook status, as issue #123 describes: ..."
```

Neither `nook run` nor the agent reads the issue, so put what the agent needs from it into the prompt. To talk to the agent instead, add `--interactive`.

## Decide

Read the change, also if the task passed: in [the details of the task](terminal-ui.md#the-details-of-a-task), which `enter` opens on the board, or with `nook task diff <task-id>`.

| State | In the terminal UI | With commands |
| --- | --- | --- |
| Passed | Review the pull request that Nook opened. `O` opens it. | Review the pull request that Nook opened. Its address is in `nook status <task-id>`. |
| Needs review | Read each signal in the details. Then approve with `a`, or reject with `r`. | Read each signal in `nook status <task-id>`. Then run `nook task approve <task-id>`, or `nook task reject <task-id> --reason "..."`. |
| Failed | Read the output of the gate in the details. Then press `t` and change the prompt. | Read the output with `nook task log <task-id> <gate>`. Then run `nook task retry <task-id> --prompt "..."`. |
| Error | Read the reason in the details. Repair the cause, and press `t`. | Read the reason in `nook status <task-id>`. Repair the cause, and run `nook task retry <task-id>`. |

[What you can do with a task](terminal-ui.md#what-you-can-do-with-a-task) lists the keys and the commands that do the same. In the terminal UI, you can also press `i` to [talk with the agent](terminal-ui.md#a-conversation-about-a-task-that-has-stopped) about a task in any of these states.

If the gate "mutants" did not pass, its output lists the changes to the code that no test noticed. It is in the details, and in `nook task log <task-id> mutants`. Retry the task with a prompt that asks for the missing tests, or approve it if a test is not worth it. To retry a task that needs review, reject it first. The gate took 22 minutes to try 135 such changes. With many more, it can run past its timeout, and then the list is not complete.

## Follow the pull request

Nook pushes a task that passed or that you approved, and opens its pull request, whichever way you started it. [Pull requests](terminal-ui.md#pull-requests) has the details, what this needs, and how to turn it off.

1. Find the pull request in the details of the task, or in `nook status <task-id>`. If Nook could not open one, the reason is there too. Repair the cause, and press `p` in the terminal UI, or [open it yourself](#open-the-pull-request-yourself).
2. Complete its description on GitHub. The text begins with `Closes #123.` if you chose the issue in the terminal UI. Add that if you started the task with `nook run`.
3. If CI or the review asks for a change, let the agent make it. When the task has passed again, Nook pushes the new commit to the same pull request. It does not push what you commit to the branch yourself, because the gates did not run on that.
   - In the terminal UI, press `i` and talk to the agent. Nook [tells it](terminal-ui.md#after-the-pull-request-is-open) what is wrong.
   - With commands, drop the task and retry it, because a task that passed cannot be retried directly. Its branch stays, and the agent goes on from there. Put what is wrong into the prompt.

     ```sh
     nook task drop <task-id>
     nook task retry <task-id> --prompt "..."
     ```

4. After the merge, Nook closes the task on its own and removes its worktree, which holds several gigabytes of build output. It keeps the local branch. Update your local `main`, and delete the branch with `git branch -d add-a-flag`.

### Open the pull request yourself

Do this for a passed task without a pull request if you do not want to press `p`, for example because you turned the automatic pull requests off.

1. In your clone, push the branch and open the pull request. Put `Closes #123` and the output of `nook status <task-id>` into its description.

   ```sh
   git push -u origin add-a-flag
   gh pr create --head add-a-flag
   ```

2. Nook does not follow this pull request. If it needs a change, drop and retry the task as above, and push the branch again once the task has passed.
3. After the merge, update your local `main`, and run `nook task clean <task-id>`. This removes the worktree and the merged branch.
