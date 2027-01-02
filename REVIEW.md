# Review of `open-a-terminal-in-a-worktree` (56a75844, the last commit alone)

## Verdict

**It can go in after corrections.** The daemon refuses the four new requests to agents and leads. But a lead can still end a person's terminal in another way (1), and removing or turning off a device does less than one expects (2, 3). Correct these three; the rest is small.

## Findings

### 1. A lead ends a person's terminal, without a yes, while it works

`crates/nook-protocol/src/protocol.rs:717, 746, 753`; `crates/nook-core/src/service/scheduler/clean.rs:86`; `crates/nook-core/src/run/shell/programs.rs:49`

`CloseTerminal` is for people only. But every lead may send `CleanTask`, `RemoveProject`, and `RestartDaemon`, and each ends a terminal that is "not in use". A loop in the shell itself does not count as use, because nook looks only for other processes.

Steps: open the terminal of a passed task, type `while :; do echo t >> file; done`, and leave. A lead that does not ask sends `clean_task`.

**Ran it** in a test on the engine: the answer was `TaskCleaned`, and the terminal and the worktree were gone. The other two requests I only read.

`docs/security-model.md` says "Only a person can … close it". The author's tests pass because they send only the new requests.

Proposal: for a lead, count every open terminal as in use, also for a restart. For everybody, count a shell as busy unless it waits for input.

### 2. Removing a device leaves things running that it started

`crates/nook-core/src/service/scheduler/open_terminal.rs:87`; `docs/security-model.md`; `gui/crates/link/README.md`

- **A program that left the session goes on.** **Ran it:** `setsid bash -c '…' &` still wrote to its file 5 seconds after `close_terminals_of_device`. The documents promise "with everything that runs in them".
- **A terminal that the person opened stays, also if the device typed into it.** Only who opened it is recorded. The author's test wants this, but no document says it.

Proposal: also close the terminals that the device attached to, or say when removing it that they stay. Document the `setsid` case.

### 3. Turning devices off leaves their terminals open

`gui/crates/link/src/host.rs:277`

`Host::stop` closes the connections and tells the daemon nothing, so the shells of a phone go on. The README speaks of terminals only for removal. Removing the device later still closes them. **Only read.**

Proposal: close them as `revoke` does, or say that they stay.

### 4. One slow terminal holds up the end of the others

`open_terminal.rs:87-97`

The loop waits for the lock of each seat before it stops that shell. Closing a terminal holds the lock until everything in it has ended; cleaning a task holds it while the worktree is removed.

Steps: a device has terminals A and B, and a program in A ignores `SIGHUP` and `SIGTERM`. Close A, then remove the device. **Ran it:** B worked on for 1.8 seconds. With A and B swapped it stopped at once, because the order is that of a hash map. By the constants, it can take 7 seconds or more.

Proposal: first stop all shells of the device without waiting, then take each seat for one that is just opening.

### 5. The recording follows a link that is already there

`crates/nook-core/src/run/terminal.rs:359`

**Ran it:** with a link at `~/.nook/projects/<project>/terminal.recording`, its target got the output and kept it after the terminal closed. "Nothing is left of it" is then wrong. Only a program that writes into `~/.nook` on purpose can do this, which nook does not claim to stop.

Proposal: remove the old name, and open with `create_new`.

### 6. What is typed on a phone is written to its disk

`gui/crates/ffi/src/talk.rs:356`, `gui/crates/ffi/src/kept.rs`

Each letter in the field goes to `texts.json`, and sent text to `on-their-way.json` until it arrives. That can be a password for `sudo`. **Only read.**

Proposal: keep nothing for `About::Terminal`.

### 7. Smaller points

- **Size:** the daemon now keeps a screen of any size (`terminal.rs:627`). **Ran it:** 10000 × 1000 cells took it from 45 to 358 MB, so 65535 × 65535 should end it, with all tasks. Only a person or a paired device can ask. Set a limit.
- **`docs/terminal-ui/terminal.md:45`:** nook does not keep "the last 64 MiB". Once the encoded recording is that long, only the screen and 1000 lines stay.
- **`docs/security-model.md`** warns only of files in a worktree. An agent can also write the Git configuration and hooks shared with the clone, which a prompt with `git status` uses. Only read.

## Checked and found right

- **The new requests** are refused to tasks and both kinds of lead. When I let leads attach, two tests failed.
- **Known gaps:** a process that left its agent's tree, or comes over SSH (`--host`), counts as a person. The security model says so.
- **Variables:** the shell has nothing of the task, `[env]`, or the secret of a run. With the task variables left in, a test fails.
- **Devices:** the app names the device, and a device cannot close another's terminals. Without the stop in the daemon, a test fails.
- **Cutting off in the middle:** 13 times I sent open, attach, and a command at once, cut the connection, and removed the device. The command never ran.
- **Escape sequences:** clients draw from a parser, which dropped clipboard, title, and C1 sequences in my test. The terminal UI copies only shortly after a click.
- **Recording:** mode 0600, and no name once it is open.

**Tests:** of 53 existing tests that I chose in `nook-core`, only `an_enter_goes_only_some_time_after…` failed. It is unreliable on the parent commit too (3 of 12 runs). In `nook-app-link`, 41 passed, and 2 that need a read-only directory failed, probably because I ran as root.

## Not looked at

macOS, the running apps, a real `--host` connection, translations, keys, golden files, the update dialog, the tests of the command line and the terminal UI, and #714.
