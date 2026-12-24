# Agents

An agent is a program that writes code, such as Claude Code. Each `[[agent]]` in `nook.toml` gives one a name and says how to start it.

- The first one is used unless you choose another one in the dialog for a new task, or when you run a task again.
- `prompt` is a text around what you write, and `{task}` in it stands for that. In `args`, `{prompt}` stands for the whole text. If the agent works alone, it ends with [what Nook says about notes](notes.md).
- [Talking with an agent](talking.md) needs `interactive_args`.
- An agent in the `nook.toml` of a project replaces the one with the same name in `~/.nook/nook.toml`.

The `nook.toml` that `nook init` creates explains every setting.

## The kind of an agent

`kind` says which agent it is, so that Nook can do more for it:

```toml
[[agent]]
name = "claude"
kind = "claude-code"
command = "claude"
```

| Kind | Agent | What Nook does for it |
|---|---|---|
| `claude-code` | Claude Code | Shows [how much of your plan is used](usage.md). Refuses [forbidden commands](#forbidden-commands), and changes of the files of Nook and Git, before they happen. [Keeps what the agent did](#what-an-agent-did). Turns on [its sandbox](#the-sandbox). |

- **Without a kind, any command works.** Nook starts it with your `args`, and its exit code says how it ended. A kind that Nook does not know is an error that lists the known ones.
- **Nook does not guess the kind,** because a program of your own can have the same name. If an agent without a kind runs `claude`, `nook init` and `nook status` say what to add. Until the first release, its usage is shown without the kind too.
- **Nook never gives an agent more permissions** than your `args` do, and never changes your own settings of the agent. What it adds goes into the arguments, the environment, or files under `~/.nook/`.
- **You see what Nook added.** The details of a task and `nook status <id>` list the arguments, and the names of the variables. For Claude Code, this is `--settings` with a hook for this run, and with the sandbox. The first line says whether there is a sandbox, and which hosts it reaches. If your `args` have `--settings` too, Nook puts both together. The Git options that [keep every agent from pushing](#forbidden-commands) are not in the list.
- **If Nook cannot be asked, Claude Code does not carry out the operation.** This happens, for example, when the daemon has stopped. The agent is told why.

## What an agent did

An agent with `kind = "claude-code"` tells Nook when it starts, and before and after each operation: a command, a change of a file, a read, a request to the web, a skill, or the start of another agent.

- **The details of a task [show them](details.md#what-the-agent-did),** those that Nook refused first.
- **`nook task log <id> --operations` prints them** in order, one on each line, with how each one ended. It takes the last run of the agent, and `--run 1` the first one. `nook status <id>` says how many there were and how many Nook refused, and names the conversation.
- **It is what the agent says.** Nook decides nothing from it.
- **An agent that never says that it has started needs a look.** Its hook did not run, for example because of `--safe-mode`, `disableAllHooks`, or a new version that ignores it. The task is Needs review, and the signal stays until you approve or reject the task. If nothing happened in a conversation, the task goes back to what it was.
- **Nook keeps no content of files and no output of commands.** But [a command line can contain a secret](../security-model.md#what-nook-protects). `nook task delete-logs` deletes the list.
- **The list has a limit of 64 MiB for each run.** If there was more, its end says so.

## The sandbox

A forbidden command can hide in a script. The sandbox of Claude Code does not look at commands: the system itself limits where they can write and which hosts they can reach. The `nook.toml` that `nook init` creates turns it on:

```toml
[[agent]]
name = "claude"
kind = "claude-code"
command = "claude"
sandbox = true
sandbox_hosts = ["crates.io", "*.example.com"]
```

- **Commands can write in the worktree,** in the Git directory of the repository, and in a directory for temporary files, but not in your home folder. They can still read there.
- **Commands reach only the hosts in `sandbox_hosts`.** Without that key, they reach none. `*.example.com` stands for every host below `example.com`. A host is open for everything: with `github.com`, a script can push again. `localhost` and the daemon of Nook are closed too, so `nook status` does not work in there.
- **It covers the commands of the agent and what they start.** The agent's own tools for editing files and for the web run outside of it, and so do local MCP servers. Nook sees those tools [before each operation](#what-an-agent-did).
- **The gates run outside of it.** A test that the agent wrote can do there what you can do.
- **It applies to [conversations](talking.md) too.** There, Claude Code can ask you whether a command may reach another host. Without `--restricted`, it also reads your own settings files, which can open more.
- **Install dependencies in `worktree.setup`.** It runs before the agent and outside of the sandbox.
- **If the sandbox cannot start, neither does the agent.** The task is then an Error. A command that fails in the sandbox is never tried again outside of it.
- **It gives no permissions.** A command that your `args` do not allow is still refused.
- **Without `sandbox`, nothing changes.** For an agent whose kind has no sandbox, or without a kind, `sandbox = true` is an error.

On macOS, there is nothing to install. On Linux, the sandbox needs the packages `bubblewrap` and `socat`, and the task says which one is missing:

```sh
sudo apt-get install bubblewrap socat   # Debian and Ubuntu
sudo dnf install bubblewrap socat       # Fedora
```

On Ubuntu, AppArmor can stop `bubblewrap` from starting. Nook does not check this, but Claude Code then refuses to start.

Some programs need more than the worktree, such as a package manager with a cache in the home folder, a test that listens on `localhost`, or a directory in `worktree.shared`. Open it with Claude Code's own settings, in `args` and in `interactive_args`. Nook adds its part to them:

```toml
args = [
    "--settings", '{"sandbox": {"filesystem": {"allowWrite": ["~/.npm"]}, "network": {"allowLocalBinding": true}}}',
    # ...
]
```

`allowLocalBinding` opens every server on your machine that listens on `localhost`. Two settings are refused there: `sandbox.excludedCommands`, because it lets commands out of the sandbox, and `sandbox.network.allowedDomains`, because the hosts belong into `sandbox_hosts`.

It is not a boundary for security. [The security model](../security-model.md#what-nook-protects) says why.

## Forbidden commands

Some commands are not for an agent. These are forbidden by default:

| Command | Why |
|---|---|
| `git push` | It leaves the machine before the checks. Nook pushes what passed. |
| `gh`, except what only reads: `view`, `list`, `diff`, `status`, `checks`, the help, and the version | It opens, merges, or closes things on GitHub. |
| `nook`, except what only reads: `status`, `task log`, `task diff`, the help, and the version | An agent could approve its own task. |

Add your own with `[[forbid]]`, in the `nook.toml` of a project or in `~/.nook/nook.toml` for every project:

```toml
[[forbid]]
commands = ["terraform apply *", "npm publish *"]
reason = "Changes something outside the worktree"
```

- **An agent with `kind = "claude-code"` is refused such a command before it runs.** It is told why and what to do instead, and goes on. This alone does not change the result of the task. Without a kind, no rule refuses anything.
- **It holds in a conversation too,** also if you ask the agent for it. The agent then names what does it in Nook, such as `p` for the pull request.
- **A task keeps the rules that it started with.** A rule that you add while its agent runs is for later runs.
- **Changes of some files are refused as well:** those under `~/.nook/`, apart from the worktree of the task, and those in the Git directory of the repository. No setting turns this off.
- **Pushes and decisions are stopped without a rule.** For every agent, and also in a script, a `git push` to another machine fails, and the daemon refuses each request that changes something, such as `nook task approve`. No setting turns this off. The error says that Nook pushes after the checks passed, or that a person has to do this. `git fetch` and `nook status` work. [The security model](../security-model.md#what-an-agent-is-refused) says what gets around it.
- **It prevents mistakes.** It is not a boundary for security, because a script can run the same command without being seen. [The security model](../security-model.md#what-an-agent-is-refused) says what is blocked and what is not seen.
- **A command is its first words.** `terraform apply *` and `terraform apply` mean the same, and both match `terraform apply -auto-approve`. A `*` can only be the last word. Words are compared as a whole, so `git push` does not match `git stash push`.
- **Options in front of a word do not count.** `terraform apply` also matches `terraform -chdir=infra apply`. If an option has its value in a word of its own, the rule does not match. Only the options of Git are known, so `git push` also matches `git -C path push`, and an alias for it.
- **Variables and redirections are not compared.** A rule cannot name `X=1` in front of a command, or `> file` behind it.
- **What is not clear is mostly allowed.** In `sh -c "$X"`, Nook cannot know what runs. That is forbidden only if it has the words of a rule, as in `$X push`, and the agent is asked to write it plainly.
- **All rules count.** Those of a project and those in `~/.nook/nook.toml` apply together, so a project cannot take one of yours away.

Only `~/.nook/nook.toml` can turn a default off:

```toml
[forbid_default]
git_push = false
gh = false
nook = false
```
