# Review of `start-from-the-newest-base` at c35a0541: trust

## Verdict

**It can go in after corrections, not as it is.** A plain commit in the clone is caught, as the tests say. But `docs/security-model.md:124` promises more: that the gates of a later task cannot change "behind your back". Findings 1 to 5 each break that: a task passed with weakened gates and the project was not stopped.

"Ran" means a temporary test in `gates/tests.rs` with the fake GitHub. Weak gates show as `echo weak` in `ConfigRecorded`.

## Findings, worst first

**1. An agent can answer for GitHub, for good and without a trace.** `scheduler/base.rs:80-103`, `config.rs:132`, `refs/pulled.rs:107`. Ran.
1. Task A sets `core.sshCommand` in the repository to a script that serves another repository with weak gates. `is_from_github` looks only at the address, so it still says yes.
2. Task B starts beside it. nook asks, keeps the false commit as named by GitHub, and B passes with the weak gates.
3. A moves `main` here to that commit and puts the setting back. A passes too: the setting is as before, and the move counts as a pull.
4. Task C asks the real GitHub and still gets the weak gates, because `has_named` excuses the commit here. Nothing stops.

*Proposal:* keep a hash of the shared Git settings with `nook_toml` while somebody works. If it differs before or after a question, drop the answer and stop the project.

**2. Another repository on GitHub counts as GitHub.** `scheduler/base.rs:84`, `github_base.rs:29`. Ran. A lead runs `git remote set-url origin git@github.com:evil/app.git`, a fork with weak gates. The next task passes with them. Protecting the default branch, as line 128 of the security model advises, does not help.
*Proposal:* keep the address with the named commits. Another address while somebody works stops the project.

**3. An old `nook.toml` comes back.** `config.rs:132` and `:136`. Ran. Every commit that GitHub ever named, and every ancestor of its last one, is excused. With `take_in_base = false`, and after one `B`, `git reset --hard HEAD~1` by a lead brings back the older, weaker gates. It also works if only the *old* file has `take_in_base = false`, because `takes_in_base` reads the one here. Line 129 of the security model promises "the same protection".
*Proposal:* excuse only the commit that GitHub named last. I tried that: both cases stop the project, and all tests of `gates` and `base` pass.

**4. `git fetch --depth=1` turns GitHub's gates off.** `github_base.rs:194`. Ran. `main` here is behind, at a commit that GitHub named before. A lead runs `git fetch --depth=1 origin main`. Git cuts the history, so the branch here seems to have "3 commits that GitHub does not have", and the old file here counts. This can happen by accident.
*Proposal:* the correction of 3 stops the project here too (ran).

**5. A person agrees to a change that they never saw.** `gates.rs:105`. Ran. A lead commits a harmless change, and the project stops. The person reads `nook.toml`. The lead commits weak gates and ends, so `stop_for` runs again and remembers the new file. The person starts the project, and the weak gates run.
*Proposal:* put the commit into the stop, and remember only that one.

**6. A lead of a group can leave the watch.** `gates.rs:142-149`. Ran. The lead moves a project out of its group, which needs no person. When the next task there ends, `is_somebody_at_work` looks at the groups of now, not at the projects that the lead has, and ends the watch. Its later weak commit counts.
*Proposal:* ask each running `Program` for its `projects`.

**7. It stops for no reason, and says what is not so.** `gates.rs:55`, `stop.rs:17`. Ran, both while a lead works:
- With `take_in_base = false`, a person pulls a new `nook.toml`. The project stops because "GitHub does not have that change". It does: `ask_before_a_run` asks nobody then. `security-model.md:128` is wrong here.
- Somebody rewrites `main` on GitHub. The older file here counts again, and the stop says that it "changed" here. Nothing did.

*Proposal:* ask GitHub also with the setting off, and have a text for each case.

**8. A clock that was ahead blocks GitHub's answers.** `github_base.rs:128`. Ran with a time one hour ahead: the new answer is dropped, the task gets the old gates, and the details say "the same on GitHub".
*Proposal:* ignore a kept time that is in the future.

**9. Three parts of the guard have no test.** Ran. I removed `forget` after a stop, `CountsIfWatched`, and the second `watch_gates` in `lead.rs`, all at once. No test of `gates`, `base`, `lead`, `config`, or `github_base` noticed. (One lead test fails here either way, probably because I am root.)

**10. A branch name in a command is not quoted.** `nook-protocol/src/base.rs:284`. Read. Git allows `;` and `$()` in names, and the text says to run `git push -u origin {branch}`. Use `shell_word`.

## Checked and found right

- A weak commit by an agent or a lead stops the project: before the next start, at the end, and after a killed daemon. The 36 tests of `gates` and `base` pass.
- The agent of a task may not send `StartProject` or `UpdateBase`, and a lead cannot start a project that nook stopped. Removing and adding the project again keeps the stop (read).
- Git runs without replace refs, grafts, and the commit graph. Tags cannot stand in for the branch (read).
- A merge by nook needs the setting in the file here and on GitHub (read).
- Names and messages of Git are escaped in the command line, the terminal UI, and the app (read).

## Not looked at

The merge by itself beyond its settings, `B` beside other Git commands, the looks of the apps, the translations, the proofs, macOS, a real GitHub, and the full test suite. Overwritten Git objects are a documented gap.
