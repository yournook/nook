# Install Nook

> [!NOTE]
> There is no release yet. Until the first one, [build Nook yourself](develop-nook-with-nook.md#before-the-first-task).

```sh
curl -fsSL https://github.com/yournook/nook/releases/latest/download/install.sh | sh
```

[The script](../scripts/install.sh) finds your system and processor, downloads the program from the latest release, and compares its checksum. Then it puts `nook` into `~/.local/bin`, without `sudo`. If that directory is not in your `PATH`, it prints the line to add. If anything is wrong, it exits with an error, and a `nook` that is there already stays as it is.

Run the same command to get a newer version.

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

## Where it runs

| System | Processors | Versions |
| --- | --- | --- |
| macOS | Apple silicon, Intel | Built for macOS 11 or later. Each release is tried on macOS 15. |
| Linux | x86-64, ARM (64 bits) | Any distribution, because the program brings its own C library (musl). Each release is started on Debian 10, Ubuntu 18.04, AlmaLinux 8, and Alpine 3.12. |

These Linux distributions are tried in containers on a new kernel, so the kernel of an old distribution is not tried.

Nook uses the `git` of your system, and that of an old distribution can be too old for a part of it. [The security model](security-model.md#what-nook-protects) says what needs Git 2.41.

The program for macOS is not notarized by Apple. That makes no difference for the script and for Homebrew. If you download the archive with a browser instead, macOS refuses to open the program.

## Remove it

Stop the daemon, and delete the program:

```sh
nook daemon stop
rm ~/.local/bin/nook
```

Your tasks and settings stay in `~/.nook`.
