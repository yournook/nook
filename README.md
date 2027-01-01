# nook

Quality Control for AI Coding Agents

nook gives a coding agent a task, commits what it changed, and runs your own checks on that commit. The checks decide whether the work passed. The agent's own report ("done", "tests pass") never does.

![The board of a project: two tasks are being worked on, two need you, and one is ready to merge](docs/images/board.png)

nook is built as a modern cottage industry: one person and a few AI agents, building with care. It is not a software factory.

> [!NOTE]
> nook is in beta, and the first release, `0.1.0`, is not out yet. Until then, [build nook yourself](docs/develop-nook-with-nook.md#before-the-first-task).

## What it does

```sh
nook init                                           # once in each project: writes a nook.toml
nook run "Show a message when the cart is empty"    # starts a task
nook                                                # opens the board
```

1. **The agent works alone.** Each task has its own branch and its own directory, so several can run at once, and your files stay as they are.
2. **nook runs your checks.** They are ordinary commands in the `nook.toml` that you commit, such as your tests and your linter. They run on exactly the commit that nook made.
3. **You are asked only when it matters.** A task waits for you if a check failed, if it changed a file that you protect, if it weakened a test, or if its risk is high. The board says why. You approve it, reject it, or let the agent fix it.
4. **What passed becomes a pull request.** nook follows its checks and reviews. It never merges on its own.

nook runs on your machine and keeps the record of each task there. Your agent talks to its provider as it always does.

nook is not a sandbox: the agent and the checks run as your user. [The security model](docs/security-model.md) says what nook protects, and what it doesn't.

## What it works with

| | |
| --- | --- |
| **Systems** | macOS and Linux, on ARM and x86-64. [The versions](docs/install.md#where-it-runs) |
| **Git** | 2.43 or later. Pull requests need GitHub and its command line tool, `gh`. Everything else works without them |
| **Claude Code** | Tried with real logins, and used to develop nook itself |
| **Codex, OpenCode 2** | Supported, but not tried with a real login yet. What is untested: [Codex](docs/terminal-ui/agents.md#codex), [OpenCode](docs/terminal-ui/agents.md#opencode) |
| **Any other agent** | [Every command](docs/terminal-ui/agents.md) that takes a prompt works, without what nook does for the three above |
| **Languages** | Any. `nook init` knows [Go](docs/presets/go.md), [JavaScript and TypeScript](docs/presets/javascript.md), [Python](docs/presets/python.md), [Ruby](docs/presets/ruby.md), and [Rust](docs/presets/rust.md) |

## Install it

```sh
curl -fsSL https://github.com/yournook/nook/releases/latest/download/install.sh | sh
```

[Install nook](docs/install.md) explains what the script does, and how to update, go back, and remove nook. Then [the first task in your own project](docs/first-task.md) takes you to your first pull request.

## What beta means

- **Commands, settings, and the JSON of `nook status` can still change** between two versions. The notes of each release say what you have to do.
- **An update can lose the list of your tasks.** nook can't convert its database to a new version yet. Your branches, commits, and pull requests stay, but nook then starts again with task 1. The notes of a release begin with this if it applies. [#601](https://github.com/yournook/nook/issues/601) will change it.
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
- [The daemon on another machine](docs/terminal-ui/another-machine.md)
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
