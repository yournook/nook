# The graphical interface

The apps of nook show the tasks of a daemon and let you decide on them, as the terminal UI does.

| Directory | What is in it |
|---|---|
| [`apps/desktop`](apps/desktop/README.md) | The app for the Mac |
| [`apps/ios`](apps/ios/README.md) | The app for the iPhone and the iPad |
| `crates/model` | What every app shows: the board, the cards, why a task needs you, and what you can do |
| [`crates/link`](crates/link/README.md) | How a phone reaches a computer: pairing, encryption, and the rights of each device |
| `crates/ffi` | The model and the link for Swift |

This is a Cargo workspace of its own, apart from the one in the root of the repository, so that work on `crates/` does not build what only the graphical interface needs. Run its commands in this directory, such as `cargo test --workspace`.
