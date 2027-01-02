# nook for the Mac

An app that shows the board of the nook on this Mac, and in which you look at a task and decide. It talks to the daemon that the terminal interface also uses, so both can be open at the same time. It needs macOS 14 on a Mac with Apple silicon.

## Build the app

```sh
gui/apps/desktop/bundle.sh ~/Applications
```

This makes `nook.app` in that directory, in place of one that is there. Quit the app first. The signature holds only for this build, so macOS can ask again after an update whether nook may use the local network and show notifications. `nook self update --app` replaces only the app of a release, so build this one again to update it.

The app starts the daemon when it opens, as `nook ui` does, and it never stops one. If the daemon stops while the app is open, `Start it` starts it again. It looks for `nook` in `~/.local/bin` and `/usr/local/bin`.

After you close the window, nook stays in the menu bar. It shows there how many tasks need you, goes on sending notifications, and paired devices can still connect. `Quit nook` ends it, and asks before if you wrote something that is not sent. With `Stay in the menu bar` turned off in the settings, it ends with its window.

The settings and the keys are in `~/.nook/ui.toml`, which the terminal UI reads too. [Settings](../../../docs/terminal-ui/settings.md#in-the-app) says what a person sees.

## Update the app

The app of a release updates itself together with `nook`. [Install nook](../../../docs/install.md#update-in-the-app-for-the-mac) says what a person sees. The app runs `nook self update --app PATH --steps`, which replaces both, and then opens the new one at the same place. An app that you built yourself doesn't look for a new version, and says so if you choose `Look for a new version`.

`nook self update` runs the new app with `--version` before it replaces anything, so that has to print `nook X.Y.Z` and open no window. It swaps the whole directory while the app still runs. So the app reads nothing from it by itself after the start. Only macOS does, such as the Japanese font, and finds the same file in the new app.

## Try a change

A build without the feature `installed` never opens `~/.nook`. It needs the home directory of another nook:

```sh
HOME=/tmp/nook-dev target/debug/nook daemon start
NOOK_APP_HOME=/tmp/nook-dev cargo run --manifest-path gui/Cargo.toml -p nook-app
```

`bundle.sh DIRECTORY --trial` makes an app of such a build, which macOS keeps apart from the installed one. Notifications, the icon, and the Japanese font are only in an app. Devices can connect to a trial only from the same Mac, unless it is started with `NOOK_APP_NETWORK=1`.

`examples/picture.rs` draws the app to a file without a window, and presses keys and clicks before:

```sh
NOOK_APP_HOME=/tmp/nook-dev cargo run --manifest-path gui/Cargo.toml -p nook-app \
  --example picture -- board.png dark 1280x800 wait enter wait
```

To draw what an update says, set `NOOK_PICTURE_UPDATE` to a script that answers `--version` and `self …` in the place of `nook`.

## Where its files are

| Path | What it is |
| --- | --- |
| `~/.nook/ui.toml` | The settings and the keys |
| `~/.nook/devices` | The paired phones and computers, and the key of this Mac |
| `~/.nook/computers` | The other Macs that this app can show, and the key with which it connects to them |
| `~/Library/Application Support/nook` | What you have looked at |

## Where the code is

| Path | What it is |
| --- | --- |
| `src/ui` | Parts that know nothing of nook: fields, lines of a diff, the terminal, buttons |
| `src/screens` | The board, a task, a conversation, and the dialogs |
| `src/nook.rs`, `src/devices.rs` | What the whole app follows: the daemon and the paired devices |
| `src/machines.rs` | The machines that the app can show, one at a time |
| `src/updates.rs`, `src/open_at.rs` | The update, and where the new app opens |
| `src/settings.rs`, `src/keys.rs` | What the person has chosen in `ui.toml`, and what each key does |
| `src/menu_bar.rs`, `src/notices.rs` | What it says outside of its window |
| `src/mac.rs` | What macOS has and GPUI does not |

What a state means, which actions a task has, and what a question says is decided in `gui/crates/model`, so that every app of nook says the same.
