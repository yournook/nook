# Contributing

Nook is open source, but not open contribution. Like [SQLite](https://sqlite.org/copyright.html), it does not accept pull requests. Pull requests are closed without review.

Bug reports, suggestions, and questions are welcome.

## Reporting a bug

Open an issue with the [bug report form](https://github.com/yournook/nook/issues/new?template=bug_report.yml). Include the steps to reproduce the bug, what you expected, and what happened.

To report a security vulnerability, do not open an issue. Follow the [security policy](SECURITY.md).

## Making a suggestion

Open an issue with the [suggestion form](https://github.com/yournook/nook/issues/new?template=suggestion.yml) when you have a concrete change in mind. Describe the problem first, then the change you suggest.

To discuss an idea that is not yet concrete, start a thread in [Discussions](https://github.com/yournook/nook/discussions).

## Asking a question

Ask in [Discussions](https://github.com/yournook/nook/discussions).

## Adding a feature to the code

What belongs to one feature is in files of its own, and a shared file has one line for it. So two changes that have nothing to do with each other do not conflict.

- **An error:** add it to the enum of the feature, which is in an `error.rs` next to the code, such as `crates/nook-core/src/pull_request/error.rs`. The first error of a feature needs that file, `mod error;` and `pub use error::…;` in the module of the feature, and one line in `Error` in `crates/nook-core/src/error.rs`, sorted by name. Only an error that several features report or look for is a variant of `Error` itself.
- **An event:** put its data into the `event.rs` next to the code of the feature, such as `crates/nook-core/src/pull_request/event.rs`, and say there when it is recorded. Then add one line to each of these:
  - `Event` in `crates/nook-core/src/event.rs`. The first event of a feature needs its `event.rs`, `mod event;` and `pub use event::…;` in the module of the feature, and the path of the data in that line, such as `ReminderSet(crate::reminder::ReminderSet)`. The name in the database is the variant in snake case and never changes.
  - The match in `LiveTasks::fold` in `crates/nook-core/src/subscription.rs`. If the event changes the overview of a task, the line calls `apply_to` of the data. If not, the event is one more in the last arm.
  - The match in `describe` in `crates/nook-core/src/status.rs`, for the details of a task.
  - The match in `apply_to_tasks` in `crates/nook-core/src/store.rs`, for the table of tasks.

  A new kind also needs a migration in `store.rs`, a higher `PROTOCOL_VERSION`, and a sample in `sample_events` in `crates/nook-core/src/protocol.rs`. The documentation of `event.rs` says why.

## Code of Conduct

Everyone who takes part in this project is expected to follow the [Code of Conduct](CODE_OF_CONDUCT.md).
