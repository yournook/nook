# nook for the iPhone and the iPad

It follows the daemon of a computer, shows what the tasks do and what needs you, and lets you decide.
You can also talk with the agent of a task, and with the lead of a project or a group.
What a state means and what can be done comes from the Rust crates in [`gui/crates`](../../crates),
so the app says the same as the terminal UI.

## Build it

You need Xcode with the platform for the iOS version of your device, and Rust with the targets
`aarch64-apple-ios` and `aarch64-apple-ios-sim` (`rustup target add`).

1. For a device, copy `Team.example.xcconfig` to `Team.xcconfig`, and put in the ID of your team. The
   simulator needs no team.
2. Open `Nook.xcodeproj` and run it. Each build first runs `build-rust.sh`, which builds the Rust side
   and writes its Swift side to `Build/`.

On the command line, `DEVELOPER_DIR` chooses the Xcode if there are several:

```sh
DEVELOPER_DIR=/path/to/Xcode.app/Contents/Developer \
    xcodebuild -project Nook.xcodeproj -scheme Nook -destination 'generic/platform=iOS' \
    -allowProvisioningUpdates build
```

`NOOK_RUST_PROFILE=dev` builds the Rust side faster, and it runs slower.

## Try it without a device

`cargo run -p nook-app-ffi --example host -- DIR SOCKET` lets the simulator reach the daemon with that
socket, and prints a code. `UITests/Walk.swift` pairs with such a code and goes through the screens.
`xcodebuild test` hands it over in `TEST_RUNNER_NOOK_LINK`. The tests act on tasks with certain titles, so
they need a daemon with those, and never the one that you work with.
