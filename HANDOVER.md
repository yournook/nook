# Handover: the tokens of each run (#607)

Everything of #607 is built except the screens of the app in `gui/apps`. Two sessions wrote it, another one reviewed it, and this one corrected the six findings of the review. The branch has the author's branch (`claude/nook-solo-work-du32h9`) and the main branch of 2027-01-02 in one merge (`0a8e336a`), and after that only the corrections.

## What #607 changed

- **`nook-agent`**: `Adapter::tokens` gives what one run used. Claude Code: `claude_code/tokens.rs`, from the transcript, those of the subagents, and the line `cost-state`. Codex: `codex/tokens.rs`, from the lines `token_usage_record` and the reviews of operations, also in the transcripts of subagents. OpenCode: `opencode/tokens.rs`, from what the plugin of nook writes into `tokens.jsonl`. `Amount` and `Tokens` (`tokens.rs`) can say "unknown" and "at least".
- **`nook-protocol`**: the event `TokensUsed`, `Purpose` (what a run was started for, for #608 too), the sum `TokensSoFar` in `Task`, `tokens` in `TaskReport` and `AgentReport`, and the words for the numbers. All fields are additive. `PROTOCOL_VERSION` and the `VERSION` of the database are unchanged.
- **`nook-core`**: `run/tokens.rs` records them when an agent ends, also if it failed, was stopped, reached a limit, or lost its daemon.
- **Clients**: a column and a table in `nook status`, its JSON, the section `Tokens` and the top line of a card in the terminal UI, and the same in `gui/crates/model`. The texts are in all four languages.
- **Documentation**: `docs/agent-behavior.md` 1.14, 2.11, and 4.11 (where each number comes from), `docs/terminal-ui/tokens.md`, `docs/status-json/tokens.md`, and a paragraph in `docs/security-model.md`.

## The findings of the review

### 1. Counting holds nothing up (`58151cca`)

All that is read for a run shares one limit, with the files of subagents and the directories that are listed: 512 MiB and 2 seconds (`Reading` in `nook-agent/src/file.rs`, the numbers in `nook-core/src/run/tokens.rs`). All tasks that a starting daemon finds share 1 second. What was not read makes the numbers "at least", and so does a line that nobody can read.

**The task and the starting daemon still wait for it, within that limit.** Once a task has left Running, its next run can begin at once. It would write into the same conversation, where `cost-state` of Claude Code has no time, and `TokensUsed` counts for the agent that started last, which would then be the wrong one. So the order of the events would not stay right. The limit at the start is half of the 2 seconds that the start keeps for work without a limit (`system/start_time.rs`).

The gates and the retry do not use the numbers.

A disk that does not answer can hang longer than the limit, because it is checked between two reads. That is no new risk: nook reads the end of the same transcript before this to look for the limit of the plan.

### 2. An agent that was cut off (`9bbd2710`)

- An exit code from 129 on is no end by itself.
- Claude Code: each `api-request` of the run needs an answer with a `stop_reason`. This also finds `esc` and `/exit`, which ends with 0, and a request that was tried again after an error.
- Codex: `turn_aborted` makes the numbers "at least" (in `2e0d025a`).
- 0 is unknown then, because "at least 0" always was.

### 3. Codex: an answer that broke off (`2e0d025a`)

Codex leaves a trace. I tried it with 0.180.0: each request whose answer began ends with a `token_count`, and if no `token_usage_record` came since the one before, its answer is missing. So the sum is "at least". The line `Reconnecting...` is a worse trace: it is missing for the first attempt over a WebSocket, and it also comes if nothing was sent.

Codex writes one such `token_count` without an answer before it compacts by itself, and that one is forgiven (`Requests::compact`). I tried this compaction. The one by the server is from the source.

What an exact number can still lack is in one place, `docs/terminal-ui/tokens.md` ("can still lack a little").

### 4. OpenCode: a late title, and an old last sum (`ffcf61f2`, `52f68167`)

Exact only if the last sum came after the last step and is at least all steps, and, for the session of the agent, if it has something beside the steps and `session.renamed` came. The plugin keeps that event now. It comes after the title is in the sum, so a title that is only begun is found too.

**With `--title` in the arguments, the numbers always say "at least"**, because OpenCode asks for no title then, and nook cannot tell that from a title that is missing.

Two more corrections there: a step that is started twice with the same name was tried again and lacks the first attempt. And if the first sum of an old session was smaller than the step before it, the whole session counted for this run.

### 5. `retry` (`7f782b3c`)

Only a `resume` becomes a `retry` when another agent takes it over in the queue. An automatic retry and a fix keep their purpose. A resume whose conversation turns out to be gone when it starts stays `resume`, because both agents are in the same run.

### 6. Tests (`8748daae`, `9bbd2710`)

- `an_agent_that_a_signal_or_nook_ended_did_not_end_by_itself`: the exit code and the stop of the daemon.
- `an_agent_whose_conversation_is_gone_has_used_what_it_told`: the record in the branch `lost`.
- `the_agent_that_started_last_is_counted_once_and_with_its_own_conversations`, the end of it: `sessions.clear()`.

MUTANTS

## Decided before, and still true

- The sum of a task counts an agent that told nothing as unknown, so the sum says "at least". So do tasks with runs from before this change.
- Claude Code: the run is the last `cost-state` without the one before the run. Its sums include compactions, which the answers in the transcript lack.
- Codex: `turn.completed` is not used, because after a resume it has the sum of the whole thread and it leaves out subagents. The reviews of operations (`guardian`) count, each `response_id` once.
- OpenCode: if the session can be older than the run, the numbers say "at least".
- An automatic retry of a fix is `auto_retry`, not the fix: nook did the same again for another reason.
- The board shows the sum of each task. There is no sum of a project.
- The numbers are what the agent says, so nothing is decided from them.

## What was run

RUN

## What is missing or not checked

- The screens in `gui/apps`. The app for the Mac was not built. `nook-app-ffi` does not pass the tokens of a card on to iOS yet.
- **Numbers that are exact and can lack something**, all without a trace that nook could read: an answer of Codex over a WebSocket that broke off before the server said anything about the limits of the plan, a summary of Claude Code or a title of OpenCode that broke off and was asked for again, and a summary that OpenCode had not finished in the background.
- The review of operations in Codex, its compaction by the server, and its subagents are from the source, or from the author. I could not make the fake server start them.
- All trials with the real programs ran on Linux with a fake server and invented keys. Nothing was measured with an account, so there are no real numbers per kind of run yet. That is part of #608.
- macOS was not tried.

## Look at this first

1. `crates/nook-core/src/run/tokens.rs`: the comment at the top says why the task waits, and how long.
2. `crates/nook-agent/src/codex/tokens.rs`, `Requests`: which `token_count` is a missing answer.
3. `crates/nook-agent/src/claude_code/tokens.rs`: the difference of the sums, and when it is exact.
4. `crates/nook-agent/src/opencode/tokens.rs`, `Session::is_whole`, and the decision about `--title`.
5. `crates/nook-core/src/run/agent.rs` and `run/recovery/left.rs`: that each start of an agent is recorded at most once, before its task leaves Running.
