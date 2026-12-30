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

What the daemon and every client share is in `crates/nook-protocol`: the messages, the events, the types in them such as `Task`, and the rules and the words that come from these types alone. It reads no file, starts no process, and asks neither Git nor a database. Everything that does is in `crates/nook-core`, which is for the daemon and the commands of `nook`. `nook-client` and `nook-tui` do not depend on it, so a change there does not rebuild them, and a test fails if they do. A module that has a part in both has the same name in both, and the one in `nook-core` has everything of the other with `pub use`. A method on a type of `nook-protocol` that needs more than that is a function in `nook-core`, or is in an `impl` of a type there, such as `EventStore`.

What belongs to one feature is in files of its own, and a shared file has one line for it. So two changes that have nothing to do with each other do not conflict. Requests and responses are the exception: all of them are in one file, and what the daemon does for each request is in one `match`.

The unit tests of `<file>.rs` are in `<file>/tests.rs`, and the code has only `#[cfg(test)] mod tests;` at its end. They can use everything private in the file, as if they were in it. Cargo does not read them for the library, so a change to a test rebuilds only the tests of its crate, and not every crate that depends on it.

- **An error:** write its text where it happens, with `Error::other(…)`, or with `Error::failed(…, source)` if another error is the reason. A text that several features need is a function on `Error` in `crates/nook-protocol/src/error.rs`, such as `Error::daemon_stopping`. Only an error that some code tells from the others is a variant of `Error`. A test compares the text that the user sees.
- **An event:** put its data into the `event.rs` of the feature in `nook-protocol`, such as `crates/nook-protocol/src/pull_request/event.rs`, and say there when it is recorded. Then add one line to each of these:
  - `Event` in `crates/nook-protocol/src/event.rs`. The first event of a feature needs its `event.rs`, `mod event;` and `pub use event::…;` in the module of the feature, and the path of the data in that line, such as `ReminderSet(crate::reminder::ReminderSet)`. The name in the database is the variant in snake case and never changes.
  - The match in `Task::apply` in `crates/nook-protocol/src/task/fold.rs`, for the list of tasks. If the event does not change the `Task`, it is one more in the last arm.
  - The match in `History::apply` in `crates/nook-core/src/records/task/history.rs`, for the details of a task and for what its next run starts from.

  A new kind also needs a sample in `samples` at the end of the same `event.rs` of the feature, with any `seq`. Leave `VERSION` in `crates/nook-core/src/records/store.rs` and `PROTOCOL_VERSION` as they are, also after another change to the database or the protocol: if each pull request raised them, all open ones would conflict. [A release](docs/releases.md#raise-the-versions-of-the-formats) raises each of them once if its format changed since the last release. The documentation of `crates/nook-protocol/src/event.rs` says why they have to change.

  The method that records the event, such as `record_note`, is in an `impl EventStore` in the `event.rs` of the feature in `nook-core`, and its tests are in `event/tests.rs` there. What such tests share is in `crates/nook-core/src/records/store/fixture.rs`. The samples are for the tests of every crate, which get them with the feature `samples` of `nook-protocol`.
- **A state, a trigger, or a transition of a task:** change the table in `crates/nook-protocol/src/transition.rs` and the same table in `formal/`, as [The rules of a task](docs/task-model.md#change-the-table) describes. A test fails if only one of them changes.
- **A field of a task:** add it to `Task` in `crates/nook-protocol/src/task.rs`, and say in `crates/nook-protocol/src/task/fold.rs` what it is in a new task and which events change it. The database has only the events of a task, so nothing else is stored. The compiler names the tests that build a `Task` by hand.
- **A request:** add a variant with its fields to `Request` in `crates/nook-protocol/src/protocol.rs`, and say there what it asks for and what the answer is. Then add an arm to the `match` of `Engine::answer` in `crates/nook-core/src/service/engine.rs`, which calls the scheduler, and a sample to the file of the feature in `crates/nook-protocol/src/protocol/samples/`, such as `recheck.rs`. If an agent that Nook runs may send it, name it in `Request::allowed`, or it is refused.
- **A response:** add a variant with its fields to `Response` in the same `protocol.rs`, and a sample to the same file of samples. A request that changes a task needs none, because it answers with `Response::Task`. If a subscription sends the response, `LiveTasks::apply` in `crates/nook-protocol/src/subscription.rs` needs an arm for it, which the compiler does not ask for. A type that other code uses too, such as `Snapshot`, goes into the `protocol.rs` next to the code of the feature, with `pub use` in `crates/nook-protocol/src/protocol.rs`.

- **Something that the scheduler does:** add the file `crates/nook-core/src/service/scheduler/<feature>.rs` with an `impl Scheduler` that has the methods of the feature, and the types that only it uses, and `<feature>/tests.rs` with its tests. Then add one line to the `mod` lines in `crates/nook-core/src/service/scheduler.rs`, sorted by name. The new file can use everything private in `scheduler.rs`. What another module of `scheduler/` calls gets `pub(super)`. Take the project lock before `running`, and never the other way round, see `lock_when_over`. Another run of a task that has ended, such as a retry, starts with `run_again` in `run_again.rs`, which only needs to be told what to check and what runs. Blocking work leaves the async world through `Scheduler::blocking`. `scheduler.rs` itself has only what several features need: the queue and its slots, the run of a task to its end, and access to the store.
- **A command of the command line:** add a variant with its options and its help to the enum of its group, at its place in the help: `TaskCommand` in `crates/nook-cli/src/task.rs` for `nook task`, `ProjectCommand` in `project.rs`, or `DaemonCommand` in `daemon.rs`. Then add an arm to the `match` in `run` of the same file, which carries the command out, or calls a function there that does. `Here::open` in `crates/nook-cli/src/main.rs` gives a command about tasks the project of the current directory and a connection to the daemon, and an argument of type `TaskId` needs no parser of its own. A command with code of its own gets a file with a clap type such as `LogArgs` and with the function that carries it out, and the variant holds that type without documentation, because it would replace the help of the type, such as `Log(log::LogArgs)`. Commands of one feature share a file, such as `task/pull_request.rs`, whose `mod` line is in `task.rs`. A command such as `nook status` has its file in `crates/nook-cli/src/` and its variant in `Command` of `main.rs`.

  A new option of a command changes only the file of the command.
- **A kind of agent:** write an adapter in a file of its own in `crates/nook-agent/src/`, such as `claude_code.rs`, and add it to `ADAPTERS` in `kind.rs`. The core only calls the methods of the trait `Adapter`, which says what an adapter must never do. That crate does not depend on `nook-core` and starts no program, so its tests are quick.
- **A kind of project for `nook init`:** describe it as a `Preset` in a file of its own in `crates/nook-presets/src/`, such as `rust.rs`, and add it to `PRESETS` in `preset.rs`. It says which files show that a project is of this kind, and which gates, rules, setup, teardown, and copied files its `nook.toml` gets. A gate that only some of these projects can run, such as one for a script, says in `applies` how to tell. If Nook does not compare the tests of the language, name the test files in `tests`, so that a changed one needs a person. A rule that several languages need, such as the one for CI, is in `rules.rs`. Describe the kind in `docs/presets/<name>.md`, with one line in the `README.md`. That crate does not depend on `nook-core` either.
- **A decision that a client shows:** what a state means, what a person can do now, or what comes first is a pure function in `nook-protocol`, next to the type that it is about, such as `Task::allows` in `task/possible.rs`, `Task::progress` in `task/progress.rs`, or `Board` in `board.rs`. Its table is tested there. A client only decides how it looks: the symbols, the colors, the keys, and the words that name them.
- **A section of the details of a task:** write `crates/nook-tui/src/details/<feature>.rs` with a function that returns its `Section`, and add one line to `sections` in `details.rs`, at its place on the screen.
- **A dialog of the terminal UI:** write `crates/nook-tui/src/form/<feature>.rs` with what the dialog keeps, its `says`, the text above its fields, and its `request`, what `enter` sends. Its tests are in `form/<feature>/tests.rs`. `form.rs` gets the field, `form/ask.rs` one line in `request`, and `form_view/says.rs` one line in `says`. What it draws goes through `Ui` in `ui.rs`. A dialog with a list uses `finder` in `form_view.rs`.
- **A screen of the terminal UI:** add it to the `<feature>_screens` of the feature in `crates/nook-tui/src/fixtures/<feature>.rs`, such as `note_screens`, which gives the name and the app of each screen. The golden files use it, so a further screen changes only that file. The first screens of a feature need:
  - The file, with the examples of the feature, `<feature>_screens`, and a test that calls `golden_screens(<feature>_screens)` of `crates/nook-tui/src/golden.rs`. `use super::*` has the examples of all other features.
  - One line in `crates/nook-tui/src/fixtures.rs`, `mod <feature>;`, and one in `crates/nook-tui/src/fixtures/features.rs`, `pub(crate) use super::<feature>::*;`, both sorted by name.

  An example without a screen goes into the same file, and so does the answer to what a new dialog asks for, such as `give_draft`, instead of one more arm in `press_keys`. `fixtures.rs` itself has only what most features need, such as `app`, `task`, and `render`. Tests write `use crate::fixtures::*`, so that no list of names changes. `UPDATE_GOLDEN=1 cargo test -p nook-tui --lib` writes the golden files. A screen that can be clicked also gets a map in `crates/nook-tui/src/clicks.rs`, because a golden file does not show which of two places that cover each other gets the click.

  A golden file has the text of the screen, then a letter for the look of each cell, and then what the letters stand for. There is one for each size, in the dark colors only: the other themes follow from them, which `golden.rs` and the tests of `theme.rs` check. A dialog that says the same at a further size has no second file. If a test fails because such a file is missing, the dialog says something else at that size: look whether it should.
- **The documentation:** describe a feature of the terminal UI in a page of its own, `docs/terminal-ui/<feature>.md`, and add one line to the list under "Pages" in `docs/terminal-ui.md`. What belongs to a feature that has a page goes there and changes no shared file. The entry itself has only what applies on every screen. The names under "Sections that have moved" are for old links, so a new page needs none there.
  - A field of `nook status --json` gets one row in the table of `docs/status-json.md`. If it is an object with fields of its own, describe those in `docs/status-json/<feature>.md`, link to it from the name of the field in that row, and add one line to `JSON_DOCUMENT` in `crates/nook-cli/tests/status.rs`. The examples stay in `docs/status-json.md`, because tests compare them with the real output, so a new field is in them too.
  - What a feature protects, or does not protect against, is a paragraph of one line in `docs/security-model.md`, which stays one page.

The first sample of a request or a response of a feature needs its file in `crates/nook-protocol/src/protocol/samples/` and a `mod` line in `crates/nook-protocol/src/protocol/samples.rs`. The first sample of a feature, also that of an event, needs one line in `features` there.

The JSON of all samples of a feature is in `crates/nook-protocol/tests/golden/protocol/<feature>.jsonl`, with each field on a line of its own, so that Git can merge two features that add one to the same message. On the wire, a message is one line. `UPDATE_GOLDEN=1 cargo test -p nook-protocol --lib protocol::` writes it. A test fails if a request, a response, or an event has no sample.

## The layers of nook-core

The modules of `crates/nook-core/src` are in one directory for each layer. The code of a layer uses only itself and the layers below it, so a change can only break its own layer and those above. From the top down:

| Layer | What is in it |
| --- | --- |
| `service` | The daemon: the scheduler, which decides what runs when, and the answers to the clients. |
| `run` | The run of a task: its worktree, the agent, the checks, the judgment, and the commit, also after a crash of the daemon. |
| `records` | What Nook knows: the settings, and the event store with all that is read from it about tasks, issues, and pull requests. |
| `repository` | The repositories of the user: Git, GitHub, which projects are registered, and what differs in a worktree. |
| `system` | What Nook needs from the machine: directories and files, locks, processes, and room on the disk and in the memory. |

A new module goes into the lowest layer that has everything it uses, and its `mod` line into the file of that layer, such as `crates/nook-core/src/run.rs`. If a layer needs something small from a higher one, move that down or pass it as an argument. A type of `nook-protocol` is there for every layer, as `nook_protocol::task::TaskId`. `crates/nook-core/tests/layers.rs` fails if a layer uses a higher one. Unit tests may do that, and so may the documentation.

## Tests and the decisions that they protect

**A test that protects a written rule names it,** in a comment or in the message of its failure. Whoever sees the test fail can then read what was decided, and tell whether the test or the code is wrong.

- A rule in a document has the name `docs/task-model.md#change-the-table`: the path of a document in `docs/` from the root of the repository, and the heading as GitHub links to it. If the section is long, add the first words of the paragraph, such as `docs/security-model.md#what-nook-protects`, "Protected files need a person."
- A rule that was decided only in an issue or a pull request has its number, such as `#123`. If a document has the rule too, name the document.
- If most tests of a file protect the same rule, name it once, at the top of the file or at the helper that they share. If only some do, say there which ones, or name the rule at each of them.
- Read the section first, and name it only if the test fails when the code breaks that rule. A wrong name is worse than none, because people and agents trust it. A test of a detail needs no name.

`crates/nook-core/tests/decisions.rs` reads the files in `crates/`, except for itself and the golden ones, and fails if a name leads to no document in `docs/` or to no heading in it, so whoever renames a heading also changes the names. In a comment, a path such as `docs/a.md` is always one of this repository. No test checks the number of an issue.

**A new check is shown to fail on a broken example** before anybody trusts it. A check is a lint, a test that reads the code, a step in CI, or a signal that makes a task need review. If the example can stay as a test, it stays, as in `decisions.rs`. If it cannot, such as for a setting of clippy, the pull request shows the example and the failure.

## Measuring size and speed

`scripts/measure.py` counts the lines of code and tests, and measures the builds, the tests, the commands, and the memory of the daemon and the terminal UI. Run it on the commit before a change and on the commit after it, on the same machine and with nothing else running, and compare the two. `scripts/measure.py --help` lists what it can measure, so that you can run only the part that the change is about. For example, `scripts/measure.py phase3` measures the hook that an agent runs before and after each operation, the daemon while agents ask it and while it reads issues, how soon a task starts after the one that it waits for, and the proofs in Lean.

## Code of Conduct

Everyone who takes part in this project is expected to follow the [Code of Conduct](CODE_OF_CONDUCT.md).
