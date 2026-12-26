# Install Nook

> [!NOTE]
> There is no release yet. Until the first one, [build Nook yourself](develop-nook-with-nook.md#before-the-first-task).

```sh
curl -fsSL https://github.com/yournook/nook/releases/latest/download/install.sh | sh
```

[The script](../scripts/install.sh) finds your system and processor, downloads the program from the latest release, and compares its checksum. Then it puts `nook` into `~/.local/bin`, without `sudo`. If that directory is not in your `PATH`, it prints the line to add. If anything is wrong, it exits with an error, and a `nook` that is there already stays as it is.

| Variable | What it does |
| --- | --- |
| `NOOK_INSTALL_DIR` | Installs into another directory, given as an absolute path. |
| `NOOK_VERSION` | Installs another version than the latest, such as `0.1.0`. |
| `NOOK_DOWNLOAD_URL` | Takes the files from another address than the release on GitHub, such as `file:///tmp/files`. The directory needs the archive and `SHA256SUMS`. |

Set a variable for `sh`, not for `curl`:

```sh
curl -fsSL https://github.com/yournook/nook/releases/latest/download/install.sh | NOOK_VERSION=0.1.0 sh
```

The checksum comes from the same release as the program. It finds a download that is damaged or incomplete, but not a release that somebody has tampered with.

## Update it

```sh
nook self update
```

This downloads the newest release for your system, compares its checksum, and replaces the program in one step. If anything goes wrong before that, the version that you have stays as it is. Nook never updates itself without this command.

- **No task is active.** The daemon starts again with the new version.
- **A task is active.** It goes on with the version before, and so does the daemon, which also starts queued tasks until nothing is active anymore. Then it starts again with the new version. The command says so. If the messages between `nook` and the daemon have changed, commands such as `nook run` are refused until then. A second update is possible after that.
- **The terminal UI is open.** It goes on as long as it understands the daemon. If it does not, it asks you to leave and open it again.

If you installed Nook with Homebrew, `nook self update` changes nothing. Run `brew upgrade nook` instead, and then `nook daemon stop` when no task is active. The next command starts the daemon with the new version.

`NOOK_DOWNLOAD_URL` works here too. The directory also needs `nook.rb`, which says the version, and the address has to begin with `https://` or `file:///`. No `nook.toml` can set it, so no repository decides where your update comes from. For the same reason, a task cannot update Nook.

### Go back

```sh
nook self rollback
```

Nook keeps the program before the last update in `~/.nook/replaced-nook`, and this command puts it back. It works once, because no other version is kept. If the newer version has changed a database in a way that the older one cannot read, the command says so and changes nothing.

### Learn about a new version

When you use a command in a terminal, Nook asks GitHub at most once a day for the newest version. If there is a newer one, a later command says so in one line at its end. No command waits for the answer. The line never appears in JSON or if a script runs the command or its output goes to a file.

The question is a download of the file `nook.rb` of the latest release. It contains nothing about you or your projects, only the name `nook` for the program that asks. GitHub sees your IP address, as with any download.

To turn this off, put this into `~/.nook/nook.toml`, or set the environment variable `NOOK_NO_UPDATE_CHECK` to `1`:

```toml
[update]
check = false
```

## Where it runs

| System | Processors | Versions |
| --- | --- | --- |
| macOS | Apple silicon, Intel | Built for macOS 11 or later. Each release is tried on macOS 15. |
| Linux | x86-64, ARM (64 bits) | Any distribution, because the program brings its own C library (musl). Each release is started on Debian 10, Ubuntu 18.04, AlmaLinux 8, and Alpine 3.12. |

These Linux distributions are tried in containers on a new kernel, so the kernel of an old distribution is not tried.

Nook uses the `git` of your system and needs Git 2.43 or later, also on another machine that you reach with `nook --host`. `git --version` shows yours. Ubuntu 24.04 and Debian 13 have a new enough one. Ubuntu 22.04, Debian 12, and the older distributions in the table do not, so install a newer Git there first, for example from [the page of Git](https://git-scm.com/downloads/linux). On macOS, the Git in the command line tools of Xcode before version 26 is too old too. Update them, or run `brew install git`.

With an older Git, `nook init` changes nothing, and `nook run`, `nook task retry`, and the terminal UI start no task. They say which version is there. Issues with [a label](terminal-ui/issues.md#tasks-from-a-label) get no task either, and `nook status` says why. Tasks that you started before go on, and so does the daemon. Only a Git before 2.31 stops them: it cannot [keep an agent from pushing](security-model.md#what-nook-protects), so a new run of the agent does not start, and the task says why. Nook looks at two: the Git that the daemon found when it started, and the one that the tasks find. The tasks have the `PATH` of your login shell, which can be another one than in your terminal, or the `PATH` under `[env]` in a `nook.toml`. The message says which of the two is too old. If a newer Git is in another directory, run `nook daemon stop` once no task is active, and the next command starts the daemon again.

The program for macOS is not notarized by Apple. That makes no difference for the script and for Homebrew. If you download the archive with a browser instead, macOS refuses to open the program.

## Remove it

Stop the daemon, and delete the program:

```sh
nook daemon stop
rm ~/.local/bin/nook
```

Your tasks and settings stay in `~/.nook`.

## What comes next

[The first task in your own project](first-task.md) goes from here to your first pull request.
