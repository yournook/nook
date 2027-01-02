# Handover: the findings of the two reviews of #714

This branch goes on from `start-from-the-newest-base` at c35a0541 and corrects what the two reviews found (trust: 19b4ec9d, everything else: 72a1cfb4). Both were fetched once more at the end, and nothing new was in them. Nothing was renamed or moved.

## Look at this first

1. `records/gates.rs` and `service/scheduler/gates.rs`: what counts, when a project stops, and what a person agrees to.
2. `repository/remote.rs`: how GitHub is asked without anything of the clone that could change meanwhile.
3. `run/update_base/before.rs`: how `B` puts everything back. It writes files of the person, so it deserves the closest look.
4. `docs/security-model.md`, "Nothing in your clone can change the gates of a later task behind your back": the promise, and the one list of what nook does not notice.

All paths without a crate are in `crates/nook-core/src`.

## The trust review

| | Finding | Corrected in |
| --- | --- | --- |
| 1 | Somebody else answers for GitHub through `core.sshCommand` | 3b135cfa |
| 2 | `git remote set-url origin` to a fork | 3b135cfa |
| 3 | An old `nook.toml` comes back | 3b135cfa |
| 4 | `git fetch --depth=1` | 3b135cfa |
| 5 | A person agrees to a change that they never saw | 3b135cfa |
| 6 | The lead of a group moves the project out of the group | 3b135cfa, and the test of a group in d1e2fab7 |
| 7 | A stop without a reason, or with one that isn't so | 3b135cfa |
| 8 | A clock that was ahead blocks later answers | 3b135cfa |
| 9 | Three parts of the guard without a test | 3b135cfa. `forget` after a stop is gone, because an answer is now tied to the address that gave it. The second `watch_gates` of a lead is gone too, because a lead names its projects before the first one. The third part has a test. |
| 10 | The name of a branch is not quoted | e70f4fe2 |

## The other review

| | Finding | Corrected in |
| --- | --- | --- |
| 1 | `B` that fails halfway leaves files | 77ee0ce8 |
| 2 | The document names the wrong table for `base` | ba95a49f |
| 3 | `take_in_base = false` on GitHub freezes the settings | b4e9b690 |
| 4 | A base branch that is newly named is not asked for, or is not here | b4e9b690, and 2d425d58 for the clean of a task |
| 5 | The same as 8 of the trust review | 3b135cfa |
| 6 | Two updates at once | 77ee0ce8 |
| 7 | An update waits for what a hook leaves running | 77ee0ce8 |
| 8 | The details show a commit that the sentence above does not fit | 38b04f60 |
| 9 | On the board of a group, a diverged project blocks `B` | bcae1f43, and the document in aa89082d |
| 10 | `HEAD` is checked too early; Git starts on each look; nobody notices a `git pull` | 77ee0ce8 for `HEAD`, 41ce01d5 for the others |
| 11 | Four corrections without a unit test | 1c2e111c (after a crash) and 41ce01d5 (wake-up, update of a task, `newest`) |

## What I decided, and why

- **The question itself is safe.** nook reads the Git settings of the clone once, and asks outside of the repository with exactly what it has read. An agent that changes a setting and puts it back in time changes nothing. To ignore the settings of the repository would have been simpler, but would break a key, a proxy, or a credential helper that a person has set for this repository alone.
- **A change that stays is noticed.** The address and a hash of these settings are kept with what GitHub said. If they differ while somebody works, nook asks nobody and the project stops.
- **Only the same `nook.toml` is excused,** namely that of the commit that GitHub named last. An older one of GitHub is not.
- **The `nook.toml` here decides about `take_in_base`,** or the one in the home, never the one on GitHub. Otherwise GitHub could switch off the only way to hear of its next change.
- **`B` keeps a copy and puts it back.** Git has no fast-forward that is undone if it fails halfway. What somebody else changes meanwhile stays, and the person reads the names of these files.
- **Nothing is fetched for the board.** In a partial clone, Git fetches what is missing as soon as something looks for it, so even `git cat-file -e` could ask GitHub (I tried it). nook now looks for commits without the network and gets the `nook.toml` of GitHub's commit together with that commit.
- **nook looks for a `git pull` every 2 seconds while a client is connected.** That reads a few files and starts no Git if nothing changed. A watcher of files would be a new dependency and can miss changes on network disks.
- **A name that is no branch here and that GitHub never named is still an error** when a task is cleaned.

New and additive in the protocol: `WhyNotUpdated::{WhomNookAsks, Unfinished}`, `StartedFrom::OnlyOnGitHub`, and `start.first` in the details of a task. `PROTOCOL_VERSION` and the version of the database are as before. In the code of the app for the Mac, I found no use of these names, so I changed nothing there.

## What is missing

- **If nook is killed in the middle of `B`,** nothing puts the files back. The copies stay in the directory of the project until the next update deletes them.
- **The network and locks.** I read every caller that fetches, and none holds the lock of the project. Two things remain: a filter such as Git LFS can fetch while `B` merges, and only another `B` of the same project waits for that. And in a partial clone, if the branch here moved to a commit that was never checked out, Git fetches its `nook.toml` when nook first reads it, which can be for the board. That was so before #714 too.
- **The app for the Mac** could not be built here.
- What nook does not notice is in `docs/security-model.md` and not repeated here.

## What I ran

On Linux x86-64, in a container. The normal user had a clone and a build of their own.

| What | Result |
| --- | --- |
| `cargo fmt --all --check`, in the root and in `gui/` | passes |
| `cargo clippy --workspace --all-targets --locked -- -D warnings`, and in `gui/` without `nook-app` | passes |
| Every test of the workspace at 9f464e4c (after it, only one test changed), as a normal user | passes, apart from the three below |
| `cargo test -p nook-cli --test all --locked e2e_script -- --include-ignored`, as a normal user | 5 pass, and all 30 cases end as expected |
| Every test of `gui/` without `nook-app`, as a normal user | pass |

The three that failed in the run of everything:

- `a_queued_task_whose_agent_was_removed_…` changed the `nook.toml` before the first task had surely begun. That was a race in the test. It now waits (b280ecba), and passed 40 of 40 times with 8 at a time.
- `the_first_task_of_a_rust_project_passes_…` needs `cargo`, which the normal user did not have. It passes as root.
- `the_program_is_killed_when_the_terminal_is_dropped` failed because I had started the run with `nohup`, so the signal was ignored. Without it, it passes as both users.

As root, 11 tests of `nook-core` fail, and as many did before my first change, because root can read and write everything. Two of `gui/` fail as root in the same way. The case `ssh` of the end-to-end script fails as root too. All of these pass as a normal user.

To see that the tests protect the corrections, I took 30 parts of them out, one at a time. In 28 cases a test failed. In two, a test never ended: if a kept commit of a branch counts for ever, and if an update waits for what a hook leaves. One of the 28 went unnoticed at first, the look for a `git pull`; I corrected its test, which fails now. I did not do this for the findings 4, 7 (only its texts), and 10 of the trust review and 2 of the other one. All but the last, which is about a document, have a test.

Not run: the tests that are marked as ignored, apart from the end-to-end cases, such as those with the real `cargo-mutants`; macOS; and Git 2.43 by itself.
