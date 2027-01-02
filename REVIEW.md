# Review of `open-a-terminal-in-a-worktree` (56a7584)

**Verdict: can go in after corrections.** Findings 1 to 4 should be corrected first; the rest can follow.

"Ran": I saw it happen. "Read": I only followed the code. Paths without a crate are in `crates/nook-core/src`; `sched/` is `service/scheduler/`.

## Findings, worst first

**1. After a failed setup, the terminal UI refuses the terminal although the worktree exists.** Ran.
`nook-protocol/src/task/possible.rs:75-85`, used in `nook-tui/src/console.rs:219`.
Set `[worktree] setup = "false"`, run a task, and open its terminal. The UI says "has no worktree yet"; `nook terminal 1` opens it. The apps use the same rule (read). `a_terminal_needs_a_worktree_or_is_open_already` tests for the wrong behavior.
*Proposal:* refuse only for closed tasks and those that never ran; the daemon decides the rest.

**2. A worktree goes while work goes on in it.** Ran, two ways.
- `run/shell/programs.rs:49-61` looks only at the session of the shell. Start `tmux`, run something, detach, leave, `nook task drop 1`: the program runs on in a deleted directory. `docs/terminal-ui/terminal.md:32` promises that closing "ends everything that runs in it".
- The look is a single moment. During `while :; do echo x > f; rm f; done`, without a client, 87 of 100 looks said "not in use".

*Proposal:* ask whether the shell itself is in the foreground, or look several times. Document what leaves the session, or find it by its current directory.

**3. Programs outlive a killed daemon, and the next one does not know them.** Ran.
`sched/open_terminal.rs:202-290`. In a terminal, run `nohup sleep 4001 &`, leave, and `kill -9` the daemon. The program survives. The next daemon drops the task and removes the worktree under it. Tasks and leads have a record for this, the shell has none.
*Proposal:* record the process group as for a lead, and end what is left at the start.

**4. An idle terminal can count as used forever.** Ran.
`run/shell/programs.rs:34-58`. The shell's own processes are listed at the first key.
- Type while the profile still runs: a helper that it starts later counts as a program of the person.
- `exec bash` counts too, as the same pid has a new name.

Until it is closed, the worktree stays, planned starts wait, and nook does not update itself.
*Proposal:* compare the shell by pid only, and do not fix the list before the first prompt.

**5. A client that pastes and leaves stays "on a screen".** Ran in a unit test.
`service/connection.rs:290-326`. While `sleep 1000` runs, paste several 4 KiB lines and close the client. `keyboard.send().await` blocks. It still counted as a client 4 s later, and blocks what finding 4 blocks.
*Proposal:* notice the end of the connection while sending.

**6. Revoking a device waits for other terminals.** Ran in a unit test.
`sched/open_terminal.rs:87-99` waits for each seat in turn. With another task's seat held, as in a long teardown, the phone's shell still ran after 3 s.
*Proposal:* stop the running shells of the device first, then wait.

**7. Names of a person's programs stay in the database.** Ran.
`sched/next_start.rs:128-160` records the refusal with the program's name, again at each change of the list. `run/shell.rs` says that nothing of it is kept.
*Proposal:* a fixed text in the event.

**8. An update of a passed task does not look at the terminal.** Read.
`sched/push.rs:200-212` changes files in the worktree without `ensure_unused`, unlike a planned start.
*Proposal:* look there too, or document it.

**9. Removing a project has a gap.** Read.
`sched/project.rs:24-31` looks at all terminals, but does not hold them. What starts in between is killed; a terminal that is just opening can stay without a project.
*Proposal:* hold the seats, as `hold_unused` does.

**10. Leaving wakes nothing.** Read.
Only the end of the shell does (`sched/open_terminal.rs:230-234`). After the last client leaves or the program ends, a merged task's worktree can stay up to an hour (`sched/follow/not_closed.rs:21`).
*Proposal:* wake in `leave` (`run/terminal.rs:144`).

**11. Two messages get lost.**
- `nook terminal` prints "The agent works here too" just before the alternate screen hides it (ran).
- In the terminal UI, an error that ends a terminal is shown only as "closed" (`What::Message(_)` in `nook-tui/src/console.rs`; read).

**12. Rules without a test.** With each switched off, the terminal, shell, restart, and dropped-again tests passed:
- ending the shell before the worktree goes (`run/worktree/teardown.rs`), or if its directory is gone already (`sched/clean.rs`)
- the wake at the end of the shell, and waiting for the old shell before a new one opens
- `try_alone` in `run/seats.rs`

## Checked and found right

- Exit, close, and daemon stop: a program that ignores the hang-up is ended too, if it is in the session.
- The redraw after the cut at 64 MiB: 60,000 random streams without a panic; 2 of 30,000 redraws differed, in a rare cursor state.
- `seats.rs` against the old `lead.rs`: leads behave as before, and a busy terminal stops an update before anything closes (read).
- No deadlock between seats, project lock, and teardown; no key shadowed by `!`; all new protocol fields have defaults (read).
- The full test run: no failure points to this change. All of nook-core, nook-tui, nook-client, and nook-words pass, as do the five end-to-end tests of the terminal. Some need an ordinary user; as root, the terminal tests wait for `$` in vain. In nook-cli, 24 tests could not pass here, as `ssh` is missing or for root's rights: `host::*`, two of `e2e_script::*`, and three of `update::*`.

## Not looked at

Trust, macOS, the apps in use, translations, golden files, fish and zsh, and real pairs of old and new versions.
