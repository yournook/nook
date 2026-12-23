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

What belongs to one feature is in files of its own, and a shared file has one line for it. So two changes that have nothing to do with each other do not conflict. Requests and responses are the exception: all of them are in one file, and what the daemon does for each request is in one `match`.

- **An error:** write its text where it happens, with `Error::other(…)`, or with `Error::failed(…, source)` if another error is the reason. A text that several features need is a function on `Error` in `crates/nook-core/src/error.rs`, such as `Error::daemon_stopping`. Only an error that some code tells from the others is a variant of `Error`. A test compares the text that the user sees.
- **An event:** put its data into the `event.rs` next to the code of the feature, such as `crates/nook-core/src/pull_request/event.rs`, and say there when it is recorded. Then add one line to each of these:
  - `Event` in `crates/nook-core/src/event.rs`. The first event of a feature needs its `event.rs`, `mod event;` and `pub use event::…;` in the module of the feature, and the path of the data in that line, such as `ReminderSet(crate::reminder::ReminderSet)`. The name in the database is the variant in snake case and never changes.
  - The match in `Task::apply` in `crates/nook-core/src/task/fold.rs`, for the list of tasks. If the event does not change the `Task`, it is one more in the last arm.
  - The match in `History::apply` in `crates/nook-core/src/task/history.rs`, for the details of a task and for what its next run starts from.

  A new kind also needs a higher `VERSION` in `crates/nook-core/src/store.rs`, a higher `PROTOCOL_VERSION`, and a sample in `samples` at the end of the same `event.rs` of the feature, with any `seq`. The documentation of `crates/nook-core/src/event.rs` says why. No test fails if the higher version is missing.

  The method that records the event, such as `record_note`, is in an `impl EventStore` in the same `event.rs`, and its tests are at the end of that file. What such tests share is in `crates/nook-core/src/store/fixture.rs`.
- **A state, a trigger, or a transition of a task:** change the table in `crates/nook-core/src/transition.rs` and the same table in `formal/`, as [The rules of a task](docs/task-model.md#change-the-table) describes. A test fails if only one of them changes.
- **A field of a task:** add it to `Task` in `crates/nook-core/src/task.rs`, and say in `crates/nook-core/src/task/fold.rs` what it is in a new task and which events change it. The database has only the events of a task, so nothing else is stored. The compiler names the tests that build a `Task` by hand.
- **A request:** add a variant with its fields to `Request` in `crates/nook-core/src/protocol.rs`, and say there what it asks for and what the answer is. Then add an arm to the `match` of `Engine::answer` in `crates/nook-core/src/engine.rs`, which calls the scheduler, and a sample to the file of the feature in `crates/nook-core/src/protocol/samples/`, such as `recheck.rs`.
- **A response:** add a variant with its fields to `Response` in the same `protocol.rs`, a sample to the same file of samples, and one line to the last arm of `LiveTasks::apply` in `crates/nook-core/src/subscription.rs`. A request that changes a task needs none, because it answers with `Response::Task`. A type that other code uses too, such as `Snapshot`, goes into the `protocol.rs` next to the code of the feature, with `pub use` in `crates/nook-core/src/protocol.rs`.

- **Something that the scheduler does:** add the file `crates/nook-core/src/scheduler/<feature>.rs` with an `impl Scheduler` that has the methods of the feature, the types that only it uses, and its tests. Then add one line to the `mod` lines in `crates/nook-core/src/scheduler.rs`, sorted by name. The new file can use everything private in `scheduler.rs`. What another module of `scheduler/` calls gets `pub(super)`. Take the project lock before `running`, and never the other way round, see `lock_when_over`. Another run of a task that has ended, such as a retry, starts with `run_again` in `run_again.rs`, which only needs to be told what to check and what runs. Blocking work leaves the async world through `Scheduler::blocking`. `scheduler.rs` itself has only what several features need: the queue and its slots, the run of a task to its end, and access to the store.
- **A command of the command line:** add a variant with its options and its help to the enum of its group, at its place in the help: `TaskCommand` in `crates/nook-cli/src/task.rs` for `nook task`, `ProjectCommand` in `project.rs`, or `DaemonCommand` in `daemon.rs`. Then add an arm to the `match` in `run` of the same file, which carries the command out, or calls a function there that does. `Here::open` in `crates/nook-cli/src/main.rs` gives a command about tasks the project of the current directory and a connection to the daemon, and an argument of type `TaskId` needs no parser of its own. A command with code of its own gets a file with a clap type such as `LogArgs` and with the function that carries it out, and the variant holds that type without documentation, because it would replace the help of the type, such as `Log(log::LogArgs)`. Commands of one feature share a file, such as `task/pull_request.rs`, whose `mod` line is in `task.rs`. A command such as `nook status` has its file in `crates/nook-cli/src/` and its variant in `Command` of `main.rs`.

  A new option of a command changes only the file of the command.
- **A kind of agent:** write an adapter in a file of its own in `crates/nook-agent/src/`, such as `claude_code.rs`, and add it to `ADAPTERS` in `kind.rs`. The core only calls the methods of the trait `Adapter`, which says what an adapter must never do. That crate does not depend on `nook-core` and starts no program, so its tests are quick.
- **A language whose tests are compared:** describe it as a `Language` in a file of its own in `crates/nook-test-reader/src/`, such as `go.rs`, and add it to `LANGUAGES` in `lib.rs`. It says which files hold tests, and what each place in the syntax tree is: a test, a group, a skip, a focus, a condition, or an assertion. The code is read with the tree-sitter grammar of the language, never with patterns on lines. That crate does not depend on `nook-core`, so its tests are quick, and they have to notice every change that the gate `mutants` makes. Then weaken the tests of a project on purpose: put its test files into `crates/nook-core/tests/fixtures/weakening/<language>/`, and say in `crates/nook-core/src/judgment/weakening/<language>.rs`, such as `go.rs`, how they are weakened and which signal each change gives. The `mod` line is in `weakening.rs`. Take the test files out of `tests` in the preset of the language, and say in `docs/security-model.md` what is compared and what is not seen. Rust is older than this and has its own code in `crates/nook-core/src/rust_tests.rs`.
- **A kind of project for `nook init`:** describe it as a `Preset` in a file of its own in `crates/nook-presets/src/`, such as `rust.rs`, and add it to `PRESETS` in `preset.rs`. It says which files show that a project is of this kind, and which gates, rules, setup, and copied files its `nook.toml` gets. A gate that only some of these projects can run, such as one for a script, says in `applies` how to tell. If Nook does not compare the tests of the language, name the test files in `tests`, so that a changed one needs a person. A rule that several languages need, such as the one for CI, is in `rules.rs`. Describe the kind in `docs/presets/<name>.md`, with one line in the `README.md`. That crate does not depend on `nook-core` either.
- **A screen of the terminal UI:** add it to the `<feature>_screens` of the feature in `crates/nook-tui/src/fixtures/<feature>.rs`, such as `note_screens`, which gives the name and the app of each screen. The golden files and the pictures both use it, so a further screen changes only that file. The first screens of a feature need:
  - The file, with the examples of the feature, `<feature>_screens`, and a test that calls `golden_screens(&ALL, <feature>_screens)` of `crates/nook-tui/src/golden.rs`, or `&TWO` if two themes are enough. `use super::*` has the examples of all other features.
  - One line in `crates/nook-tui/src/fixtures.rs`, `mod <feature>;`, and one in `crates/nook-tui/src/fixtures/features.rs`, `pub(crate) use super::<feature>::*;`, both sorted by name.
  - One line in `write_pictures` in `crates/nook-tui/src/picture.rs`, such as `note_screens(scheme, size),`.

  An example without a screen goes into the same file, and so does the answer to what a new dialog asks for, such as `give_draft`, instead of one more arm in `press_keys`. `fixtures.rs` itself has only what most features need, such as `app`, `task`, and `render`. Tests write `use crate::fixtures::*`, so that no list of names changes. `UPDATE_GOLDEN=1 cargo test -p nook-tui --lib` writes the golden files, and `cargo test -p nook-tui write_pictures -- --ignored` the pictures. A screen that can be clicked also gets a map in `crates/nook-tui/src/clicks.rs`, because a golden file does not show which of two places that cover each other gets the click.
- **The documentation:** describe a feature of the terminal UI in a page of its own, `docs/terminal-ui/<feature>.md`, and add one line to the list under "Pages" in `docs/terminal-ui.md`. What belongs to a feature that has a page goes there and changes no shared file. The entry itself has only what applies on every screen. The names under "Sections that have moved" are for old links, so a new page needs none there.
  - A field of `nook status --json` gets one row in the table of `docs/status-json.md`. If it is an object with fields of its own, describe those in `docs/status-json/<feature>.md`, link to it from the name of the field in that row, and add one line to `JSON_DOCUMENT` in `crates/nook-cli/tests/status.rs`. The examples stay in `docs/status-json.md`, because tests compare them with the real output, so a new field is in them too.
  - What a feature protects, or does not protect against, is a paragraph of one line in `docs/security-model.md`, which stays one page.

The first sample of a request or a response of a feature needs its file in `crates/nook-core/src/protocol/samples/` and a `mod` line in `crates/nook-core/src/protocol/samples.rs`. The first sample of a feature, also that of an event, needs one line in `features` there.

The JSON of all samples of a feature is in `crates/nook-core/tests/golden/protocol/<feature>.jsonl`. `UPDATE_GOLDEN=1 cargo test -p nook-core --lib protocol::` writes it. A test fails if a request, a response, or an event has no sample.

## Measuring size and speed

`scripts/measure.py` counts the lines of code and tests, and measures the builds, the tests, the commands, and the memory of the daemon and the terminal UI. Run it on the commit before a change and on the commit after it, on the same machine and with nothing else running, and compare the two. `scripts/measure.py --help` lists what it can measure, so that you can run only the part that the change is about.

## Code of Conduct

Everyone who takes part in this project is expected to follow the [Code of Conduct](CODE_OF_CONDUCT.md).
