# The daemon on another machine

```sh
nook --host build-server          # the terminal UI
nook --host build-server status   # a command
```

The name is one that `ssh` knows, such as a `Host` of your `~/.ssh/config`, or `user@address`. The agents, the worktrees, the checks, and the history stay on that machine. Only the screen is on yours. Put `--host` before the command.

nook runs `ssh` with your settings and keys. The daemon on the other machine opens no port. If no daemon is running there, nook starts one.

- **You see which machine it is.** The first row of the terminal UI begins with `on build-server`, even while a dialog is open. The list of projects has the name at its top. A long name is cut. Anything that runs commands, such as agreeing to an issue, names the machine too. One terminal UI shows one machine. For another one, open nook in another terminal.
- **You log in once.** `ssh` may ask for a passphrase, or whether you trust the machine. The connection stays open for a minute after its last use, so the next command doesn't ask again. If the path of `~/.nook` is too long for this, or has a space in it, each connection logs in by itself, which needs a key that asks nothing. The same applies to each connection beyond the number that the machine allows for one login, which is 10 if its `MaxSessions` isn't set. The terminal UI has one connection for all projects, and a few for what you look at and do.
- **If nook isn't installed there, it asks you.** If you say yes, nook runs [`install.sh`](../install.md) there, for the version that you use. Without a terminal, the command fails instead.
- **The versions have to match.** If the daemon there speaks another protocol, nook says which machine to update. It never stops a daemon that has active tasks.
- **If the connection breaks, the tasks keep running.** The screen stays as it is. The name of the machine turns red with a `!`, and a row says `No connection to build-server, trying again:` and why. nook reconnects by itself. Then the row goes away, and the screen says `Connected to build-server again.` An open conversation comes back too. What you type in the meantime isn't sent, and the screen says so.
  - If the connection works but the daemon there can't follow a project, for example because it was removed, the row shows what the daemon says about it.
  - `nook run --wait` reconnects too, and says why if it can't.
  - If your key needs a passphrase that no agent of `ssh` has, close nook and open it again, because `ssh` can't ask while the screen is in use.
- **When nook suggests a command, it is for the same machine.** `nook --host build-server status` says `nook --host build-server task drop 3`, so you can paste it. If a command works only on the machine itself, such as `nook init` or `gh auth login`, nook names that machine with it. It does the same for `~/.nook/nook.toml` if it means the one there. What a person or an agent wrote stays as it is.
- **If an answer takes long, the screen says so**, with the seconds since the oldest request. A request that has no answer after its limit fails. The limit is 1 minute for most requests, and 30 minutes for one that takes longer, such as a push. Waiting for a task has no limit. Neither does removing a worktree, whose teardown can take as long as you allow.

Some Linux machines end the processes of a user who logs out (`KillUserProcesses=yes` of systemd). On such a machine, run `loginctl enable-linger` once. Otherwise the daemon ends with your last connection. The same applies to a machine where [the daemon starts when you log in](../install.md#start-it-when-you-log-in).

## In the app for the Mac

The app can show the nook of another Mac on which the app runs too. It doesn't use `ssh`, but connects as [a paired phone](../../gui/crates/link/README.md) does.

1. On the other Mac, choose `Devices` under `More`, turn devices on, and press `Copy the link`. The link works once, for 5 minutes.
2. On this Mac, choose `Connect to another Mac` under `More`, and paste the link. You can also open the link, if you have sent it to yourself. The app asks before it connects.

Both Macs are then under `Machines` in the sidebar. Click one to show it. The app shows one machine at a time, and its name is beside the title of the board. Notifications, the number in the menu bar, and the list of projects are those of that machine. What you wrote about a task of the other one and didn't send is still there when you go back.

- **It works while the app is open on the other Mac** and both can reach each other, in the same network or over a VPN. If the connection breaks, the app says so and connects again by itself.
- **The project that you add is on the other Mac,** so you write its path instead of choosing a folder.
- **To remove a machine,** click its name with the right button. Remove this Mac under `Devices` on the other one too, because its key stays valid there until then.
- **The settings and updates in the app** are always about the Mac in front of you.

## What comes from which machine

The daemon has your repositories, the worktrees, the logs, the diffs, and the settings of the projects. The terminal UI and the commands about tasks and projects read none of these files. They ask the daemon, and get logs and diffs in pieces while you read them.

- **Every path is on the machine of the daemon.** That applies to the worktree and the logs in `nook status`, to the repositories in the dialog that adds a project, and to `~`, which is the home directory there. If you type the path of a folder into the dialog, it is on that machine too.
- **A page opens in your own browser.** The daemon gives only the address. nook opens it with `open` on macOS and `xdg-open` on Linux, and only if it begins with `https://` or `http://`.
- **A conversation uses only this connection.** That includes the screen of the agent, your keys, and the changes beside it.

The program that you run reads the following itself, from your own machine:

- [The settings of the screen](settings.md) in `~/.nook/ui.toml`
- Which board was open last, for each machine
- Whether there is a newer version of the program, [and the update to it](../install.md#update-in-the-terminal-ui)
- The current directory. The program sends only the path of the directory, and the daemon looks up which project has it. A folder in your home directory stands for the same folder in the home directory there: in `~/code/app`, you work with the project in `~/code/app` of the other machine.

## What is not offered for another machine

| Not offered | What to do instead |
|---|---|
| Opening a file of a worktree in an editor. nook does not do that on one machine either. | Read [the changes in the details](details.md), or log in to the machine and open the worktree that `nook status <id>` names |
| `nook init` | Add the project with [`n` in the list of projects](projects.md), which writes the same `nook.toml`, or run it on the machine of the daemon |
| `nook project relocate` | Run it on the machine of the daemon |
| `nook daemon` and `nook self` | Run them on the machine that they are about |

`nook hook`, the program that an agent runs before each operation, always runs on the machine of the daemon, beside the agent.

If the connection is lost, the text that you are reading stays on the screen. You can open another log or diff only once the daemon is back. If the daemon couldn't read something that you have open, nook asks for it again every few seconds, so it appears or continues by itself.
