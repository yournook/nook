# Review: the corrections to #714 (`c35a0541..9bd3465c`)

## Verdict

**It can go in after corrections, but not as it is.** Findings 1 to 3 come first: `B` can delete a file outside the clone, and there are two ways to get other gates past a person.

"Ran" means that I saw the fault in a small test on top of 9bd3465c. Paths are in `crates/nook-core/src`.

## Findings

### 1. `B` deletes a file behind a symbolic link (ran)

`run/update_base/before.rs:128`, `:181`, `:211`, `:257`

1. In the clone, `dir` is a symbolic link to `../shared`, which has `file`. The link can be tracked, untracked, or ignored.
2. GitHub's new commit has `dir/file`. Press `B`.
3. Git refuses and changes nothing. For an untracked or ignored link, it does so because of `dir` itself. For the tracked link, I put another file in the way.
4. nook says `InTheWay`, and **`../shared/file` is gone**, without a copy.

`Was::read` does not follow the link and says `Missing`. `is_still` follows it and finds a file. `is_by_git` then says yes, and `remove` deletes through the link.

**Proposal:** use `at_place` in `is_still` too. With that alone, my tests pass. `remove` and `put_back` should also refuse a path below a link.

### 2. A person agrees to a `nook.toml` that the stop did not mention (ran)

`records/gates.rs:97`, `:164`

1. A lead commits a weaker gate to `main` here, and also runs `git config http.postBuffer 1000000` or changes the address of `origin`.
2. The next task stops the project. The reason names only the setting or the address, not `nook.toml` or its commit.
3. The person finds that harmless and starts the project.
4. The task passes with the weak gate. There is no second stop.

`change` returns only the first difference, but `agree` accepts all of them. `docs/security-model.md` says that the reason names the commit, and that "You agree only to what the stop named".

**Proposal:** name every difference, or accept only the named one.

### 3. A group's lead is not watched if a `nook.toml` is not valid (ran)

`service/scheduler/gates.rs:158`

1. The `nook.toml` of a project in the group is not valid, for example after a typo.
2. The group's lead starts. `look_now` fails, which is only logged, so nothing is watched.
3. The lead commits a valid file with a weaker gate. The next task runs with it, without a stop.

**Proposal:** if nook cannot read what counts, watch it as "unknown", so that whatever counts later stops the project.

### 4. A full disk leaves the clone half done (ran)

`run/update_base/before.rs:118`, `:179`, `:267`; `move_to` in `run/update_base.rs`

On a 3 MB disk, the update makes `aaa` smaller, changes `code`, and makes `big` too large. Afterwards:

- `big` stays cut off, because nook takes it for somebody else's change.
- `aaa` has 8 KB of its 900 KB, because `put_back` deletes it before copying.
- That error ends `restore`, so `code` stays new. Then all copies are deleted.
- The person reads only `could not use …/aaa: No space left on device`.

`docs/task-model.md` promises the clone as before. Git still has the content, but nobody says so. By reading, a Git that is killed while writing also leaves a cut-off file.

**Proposal:** copy beside the file, then rename. Go on after an error, name what is left, and keep the copies.

### 5. An agent can remove stricter gates that are not pushed (ran)

`records/gates.rs:123`

A task has run with the person's stricter, unpushed gate. A lead runs `git reset --hard HEAD~1`. That `nook.toml` is the one on GitHub, so the next task runs with the weaker gate, without a stop. The existing test covers this only while GitHub is offline. The document's first case allows it, but its heading does not.

**Proposal:** stop if what counted before was not from GitHub, or list this as a limit.

### 6. Files with CRLF in Git are blamed on somebody else (ran)

`run/update_base/before.rs:203`

With `* text=auto`, a file stored with CRLF, and a hook that refuses, the file keeps the new content, and the person reads that "Something else changed" it. `hash-object --path` changes the line ends, so the hash differs. By reading, other filters that don't give back the same bytes do this too.

**Proposal:** also compare with `--no-filters`.

### 7. A rotated token stops the project (ran)

`repository/remote.rs`, `Remote::read`

A new `http.https://github.com/.extraheader` while a lead works stops the project. A new password in `remote.origin.url` counts as another origin too. The reason names no setting, so a token looks like an attack.

**Proposal:** name the changed keys, without values, and leave logins in URLs out of the hash.

### 8. The look every 2 seconds can start Git each time (ran)

`until_base_moves` in `service/scheduler/base.rs`; `commit_at` in `repository/branch/default.rs`

Per client and project, a look starts no Git in a usual clone, 2 processes with `objects/info/alternates`, and 6 without a default branch. `commit_at` clears its cache at 64 entries: 70 projects start 70 processes each round, 60 start none.

**Proposal:** one look per project for all clients, a pause after errors, and a larger cache.

## Checked and found right

- By reading: the question to GitHub uses only the settings that were read, and replace refs and grafts are off.
- By reading: I found no other gap between runs, leads, and a restart.
- By reading: other remotes, a missing `origin`, and GitHub Enterprise stop nothing by themselves.
- I took out the comparison in `agree`, `has_answered`, and the check for staged files. Tests failed for each.
- The unit tests of `nook-core`: 17 failed as root, and all 17 pass as a normal user.

## Not looked at

macOS, case-insensitive disks, the Mac app, translations, real GitHub, Git LFS, and submodules beyond reading. I did not run the end-to-end script, the other crates' tests, `clippy`, or `fmt`.
