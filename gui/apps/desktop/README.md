# nook for the Mac

An app that shows the board of the nook on this Mac, and in which you look at a task and decide. It talks to the daemon that the terminal interface also uses, so both can be open at the same time. It needs macOS 14 on a Mac with Apple silicon.

## Build the app

```sh
gui/apps/desktop/bundle.sh ~/Applications
```

This makes `nook.app` in that directory, in place of one that is there. Quit the app first. The signature holds only for this build, so macOS can ask again after an update whether nook may use the local network and show notifications.

The app starts the daemon when it opens, as `nook ui` does, and it never stops one. If the daemon stops while the app is open, `Start it` starts it again. It looks for `nook` in `~/.local/bin`, `/opt/homebrew/bin`, and `/usr/local/bin`.

After you close the window, nook stays in the menu bar. It shows there how many tasks need you, goes on sending notifications, and paired devices can still connect. `Quit nook` ends it, and asks before if you wrote something that is not sent. With `More`, `Keep nook in the menu bar` turned off, it ends with its window.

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

## Where its files are

| Path | What it is |
| --- | --- |
| `~/.nook/devices` | The paired phones and computers, and the key of this Mac |
| `~/Library/Application Support/nook` | What you have looked at, the appearance and the language that you chose, and whether nook stays in the menu bar |

## Where the code is

| Path | What it is |
| --- | --- |
| `src/ui` | Parts that know nothing of nook: fields, lines of a diff, the terminal, buttons |
| `src/screens` | The board, a task, a conversation, and the dialogs |
| `src/nook.rs`, `src/devices.rs` | What the whole app follows: the daemon and the paired devices |
| `src/menu_bar.rs`, `src/notices.rs` | What it says outside of its window |
| `src/mac.rs` | What macOS has and GPUI does not |

What a state means, which actions a task has, and what a question says is decided in `gui/crates/model`, so that every app of nook says the same.
