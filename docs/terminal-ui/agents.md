# Agents

An agent is a program that writes code, such as Claude Code. Each `[[agent]]` in `nook.toml` gives one a name and says how to start it.

`nook init` writes one for Claude Code. For another agent, name its [kind](#the-kind-of-an-agent): `nook init --agent codex` or `nook init --agent opencode`.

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
| `opencode` | [OpenCode 2](#opencode) | Refuses forbidden commands and changes, and keeps what the agent did, as for Claude Code. It has no sandbox. |

- **Without a kind, any command works.** nook starts it with your `args`, and its exit code says how it ended. If nook doesn't know a kind, you get an error that lists the known ones.
- **nook doesn't guess the kind,** because a program of your own can have the same name. If an agent without a kind runs `claude`, `codex`, or `opencode`, `nook init` and `nook status` say what to add.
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
- **A conversation runs with `--no-daemon`,** so that it uses no server of Codex that is already running. The hooks of nook are only in the arguments of this run.
- **Codex runs hooks through your login shell.** If your profile is slow, every operation is slow. If Codex waits for more than 10 seconds, it doesn't carry out the operation.
- **The board says nothing about the usage while Codex reports no numbers.** The dialog says why. [More about it](usage.md#the-limits-of-codex).
- **An organization can turn off hooks from the arguments.** Then every task needs a look.

Differences in [the sandbox](#the-sandbox), whose settings have [some conditions](#conditions-of-the-settings):

- **For `sandbox_hosts`, nook turns on `network_proxy`,** a feature that Codex calls experimental.
- **Codex never asks whether a command may run outside of the sandbox.** Such a command fails, even in a conversation.
- **Nothing else may decide about the sandbox.** Options such as `--yolo`, `-c sandbox_mode=…`, or `-c approval_policy=…` in the `args` are an error, and so are [some settings in a `config.toml`](#conditions-of-the-settings) of Codex. The task says what to take out. nook doesn't look into a profile of Codex (`-p`) or into `/etc/codex`, so don't choose a sandbox there.
- **The directories in `sandbox_write` replace those in `writable_roots`** of your own `config.toml`. `writable_roots` or `--add-dir` in the `args` is an error.
- **Commands reach no server on your machine.** Tests that start a server or need a database fail when the agent runs them, but still work as gates. `nook init --agent codex` leaves `sandbox_localhost` out.
- **The Git directory is closed.** A commit by the agent can fail. nook commits what the agent left.
- **On Linux, it needs only `bubblewrap`.**

### Resume Codex

With [`nook task resume`](../resume.md), Codex continues the same conversation if all of the following is true. If not, `nook status <id>` says what is missing, and `nook task retry` starts a new conversation.

- **nook knows the conversation.** Codex chooses the ID itself, and passes it on through the hooks of nook once you trust them. Without the hooks, add `--json` to `args`. nook then reads the ID from the first line that Codex prints. The log of the task and what the agent said are JSON in that case, but nook still finds [a note](notes.md) of the agent in there. A conversation on a terminal has no such line.
- **`--sandbox` is in the arguments,** as `nook init` writes it. Codex keeps the sandbox with the conversation. Without the option, it would use the one of the last run, which can be wider than what your `nook.toml` says now.
- **The agent has no `sandbox_hosts`.**
- **`{prompt}` is the last argument or comes after `--`.** Codex takes no options after the ID.
- **No argument decides about the conversation itself:** `resume`, `fork`, `review`, `--last`, or `--ephemeral`.

Unless you name a model in the arguments, Codex continues with the one that the conversation had.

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

**There is no sandbox, and `--auto` allows everything that OpenCode would ask you about.** A command can then do what you can do, except what [nook refuses](#forbidden-commands). To allow less, take `--auto` out and commit an `opencode.json` with the `permissions` that the agent needs. The `nook.toml` has an example. OpenCode refuses everything else when it works alone. Don't treat the rules as a sandbox, and don't count on a rule for `npm test` to stop a longer command line that begins with it.

- **It has to be OpenCode 2,** the package `@opencode/cli`. OpenCode 1 doesn't load the plugin of nook, and its commands keep running after nook has stopped it.
- **`--standalone` has to be in `args` and in `interactive_args`.** Otherwise a server in the background, which all sessions share, can run the tools. nook could neither refuse nor stop anything there, so the agent doesn't start, and the task says why.
- **nook gives OpenCode a plugin for this run only.** The plugin asks nook before each operation. Your settings and your own plugins stay as they are. If `OPENCODE_CONFIG_CONTENT` is already set, nook [adds its plugin](#conditions-of-the-settings) to what is in there.
- **If the plugin doesn't load, the task is Needs review.** OpenCode continues without it and writes the reason only into its log, `~/.local/share/opencode/log/opencode.log`.
- **Your own plugins can change an operation** after nook has allowed it, if they run later. nook doesn't see that.
- **nook isn't told how an operation ended.** `nook task log <id> --operations` says `allowed` for each one that was not refused.
- **A tool that nook doesn't know has `mcp__` in front of its name,** because OpenCode doesn't say which tools are those of an MCP server. If a branch changes in the meantime, nook doesn't take that for your own work.
- **The tools `patch` and `apply_patch` are refused,** because nook can't tell which files they change. The agent is told to use `edit` or `write`.
- **Its commands end a moment after OpenCode.** Each one has its own process group, which nook doesn't know. They end once the server of OpenCode is gone, which took up to 6 seconds.
- **You type the first prompt of a conversation yourself.** Start it with `nook run --interactive`, without a text. To give it a text, or to talk about a task that has already run, add `"--prompt={prompt}"` to `interactive_args`.
- **Without a provider, OpenCode doesn't use its free hosted models.** They would get your prompt and the output of commands. nook sets `OPENCODE_DISABLE_FREE_MODELS=1` for this, unless you have set that variable yourself.
- **What you run yourself with `!` in a conversation** doesn't reach nook.
- **nook doesn't show how much of your plan is used.**
- **It can have [several accounts](accounts.md#opencode).**
- **You can't resume its tasks, only [retry](../resume.md) them.** If the record of a conversation is gone, OpenCode starts a new one and says nothing, so the agent wouldn't know what your text is about. That is why nook doesn't resume them. A retry gives the agent what you asked for before, and your new text.

## Conditions of the settings

Some settings of Codex and OpenCode 2 have a condition. If it isn't met, nook refuses to start the agent and says what to change.

| Agent | Setting | Condition |
|---|---|---|
| Codex | `sandbox = true` | `args` and `interactive_args` have `--sandbox workspace-write` or `--sandbox read-only`, and [nothing else decides about the sandbox](#codex) |
| Codex | `sandbox_hosts` | `--sandbox workspace-write`, and the full name of each host, without a `*`. You can [retry](../resume.md) such a task, which starts a new conversation, but not resume it |
| Codex | `sandbox_write` | `--sandbox workspace-write`, and no `sandbox_hosts` |
| Codex | `sandbox_localhost` | Left out or `false`, because nook opens no server on your machine in the sandbox of Codex |
| Codex | `sandbox_mode` in a `config.toml` of Codex | No `sandbox_hosts`, or `sandbox = false` and no `--sandbox` in the `args` |
| Codex | `default_permissions` in a `config.toml` of Codex | `sandbox_hosts`, or `sandbox = false` and no `--sandbox` in the `args` |
| OpenCode 2 | `sandbox` | Left out or `false`, because [OpenCode has no sandbox](#opencode) |
| OpenCode 2 | `args` and `interactive_args` | [`--standalone`](#opencode) in both |
| OpenCode 2 | A conversation with a text, or about a task that has already run | `interactive_args` has `"--prompt={prompt}"`, as one argument |
| OpenCode 2 | The variable `OPENCODE_CONFIG_CONTENT` | A JSON object without comments. Your own plugins are in the list `plugins`, not in `plugin`, the key of OpenCode 1 |

## What an agent did

An agent with a kind tells nook when it starts, and before and after each operation. An operation is a command, a change of a file, a read, a request to the web, a skill, or the start of another agent. [Codex](#codex) and [OpenCode](#opencode) report less.

- **The details of a task [show them](details.md#what-the-agent-did),** with those that nook refused first.
- **`nook task log <id> --operations` prints them** in order, one on each line, with how each one ended. By default you get the last run of the agent, and with `--run 1` the first one. `nook status <id>` says how many there were and how many nook refused, and names the conversation.
- **It is only what the agent says.** nook decides nothing based on it.
- **An agent that never says that it has started needs a look.** Its hook didn't run, for example because of `--safe-mode` or `disableAllHooks` of Claude Code, because [Codex doesn't trust it](#codex), because [OpenCode didn't load the plugin](#opencode), or because a new version ignores it. The task is Needs review, and the signal stays until you approve or reject the task. If nothing happened in a conversation, the task goes back to what it was.
- **nook keeps no content of files and no output of commands.** But [a command line can contain a secret](../security-model.md#what-nook-protects). `nook task delete-logs` deletes the list.
- **The list is limited to 64 MiB for each run.** If there was more, its end says so.

## The time limit

nook stops an agent after the `timeout` of its `[[agent]]`, `"1h"` by default, also in the middle of an edit. What is in the worktree then stays there, and the gates do not run. There is one exception: if the agent was only asked to [solve a conflict](../task-model.md#the-base-branch-before-the-gates) and had committed everything, they do, and the reason says that it left nothing that is not committed.

- **An agent with a kind is told before.** It hears at what time the run ends, and is asked to bring the worktree into a state that can stay, and to end.
- **If it ends then, it has to say whether everything is done,** because the gates can pass although something is missing. It says so with [a line of its own](notes.md#when-everything-is-done) in its last message. nook never concludes it from other words. The gates run in any case, and one that fails is treated as always. If they pass and the line is missing, the work counts as unfinished:
  - If [`[retry]`](../resume.md#automatic-retries) has `timeout` in `on` and a retry is left, nook goes on with the task as after a run that the limit ended, in the same conversation. It asks the agent to finish what is missing, or to say that nothing is. nook does not do so if something waits for you anyway: a [note](notes.md) that you have not answered, or a gate with `on_fail = "review"` that did not pass.
  - Otherwise, and after a recheck or a conversation, the task needs review. The reason says why, and the last message of the agent, which was asked to say there what is missing, is among what to look at.
- **Unfinished work stays so** until an agent says that everything is done, or you approve or reject the task. It does not matter how the run of the agent that was told ended: also after an error, at the limit, after a stop, or after a crash of the daemon, each later agent is asked whether everything is done. An agent that only solves a conflict changes nothing about it.
- **It hears this in the last sixth of its time,** so 10 minutes before the end of an hour. This is never more than 15 minutes, and at least one, or half of a limit that is shorter than two minutes. There is no setting for it.
- **It hears this once in each run,** together with the result of an operation. Claude Code reads it at once, so it also hears how many minutes are left. Codex and OpenCode can read it only after the command that they have just begun. While it waits for a long command, it can hear nothing. So a command that runs until the limit still ends the run. A subagent isn't told.
- **nook notes it before it tells the agent,** because what the agent does then is judged by it. If its database is locked for more than half a second, nook lets the operation go on and tries again half a minute later.
- **OpenCode can miss it.** It reads it only with the result of an operation. If that operation fails as a whole, it comes with the next one, and an agent that ends without a next one never hears it. nook cannot see that, so the work counts as unfinished all the same. It costs a retry or a look from you, and nothing passes because of it.
- **If the limit ends the run,** the reason names the last three operations that the agent told nook of, the latest first. You see it in the details and in `nook status <id>`. Claude Code also says how an operation ended, so one that still ran is marked `no end reported`. So is one that the agent's own permissions refused. Codex and OpenCode never say it, so nothing is marked there.
- **In a conversation,** the limit counts only the time in which nothing happens. The agent isn't told then, because you are there.
- **Codex** hears it only if [you trusted the hooks](#codex).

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
- **If the sandbox can't start, no command runs.** Claude Code doesn't start then, and the task is an Error. Codex starts, but its commands fail. A command that fails in the sandbox is never tried again outside of it.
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

Commands can write to the worktree and to the directory that nook makes for the temporary files of the task, unless Codex runs with `--sandbox read-only`. With `sandbox_hosts` for Codex, its own profile `:workspace` decides where they can write. The directory for the temporary files has a file `.nook-task`, which says whose it is. The sandbox of Claude Code keeps commands from changing this file, but that of Codex doesn't. If a command changes it, the directory stays when the worktree is removed.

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
