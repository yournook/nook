# Contributing

nook is open source, but not open contribution. Like [SQLite](https://sqlite.org/copyright.html), it does not accept pull requests, and any that arrive are closed without review.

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

Everything the daemon and the clients share is in `crates/nook-protocol`: the messages, the events, the types in them such as `Task`, and the rules and wording that follow from these types alone. That crate reads no files, starts no processes, and queries neither Git nor a database. Code that does any of this is in `crates/nook-core`, which serves the daemon and the commands of `nook`. `nook-client` and `nook-tui` do not depend on `nook-core`, so changing it does not rebuild them. A test fails if they do depend on it. A module with a part in both crates has the same name in both, and the one in `nook-core` re-exports everything from the other with `pub use`. If a method on a `nook-protocol` type needs more than that crate allows, write it as a function in `nook-core`, or in an `impl` of a type there, such as `EventStore`.

Each feature has files of its own, and a shared file has one line for it, so two unrelated changes do not conflict. Requests and responses are the exception: they are all in one file, and one `match` has what the daemon does for each request.

The unit tests of `<file>.rs` are in `<file>/tests.rs`, and the code has only `#[cfg(test)] mod tests;` at its end. The tests can use everything private in the file, as if they were in it. Cargo does not read them when it builds the library, so changing a test rebuilds only the tests of its crate, not every crate that depends on it.

- **An error:** write its text where it happens, with `Error::other(…)`, or with `Error::failed(…, source)` if another error caused it. If several features need the same text, make it a function on `Error` in `crates/nook-protocol/src/error.rs`, such as `Error::daemon_stopping`. An error gets its own variant of `Error` only if some code has to tell it from the others. Tests compare the text that the user sees.
- **An event:** put its data into the `event.rs` of the feature in `nook-protocol`, such as `crates/nook-protocol/src/pull_request/event.rs`, and document there when it is recorded. Then add one line to each of these:
  - `Event` in `crates/nook-protocol/src/event.rs`. The first event of a feature also needs its `event.rs`, `mod event;` and `pub use event::…;` in the feature's module, and the path of the data in the `Event` line, such as `ReminderSet(crate::reminder::ReminderSet)`. The name in the database is the variant in snake case and never changes.
  - The match in `Task::apply` in `crates/nook-protocol/src/task/fold.rs`, for the list of tasks. If the event does not change the `Task`, add it to the last arm.
  - The match in `History::apply` in `crates/nook-core/src/records/task/history.rs`, for the details of a task and the starting point of its next run.

  A new kind also needs a sample in `samples` at the end of the feature's `event.rs`, with any `seq`. Don't change `VERSION` in `crates/nook-core/src/records/store.rs` or `PROTOCOL_VERSION`, even after other changes to the database or the protocol: if each pull request raised them, all open ones would conflict. [A release](docs/releases.md#raise-the-versions-of-the-formats) raises each version once if its format changed since the last release. The documentation of `crates/nook-protocol/src/event.rs` explains why they have to change.

  The method that records the event, such as `record_note`, goes into an `impl EventStore` in the feature's `event.rs` in `nook-core`, with its tests in `event/tests.rs` there. Code that such tests share is in `crates/nook-core/src/records/store/fixture.rs`. The samples are for the tests of every crate, which get them through the feature `samples` of `nook-protocol`.
- **A state, a trigger, or a transition of a task:** change the table in `crates/nook-protocol/src/transition.rs` and the same table in `formal/`, as [The rules of a task](docs/task-model.md#change-the-table) describes. A test fails if only one of them changes.
- **What a daemon leaves when it dies, or what the next one does with it:** change the model in [formal/tla](formal/tla/README.md) too. No test compares it with the code.
- **A field of a task:** add it to `Task` in `crates/nook-protocol/src/task.rs`, and define its value in a new task and the events that change it in `crates/nook-protocol/src/task/fold.rs`. The database stores only the events of a task, so there is nothing else to store. The compiler points out the tests that build a `Task` by hand.
- **A request:** add a variant with its fields to `Request` in `crates/nook-protocol/src/protocol.rs`, and document there what it asks for and what the answer is. Then add an arm to the `match` of `Engine::answer` in `crates/nook-core/src/service/engine.rs`, which calls the scheduler, and a sample to the file of the feature in `crates/nook-protocol/src/protocol/samples/`, such as `recheck.rs`. If it acts on a task, give it a `run`, and check that with `Seen::ensure_still` under the lock that keeps the task from running again: [what a person decides is about the run that they saw](docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw). Add it to `samples/seen.rs` too, and the daemon is tested with it. If agents that nook runs may send it, list it in `Request::allowed`. Otherwise it is refused.
- **A response:** add a variant with its fields to `Response` in the same `protocol.rs`, and a sample to the same samples file. A request that changes a task needs no new response, because it is answered with `Response::Task`. If a subscription sends the response, `LiveTasks::apply` in `crates/nook-protocol/src/subscription.rs` needs an arm for it, and the compiler will not remind you. A type that other code also uses, such as `Snapshot`, goes into the `protocol.rs` next to the feature's code, with `pub use` in `crates/nook-protocol/src/protocol.rs`.
- **Something that the scheduler does:** add the file `crates/nook-core/src/service/scheduler/<feature>.rs` with an `impl Scheduler` for the feature's methods and the types that only the feature uses. Put its tests into `<feature>/tests.rs`. Then add one line to the `mod` lines in `crates/nook-core/src/service/scheduler.rs`, sorted by name. The new file can use everything private in `scheduler.rs`. Anything that another module of `scheduler/` calls gets `pub(super)`. Take the project lock before `running`, never the other way round (see `lock_when_over`). To run a task again after it has ended, as a retry does, use `run_again` in `run_again.rs`, and tell it only what to check and what runs. Blocking work leaves the async world through `Scheduler::blocking`. `scheduler.rs` itself contains only what several features need: the queue and its slots, the run of a task to its end, and access to the store.
- **A command of the command line:** add a variant with its options and help text to the enum of its group, at the position where the help should show it: `TaskCommand` in `crates/nook-cli/src/task.rs` for `nook task`, `ProjectCommand` in `project.rs`, or `DaemonCommand` in `daemon.rs`. Then add an arm to the `match` in `run` of the same file that carries out the command, or calls a function there that does. For a command about tasks, `Here::open` in `crates/nook-cli/src/main.rs` provides the project of the current directory and a connection to the daemon. An argument of type `TaskId` needs no parser of its own.

  A command with code of its own gets a file with a clap type such as `LogArgs` and the function that carries it out. The variant holds that type, as in `Log(log::LogArgs)`, and has no documentation, because that would replace the help of the type. Commands of one feature share a file, such as `task/pull_request.rs`, whose `mod` line is in `task.rs`. A command such as `nook status` has its file in `crates/nook-cli/src/` and its variant in `Command` of `main.rs`.

  A new option of a command changes only the file of the command.
- **A kind of agent:** write an adapter in a file of its own in `crates/nook-agent/src/`, such as `claude_code.rs`, and add it to `ADAPTERS` in `kind.rs`. The core only calls the methods of the trait `Adapter`, whose documentation lists what an adapter must never do. The crate does not depend on `nook-core` and starts no programs, so its tests are quick.
- **A kind of project for `nook init`:** describe it as a `Preset` in a file of its own in `crates/nook-presets/src/`, such as `rust.rs`, and add it to `PRESETS` in `preset.rs`. The preset names the files that identify a project of this kind, and the gates, rules, setup, teardown, and copied files that its `nook.toml` gets. If only some of these projects can run a gate, such as one for a script, its `applies` tells which ones. If nook does not compare the tests of the language, name the test files in `tests`, so that a changed test file needs a person. Rules that several languages need, such as the one for CI, are in `rules.rs`. Describe the kind in `docs/presets/<name>.md`, and add it to the languages in the `README.md`. This crate does not depend on `nook-core` either.
- **A decision that a client shows:** what a state means, what a person can do now, or what comes first is decided by a pure function in `nook-protocol`, next to the type it is about, such as `Task::allows` in `task/possible.rs`, `Task::progress` in `task/progress.rs`, or `Board` in `board.rs`. Its table is tested there. The client decides only the presentation: the symbols, the colors, the keys, and the words that name them.
- **A text that a person reads:** write it in English where it is shown, with `say!("…")` from `crates/nook-words`, with its values as `{name}` inside, and a number as `count` with both forms. Do not put a sentence together from parts that are said on their own, because other languages have another order. Add the text to each file in `crates/nook-words/languages/`, or a test fails. What the daemon records and what a command prints stays in English, and a sentence of the daemon that the apps show is also in `languages/daemon.txt`. If the daemon stops saying it, it moves to `languages/daemon-earlier.txt`, because an earlier release can still say it. Nothing may be decided by a text that was said: compare the kind or the value instead.
- **A section of the details of a task:** write `crates/nook-tui/src/details/<feature>.rs` with a function that returns its `Section`, and add one line to `sections` in `details.rs`, in the order of the screen.
- **A dialog of the terminal UI:** write `crates/nook-tui/src/form/<feature>.rs` with the state of the dialog, its `says` (the text above its fields), and its `request` (what `enter` sends). Its tests go into `form/<feature>/tests.rs`. Add the field to `form.rs`, one line to `request` in `form/ask.rs`, and one line to `says` in `form_view/says.rs`. Everything it draws goes through `Ui` in `ui.rs`. A dialog with a list uses `finder` in `form_view.rs`.
- **A screen of the terminal UI:** add it to the `<feature>_screens` of the feature in `crates/nook-tui/src/fixtures/<feature>.rs`, such as `note_screens`, which returns the name and the app of each screen. The golden files are made from it, so adding another screen changes only that file. The first screens of a feature need:
  - The file, with the examples of the feature, `<feature>_screens`, and a test that calls `golden_screens(<feature>_screens)` of `crates/nook-tui/src/golden.rs`. `use super::*` brings in the examples of all other features.
  - One line in `crates/nook-tui/src/fixtures.rs`, `mod <feature>;`, and one in `crates/nook-tui/src/fixtures/features.rs`, `pub(crate) use super::<feature>::*;`, both sorted by name.

  Examples without a screen go into the same file. So does the answer to what a new dialog asks for, such as `give_draft`. Don't add another arm to `press_keys` for it. `fixtures.rs` itself contains only what most features need, such as `app`, `task`, and `render`. Tests write `use crate::fixtures::*`, so there is no list of names to change. `UPDATE_GOLDEN=1 cargo test -p nook-tui --lib` writes the golden files. A screen that can be clicked also gets a map in `crates/nook-tui/src/clicks.rs`, because a golden file does not show which of two overlapping places gets the click.

  A golden file contains the text of the screen, then a letter for the look of each cell, and then a key to the letters. There is one file for each size, in the dark colors only. The other themes follow from the dark one, which `golden.rs` and the tests of `theme.rs` check. If a dialog says the same at another size, it has no second file. So if a test fails because such a file is missing, the dialog says something different at that size: check whether it should.
- **The documentation:** describe a feature of the terminal UI in a page of its own, `docs/terminal-ui/<feature>.md`, and add one line to the list under "Pages" in `docs/terminal-ui.md`. Anything about a feature that already has a page goes there and changes no shared file. `docs/terminal-ui.md` itself covers only what applies on every screen. The names under "Sections that have moved" are for old links, so a new page needs none there.
  - A field of `nook status --json` gets one row in the table of `docs/status-json.md`. If it is an object with fields of its own, describe those in `docs/status-json/<feature>.md`, link to that page from the name of the field in the row, and add one line to `JSON_DOCUMENT` in `crates/nook-cli/tests/status.rs`. The examples stay in `docs/status-json.md`. Tests compare them with the real output, so add the new field to them too.
  - What a feature protects, or does not protect against, goes into a one-line paragraph in `docs/security-model.md`, which stays one page.

The first sample of a request or a response of a feature needs a file in `crates/nook-protocol/src/protocol/samples/` and a `mod` line in `crates/nook-protocol/src/protocol/samples.rs`. The first sample of a feature, even if it is one of an event, needs one line in `features` there.

The JSON of all samples of a feature is in `crates/nook-protocol/tests/golden/protocol/<feature>.jsonl`. Each field is on its own line, so that Git can merge two features that each add a field to the same message. On the wire, a message is one line. `UPDATE_GOLDEN=1 cargo test -p nook-protocol --lib protocol::` writes the file. A test fails if a request, a response, or an event has no sample.

## The layers of nook-core

The modules of `crates/nook-core/src` are grouped into one directory per layer. The code of a layer uses only that layer and the ones below it, so a change can break only its own layer and those above. From the top down:

| Layer | What is in it |
| --- | --- |
| `service` | The daemon: the scheduler, which decides what runs when, and the answers to the clients. |
| `run` | The run of a task: its worktree, the agent, the checks, the judgment, and the commit, including after a crash of the daemon. |
| `records` | What nook knows: the settings, and the event store with everything read from it about tasks, issues, and pull requests. |
| `repository` | The repositories of the user: Git, GitHub, which projects are registered, and what differs in a worktree. |
| `system` | What nook needs from the machine: directories and files, locks, processes, and room on the disk and in memory. |

Put a new module into the lowest layer that has everything it uses, and its `mod` line into the file of that layer, such as `crates/nook-core/src/run.rs`. If a layer needs something small from a higher one, move that down or pass it as an argument. Types of `nook-protocol` are available to every layer, as `nook_protocol::task::TaskId`. `crates/nook-core/tests/layers.rs` fails if a layer uses a higher one. Unit tests and documentation are allowed to.

## Tests and the decisions that they protect

**A test that protects a written rule names it,** in a comment or in its failure message. Whoever sees the test fail can then read what was decided and tell whether the test or the code is wrong.

- Name a rule in a document like `docs/task-model.md#change-the-table`: the path of a document in `docs/` from the root of the repository, and the heading as GitHub links to it. If the section is long, add the first words of the paragraph, such as `docs/security-model.md#what-nook-protects`, "Protected files need a person."
- If a rule was decided only in an issue or a pull request, use its number, such as `#123`. If a document has the rule too, name the document.
- If most tests in a file protect the same rule, name it once, at the top of the file or at the helper that they share. If only some do, say there which ones, or name the rule at each of them.
- Read the section first, and name it only if the test fails when the code breaks that rule. A wrong name is worse than none, because people and agents trust it. A test of a detail needs no name.

`crates/nook-core/tests/decisions.rs` reads the files in `crates/`, except itself and the golden files. It fails if a name points to a document that is not in `docs/`, or to a heading that is not in the document, so whoever renames a heading also has to change the names. In a comment, a path such as `docs/a.md` always refers to this repository. No test checks issue numbers.

**A new check is shown to fail on a broken example** before anybody trusts it. A check is a lint, a test that reads the code, a step in CI, or a signal that makes a task need review. If the example can stay as a test, keep it, as in `decisions.rs`. If it cannot, as with a clippy setting, show the example and the failure in the pull request.

## Measuring size and speed

`scripts/measure.py` counts the lines of code and tests, and measures the builds, the tests, the commands, and the memory of the daemon and the terminal UI. Run it on the commit before a change and on the commit after it, on the same machine with nothing else running, and compare the results. `scripts/measure.py --help` lists what it can measure, so you can run only the part your change affects. For example, `scripts/measure.py phase3` measures the hook that an agent runs before and after each operation, the daemon while agents query it and while it reads issues, how soon a task starts after the one it waits for, and the proofs in Lean.

## Code of Conduct

Everyone who takes part in this project is expected to follow the [Code of Conduct](CODE_OF_CONDUCT.md).
