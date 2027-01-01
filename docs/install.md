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

## Update it

```sh
nook self update
```

This downloads the newest release for your system, verifies its checksum, and replaces the program in one step. If anything goes wrong before that, you keep the version you have. nook never updates itself without this command.

Your tasks stay. If the new version needs another database, the daemon [converts yours](terminal-ui/projects.md) when it opens it, and keeps a copy from before. Read [the notes](https://github.com/yournook/nook/releases) before you update.

- **If no task is active,** the daemon restarts with the new version.
- **If a task is active,** it continues with the previous version, and so does the daemon. The daemon also keeps starting queued tasks until nothing is active anymore, and then restarts with the new version. The command tells you so. If the messages between `nook` and the daemon have changed, commands such as `nook run` are refused until then. You can only update again after that.
- **If the terminal UI is open,** it keeps working as long as it understands the daemon. If it doesn't, it asks you to close and reopen it.

`NOOK_DOWNLOAD_URL` works here too. The directory also needs `nook.rb`, which contains the version, and the address must start with `https://` or `file:///`. A `nook.toml` can't set this variable, so a repository can't decide where your update comes from. For the same reason, a task can't update nook.

### Go back

```sh
nook self rollback
```

nook keeps the program from before the last update in `~/.nook/replaced-nook`, and this command puts it back. It works once, because no other version is kept. If the newer version has [converted a database](terminal-ui/projects.md) so that the older one can't read it, the command changes nothing. It then names the copy that nook made of each database before it converted it, and says how to go back to these. You lose every task and every change since then.

### Learn about a new version

When you use a command in a terminal, nook asks GitHub at most once a day for the newest version. If there is a newer one, a later command mentions it in one line at the end of its output. No command waits for the answer. The line never appears in JSON, when a script runs the command, or when the output goes to a file.

To check, nook downloads the file `nook.rb` from the latest release. The request contains nothing about you or your projects, only `nook` as the name of the program. GitHub sees your IP address, as with any download.

To turn this off, add this to `~/.nook/nook.toml`, or set the environment variable `NOOK_NO_UPDATE_CHECK` to `1`:

```toml
[update]
check = false
```

## Where it runs

| System | Processors | Versions |
| --- | --- | --- |
| macOS | Apple silicon, Intel | Built for macOS 11 or later. Each release is tested on macOS 15. |
| Linux | x86-64, ARM (64 bits) | Any distribution, because the program includes its own C library (musl). Each release is started on Debian 10, Ubuntu 18.04, AlmaLinux 8, and Alpine 3.12. |

nook uses your system's `git` and needs Git 2.43 or later, including on another machine that you reach with `nook --host`. `git --version` shows yours. Ubuntu 24.04 and Debian 13 come with a new enough version. Ubuntu 22.04, Debian 12, and the older distributions in the table don't, so install a newer Git there first, for example from [the Git website](https://git-scm.com/downloads/linux). On macOS, the Git in the Xcode command line tools before version 26 is also too old. Update the tools, or run `brew install git`.

With an older Git, `nook init` changes nothing, and `nook run`, `nook task retry`, and the terminal UI don't start tasks. They tell you which version they found. Issues with [a label](terminal-ui/issues.md#tasks-from-a-label) don't get a task either, and `nook status` tells you why. Tasks that you started earlier keep running, and so does the daemon. Only a Git older than 2.31 stops these tasks: it can't [keep an agent from pushing](security-model.md#what-nook-protects), so nook doesn't start a new run of the agent, and the task tells you why.

nook checks two versions: the Git that the daemon found when it started, and the one that the tasks find. Tasks use the `PATH` of your login shell, which can differ from the one in your terminal, or the `PATH` under `[env]` in a `nook.toml`. The message tells you which of the two is too old. If there is a newer Git in another directory, run `nook daemon stop` once no task is active. The next command starts the daemon again.

The macOS program is not notarized by Apple. That makes no difference if you install it with the script. If you download the archive in a browser instead, macOS refuses to open the program.

## Keep the data somewhere else

nook keeps everything in `~/.nook`. To use another directory, set `NOOK_DATA_DIR` to its absolute path, in the profile of your login shell, so that every `nook` finds the same one:

```sh
export NOOK_DATA_DIR="$HOME/work/nook"
```

- **Wherever these pages say `~/.nook`,** that directory is meant then, including for `nook.toml` and `ui.toml`. nook doesn't move what is in `~/.nook` already.
- **Choose a short path.** The daemon has its socket there, and the path of a socket is limited to about 100 bytes.
- **Each directory has a daemon of its own,** with its own projects and tasks. The agents that a daemon starts get the variable too, so the commands of nook that they run reach that daemon. A `nook.toml` can't set it.
- **With `nook --host`,** the variable counts only on your machine. On the other one, its own environment decides.

## Remove it

Stop the daemon and delete the program:

```sh
nook daemon stop
rm ~/.local/bin/nook
```

Your tasks and settings stay in `~/.nook`. To remove them too, delete this directory. It also contains the worktrees of your tasks, and files that nook [took out of them and kept](terminal-ui/kept-output.md). So first look for anything that you still want. If you [added accounts](terminal-ui/accounts.md), remove them with `nook account remove` before you stop the daemon, because that also signs them out. Then run `git worktree prune` in each repository. The branches of the tasks stay there until you delete them.

## What comes next

[The first task in your own project](first-task.md) takes you from here to your first pull request.
