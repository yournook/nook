# The daemon on another machine

The daemon has your repositories, the worktrees, the logs, the diffs, and the settings of the projects. The terminal UI and the commands about tasks and projects read none of these files. They ask the daemon, and get logs and diffs in pieces while you read them. So they work the same whether the daemon runs on the same machine or on another one.

Nook has no option yet that connects to the daemon of another machine. This page says what will work then, so that nothing is built on the assumption of one machine.

- **A path is one of the machine of the daemon.** That holds for the worktree and the logs in `nook status`, for the repositories in the dialog that adds a project, and for `~`, which is the home directory there. The path of a folder that you type into the dialog is one of that machine too.
- **A page opens in your own browser.** The daemon gives only the address. Nook opens it with `open` on macOS and `xdg-open` on Linux, and only if it begins with `https://` or `http://`.
- **A conversation goes only through the connection.** That includes the screen of the agent, your keys, and the changes beside it.

## What is not offered for another machine

| Not offered | What to do instead |
|---|---|
| Opening a file of a worktree in an editor. Nook does not do that on one machine either. | Read [the changes in the details](details.md), or log in to the machine and open the worktree that `nook status <id>` names |
| `nook init`, also with `--try` | Add the project with [`n` in the list of projects](projects.md), which writes the same `nook.toml` and tries the gates, or run it on the machine of the daemon |
| `nook project relocate` | Run it on the machine of the daemon |
| `nook daemon` and `nook self` | Run them on the machine that they are about |

The program that an agent runs before each operation, `nook hook`, always runs beside the agent, on the machine of the daemon.

## What stays on your machine

The program that you run reads these itself, from the machine that it runs on:

- `[screen]`, `[notify]`, and `[clipboard]` in `~/.nook/nook.toml`, as far as they are about the terminal in front of you
- Which board was open last
- Whether there is a newer version of the program
- The file that you name with [`nook run --file`](../task-files.md)
- The current directory, of which it sends only the path. The daemon looks up which project has it.

If the connection is lost, the text that you read stays on the screen. Another log or diff can be opened only once the daemon is back. What the daemon could not read is asked for again every few seconds while it is open, so it appears or goes on by itself.
