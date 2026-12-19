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
   nook run --branch add-a-flag --scope "crates/nook-cli/**" --scope CHANGELOG.md \
       "Add the flag --example to nook status, as issue #123 describes: ..."
   ```

   The agent cannot read GitHub, so put what it needs from the issue into the prompt. To talk to the agent instead, add `--interactive`.

3. Follow the task with `nook`, or with `nook status <task-id>`.

## Decide

Read the change with `nook task diff <task-id>`, also if the task passed.

| State | What to do |
| --- | --- |
| Passed | Go on to the pull request. |
| Needs review | Read each signal in `nook status <task-id>`. Then run `nook task approve <task-id>`, or `nook task reject <task-id> --reason "..."`. |
| Failed | Read the output with `nook task log <task-id> <gate>`. Then run `nook task retry <task-id> --prompt "..."`. |
| Error | Read the reason in `nook status <task-id>`. Repair the cause, and run `nook task retry <task-id>`. |

If the gate "mutants" did not pass, `nook task log <task-id> mutants` lists the changes to the code that no test noticed. Retry the task with a prompt that asks for the missing tests, or approve it if a test is not worth it. To retry a task that needs review, reject it first. The gate took 43 minutes for a change with 135 such changes to try. A much larger one can run past its timeout, and then the list is not complete.

## Open the pull request

Nook does not push. The worktree of the task is in `nook status <task-id>`.

1. Push the branch from your clone.

   ```sh
   git push -u origin add-a-flag
   ```

2. Open the pull request. Put `Closes #123` and the output of `nook status <task-id>` into its description.
3. If CI or the review asks for a change, make it in the worktree of the task and push again. A recheck or an approval is about the commit that Nook checked, not about a later one.
4. After the merge, update your local `main`, and run `nook task clean <task-id>`. This removes the worktree, which holds several gigabytes of build output, and the merged branch.
