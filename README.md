# nook

Quality Control for AI Coding Agents

nook gives a coding agent a task, commits what it changed, and runs your own checks on that commit. The checks decide whether the work passed. The agent's own report ("done", "tests pass") never does.

![The board of a project: two tasks are being worked on, two need you, and one is ready to merge](docs/images/board.png)

nook is built as a modern cottage industry: one person and a few AI agents, building with care. It is not a software factory.

> [!NOTE]
> nook is in beta, and the first release, `0.1.0`, is not out yet. Until then, [build nook yourself](docs/develop-nook-with-nook.md#before-the-first-task).

## What it does

In your repository:

```sh
nook init                                         # once: writes a nook.toml with your checks
git add nook.toml && git commit                   # on your default branch: nook reads it only from there
nook run "Show a message when the cart is empty"  # starts a task
nook                                              # opens the board in your terminal
```

1. **The agent works alone.** Each task has its own branch and its own directory, so several can run at once, and your files stay as they are.
2. **nook runs your checks.** They are ordinary commands in the `nook.toml`, such as your tests and your linter. They run on exactly the commit that nook made.
3. **You are asked only when it matters.** If a check fails, you see its output and can let the agent fix it. Even if every check passes, nook can hold a task back until you approve or reject it, for example because it changed a file that your `nook.toml` protects, or weakened a test. The board says why.
4. **What passed becomes a pull request, without asking you first.** nook pushes the branch and opens the pull request, which contains what you asked the agent. Then it follows the checks and reviews there. It never merges on its own. To open pull requests yourself, set [`auto = false`](docs/terminal-ui/pull-requests.md).

nook runs on your machine and keeps the record of each task there. Your agent talks to its provider as it always does. Once a day at most, nook asks GitHub for its newest version, which you can [turn off](docs/install.md#learn-about-a-new-version).

nook is not a sandbox: the agent and the checks run as your user. [The security model](docs/security-model.md) says what nook protects, and what it doesn't.

## What it works with

| | |
| --- | --- |
| **Systems** | macOS and Linux, on ARM and x86-64. [The versions](docs/install.md#where-it-runs) |
| **Git** | 2.43 or later |
| **GitHub** | For pull requests and for tasks from issues, with its command line tool `gh`. You can run and check tasks [without it](docs/first-task.md#without-github) |
| **Claude Code** | Tried with real logins on macOS, and used to develop nook itself. On Linux, tried only with a fake model |
| **Codex** | Supported, but [not tried with a real login yet](docs/terminal-ui/agents.md#codex). You have to trust the hooks of nook once |
| **OpenCode 2** | Supported, but [not tried with a real login yet](docs/terminal-ui/agents.md#opencode). OpenCode 1 doesn't work |
| **Any other agent** | Every command that takes a prompt works, but nook [does less for it](docs/terminal-ui/agents.md#the-kind-of-an-agent) |
| **Languages** | Any. `nook init` knows [Go](docs/presets/go.md), [JavaScript and TypeScript](docs/presets/javascript.md), [Python](docs/presets/python.md), [Ruby](docs/presets/ruby.md), and [Rust](docs/presets/rust.md), and only in these does nook notice weakened tests |

## Install it

You need an agent that is installed and logged in. On Linux, [the sandbox of Claude Code](docs/terminal-ui/agents.md#the-sandbox) also needs the packages `bubblewrap` and `socat`.

```sh
curl -fsSL https://github.com/yournook/nook/releases/latest/download/install.sh | sh
```

[Install nook](docs/install.md) explains what the script does, and how to update, go back, and remove nook. Then [the first task in your own project](docs/first-task.md) takes you to your first pull request.

## What beta means

- **Commands, settings, and the JSON of `nook status` can still change** between two versions. The notes of each release say what you have to do.
- **After an update, nook may not be able to read your old tasks.** It can't convert its database to a new version yet. It then refuses the old one, and you [start again with task 1](docs/terminal-ui/projects.md). Your branches, commits, and pull requests stay. The notes of a release begin with this if it applies. [#601](https://github.com/yournook/nook/issues/601) will change it.
- **Tell us what goes wrong.** Open [an issue](https://github.com/yournook/nook/issues/new/choose) for a bug, or ask in [Discussions](https://github.com/yournook/nook/discussions).

## Documents

**Use nook**

- [Install nook](docs/install.md)
- [The first task in your own project](docs/first-task.md)
- [The terminal UI](docs/terminal-ui.md), with a page for each of its features
- [Resume or retry a task](docs/resume.md)
- [The lead of a project](docs/lead.md): talk with an agent outside of any task
- [Groups of projects](docs/terminal-ui/groups.md)
- [Several accounts](docs/terminal-ui/accounts.md)
- [Another machine](docs/terminal-ui/another-machine.md): the agents work there, and the screen is on yours
- [The JSON of `nook status`](docs/status-json.md)

**Understand nook**

- [The security model](docs/security-model.md)
- [The rules of a task](docs/task-model.md)
- [When and why a task stopped](docs/task-history.md)
- [How the agents behave](docs/agent-behavior.md)
- [How macOS and Linux behave](docs/platform-behavior.md)

**Work on nook**

- [Contributing](CONTRIBUTING.md): bug reports and suggestions are welcome, pull requests are not accepted
- [Security policy](SECURITY.md)
- [Code of Conduct](CODE_OF_CONDUCT.md)
- [Develop nook with nook](docs/develop-nook-with-nook.md)
- [The design of the terminal UI](docs/terminal-ui-design.md)
- [Make a release](docs/releases.md)

## License

nook is licensed under the [Apache License 2.0](LICENSE).
