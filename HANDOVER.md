# Handover: corrections of the terminal of a person (#713)

Work in progress. This is how the three commits of the session before compare with the task.

| Finding | Where the earlier commits correct it | Test | Left to do |
|---|---|---|---|
| T1, E2, E4 | `run/shell/programs.rs` | `programs/tests.rs`, `in_use.rs` | A shell that the profile starts inside of the first one counts for ever |
| T1, lead | `Shell::ensure_unused`, `Shell::busy`, `restart.rs`, `hello` | `open_terminal/tests/lead.rs` asks each sample of the protocol | `nook daemon stop` is no request; the documents have to say so |
| T2, T3, T4, E6 | `close_terminals_of_devices`, `gui/crates/link` | `tests/devices.rs`, `revoking.rs` | Check |
| T5, T7 | `run/terminal.rs`, documents | `run/terminal/tests.rs` | Check |
| E1 | `task/possible.rs`, `place_of` | `possible/tests.rs` | Check the messages of the daemon |
| E3 | `run/recovery/terminal.rs` | its tests, `nook-cli/tests/terminal.rs` | Check |
| E5, E7, E8, E9, E10 | `terminal.rs`, `error.rs`, `push.rs`, `project.rs`, `wake_when_left` | one each | Check |
| E11 | `session.rs` (`Below`), `console.rs` | one each | Check |
| E12 | `seats/tests.rs`, `in_use.rs` | | Check |

Not run so far: the whole test suite as a normal user, clippy, the end-to-end cases, `gui/`, and the mutants.
