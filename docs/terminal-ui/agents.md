# Agents

An agent is a program that writes code, such as Claude Code. Each `[[agent]]` in `nook.toml` gives one a name and says how to start it.

- nook uses the first one unless you choose another one in the dialog for a new task, or when you run a task again. [Tasks from a label](issues.md#the-agent-for-these-tasks) can have an agent of their own.
- `prompt` is a text around what you write, and `{task}` in it stands for what you wrote. In `args`, `{prompt}` stands for the whole text. If the agent works alone, the text ends with [what nook says about notes](notes.md).
- [Talking with an agent](talking.md) needs `interactive_args`.
- An agent in the `nook.toml` of a project replaces the one with the same name in `~/.nook/nook.toml`.

The `nook.toml` that `nook init` creates explains every setting.

## The kind of an agent

`kind` tells nook which agent it is, so that nook can do more for it:

```toml
[[agent]]
name = "claude"
kind = "claude-code"
command = "claude"
```

| Kind | Agent | What nook does for it |
|---|---|---|
| `claude-code` | Claude Code | Shows [how much of your plan is used](usage.md). Refuses [forbidden commands](#forbidden-commands), and changes of the files of nook and Git, before they happen. [Keeps what the agent did](#what-an-agent-did). Turns on [its sandbox](#the-sandbox). |
| `codex` | Codex of OpenAI | The same. Everything except the usage and the sandbox works only if [you trust the hooks of nook](#codex). For a resume and a usage limit, [`--json`](#resume-codex) is enough too. |
| `opencode` | [OpenCode 2](#opencode) | Refuses forbidden commands and changes, and keeps what the agent did, as for Claude Code. It has no sandbox. Not tried with a real model yet. |

- **Without a kind, any command works.** nook starts it with your `args`, and its exit code says how it ended. If nook doesn't know a kind, you get an error that lists the known ones.
- **nook doesn't guess the kind,** because a program of your own can have the same name. If an agent without a kind runs `claude`, `codex`, or `opencode`, `nook init` and `nook status` say what to add. Until the first release, the usage of `claude` is shown without the kind too.
- **nook never gives an agent more permissions** than your `args` do, and never changes your own settings of the agent. What it adds goes into the arguments, the environment, or files under `~/.nook/`.
- **You see what nook added.** The details of a task and `nook status <id>` list the arguments, and the names of the variables. The first line says whether there is a sandbox, which hosts it reaches, and which directories it opens. The Git options that [keep every agent from pushing](#forbidden-commands) are not in the list. What nook adds depends on the kind:
  - For Claude Code, it is `--settings` with a hook for this run, and with the sandbox. It is also `--session-id` or `--resume` with the ID of the conversation, unless your `args` decide about the conversation. If your `args` have `--settings` too, nook combines both.
  - For Codex, it is several `-c`, and `resume` with the ID of the conversation if you resume the task.
  - For OpenCode, it is the variables `OPENCODE_CONFIG_CONTENT`, which names the plugin for this run, and `OPENCODE_DISABLE_FREE_MODELS`.
- **If the agent can't ask nook, it doesn't carry out the operation.** This happens, for example, when the daemon has stopped or doesn't answer in time. The agent is told why.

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

**You have to trust the hooks of nook once.** Codex skips a hook that you don't trust, and says nothing about it. nook then couldn't refuse anything. It doesn't answer that question for you, so the first task is Needs review:

1. The reason of the task names a file, `trust.toml`. Read it. It says which command the hooks run.
2. Add all of its lines to the end of `~/.codex/config.toml`, or of the `config.toml` in your `CODEX_HOME`.
3. Look at what the agent did, and approve or reject the task.

This applies to every project. If the path of the program `nook` changes, Codex skips the hooks again, and the next task says so with new lines. Replace the old ones. Always add both entries. With only the one for `session_start`, Codex tells nook that it has started but asks nothing, and no signal says so.

Differences from Claude Code:

- **nook isn't told how an operation ended.** `nook task log <id> --operations` says `allowed` for each one that was not refused.
- **Some operations never reach nook:** a search on the web (`web_search`), what the agent types into a command that is still running (`write_stdin`), and waiting in code mode. Reading a file and a request to the web are commands, and appear as such. If Codex starts another agent, nook knows only that it was started.
- **A patch that nook can't read is refused,** because Codex names the changed files only in the text of the patch.
- **`hooks` in `-c` of your `args` is an error,** because it would replace the hooks of nook. Put your own hooks into `config.toml`, where they run next to those of nook.
- **A conversation runs with `--no-daemon`.** Nobody knows whether the hooks reach a server of Codex that is already running.
- **Codex runs hooks through your login shell.** If your profile is slow, every operation is slow. If Codex waits for more than 10 seconds, it doesn't carry out the operation.
- **The board says nothing about the usage while Codex reports no numbers.** The dialog says why. [More about it](usage.md#what-is-not-known-about-codex).

Differences in [the sandbox](#the-sandbox):

- **You choose the mode.** `--sandbox workspace-write` or `--sandbox read-only` has to be in `args` and in `interactive_args`.
- **Every host in `sandbox_hosts` needs its full name.** `*.example.com` is an error. The hosts need `workspace-write` and the feature `network_proxy`, which Codex calls experimental.
- **Codex never asks whether a command may run outside of the sandbox.** Such a command fails, even in a conversation.
- **Nothing else may decide about the sandbox.** Options such as `--yolo`, `-c sandbox_mode=…`, or `-c approval_policy=…` in the `args` are an error. In a `config.toml` of Codex, `default_permissions` is an error if there are no `sandbox_hosts`, and `sandbox_mode` is one if there are some. The task says what to take out.
- **`sandbox_write` needs `workspace-write` and no `sandbox_hosts`.** Anything else is an error, because nobody has tried it. The directories replace those in `writable_roots` of your own `config.toml`. `writable_roots` or `--add-dir` in the `args` is an error.
- **`sandbox_localhost = true` is an error.** Nobody has tried how to open only this machine. Tests that start a server or need a database fail when the agent runs them, but still work as gates. `nook init --agent codex` leaves the key out.
- **The Git directory is closed.** A commit by the agent can fail. nook commits what the agent left.
- **On Linux, it needs only `bubblewrap`.**

### Resume Codex

With [`nook task resume`](../resume.md), Codex continues the same conversation if all of the following is true. If not, `nook status <id>` says what is missing, and `nook task retry` starts a new conversation.

- **nook knows the conversation.** Codex chooses the ID itself, and passes it on through the hooks of nook once you trust them. Without the hooks, add `--json` to `args`. nook then reads the ID from the first line that Codex prints. The log of the task and what the agent said are JSON in that case, but nook still finds [a note](notes.md) of the agent in there. A conversation on a terminal has no such line.
- **`--sandbox` is in the arguments,** as `nook init` writes it. Codex keeps the sandbox with the conversation. Without the option, it would use the one of the last run, which can be wider than what your `nook.toml` says now.
- **There are no `sandbox_hosts`.** Nobody has tried whether Codex opens only these when it continues.
- **`{prompt}` is the last argument or comes after `--`.** Codex takes no options after the ID.
- **No argument decides about the conversation itself:** `resume`, `fork`, `review`, `--last`, or `--ephemeral`.

Unless you name a model in the arguments, Codex continues with the one that the conversation had.

**Not tried with the real Codex.** nook was tested with a program that behaves as [these findings](../agent-behavior.md#2-codex) about codex-cli 0.179.0 say, and not with a login. The following is still untested:

- A whole task, and a conversation with its screen that asks for trust.
- `--no-daemon` together with the hooks, and `--` in front of the prompt.
- A resume with a login, and with the hooks and the sandbox of nook in one command.
- What Codex prints when its login has expired.
- The format of its last message with `--json`, in which nook looks for a note.
- Hooks in agents that Codex starts, and for the tools of MCP servers.
- Patches that change, move, or delete a file. Only one that adds a file was seen.
- A commit in the worktree of a task, inside the sandbox.
- [The usage](usage.md#what-is-not-known-about-codex), and a limit that is reached.
- Profiles (`-p`), settings in `/etc/codex`, and `writable_roots` together with `sandbox_hosts`. An organization can also turn off hooks from the arguments, and then every task needs a look.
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

**There is no sandbox, and `--auto` allows everything that OpenCode would ask you about.** A command can then do what you can do, except what [nook refuses](#forbidden-commands). `sandbox = true` is an error for this kind. To allow less, take `--auto` out and commit an `opencode.json` with the `permissions` that the agent needs. The `nook.toml` has an example. OpenCode refuses everything else when it works alone. Don't treat the rules as a sandbox: it isn't known whether a rule for `npm test` also matches a longer command line that begins with it.

- **It has to be OpenCode 2,** the package `@opencode/cli`. OpenCode 1 doesn't load the plugin of nook, and its commands keep running after nook has stopped it.
- **`--standalone` has to be in `args` and in `interactive_args`.** Otherwise a server in the background, which all sessions share, can run the tools. nook could neither refuse nor stop anything there, so the agent doesn't start, and the task says why.
- **nook gives OpenCode a plugin for this run only.** The plugin asks nook before each operation. Your settings and your own plugins stay as they are. If `OPENCODE_CONFIG_CONTENT` is already set, nook adds its plugin to what is in there. If that isn't possible, for example because of a comment in the JSON, the agent doesn't start.
- **If the plugin doesn't load, the task is Needs review.** OpenCode continues without it and writes the reason only into its log, `~/.local/share/opencode/log/opencode.log`.
- **Your own plugins can change an operation** after nook has allowed it, if they run later. nook doesn't see that.
- **nook isn't told how an operation ended.** `nook task log <id> --operations` says `allowed` for each one that was not refused.
- **A tool that nook doesn't know has `mcp__` in front of its name,** because OpenCode doesn't say which tools are those of an MCP server. If a branch changes in the meantime, nook doesn't take that for your own work.
- **The tools `patch` and `apply_patch` are refused.** It isn't known how they name the files that they change. The agent is told to use `edit` or `write`.
- **Its commands end a moment after OpenCode.** Each one has its own process group, which nook doesn't know. They end once the server of OpenCode is gone, which took up to 6 seconds.
- **A conversation starts only without a prompt.** Nobody has tried how the interactive program takes the first one, and nook doesn't guess. So `nook run --interactive` works, and you type the prompt yourself. With a text, nook refuses to start one. It also refuses a conversation about a task that has already run, because nook tells the agent there why the task stopped. If you know the argument, add it with `{prompt}` to `interactive_args`, and both work.
- **Without a provider, OpenCode doesn't use its free hosted models.** They would get your prompt and the output of commands. nook sets `OPENCODE_DISABLE_FREE_MODELS=1` for this, unless you have set that variable yourself.
- **nook doesn't show how much of your plan is used.**
- **It can have [several accounts](accounts.md#opencode).** Nobody has tried that with real logins.
- **You can't resume its tasks, only [retry](../resume.md) them.** If the record of a conversation is gone, OpenCode starts a new one and says nothing, so the agent wouldn't know what your text is about. That is why nook doesn't resume them. A retry gives the agent what you asked for before, and your new text.

**Not tried with a real model.** nook was tested with a program that behaves as [these findings](../agent-behavior.md#4-opencode-267) say. They come from the source of OpenCode 2.6.7 (commit `e78283a2`), and from runs of it with a fake model. The following is still untested:

- A whole task, and a conversation.
- `--` in front of the prompt, and a plugin that starts a program.
- The tools of MCP servers, code mode, and what you run yourself with `!` in a conversation. According to the source of OpenCode, nook isn't asked about the latter.
- Linux.

## What an agent did

An agent with a kind tells nook when it starts, and before and after each operation. An operation is a command, a change of a file, a read, a request to the web, a skill, or the start of another agent. [Codex](#codex) and [OpenCode](#opencode) report less.

- **The details of a task [show them](details.md#what-the-agent-did),** with those that nook refused first.
- **`nook task log <id> --operations` prints them** in order, one on each line, with how each one ended. By default you get the last run of the agent, and with `--run 1` the first one. `nook status <id>` says how many there were and how many nook refused, and names the conversation.
- **It is only what the agent says.** nook decides nothing based on it.
- **An agent that never says that it has started needs a look.** Its hook didn't run, for example because of `--safe-mode` or `disableAllHooks` of Claude Code, because [Codex doesn't trust it](#codex), because [OpenCode didn't load the plugin](#opencode), or because a new version ignores it. The task is Needs review, and the signal stays until you approve or reject the task. If nothing happened in a conversation, the task goes back to what it was.
- **nook keeps no content of files and no output of commands.** But [a command line can contain a secret](../security-model.md#what-nook-protects). `nook task delete-logs` deletes the list.
- **The list is limited to 64 MiB for each run.** If there was more, its end says so.

## The sandbox

A forbidden command can hide in a script. The sandbox of an agent doesn't look at commands. Instead, the system itself limits where they can write and which hosts they can reach. The `nook.toml` that `nook init` creates turns the sandbox on. This section describes the one of Claude Code, and [the section about Codex](#codex) lists the differences. [OpenCode](#opencode) has none.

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
- **Commands reach only the hosts in `sandbox_hosts`.** Without that key, they reach none. `*.example.com` stands for every host below `example.com`. A host is open for everything: with `github.com`, a script can push again. The daemon of nook is closed too, so `nook status` doesn't work in there.
- **Commands reach no server on your machine,** and tests can't start one, unless you set [`sandbox_localhost = true`](#open-what-your-tools-need).
- **It covers the commands of the agent and what they start.** The agent's own tools for editing files and for the web run outside of it, and so do local MCP servers. nook sees those tools [before each operation](#what-an-agent-did).
- **The gates run outside of it.** There, a test that the agent wrote can do what you can do.
- **It applies to [conversations](talking.md) too.** There, Claude Code can ask you whether a command may reach another host. Without `--restricted`, it also reads your own settings files, which can open more.
- **Commands can read one file of nook in `~/.nook/tmp`,** which [keeps Git from pushing](../security-model.md#what-nook-protects). Without it, no Git command would work. nook opens it even if your own settings of Claude Code close the directory with `denyRead`. If you turn on the sandbox only in your own settings, and not with `sandbox = true`, leave `~/.nook/tmp` readable there.
- **Install dependencies in `worktree.setup`.** It runs before the agent and outside of the sandbox.
- **If the sandbox can't start, neither does the agent.** The task is then an Error. If a command fails in the sandbox, it is never tried again outside of it.
- **It gives no permissions.** A command that your `args` don't allow is still refused.
- **Without `sandbox`, nothing changes.** For an agent whose kind has no sandbox, or without a kind, `sandbox = true` is an error.

On macOS, there is nothing to install. On Linux, the sandbox needs the packages `bubblewrap` and `socat`, and the task says which one is missing:

```sh
sudo apt-get install bubblewrap socat   # Debian and Ubuntu
sudo dnf install bubblewrap socat       # Fedora
```

On Ubuntu, AppArmor can stop `bubblewrap` from starting. nook doesn't check this, but Claude Code then refuses to start.

The sandbox isn't a security boundary. [The security model](../security-model.md#what-nook-protects) says why.

### Open what your tools need

Commands can write to the worktree and to the directory that nook makes for the temporary files of the task, unless Codex runs with `--sandbox read-only`. That directory has a file `.nook-task`, which says whose it is. The sandbox of Claude Code keeps commands from changing this file, but that of Codex doesn't. If a command changes it, the directory stays when the worktree is removed. With `sandbox_hosts` for Codex, nobody has tried whether commands can write to this directory.

Some programs need more, such as a build tool with a cache in the home folder, or a test with a database. `nook init` opens what the gates of your project need:

| Project | In the `nook.toml` |
|---|---|
| [Go](../presets/go.md) | `~/Library/Caches/go-build` and `~/.cache/go-build` |
| Ruby with [RuboCop or Standard](../presets/ruby.md#what-the-agent-can-open) | `~/.cache/rubocop_cache` |
| Python with [uv](../presets/python.md#what-the-agent-can-open) | `~/.cache/uv` |
| Rails, Django, and other Python projects with tests on a database server | `sandbox_localhost = true` |
| JavaScript and Rust | Nothing |

Go uses one path on macOS and another one on Linux, and the file names both. If your tool keeps its cache elsewhere, change the path.

**`sandbox_write`** names directories that commands may write to, by their path from `/` or `~/`. If a command writes to a directory in `worktree.shared`, open that one this way too. Name only what a tool needs, because your own builds, the gates, and other projects use what a command leaves there. The following would undo the sandbox, so the agent doesn't start with them:

- Your home folder, and every directory that contains `~/.nook`, `~/.claude`, `~/.codex`, `~/.config/opencode`, `~/.ssh`, or `~/Library/LaunchAgents`, or is in one of them.
- A link or a file in place of the directory.

**`sandbox_localhost = true`** opens every server on your machine that listens on `localhost`, not only the one for your tests, and lets commands start one. It also opens these sockets:

- Those where PostgreSQL and MySQL listen on macOS by default, in `/tmp`.
- All sockets in the directory for temporary files that Claude Code gives to commands, `/tmp/claude-<your user ID>`. Tests can talk over their own sockets there, as the parallel tests of Rails do. All agents that you run with Claude Code use the same directory, so a command also reaches the sockets that commands of another agent opened there. nook can't tell which task made what in it, so it removes nothing there. If `CLAUDE_CODE_TMPDIR` is set for the agent, nook opens `claude-<your user ID>` in that directory instead.

To open another socket, name its path in Claude Code's own settings, in `args` and in `interactive_args`. nook adds its part to them:

```toml
args = [
    "--settings", '{"sandbox": {"network": {"allowUnixSockets": ["/opt/db/.s.PGSQL.5433"]}}}',
    # ...
]
```

Never name the socket of Docker. A command could use it to start a container that writes anywhere.

nook refuses some settings in `--settings`: `sandbox.excludedCommands`, because it lets commands out of the sandbox, and `allowWrite`, `allowedDomains`, and `allowLocalBinding`, because the `[[agent]]` has a key for each of them.

On Linux, nobody has tried whether a command reaches a server on your machine with `sandbox_localhost`.

## Forbidden commands

Some commands are not for agents. These are forbidden by default:

| Command | Why |
|---|---|
| `git push` | It leaves the machine before the checks. nook pushes what passed. |
| `gh`, except what only reads: `view`, `list`, `diff`, `status`, `checks`, the help, and the version | It opens, merges, or closes things on GitHub. |
| `nook`, except what only reads: `status`, `task history`, `task log`, `task diff`, the help, and the version | An agent could approve its own task. |

Add your own with `[[forbid]]`, in the `nook.toml` of a project or in `~/.nook/nook.toml` for every project:

```toml
[[forbid]]
commands = ["terraform apply *", "npm publish *"]
reason = "Changes something outside the worktree"
```

- **An agent with a kind is refused such a command before it runs.** It is told why and what to do instead, and continues. This alone doesn't change the result of the task. Without a kind, no rule refuses anything.
- **This applies in a conversation too,** even if you ask the agent for the command. The agent then names what does it in nook, such as `p` for the pull request.
- **A task keeps the rules that it started with.** If you add a rule while its agent runs, it applies to later runs.
- **Changes of some files are refused as well:** those under `~/.nook/`, apart from the worktree of the task and its `TMPDIR`, and those in the Git directory of the repository. No setting turns this off.
- **Pushes and decisions are stopped without a rule.** For every agent, and even in a script, a `git push` to another machine fails, and the daemon refuses each request that changes something, such as `nook task approve`. No setting turns this off. The error says that nook pushes after the checks passed, or that a person has to do this. `git fetch` and `nook status` work. [The security model](../security-model.md#what-an-agent-is-refused) says what gets around it.
- **It prevents mistakes.** It isn't a security boundary, because a script can run the same command without being seen. [The security model](../security-model.md#what-an-agent-is-refused) says what is blocked and what isn't seen.
- **A command is identified by its first words.** `terraform apply *` and `terraform apply` mean the same, and both match `terraform apply -auto-approve`. A `*` can only be the last word. Words are compared as a whole, so `git push` doesn't match `git stash push`. Upper and lower case are ignored only in the name of the program, because a Mac runs `gh` for `GH` too.
- **Options in front of a word don't count.** `terraform apply` also matches `terraform -chdir=infra apply`. If the value of an option is a separate word, the rule doesn't match. nook knows only the options of Git, so `git push` also matches `git -C path push`, and an alias for it.
- **Variables and redirections are not compared.** A rule can't name `X=1` in front of a command, or `> file` after it.
- **What isn't clear is mostly allowed.** In `sh -c "$X"`, nook can't know what runs. It is forbidden only if it has the words of a rule, as in `$X push`, and the agent is asked to write it plainly.
- **All rules count.** Those of a project and those in `~/.nook/nook.toml` apply together, so a project can't remove one of yours.

Only `~/.nook/nook.toml` can turn a default off:

```toml
[forbid_default]
git_push = false
gh = false
nook = false
```
