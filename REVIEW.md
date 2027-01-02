# Review: the tokens of each run (#607)

Branch `show-how-many-tokens-each-run-used` at `d7e5b99e`, against main at `28606534`. Linux, as root.

## Verdict

**It can go in after corrections.** The corrections in the adapters do what the handover says. Correct finding 1 before the merge: counting can still stop a task or the whole daemon. Correct finding 2 before #608 uses the numbers.

## Findings

### 1. The limit of 2 seconds does not hold if a read does not return (ran it)

`nook-core/src/run/tokens.rs:83` and `:93`, `nook-agent/src/file.rs:112`

The time is only checked between two reads. `record` awaits `spawn_blocking` without a timeout and without looking at `cancel`. `record_left` reads in the start of the daemon, before its socket is there.

Steps: while an agent of the kind `claude-code` runs, replace its transcript by a link into a FUSE mount that never answers, like a network disk that is gone. An agent that can mount FUSE can do this on purpose.

| | This branch | main |
| --- | --- | --- |
| The agent ends with 0 | The task stays Running. `nook task stop 1` had not returned after almost 5 minutes, when I killed it. | The task passes. |
| The daemon is killed and starts again | It does not answer: two `nook status` gave up after 10 seconds each. No project can be used. | It starts, and the task is in Error. |

The handover calls this "no new risk", because nook reads the same transcript before. That holds only for an agent that failed. But on main, `nook status` hangs in this case too, because it looks whether the task can be resumed.

Proposal: read in a detached thread, wait for it with a real timeout in both places, and let a stop end the wait. The runtime waits for `spawn_blocking` when it ends, so that is not enough.

### 2. The comparison for #608 would mislead

- **A run that says `resume` can be a new conversation (ran it).** `records/task/history.rs:362`: if the conversation is gone at the start (`--or-retry`, an automatic retry), `ConversationLeft` changes neither `purpose` nor `resumed`. In a test, both still said "resumed" after the second agent had started. #608 asks which of the two is cheaper. Only the handover names this, and only for `purpose`. Proposal: record that a new conversation began.
- **New and resumed conversations are mixed (read).** `fix_*`, `auto_retry`, and `after_limit` can be either. Only the JSON has `resumed`; the tables of `nook status <id>` and the terminal UI do not. Proposal: one word next to the purpose.
- **Exact numbers alone are a biased choice (read).** Each attempt of Claude Code that was tried again makes the run "at least", which is likelier in long runs. #608 must not leave those out.

### 3. An exact input can contain the cache (ran it for Codex)

`nook-agent/src/codex/tokens.rs:196`, `nook-agent/src/opencode/tokens.rs:229`

If the agent says 0 for the cache, `cache_read` is unknown, but `input` stays exact. The author's test `what_codex_was_not_told_is_unknown_and_the_total_is_not` expects this. `docs/agent-behavior.md` admits that the input "can have it", but `docs/status-json/tokens.md` says that `input` was "neither read from the cache nor written to it". So an exact number can be too large. A request with a cold cache is such a case, which matters for the new conversations of #608.

Proposal: make `input` unknown then, or say it in the two pages for users and compare `total` and `output`.

### 4. Two places that decide "exact" have no test (ran it)

I changed `ended_by_itself(&ended)` to `true` in `converse` (`run/agent.rs:479`) and `read(false, …)` to `read(true, …)` in `record_left` (`run/tokens.rs:93`), both at once. `nook-cli/tests/tokens.rs` passed. In `nook-core`, 14 tests failed, none about tokens: without the change, 11 of them fail too, and 3 pass. The transcripts in the tests of these paths lack `cost-state`, so they are never exact anyway.

Proposal: add `cost-state` to them and expect "at least".

### 5. One file that cannot be read loses all numbers (ran it for Codex)

`nook-agent/src/codex/tokens.rs:144`, `nook-agent/src/claude_code/tokens.rs:150`

If the record of **another** conversation of Codex changed during the run and cannot be opened (tried with mode 000; deleted after the listing is the same), the `?` makes the whole run unknown. So does a directory `subagents` of Claude Code that cannot be listed (read).

Proposal: `lack()` and go on. Also read the agent's own record first: with 300,000 other records and a limit of 1 second, the time was over before it, and everything was unknown.

### 6. Small things (read)

- `docs/terminal-ui/tokens.md` says "Counting never holds up a task", but the task waits up to 2 seconds.
- `run/step.rs:204`: if `AgentStarted` cannot be recorded, the agent goes on uncounted, and the sum of the task can still be exact.

## Checked and found right

- **Corrections in the adapters:** I took 11 out one by one, and a test failed each time.
- **Twice or never (read):** a crash between the kept end, `TokensUsed`, and the change of state counts once.
- **Huge or hostile files:** pipes do not block. 500 MB of hostile lines took 2.2 s and 112 MB of memory (release build). Sums saturate.
- **Older data (read):** new fields have defaults, and the JSON of release 60 only gained fields. An older client does not know the event; `CONTRIBUTING.md` leaves that to the release.
- **Security (read):** only numbers are kept, and nothing is decided from them.
- All unit tests of `nook-agent`, `nook-protocol`, and `nook-tui` passed.

## Not looked at

The real agents, macOS, an old client against a new daemon, the other tests of `nook-cli`, clippy, and all translations except German. `gui/` was only read.
