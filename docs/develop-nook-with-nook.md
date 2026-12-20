# Develop Nook with Nook

This page takes a change to this repository from `nook run` to a pull request. The [nook.toml](../nook.toml) has the agent, the gates, and the rules.

## Before the first task

1. Install Claude Code and log in.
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
2. Start the task. Name the branch after the issue, and name the files that you expect to change.

   ```sh
   nook run --branch add-a-flag --scope "crates/nook-cli/**" --scope docs/status-json.md \
       "Add the flag --example to nook status, as issue #123 describes: ..."
   ```

   The agent cannot read GitHub, so put what it needs from the issue into the prompt. To talk to the agent instead, add `--interactive`.

3. Follow the task with `nook`, or with `nook status <task-id>`.

A change does not write a changelog, so do not add a `CHANGELOG.md`. The subject of each commit says what changed for a user, because the notes of a release are written from it.

## Decide

Read the change with `nook task diff <task-id>`, also if the task passed.

| State | What to do |
| --- | --- |
| Passed | Review the pull request that Nook opened. |
| Needs review | Read each signal in `nook status <task-id>`. Then run `nook task approve <task-id>`, or `nook task reject <task-id> --reason "..."`. |
| Failed | Read the output with `nook task log <task-id> <gate>`. Then run `nook task retry <task-id> --prompt "..."`. |
| Error | Read the reason in `nook status <task-id>`. Repair the cause, and run `nook task retry <task-id>`. |

If the gate "mutants" did not pass, `nook task log <task-id> mutants` lists the changes to the code that no test noticed. Retry the task with a prompt that asks for the missing tests, or approve it if a test is not worth it. To retry a task that needs review, reject it first. The gate took 22 minutes to try 135 such changes. With many more, it can run past its timeout, and then the list is not complete.

## Follow the pull request

Nook pushes a task that passed or that you approved, and opens its pull request. This needs a remote `origin` on github.com and the [GitHub CLI](https://cli.github.com) with a login. [The terminal UI](terminal-ui.md#pull-requests) has the details, and how to turn it off.

1. Find the pull request in `nook status <task-id>`. If Nook could not push the task or open the pull request, the reason is there too. Repair the cause, and run `nook task pr <task-id>`. If you turned the automatic push off, run the same command for each task that passed.

   ```sh
   nook task pr 12 --title "Add --example to nook status"
   ```

   The command prints what it pushes where, does not ask, and ends with the address of the pull request. `--draft` opens the pull request as a draft. `p` in `nook` does the same after a dialog.

2. Complete its description. The text begins with `Closes #123.` only if you started the task from the issue in the terminal UI, so add that otherwise.
3. If CI or the review asks for a change, press `i` in `nook` and talk to the agent. When the gates have passed again, Nook pushes the new commit to the same pull request. If that is turned off or failed, `nook task pr <task-id>` does it. Nook does not push what you commit to the branch yourself, because the gates did not run on that.
4. After the merge, update your local `main`, and run `nook task clean <task-id>`. This removes the worktree, which holds several gigabytes of build output, and the merged branch.
