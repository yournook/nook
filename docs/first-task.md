# The first task in your own project

This page goes from an installed `nook` to the first pull request. If you do not have `nook` yet, [install it](install.md). The steps are the same for every language. The example is a JavaScript project whose `package.json` has a script `test`.

## What has to be there

- **A Git repository** with at least one commit.
- **An agent that is logged in.** Nook takes Claude Code unless you choose [another agent](terminal-ui/agents.md#the-kind-of-an-agent). Run `claude` once to log in. On Linux, install [the two packages for its sandbox](terminal-ui/agents.md#the-sandbox) too.
- **GitHub, for the pull request.** The repository needs a remote `origin` on github.com. Install the [GitHub CLI](https://cli.github.com) and log in with `gh auth login`. You can also start [without GitHub](#without-github).

## Set up the project

1. Go to your repository, check out the default branch, and run:

   ```sh
   nook init
   ```

   Nook recognizes the kind of project from the files in the top directory. It shows the `nook.toml` that fits, and asks whether to create it. The pages for [Go](presets/go.md), [JavaScript and TypeScript](presets/javascript.md), [Python](presets/python.md), [Ruby](presets/ruby.md), and [Rust](presets/rust.md) say what is in it. For a language that Nook does not know, the file has only examples of gates, and you write your own.

2. If the file has a gate, Nook then asks whether to try it. A [gate](terminal-ui/gates.md) is a command that judges each change, such as your tests. Answer `y`. A gate that does not pass now would fail every task. If one does not pass, correct the `nook.toml`, or correct the code and commit that. Then try again:

   ```sh
   nook init --try
   ```

3. Read the `nook.toml`. Its comments explain every setting. Look at these first:
   - `[[gate]]` has the commands that decide whether a task passed.
   - `args` in `[[agent]]` says what the agent may do without asking.
   - `[[protect]]` and `[[risk.rule]]` name the files whose change a person has to look at.

4. Commit the file to the default branch, because Nook reads it only from there:

   ```sh
   git add :/nook.toml && git commit -m "Add nook.toml" -- :/nook.toml
   ```

   Then push the commit. Otherwise it becomes a part of the first pull request.

   ```sh
   git push
   ```

## Run a task

Start with something small, and say what should be different afterwards:

```sh
nook run "Show a message when the list is empty"
```

The command prints the number of the task and returns at once. The agent works on a branch and in a directory of its own, so your files stay as they are. When it is done, Nook commits the change and runs the gates.

See how far the task is, and then what it changed. `1` is its number:

```sh
nook status 1
nook task diff 1
```

You can do the same on [the board](terminal-ui.md). Run `nook` in the repository, press `n`, write what you want, and press `enter`. The card of the task moves from Working to Ready or to Needs you. `enter` opens its details, with the change and the output of each gate. Press `q` twice to leave. The task goes on.

## Read the result

A task ends in one of four states. Read the change in each of them, also if the task passed.

| State | What it means | On the board | With commands |
| --- | --- | --- | --- |
| Passed | Every gate passed, and nothing else needs a person. Nook opens the pull request. | `O` opens the pull request. | `nook status 1` has its address. |
| Needs review | No gate failed the task, but a person has to decide, for example because the `package.json` changed. The signals in the details say why. | `a` approves, and `r` rejects. | `nook task approve 1`, or `nook task reject 1 --reason "Keep the scripts"` |
| Failed | A gate did not pass. | Read its output in the details. `f` lets the agent fix it. | `nook task log 1 test` prints the output of the gate `test`. `nook task fix 1` lets the agent fix it. |
| Error | The setup or the agent did not get to its end, for example because the agent is not logged in. | Read the reason in the details, and repair the cause. `T` runs the task again. | `nook status 1` has the reason. `nook task retry 1` runs the task again. |

A retry keeps the changes and starts a new conversation. To let the agent go on in the same one, for example after an interruption or for a small correction, [resume the task](resume.md) instead, on the board with `t`.

[What you can do with a task](terminal-ui/actions.md) lists everything else.

## The pull request

When a task passes, or you approve it, Nook pushes its branch and opens the pull request. Review it as you would any other. Nook never merges on its own: merge it on GitHub, or press `m` on the board.

After the merge, Nook closes the task and removes its directory and its local branch. Run `git pull` on your default branch, because the next task starts from what you have there.

[Pull requests](terminal-ui/pull-requests.md) says what happens when a check fails or a reviewer wants a change.

### Without GitHub

Everything up to the result works without GitHub. The task then ends with a branch that has the change, and `nook status 1` says why there is no pull request:

```text
no pull request  the repository has no remote "origin" to push to; add one with `git remote add origin <url>`
```

The line `branch` above it has the name of the branch. You can merge that yourself, and then let Nook remove what is left of the task:

```sh
git merge nook/1
nook task clean 1
```

If you want a pull request instead, repair what the line says, and run `nook task pr 1`.

## What comes next

- [Several tasks from a file](task-files.md): describe them in one file, and start all of them with one command.
- [Tasks that wait for others](terminal-ui/board.md#a-task-that-waits-for-others): start a task when another one has passed, with its changes.
- [Tasks from issues with a label](terminal-ui/issues.md#tasks-from-a-label): plan on GitHub, and let Nook make a task of each issue.
