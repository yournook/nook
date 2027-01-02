# Install nook

```sh
curl -fsSL https://github.com/yournook/nook/releases/latest/download/install.sh | sh
```

[The script](../scripts/install.sh) detects your system and processor, downloads the program from the latest release, and verifies its checksum. Then it puts `nook` into `~/.local/bin`, without `sudo`. If that directory isn't in your `PATH`, the script prints the line to add. If anything goes wrong, it exits with an error and leaves an existing `nook` untouched.

| Variable | What it does |
| --- | --- |
| `NOOK_INSTALL_DIR` | Installs into a different directory. Give an absolute path. |
| `NOOK_VERSION` | Installs a specific version instead of the latest, such as `0.1.0`. |
| `NOOK_DOWNLOAD_URL` | Gets the files from a different address instead of the GitHub release, such as `file:///tmp/files`. The directory needs the archive and `SHA256SUMS`. |

Set the variable for `sh`, not for `curl`:

```sh
curl -fsSL https://github.com/yournook/nook/releases/latest/download/install.sh | NOOK_VERSION=0.1.0 sh
```

The checksum comes from the same release as the program. It catches a damaged or incomplete download, but not a release that someone has tampered with.

## The app for the Mac

Download `nook-app-aarch64-apple-darwin.dmg` from [the latest release](https://github.com/yournook/nook/releases/latest), open it, and drag `nook` into `Applications`. The app uses the program `nook`, so install that first with the script above.

The app isn't notarized by Apple, so macOS refuses to open it the first time. Open System Settings, then `Privacy & Security`, and press `Open Anyway` beside `nook`.

Each release also has the same app as `nook-app-aarch64-apple-darwin.tar.gz`, which `nook self update` uses.

## Start it when you log in

The first command that needs the daemon starts it, and so does the app. So after a restart of your machine, a task that waits for its usage limit, for its time, or for a slot goes on only once you use nook. To start the daemon each time that you log in:

```sh
nook daemon install
```

`nook daemon uninstall` takes that back. You can also turn `Start the daemon at login` on and off in `General` of [the settings](terminal-ui/settings.md#change-them-on-a-screen), in the terminal UI and in the app for the Mac. nook never turns it on by itself.

- **It counts from the next login.** Neither command starts or stops a daemon.
- **There is still only one daemon.** The system runs `nook daemon start` when you log in, which does nothing if a daemon runs already. `nook daemon stop` works as before, and nothing starts the daemon again until you log in or use nook.
- **It is always the `nook` that you have installed.** `nook self update` and `nook self rollback` replace the program where it is, so the next login starts the new one. If you move the program, run `nook daemon install` once more from its new place.
- **Agents and gates get the same environment** as from a daemon that you started in a terminal, because nook always reads it from your login shell.

`nook daemon status` says whether the daemon runs, with how many active tasks and leads, and whether it starts when you log in. It starts nothing. If another `nook` starts, or the same one with the data of another directory, it names the file that says so, and `nook daemon install` replaces that.

| System | What starts the daemon | The file |
| --- | --- | --- |
| macOS | launchd | `~/Library/LaunchAgents/dev.yournook.nook.daemon.plist` |
| Linux | `systemd --user`. Without systemd, `nook daemon install` says so and changes nothing. | `~/.config/systemd/user/nook.service` |

On macOS, the daemon is also under `Login Items & Extensions` in System Settings. If you turn it off there, macOS doesn't start it, and nook doesn't know that.

On Linux, systemd ends the daemon and its active tasks once you have logged out everywhere. Run `loginctl enable-linger` if they should go on. Then the daemon also starts with the machine, before you log in.

## Update it

```sh
nook self update
```

This downloads the newest release for your system, verifies its checksum, and replaces the program in one step. If anything goes wrong before that, you keep the version you have. nook never updates itself unless you run this command or press `Update` [in the terminal UI](#update-in-the-terminal-ui) or [in the app for the Mac](#update-in-the-app-for-the-mac).

Your tasks stay. If the new version needs another database, the daemon [converts yours](terminal-ui/projects.md) when it opens it, and keeps a copy from before. Read [the notes](https://github.com/yournook/nook/releases) before you update.

- **If no task is active,** the daemon restarts with the new version. A [lead](lead.md) that is open and not working ends, with what you typed in it and didn't send.
- **If a task is active,** it continues with the previous version, and so does the daemon. The daemon also keeps starting queued tasks until nothing is active anymore, and then restarts with the new version. The command tells you so. If the messages between `nook` and the daemon have changed, commands such as `nook run` are refused until then. You can only update again after that.
- **If the terminal UI is open,** it keeps working as long as it understands the daemon, and its first row says `nook 0.2.0 is installed`. Click that, then `Start again`, to open it in the new version.
- **If another update is running,** the command waits for it, and then finds that there is nothing left to do.

`NOOK_DOWNLOAD_URL` works here too. The directory also needs `nook.rb`, which contains the version, and the address must start with `https://` or `file:///`. If it has a `release.json` with a `body`, the terminal UI shows that text as what is new. A `nook.toml` can't set this variable, so a repository can't decide where your update comes from. For the same reason, a task can't update nook.

### Update in the terminal UI

When there is a newer version, the first row of the [terminal UI](terminal-ui.md) says so, such as `nook 0.2.0 is there`. Click it, press `V` on the board, or choose `Update nook` in the list after `space`. The dialog shows your version, the new one, what the release says is new, and how many tasks are active.

- **`Update`** does the same as `nook self update`, and shows each step. Then the terminal UI starts again in the new version by itself, on the same board, with the same task and its details. If you have closed the dialog, it waits until no dialog, text field, or conversation is open and you haven't pressed a key for a second, so you don't lose what you typed.
- **`Later`** hides the line until there is a version after this one. It also stops the commands from mentioning it.
- **If something fails,** the dialog says what, and you keep the version you have.

Your active tasks continue as described above, and the first row says `nook 0.2.0 waits for active tasks` until the daemon has changed. If the messages between `nook` and the daemon have changed, the terminal UI also stays in the previous version until then.

The dialog looks for the newest version each time you open it, also if you have [turned off](#learn-about-a-new-version) the daily question. If it gets no answer, it shows the last one that is known.

With [`--host`](terminal-ui/another-machine.md), all of this is about the nook on your own computer. The dialog says so if the new version doesn't understand the nook on the other one, and the terminal UI stays in the previous version until you have updated that too.

### Update in the app for the Mac

When there is a newer version, a line at the bottom of the sidebar says so. Click it, or choose `Look for a new version` in `More`. `Update` brings the app and the program `nook` to the same version. Everything else is as in the terminal UI.

The app then opens again in the new version by itself, at the same project and the same task. It waits while a dialog or a task is open, while you are typing, while something that you wrote about a task isn't sent, and while somebody is in a conversation with an agent on a paired device. The dialog names the task or the conversation that it waits for.

`nook self update` in a terminal updates only the program. If the app is then too old for it, the app says so and has the button `Update this app`. To update both at once, say where the app is:

```sh
nook self update --app ~/Applications/nook.app
```

nook downloads and checks both before it replaces the first one. If `nook` is already the newest version, it replaces only the app. An app that is open while you run this command stays in the version before until you open it again. After an update, macOS can ask again whether nook may use the local network and show notifications.

nook replaces only the app of a release, and refuses one that you have built yourself. It can only replace the app if you can write to it and to the directory that it is in, and never asks for an administrator. If you can't write there, move the app to `Applications` in your home directory.

### Go back

```sh
nook self rollback
```

To go back with the app too, add `--app` and its path.

nook keeps the program from before the last update in `~/.nook/replaced-nook`, and this command puts it back. It works once, because no other version is kept. If the newer version has [converted a database](terminal-ui/projects.md) so that the older one can't read it, the command changes nothing. It then lists the steps with which you can still go back: to the copy that nook made of each database before it converted it. You lose every task and every change since the update, and every task of a project that you added after it.

With `--app PATH`, the app at that path goes back too, to the one that nook keeps in `~/.nook/replaced-app`. If there is none, the command changes nothing. If `nook` has gone back already, only the app does.

### Learn about a new version

When you use a command in a terminal, or while the terminal UI is open, nook asks GitHub at most once a day for the newest version. If there is a newer one, a later command mentions it in one line at the end of its output, and the terminal UI in its first row. No command waits for the answer. If there is none, such as without a network, nook asks again after an hour. The line never appears in JSON, when a script runs the command, or when the output goes to a file.

To check, nook downloads the file `nook.rb` from the latest release. If that is a newer version, it also gets the text of the release from the API of GitHub. The requests contain nothing about you or your projects, only `nook` as the name of the program. GitHub sees your IP address, as with any download.

To turn this off, add this to `~/.nook/nook.toml`, or set the environment variable `NOOK_NO_UPDATE_CHECK` to `1`:

```toml
[update]
check = false
```

## Where it runs

| System | Processors | Versions |
| --- | --- | --- |
| macOS | Apple silicon | Built for macOS 14 or later. Each release is tested on macOS 15. |
| Linux | x86-64, ARM (64 bits) | Any distribution, because the program includes its own C library (musl). Each release is started on Debian 10, Ubuntu 18.04, AlmaLinux 8, and Alpine 3.12. |

nook uses your system's `git` and needs Git 2.43 or later, including on another machine that you reach with `nook --host`. `git --version` shows yours. Ubuntu 24.04 and Debian 13 come with a new enough version. Ubuntu 22.04, Debian 12, and the older distributions in the table don't, so install a newer Git there first, for example from [the Git website](https://git-scm.com/downloads/linux). On macOS, the Git in the Xcode command line tools before version 26 is also too old. Update the tools, or run `brew install git`.

With an older Git, `nook init` changes nothing, and `nook run`, `nook task retry`, and the terminal UI don't start tasks. They tell you which version they found. Issues with [a label](terminal-ui/issues.md#tasks-from-a-label) don't get a task either, and `nook status` tells you why. Tasks that you started earlier keep running, and so does the daemon. Only a Git older than 2.31 stops these tasks: it can't [keep an agent from pushing](security-model.md#what-nook-protects), so nook doesn't start a new run of the agent, and the task tells you why.

nook checks two versions: the Git that the daemon found when it started, and the one that the tasks find. Tasks use the `PATH` of your login shell, which can differ from the one in your terminal, or the `PATH` under `[env]` in a `nook.toml`. The message tells you which of the two is too old. If there is a newer Git in another directory, run `nook daemon stop` once no task is active. The next command starts the daemon again.

The macOS program is not notarized by Apple. That makes no difference if you install it with the script. If you download the archive in a browser instead, macOS refuses to open the program. The same applies to [the app](#the-app-for-the-mac).

## Remove it

Stop the daemon and delete the program. The first line is only needed if the daemon [starts when you log in](#start-it-when-you-log-in):

```sh
nook daemon uninstall
nook daemon stop
rm ~/.local/bin/nook
```

Your tasks and settings stay in `~/.nook`. To remove them too, delete this directory. It also contains the worktrees of your tasks, and files that nook [took out of them and kept](terminal-ui/kept-output.md). So first look for anything that you still want. If you [added accounts](terminal-ui/accounts.md), remove them with `nook account remove` before you stop the daemon, because that also signs them out. Then run `git worktree prune` in each repository. The branches of the tasks stay there until you delete them.

## What comes next

[The first task in your own project](first-task.md) takes you from here to your first pull request.
