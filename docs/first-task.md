# The first task in your own project

This page takes you from an installed `nook` to your first pull request. If you don't have `nook` yet, [install it](install.md) first. The steps are the same for every language. The example is a JavaScript project with a `test` script in its `package.json`.

## What has to be there

- **A Git repository** with at least one commit.
- **An agent that is logged in.** nook uses Claude Code unless you choose [another agent](terminal-ui/agents.md#the-kind-of-an-agent). Run `claude` once to log in. On Linux, also install [the two packages for its sandbox](terminal-ui/agents.md#the-sandbox).
- **GitHub, for the pull request.** The repository needs a remote named `origin` on github.com. Install the [GitHub CLI](https://cli.github.com) and log in with `gh auth login`. You can also start [without GitHub](#without-github).

## Set up the project

1. Go to your repository, check out the default branch, and run:

   ```sh
   nook init
   ```

   nook recognizes the kind of project from the files in the top directory, shows you a matching `nook.toml`, and asks whether to create it. The pages for [Go](presets/go.md), [JavaScript and TypeScript](presets/javascript.md), [Python](presets/python.md), [Ruby](presets/ruby.md), and [Rust](presets/rust.md) explain what is in it. If nook doesn't know your language, the file only has example gates, and you write your own.

2. Read the `nook.toml`. Its comments explain every setting. Look at these first:
   - `[[gate]]` holds the commands that decide whether a task passed, such as your tests. Run each one yourself first, because a [gate](terminal-ui/gates.md) that fails now would fail every task.
   - `args` in `[[agent]]` sets what the agent may do without asking.
   - `[[protect]]` and `[[risk.rule]]` name the files that a person has to look at when they change.

3. Commit the file to the default branch, because nook reads it only from there:

   ```sh
   git add :/nook.toml && git commit -m "Add nook.toml" -- :/nook.toml
   ```

   Then push the commit. Otherwise it ends up in your first pull request.

   ```sh
   git push
   ```

## Run a task

Start with something small, and describe what should be different afterwards:

```sh
nook run "Show a message when the list is empty"
```

The command prints the task's number and returns immediately. The agent works on its own branch and in its own directory, so your files stay as they are. When it is done, nook commits the change and runs the gates.

Check how far the task is, then look at what it changed. `1` is the task's number:

```sh
nook status 1
nook task diff 1
```

You can do the same on [the board](terminal-ui.md). Run `nook` in the repository, press `n`, write what you want, and press `enter`. The task moves from Working to Ready or to Needs you. If a gate fails, the `nook.toml` of `nook init` first lets the agent [try again once](resume.md#automatic-retries). `enter` opens its details, with the change and the output of each gate. Press `q` twice to leave. The task keeps running.

## Read the result

A task ends in one of four states. Read the change in every case, even if the task passed.

| State | What it means | On the board | With commands |
| --- | --- | --- | --- |
| Passed | Every gate passed, and nothing else needs a person. nook opens the pull request. | `O` opens the pull request. | `nook status 1` shows its address. |
| Needs review | No gate failed the task, but a person has to decide, for example because the `package.json` changed. The signals in the details tell you why. | `a` approves, and `r` rejects. | `nook task approve 1`, or `nook task reject 1 --reason "Keep the scripts"` |
| Failed | A gate did not pass. | Read its output in the details. `f` lets the agent fix it. | `nook task log 1 test` prints the output of the gate `test`. `nook task fix 1` lets the agent fix it. |
| Error | The setup or the agent did not finish, for example because the agent is not logged in. | Read the reason in the details, and fix the cause. `T` runs the task again. | `nook status 1` shows the reason. `nook task retry 1` runs the task again. |

A retry keeps the changes and starts a new conversation. To continue in the same conversation, for example after an interruption or for a small correction, [resume the task](resume.md) instead. On the board, press `t`.

See [What you can do with a task](terminal-ui/actions.md) for everything else.

## The pull request

When a task passes or you approve it, nook pushes its branch and opens the pull request. Review it as you would any other. Merge it on GitHub, or press `m` on the board. nook merges by itself only if you [turn that on](terminal-ui/pull-requests.md#let-nook-merge).

After the merge, nook closes the task and removes its directory and its local branch. The next task starts from what GitHub has then. To bring your own default branch there too, press `B` on the board or run `nook project update-base`.

[Pull requests](terminal-ui/pull-requests.md) explains what happens when a check fails or a reviewer requests a change.

### Without GitHub

Everything up to the result works without GitHub. You end up with a branch that contains the change, and `nook status 1` tells you why there is no pull request:

```text
no pull request  the repository has no remote "origin" to push to; add one with `git remote add origin <url>`
```

The `branch` line above it has the name of the branch. You can merge it yourself, then let nook remove what is left of the task:

```sh
git merge nook/1
nook task clean 1
```

If you want a pull request after all, fix what the message names and run `nook task pr 1`.

## What comes next

- [Tasks that wait for others](terminal-ui/board.md#a-task-that-waits-for-others): start a task once another one has passed, on top of its changes.
- [Tasks from issues with a label](terminal-ui/issues.md#tasks-from-a-label): plan on GitHub, and let nook turn each issue into a task.
