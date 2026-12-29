# Agents

An agent is a program that writes code, such as Claude Code. Each `[[agent]]` in `nook.toml` gives one a name and says how to start it.

- The first one is used unless you choose another one in the dialog for a new task, or when you run a task again. [Tasks from a label](issues.md#the-agent-for-these-tasks) can have an agent of their own.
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
| `claude-code` | Claude Code | Shows [how much of your plan is used](usage.md). Refuses [forbidden commands](#forbidden-commands), and changes of the files of Nook and Git, before they happen. [Keeps what the agent did](#what-an-agent-did). Gives it the result of [fast gates before it ends](gates.md#gates-before-the-agent-ends). Turns on [its sandbox](#the-sandbox). |
| `codex` | Codex of OpenAI | The same, but no result of a gate before it ends. All but the usage and the sandbox needs that [you trust the hooks of Nook](#codex). For a resume and a usage limit, [`--json`](#resume-codex) is enough too. |
| `opencode` | [OpenCode 2](#opencode) | Refuses forbidden commands and changes, and keeps what the agent did, as for Claude Code. It has no sandbox and gets no result of a gate before it ends. Not tried with a real model yet. |

- **Without a kind, any command works.** Nook starts it with your `args`, and its exit code says how it ended. A kind that Nook does not know is an error that lists the known ones.
- **Nook does not guess the kind,** because a program of your own can have the same name. If an agent without a kind runs `claude`, `codex`, or `opencode`, `nook init` and `nook status` say what to add. Until the first release, the usage of `claude` is shown without the kind too.
- **Nook never gives an agent more permissions** than your `args` do, and never changes your own settings of the agent. What it adds goes into the arguments, the environment, or files under `~/.nook/`.
- **You see what Nook added.** The details of a task and `nook status <id>` list the arguments, and the names of the variables. For Claude Code, this is `--settings` with a hook for this run, and with the sandbox, and `--session-id` or `--resume` with the ID of the conversation, unless your `args` decide about the conversation. If it [reads other projects](reach.md), the settings have rules for these, and there can be an `--add-dir`. For Codex, it is several `-c`, and `resume` with the ID of the conversation if you resume the task. For OpenCode, it is the variables `OPENCODE_CONFIG_CONTENT`, which names the plugin for this run, and `OPENCODE_DISABLE_FREE_MODELS`. The first line says whether there is a sandbox, which hosts it reaches, and which directories it opens. If your `args` have `--settings` too, Nook puts both together. The Git options that [keep every agent from pushing](#forbidden-commands) are not in the list.
- **If Nook cannot be asked, the agent does not carry out the operation.** This happens, for example, when the daemon has stopped or does not answer in time. The agent is told why.

## Codex

`nook init --agent codex` writes a `nook.toml` with this agent:

```toml
[[agent]]
name = "codex"
kind = "codex"
command = "codex"
sandbox = true
args = ["exec", "--sandbox", "workspace-write", "--", "{prompt}"]
interactive_args = ["--sandbox", "workspace-write", "--", "{prompt}"]
```

**You have to trust the hooks of Nook once.** Codex skips a hook that you do not trust, and says nothing about it. Nook could not refuse anything then. It does not answer that question for you, so the first task is Needs review:

1. The reason of the task names a file, `trust.toml`. Read it. It says which command the hooks run.
2. Add all of its lines to the end of `~/.codex/config.toml`, or of the `config.toml` in your `CODEX_HOME`.
3. Look at what the agent did, and approve or reject the task.

This holds for every project. If the path of the program `nook` changes, Codex skips the hooks again, and the next task says so with new lines. Replace the old ones. Always add both entries: with the one for `session_start` alone, Codex tells Nook that it has started but asks nothing, and no signal says so. If Codex is also [the lead](../lead.md#a-lead-with-codex), that needs three more, which are in a `trust.toml` of its own. The two here are the same in both, so have each name only once.

What differs from Claude Code:

- **Nook does not hear how an operation ended.** `nook task log <id> --operations` says `allowed` for each one that was not refused.
- **Some operations never reach Nook:** a search on the web (`web_search`), what the agent types into a command that still runs (`write_stdin`), and waiting in code mode. Reading a file and a request to the web are commands, and appear as such. Of another agent that Codex starts, Nook knows only that it was started.
- **A patch that Nook cannot read is refused,** because Codex names the changed files only in the text of the patch.
- **`hooks` in `-c` of your `args` is an error,** because it would replace the hooks of Nook. Put your own hooks into `config.toml`, where they run next to those of Nook.
- **A conversation runs with `--no-daemon`.** Nobody knows whether the hooks reach a server of Codex that already runs.
- **Codex runs hooks through your login shell.** If your profile is slow, every operation is. If Codex waits for more than 10 seconds, it does not carry out the operation.
- **The board says nothing about the usage while Codex reports no numbers.** The dialog says why. [More about it](usage.md#what-is-not-known-about-codex).

What differs in [the sandbox](#the-sandbox):

- **The mode is yours to choose.** `--sandbox workspace-write` or `--sandbox read-only` has to be in `args` and in `interactive_args`.
- **Every host in `sandbox_hosts` needs its full name.** `*.example.com` is an error. The hosts need `workspace-write` and the feature `network_proxy`, which Codex calls experimental.
- **Codex never asks whether a command may run outside of the sandbox.** Such a command fails, also in a conversation.
- **Nothing else may decide about the sandbox.** Options such as `--yolo`, `-c sandbox_mode=…`, or `-c approval_policy=…` in the `args` are an error. So is `default_permissions` in a `config.toml` of Codex if there are no `sandbox_hosts`, and `sandbox_mode` if there are some. The task says what to take out.
- **`sandbox_write` needs `workspace-write` and no `sandbox_hosts`.** Anything else is an error, because nobody has tried it. The directories replace those in `writable_roots` of your own `config.toml`. `writable_roots` or `--add-dir` in the `args` is an error.
- **`sandbox_localhost = true` is an error.** Nobody has tried how to open only this machine. Tests that start a server or need a database fail when the agent runs them, and still work as gates. `nook init --agent codex` leaves the key out.
- **The Git directory is closed.** A commit of the agent can fail. Nook commits what the agent left.
- **On Linux, it needs only `bubblewrap`.**

### Resume Codex

[`nook task resume`](../resume.md) lets Codex go on in the same conversation, if all of this is true. If not, `nook status <id>` says what is missing, and `nook task retry` starts a new conversation.

- **Nook knows the conversation.** Codex chooses the ID itself, and tells it through the hooks of Nook once you trust them. Without them, add `--json` to `args`. Nook then reads the ID from the first line that Codex prints. The log of the task and what the agent said are JSON in that case, but Nook still finds [a note](notes.md) of the agent in there. A conversation on a terminal has no such line.
- **`--sandbox` is in the arguments,** as `nook init` writes it. Codex keeps the sandbox with the conversation, and without the option it would take the one of the last run, which can be wider than what your `nook.toml` says now.
- **There are no `sandbox_hosts`.** Nobody has tried whether Codex opens only these when it goes on.
- **`{prompt}` is the last argument or comes behind `--`.** Codex takes no options behind the ID.
- **No argument decides about the conversation itself:** `resume`, `fork`, `review`, `--last`, or `--ephemeral`.

Unless you name a model in the arguments, Codex goes on with the one that the conversation had.

**Not tried with the real Codex.** Nook was tested with a program that behaves as [these findings](../agent-behavior.md#2-codex) about codex-cli 0.179.0 say, and not with a login. So these are open:

- A whole task, and a conversation with its screen that asks for trust.
- `--no-daemon` together with the hooks, and `--` in front of the prompt.
- A resume with a login, and with the hooks and the sandbox of Nook in one command.
- What Codex prints when its login has expired.
- The form of its last message with `--json`, in which Nook looks for a note.
- Hooks in agents that Codex starts, and for the tools of MCP servers.
- Patches that change, move, or delete a file. Only one that adds a file was seen.
- A commit in the worktree of a task, inside of the sandbox.
- [The usage](usage.md#what-is-not-known-about-codex), and a limit that is reached.
- Profiles (`-p`), settings in `/etc/codex`, and `writable_roots` together with `sandbox_hosts`. An organization can also turn hooks from the arguments off, and then every task needs a look.
- Linux.

## OpenCode

`nook init --agent opencode` writes a `nook.toml` with this agent:

```toml
[[agent]]
name = "opencode"
kind = "opencode"
command = "opencode"
args = ["run", "--standalone", "--auto", "--", "{prompt}"]
interactive_args = ["--standalone"]
```

**There is no sandbox, and `--auto` allows everything that OpenCode would ask you about.** A command can then do what you can do, except what [Nook refuses](#forbidden-commands). `sandbox = true` is an error for this kind. To allow less, take `--auto` out and commit an `opencode.json` with the `permissions` that the agent needs. The `nook.toml` has an example. OpenCode refuses everything else when it works alone. It is not known whether a rule for `npm test` also matches a longer command line that begins with it, so do not take the rules for a sandbox.

- **It has to be OpenCode 2,** the package `@opencode/cli`. OpenCode 1 does not load the plugin of Nook, and its commands go on after Nook has stopped it.
- **`--standalone` has to be in `args` and in `interactive_args`.** Otherwise a server in the background, which all sessions share, can run the tools. Nook could neither refuse nor stop anything there, so the agent does not start, and the task says why.
- **Nook gives OpenCode a plugin for this run only.** The plugin asks Nook before each operation. Your settings and your own plugins stay as they are. If `OPENCODE_CONFIG_CONTENT` is set already, Nook adds its plugin to what is in there. If that is not possible, for example because of a comment in the JSON, the agent does not start.
- **If the plugin does not load, the task is Needs review.** OpenCode goes on without it and writes the reason only into its log, `~/.local/share/opencode/log/opencode.log`.
- **Your own plugins can change an operation** after Nook has allowed it, if they run later. Nook does not see that.
- **Nook does not hear how an operation ended.** `nook task log <id> --operations` says `allowed` for each one that was not refused.
- **A tool that Nook does not know has `mcp__` in front of its name,** because OpenCode does not say which tools are those of an MCP server. If a branch changes in the meantime, Nook does not take that for your own work.
- **The tools `patch` and `apply_patch` are refused.** It is not known how they name the files that they change. The agent is told to use `edit` or `write`.
- **Its commands end a moment after OpenCode.** Each has a process group of its own, which Nook does not know. They end once the server of OpenCode is gone, which took up to 6 seconds.
- **A conversation starts only without a prompt.** Nobody has tried how the interactive program takes the first one, and Nook does not guess. So `nook run --interactive` works, and you type the prompt yourself. With a text it is refused, and so is a conversation about a task that has run already, because Nook tells the agent there why the task stopped. If you know the argument, add it with `{prompt}` to `interactive_args`, and both work.
- **Without a provider, OpenCode does not use its free hosted models.** They would get your prompt and the output of commands. Nook sets `OPENCODE_DISABLE_FREE_MODELS=1` for this, unless you have set that variable yourself.
- **Nook does not show how much of your plan is used.**
- **It can have [several accounts](accounts.md#opencode).** Nobody has tried that with real logins.
- **Its tasks cannot be resumed, only [retried](../resume.md).** If the record of a conversation is gone, OpenCode starts a new one and says nothing, so the agent would not know what your text is about. Nook does not do that. A retry gives the agent what you asked for before, and your new text.

**Not tried with a real model.** Nook was tested with a program that behaves as [these findings](../agent-behavior.md#4-opencode-267) say. They come from the source of OpenCode 2.6.7 (commit `e78283a2`), and from runs of it with a fake model. So these are open:

- A whole task, and a conversation.
- `--` in front of the prompt, and a plugin that starts a program.
- The tools of MCP servers, code mode, and what you run yourself with `!` in a conversation. Nook is not asked about the latter, as the source of OpenCode says.
- Linux.

## What an agent did

An agent with a kind tells Nook when it starts, and before and after each operation: a command, a change of a file, a read, a request to the web, a skill, or the start of another agent. [Codex](#codex) and [OpenCode](#opencode) tell less.

- **The details of a task [show them](details.md#what-the-agent-did),** those that Nook refused first.
- **`nook task log <id> --operations` prints them** in order, one on each line, with how each one ended. It takes the last run of the agent, and `--run 1` the first one. `nook status <id>` says how many there were and how many Nook refused, and names the conversation.
- **It is what the agent says.** Nook decides nothing from it.
- **An agent that never says that it has started needs a look.** Its hook did not run, for example because of `--safe-mode` or `disableAllHooks` of Claude Code, because [Codex does not trust it](#codex), because [OpenCode did not load the plugin](#opencode), or because a new version ignores it. The task is Needs review, and the signal stays until you approve or reject the task. If nothing happened in a conversation, the task goes back to what it was.
- **Nook keeps no content of files and no output of commands.** But [a command line can contain a secret](../security-model.md#what-nook-protects). `nook task delete-logs` deletes the list.
- **The list has a limit of 64 MiB for each run.** If there was more, its end says so.

## The sandbox

A forbidden command can hide in a script. The sandbox of an agent does not look at commands: the system itself limits where they can write and which hosts they can reach. The `nook.toml` that `nook init` creates turns it on. This section describes the one of Claude Code, and [the section about Codex](#codex) says what differs there. [OpenCode](#opencode) has none.

```toml
[[agent]]
name = "claude"
kind = "claude-code"
command = "claude"
sandbox = true
sandbox_hosts = ["crates.io", "*.example.com"]
sandbox_write = ["~/.cache/uv"]
sandbox_localhost = true
```

- **Commands can write in the worktree,** in the Git directory of the repository, and in a directory for temporary files, but not in your home folder. They can still read there. `sandbox_write` [opens more directories](#open-what-your-tools-need).
- **Commands reach only the hosts in `sandbox_hosts`.** Without that key, they reach none. `*.example.com` stands for every host below `example.com`. A host is open for everything: with `github.com`, a script can push again. The daemon of Nook is closed too, so `nook status` does not work in there.
- **Commands reach no server on your machine,** and tests cannot start one, unless you set [`sandbox_localhost = true`](#open-what-your-tools-need).
- **It covers the commands of the agent and what they start.** The agent's own tools for editing files and for the web run outside of it, and so do local MCP servers. Nook sees those tools [before each operation](#what-an-agent-did).
- **The gates run outside of it.** A test that the agent wrote can do there what you can do.
- **It applies to [conversations](talking.md) too.** There, Claude Code can ask you whether a command may reach another host. Without `--restricted`, it also reads your own settings files, which can open more.
- **Commands can read one file of Nook in `~/.nook/tmp`,** which [keeps Git from pushing](../security-model.md#what-nook-protects). Without it, no Git command would work. Nook opens it also if your own settings of Claude Code close the directory with `denyRead`. If you turn on the sandbox only in your own settings, and not with `sandbox = true`, leave `~/.nook/tmp` readable there.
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

It is not a boundary for security. [The security model](../security-model.md#what-nook-protects) says why.

### Open what your tools need

Commands can write to the worktree and to the directory that Nook makes for the temporary files of the task, unless Codex runs with `--sandbox read-only`. The sandbox of Claude Code keeps them from changing the file `.nook-task` there, which says whose it is. That of Codex does not. If a command changes it, the directory stays when the worktree goes. With `sandbox_hosts` for Codex, nobody has tried whether commands can write to this directory.

Some programs need more, such as a build tool with a cache in the home folder, or a test with a database. `nook init` opens what the gates of your project need:

| Project | In the `nook.toml` |
|---|---|
| [Go](../presets/go.md) | `~/Library/Caches/go-build` and `~/.cache/go-build` |
| Ruby with [RuboCop or Standard](../presets/ruby.md#what-the-agent-can-open) | `~/.cache/rubocop_cache` |
| Python with [uv](../presets/python.md#what-the-agent-can-open) | `~/.cache/uv` |
| Rails, Django, and other Python projects with tests on a database server | `sandbox_localhost = true` |
| JavaScript and Rust | Nothing |

Go has one path on macOS and another one on Linux, and the file names both. If your tool keeps its cache elsewhere, change the path.

**`sandbox_write`** names directories that commands may write to, by their path from `/` or `~/`. Also open a directory in `worktree.shared` this way, if a command writes to it. Name only what a tool needs: your own builds, the gates, and other projects use what a command leaves there. These would undo the sandbox, so the agent does not start with them:

- Your home folder, and every directory around `~/.nook`, `~/.claude`, `~/.codex`, `~/.config/opencode`, `~/.ssh`, or `~/Library/LaunchAgents`, or in one of them.
- A link or a file in place of the directory.

**`sandbox_localhost = true`** opens every server on your machine that listens on `localhost`, not only the one for your tests, and lets commands start one. It also opens these sockets:

- Those where PostgreSQL and MySQL listen on macOS if nobody changed that, in `/tmp`.
- All in the directory for temporary files that Claude Code gives to commands, `/tmp/claude-<your user ID>`. Tests can talk over sockets of their own there, as the parallel tests of Rails do. All agents that you run with Claude Code use the same directory, so a command also reaches the sockets that commands of another agent opened there. Nook cannot tell which task made what in it, so it removes nothing there. If `CLAUDE_CODE_TMPDIR` is set for the agent, Nook opens `claude-<your user ID>` in that directory instead.

For another socket, name its path in Claude Code's own settings, in `args` and in `interactive_args`. Nook adds its part to them:

```toml
args = [
    "--settings", '{"sandbox": {"network": {"allowUnixSockets": ["/opt/db/.s.PGSQL.5433"]}}}',
    # ...
]
```

Never name the socket of Docker. A command could start a container there that writes anywhere.

Some settings are refused in `--settings`: `sandbox.excludedCommands`, because it lets commands out of the sandbox, and `allowWrite`, `allowedDomains`, and `allowLocalBinding`, because the `[[agent]]` has a key for each of them.

On Linux, nobody has tried whether a command reaches a server on your machine with `sandbox_localhost`.

## Forbidden commands

Some commands are not for an agent. These are forbidden by default:

| Command | Why |
|---|---|
| `git push` | It leaves the machine before the checks. Nook pushes what passed. |
| `gh`, except what only reads: `view`, `list`, `diff`, `status`, `checks`, the help, and the version | It opens, merges, or closes things on GitHub. |
| `nook`, except what only reads: `status`, `task history`, `project history`, `task log`, `task diff`, the help, and the version | An agent could approve its own task. |

Add your own with `[[forbid]]`, in the `nook.toml` of a project or in `~/.nook/nook.toml` for every project:

```toml
[[forbid]]
commands = ["terraform apply *", "npm publish *"]
reason = "Changes something outside the worktree"
```

- **An agent with a kind is refused such a command before it runs.** It is told why and what to do instead, and goes on. This alone does not change the result of the task. Without a kind, no rule refuses anything.
- **It holds in a conversation too,** also if you ask the agent for it. The agent then names what does it in Nook, such as `p` for the pull request.
- **A task keeps the rules that it started with.** A rule that you add while its agent runs is for later runs.
- **Changes of some files are refused as well:** those under `~/.nook/`, apart from the worktree of the task and its `TMPDIR`, and those in the Git directory of the repository. No setting turns this off.
- **Pushes and decisions are stopped without a rule.** For every agent, and also in a script, a `git push` to another machine fails, and the daemon refuses each request that changes something, such as `nook task approve`. No setting turns this off. The error says that Nook pushes after the checks passed, or that a person has to do this. `git fetch` and `nook status` work. [The security model](../security-model.md#what-an-agent-is-refused) says what gets around it.
- **It prevents mistakes.** It is not a boundary for security, because a script can run the same command without being seen. [The security model](../security-model.md#what-an-agent-is-refused) says what is blocked and what is not seen.
- **A command is its first words.** `terraform apply *` and `terraform apply` mean the same, and both match `terraform apply -auto-approve`. A `*` can only be the last word. Words are compared as a whole, so `git push` does not match `git stash push`. Only the name of the program matches in any case, because a Mac runs `gh` for `GH` too.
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
