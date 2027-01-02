# Review: the tokens of each run (#607)

**Verdict: it can go in after corrections.** Finding 1 can stop the daemon for all projects. Findings 2 to 4 make numbers wrong that are called exact, which #608 would compare. The rest is small.

"Real" below means Claude Code 2.1.358, Codex 0.180.0, and OpenCode 2.6.7 from npm against a fake server on this machine. I then gave their files to the adapters of the branch.

## Findings

### 1. A huge file holds up the task, and then the daemon (ran it)

`crates/nook-agent/src/file.rs:26` limits a line, but not the file. In `nook-core`, `run/agent.rs:259` waits for it before the task leaves Running, and `run/recovery/left.rs:117` reads it before a starting daemon answers.

Steps: the agent runs `truncate -s 60G` on its transcript, which takes no space on the disk.

- The agent ends: the task stayed `running` for 20 seconds. `nook task stop` was accepted and did not shorten it.
- The daemon is killed while the agent runs: the next one answered nobody for about 22 seconds. `nook status` failed twice with "did not answer within 10 seconds".

Without the huge file, both took about 2 seconds. At this speed, 16 TiB would take about 1.5 hours. `RECORD_LIMIT` in `run/resume.rs` limits another reader of the same file.

Proposal: one limit in bytes and time for everything that is read for a run, with the files of subagents. Beyond it, the numbers are "at least". A starting daemon should answer first.

### 2. An agent ended by SIGTERM counts as one that ended by itself (ran it)

`ended_by_itself` (`crates/nook-core/src/run/agent.rs:831`) looks only for a missing exit code. The real programs catch SIGTERM and exit with a code: Claude Code with 143, Codex with 1.

Steps: send SIGTERM to the agent, not through nook, while it gets an answer.

- Claude Code, first answer: **exactly 0 tokens and exactly $0**, although a request with 1000 tokens was running.
- Codex, second answer: exactly 1050, without the second request.
- A whole run of nook with the fake Claude Code and exit code 143: `is_exact: true`.

`esc` in a conversation with the real Claude Code, then `/exit`, is the same: code 0, and exactly 1 token of output for the answer that was cut off.

This contradicts `docs/terminal-ui/tokens.md` ("An agent that did not end by itself") and `docs/status-json/tokens.md` ("An unknown number is never given as 0").

Proposal: codes from 129 on are not whole. For Codex, `turn_aborted` in the transcript makes the numbers "at least". For Claude Code, so does a request without an answer, and sums of 0 are unknown.

### 3. Codex: an answer that broke off and was tried again is missing, and the sum is exact (ran it)

`crates/nook-agent/src/codex/tokens.rs:135`. Steps: the server closes the first stream before `response.completed`. Codex reconnects and exits with 0. nook says exactly 2050. The first request, with 1000 tokens of input, is nowhere. HANDOVER.md admits this for an answer without usage, but the documents for users do not. Claude Code counts such a request.

Proposal: say in `docs/terminal-ui/tokens.md` what "exact" leaves out for Codex, or never call its sums exact.

### 4. OpenCode: a title that comes late is missing, and the sum is exact (ran it)

`crates/nook-agent/src/opencode/tokens.rs:146`. OpenCode asks for the title beside the first answer and does not wait for it. Steps: let the request for the title hang and the answer succeed. OpenCode exits with 0, and nook says exactly 2050 without the 1000 of the title. So "All of these events came before `location.shutdown`" in `docs/agent-behavior.md` 4.11 does not always hold.

The same function accepts a last sum that is too old: title 100, step 10, sum 110, step 20, and no more sum gives exactly 110 of input instead of 130 (unit test).

Proposal: exact only if the last sum came after the last step and is at least the steps. If the sum equals the steps in a new session, no title was counted, so say "at least".

### 5. `Purpose` stays `resume` in a new conversation (ran it)

`change_agent` (`crates/nook-core/src/records/task/history.rs:1020`) sets `resumed` to false when a person gives a queued resume another agent, but leaves `purpose`. A unit test shows `Resume` with `resumed: false`. `purpose.rs:31` says "The agent goes on in its conversation", and #608 compares that.

Proposal: make it `retry` there, or tell #608 and the documents to group by `resumed` too.

### 6. Three corrections have no test (ran it)

I took out all three at once: the check of exit code and daemon stop in `ended_by_itself`, the record for an agent whose conversation is gone, and `sessions.clear()` at `ConversationLeft`. The 258 related unit tests of `nook-core` and 58 end-to-end tests (`tokens::`, `gone`, `anew`, `conversation`) still passed.

## Checked and found right

- Resume: each run has only its own tokens, in the end-to-end test of Claude Code and in one that I wrote for Codex, both with fake agents.
- Claude Code: an answer in several lines counts once, and a retried request is in the sums.
- Codex: the real compaction has its own `token_usage_record` and is counted.
- OpenCode: title and answer of a normal real run are counted. I read the plugin: its errors are caught and nothing waits for it.
- A start is recorded at most once, also by the next daemon: the event itself marks it (read, and the tests pass).
- Pipes, directories, and long lines do no harm. The numbers decide nothing, and agents get no new right.
- New fields have defaults, and the unchanged versions follow CONTRIBUTING.md (read only).
- The tests of `nook-agent` and `nook-protocol`, and the five of `tokens.rs`, pass.

## Not looked at

The screens of the terminal UI and `gui/` beyond reading, the translations, macOS, real accounts, `guardian` of Codex, compaction and subagents in OpenCode, and a person in the same conversation while the agent runs. I did not run clippy, the conversion of an old database, or the whole test suite.
