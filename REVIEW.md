# Review of `open-a-terminal-in-a-worktree` (56a75844, the last commit alone)

## Verdict

**It can go in after corrections.** The daemon refuses the four new requests to agents and leads, and that holds. But a lead can still end the terminal of a person by another way (1), and removing or turning off a device does less than one would expect (2, 3). Correct 1 to 3. The rest is small.

## Findings

### 1. A lead ends a person's terminal, without a yes, while it works

`crates/nook-protocol/src/protocol.rs:717, 746, 753`; `crates/nook-core/src/service/scheduler/clean.rs:86`; `crates/nook-core/src/run/shell/programs.rs:49`

`CloseTerminal` is for people only. `CleanTask`, `RemoveProject`, and `RestartDaemon` are allowed to every lead, and each ends a terminal that is "not in use". A loop that the shell runs itself is no program for nook, because only other processes count.

Steps: open the terminal of a passed task, type `while :; do echo t >> file; done`, and leave. A lead whose program does not ask sends `clean_task`.

**Ran it**, with a test of mine on the engine: the state was `clients: 0, programs: []`, the answer was `TaskCleaned`, and the terminal and worktree were gone. For the other two requests I only read the code.

This breaks "Only a person can … close it" (`docs/security-model.md`, "The terminal of a person", and `terminal.md`). The existing tests pass because they send only the new requests.

Proposal: if a lead asks (`is_person` is false in `Engine::answer`), count every open terminal as in use, and let the restart wait for it. Also count a shell as busy if it is not waiting for input, for people too.

### 2. Removing a device leaves things running that it started

`crates/nook-core/src/service/scheduler/open_terminal.rs:87`; `docs/security-model.md`, last point of the section; `gui/crates/link/README.md`, "You can end it at once"

- **A program that left the session goes on.** In a terminal opened as a device, I typed `setsid bash -c '…' &` and sent `close_terminals_of_device`. **Ran it:** the program still wrote to its file 5 seconds later. The documents promise "with everything that runs in them". A comment in the code knows the exception.
- **A terminal that the person opened stays, also if the device typed into it.** Only who opened it is recorded. The author's own test wants it so, but no document says it.

Proposal: remember each device that attached with a keyboard, and close those terminals too, or say clearly in the documents and when removing the device that they stay. Write down the `setsid` case.

### 3. Turning devices off leaves their terminals open

`gui/crates/link/src/host.rs:277`

`Host::stop` closes the connections and never tells the daemon. A phone's shell and its programs go on, with no time limit. The README speaks of terminals only for removal, so a reader can take "You can end it at once" for both. Removing the device later still closes them. **Only read.**

Proposal: close them as `revoke` does, or say that they stay.

### 4. One slow terminal holds up the end of a device's others

`open_terminal.rs:87-97`

The loop waits for the lock of each seat before it stops that shell. `close_terminal` holds the lock until everything has ended, and cleaning a task holds it while the worktree is removed.

Steps: a device has terminals A and B. A runs a program that ignores `SIGHUP` and `SIGTERM`, and somebody closes A. Then the device is removed.

**Ran it:** B worked on for 1.8 seconds. This depends on the order of a hash map: with A and B swapped, B stopped at once. By the constants, it can be about 7 seconds or more. After 10 seconds, `revoke` reports that a terminal may stay.

Proposal: first stop all shells of the device without waiting, then take each seat for one that is just opening.

### 5. The recording follows a name that somebody else put there

`crates/nook-core/src/run/terminal.rs:359`

`Recording::create` opens an existing file or link. A link `~/.nook/projects/<project>/terminal.recording` to another file sends all output there. **Ran it:** the file had what the shell printed, and kept it after the terminal closed. So "nothing is left of it" is not always true. A program has to write into `~/.nook` on purpose, which nook does not claim to stop. But the correction is small: remove the old name, and open with `create_new`.

### 6. What is typed on a phone is written to its disk

`gui/crates/ffi/src/talk.rs:356`; `gui/crates/ffi/src/kept.rs`

Each letter in the field goes to `texts.json`, and what was sent goes to `on-their-way.json` until it arrives. For a terminal, that can be a password for `sudo`. It is removed later, but stays if the connection or the app ends first. **Only read.** Proposal: keep nothing for `About::Terminal`, or say it.

### 7. Smaller points

- **Size:** the daemon now keeps a screen itself and takes any size (`terminal.rs:627`). **Ran it:** 10000 × 1000 cells took it from 45 to 358 MB. 65535 × 65535, which the protocol allows, should end it with all tasks. Only a person or a paired device can ask for it. Set a limit.
- **`docs/terminal-ui/terminal.md:45`:** "keeps the last 64 MiB" is not so. At 64 MiB of recording, which is encoded and so larger than the output, only the screen and 1000 lines stay.
- **`docs/security-model.md`** warns about files in a worktree. An agent can also write the Git configuration and hooks that the worktree shares with the clone, so a prompt that runs `git status` in the clone's terminal is exposed too. Only read.

## Checked and found right

- **The four new requests** are refused to tasks and to both kinds of lead, also through children, groups, and sessions. I let leads attach: two tests failed, as they should.
- **Known gaps:** a process that left its agent's tree, or comes over SSH (`--host`), counts as a person. The security model already says so.
- **Variables:** nothing of the task, `[env]`, or the secret of a run is in the shell. Leaving the task variables in makes the test fail.
- **Devices:** the app itself names the device that opens a terminal, and a device cannot close another's. Without the stop in the daemon, its test fails.
- **Cutting a device off in the middle:** I sent open, attach, and a command in one piece, then cut the connection and removed the device, 13 times. The command never ran. From reading, an open request that is still being checked can leave an empty shell, into which the device cannot type.
- **Escape sequences:** the command line draws the screen from a parser. Clipboard, title, and C1 sequences did not come through that parser; a character that turns the writing direction did. The terminal UI copies only shortly after a click. Questions are answered once, by the daemon.
- **Names** of programs and projects are put on one line.
- **Recording:** made with mode 0600, and without a name from the start.

**Tests:** of 54 chosen tests in `nook-core`, mine for finding 1 and `an_enter_goes_only_some_time_after…` failed. The second is unreliable on the parent commit too (3 of 12 failed there, 11 of 20 here). In `nook-app-link`, 41 passed and 2 failed that need a read-only directory; I ran as root, which probably explains it.

## Not looked at

macOS, the iPhone app on a device, the desktop app running, a real `--host` connection, the translations, keys and golden files, the update dialog, the command line and terminal UI tests, and the base branch #714.
