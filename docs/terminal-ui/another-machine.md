# The daemon on another machine

```sh
nook --host build-server          # the terminal UI
nook --host build-server status   # a command
```

The name is one that `ssh` knows, such as a `Host` of your `~/.ssh/config`, or `user@address`. The agents, the worktrees, the checks, and the history stay on that machine. Only the screen is yours. Put `--host` before the command.

Nook runs `ssh` with your settings and keys. The daemon there opens no port. If no daemon runs there, Nook starts one.

- **You see which machine it is.** The first row of the terminal UI begins with `nook on build-server`, also while a dialog is open. The list of projects has the name at its top. A long name is cut. What runs commands, such as trying the gates or agreeing to an issue, names the machine too. One terminal UI shows one machine. For another one, open Nook in another terminal.
- **You log in once.** `ssh` may ask for a passphrase, or whether you trust the machine. The connection stays open for a minute after its last use, so the next command does not ask again. If the path of `~/.nook` is too long for this, or has a space in it, each connection logs in by itself, which needs a key that asks nothing. So does each one beyond those that the machine allows for one login, which are 10 if its `MaxSessions` is not set. The terminal UI has one for each project.
- **If Nook is not installed there, you are asked.** After a yes, Nook runs [`install.sh`](../install.md) there, for the version that you use. Without a terminal, the command fails instead.
- **The versions have to fit.** If the daemon there speaks another protocol, Nook says which machine to update. It never stops a daemon that has active tasks.
- **If the connection breaks, the tasks go on.** The screen stays as it is. The name of the machine turns red with a `!`, and a row says `No connection to build-server, trying again:` and why. Nook connects again by itself. Then the row goes away, and the screen says `Connected to build-server again.` If the connection works but the daemon there cannot follow a project, for example because it was removed, the row says so with the words of the daemon. An open conversation comes back too. What you type meanwhile is not sent, and the screen says so. `nook run --wait` connects again too, and says why it cannot. If your key needs a passphrase that no agent of `ssh` has, close Nook and open it again, because `ssh` cannot ask while the screen is in use.
- **A command that a command names is for the same machine.** `nook --host build-server status` says `nook --host build-server task drop 3`, so you can paste it. One that works only on the machine itself, such as `nook init` or `gh auth login`, is named with that machine, and so is `~/.nook/nook.toml` if the one there is meant. What a person or an agent wrote stays as it is.
- **If an answer takes long, the screen says so**, with the seconds since the oldest request. A request that has no answer after its limit fails: 1 minute for most, and 30 minutes for one that works longer, such as a push. Waiting for a task has no limit, and neither has removing a worktree, whose teardown can take as long as you allow it.

On a Linux machine that ends the processes of a user who logs out (`KillUserProcesses=yes` of systemd), run `loginctl enable-linger` there once. Otherwise the daemon ends with your last connection.

## What comes from which machine

The daemon has your repositories, the worktrees, the logs, the diffs, and the settings of the projects. The terminal UI and the commands about tasks and projects read none of these files. They ask the daemon, and get logs and diffs in pieces while you read them.

- **A path is one of the machine of the daemon.** That holds for the worktree and the logs in `nook status`, for the repositories in the dialog that adds a project, and for `~`, which is the home directory there. The path of a folder that you type into the dialog is one of that machine too.
- **A page opens in your own browser.** The daemon gives only the address. Nook opens it with `open` on macOS and `xdg-open` on Linux, and only if it begins with `https://` or `http://`.
- **A conversation goes only through the connection.** That includes the screen of the agent, your keys, and the changes beside it.

The program that you run reads these itself, from your own machine:

- `[screen]`, `[notify]`, and `[clipboard]` in `~/.nook/nook.toml`, as far as they are about the terminal in front of you
- Which board was open last, for each machine
- Whether there is a newer version of the program
- The file that you name with [`nook run --file`](../task-files.md)
- The current directory, of which it sends only the path. The daemon looks up which project has it. A folder in your home directory stands for the same folder in the home directory there: in `~/code/app`, you work with the project in `~/code/app` of the other machine.

## What is not offered for another machine

| Not offered | What to do instead |
|---|---|
| Opening a file of a worktree in an editor. Nook does not do that on one machine either. | Read [the changes in the details](details.md), or log in to the machine and open the worktree that `nook status <id>` names |
| `nook init`, also with `--try` | Add the project with [`n` in the list of projects](projects.md), which writes the same `nook.toml` and tries the gates, or run it on the machine of the daemon |
| `nook project relocate` | Run it on the machine of the daemon |
| `nook daemon` and `nook self` | Run them on the machine that they are about |

The program that an agent runs before each operation, `nook hook`, always runs beside the agent, on the machine of the daemon.

If the connection is lost, the text that you read stays on the screen. Another log or diff can be opened only once the daemon is back. What the daemon could not read is asked for again every few seconds while it is open, so it appears or goes on by itself.
