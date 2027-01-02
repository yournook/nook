# Handover: the tokens of each run (#607)

Everything of #607 is built except the screens of the app in `gui/apps`. An earlier session wrote most of it, and this one read it, checked it, and corrected one thing (see "Found in the review").

## What changed

- **`nook-agent`**: `Adapter::tokens` gives what one run used. Claude Code: `claude_code/tokens.rs`, from the transcript, those of the subagents, and the line `cost-state`. Codex: `codex/tokens.rs`, from the lines `token_usage_record` and the reviews of operations, also in the transcripts of subagents. OpenCode: `opencode/tokens.rs`, from what the plugin of nook writes into `tokens.jsonl`. `Amount` and `Tokens` (`tokens.rs`) can say "unknown" and "at least".
- **`nook-protocol`**: the event `TokensUsed`, `Purpose` (what a run was started for, for #608 too), the sum `TokensSoFar` in `Task`, `tokens` in `TaskReport` and `AgentReport`, and the words for the numbers. All fields are additive. `PROTOCOL_VERSION` and the `VERSION` of the database are unchanged.
- **`nook-core`**: `run/tokens.rs` records them when an agent ends, also if it failed, was stopped, reached a limit, or lost its daemon.
- **Clients**: a column and a table in `nook status`, its JSON, the section `Tokens` and the top line of a card in the terminal UI, and the same in `gui/crates/model` (`Card::tokens` and the section). The texts are in all four languages.
- **Documentation**: `docs/agent-behavior.md` 1.14, 2.11, and 4.11 (where each number comes from), `docs/terminal-ui/tokens.md`, `docs/status-json/tokens.md`, and a paragraph in `docs/security-model.md`.

## What was decided, and why

- A number is exact only if the agent ended by itself and nothing is known to be missing. Otherwise it is "at least". A 0 that an agent also writes for "not told" is unknown.
- The sum of a task counts an agent that told nothing as unknown, so the sum says "at least". So do tasks with runs from before this change.
- Claude Code: the run is the last `cost-state` without the one before the run. Its sums include compactions, which the answers in the transcript lack.
- Codex: `turn.completed` is not used, because after a resume it has the sum of the whole thread and it leaves out subagents.
- OpenCode: if the session can be older than the run, the numbers say "at least".
- An automatic retry of a fix is `auto_retry`, not the fix: nook did the same again for another reason.
- The board shows the sum of each task. There is no sum of a project.
- The numbers are what the agent says, so nothing is decided from them.

## Found in the review

Codex writes what a review of an operation by a model (`guardian`) used into the transcript of the agent, as an `event_msg` of another form. nook left it out and still called the sum exact. It counts now, each `response_id` once. The form is from the source of Codex 0.180.0, not from a real run.

## What was run

On Linux x86-64, in a container, as root unless it says otherwise.

| Command | Result |
| --- | --- |
| `cargo fmt --all --check`, also in `gui/` | passed |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | passed |
| `cargo test` of `nook-agent`, `-protocol`, `-words`, `-tui`, `-client`, `-fakes`, `-test-support`, `-shell`, `-presets`, `-test-reader` | passed, but for one test of `nook-client` that needs a normal user |
| `cargo test -p nook-core` | 2396 of the unit tests passed and 11 failed, which need a normal user. The integration tests passed |
| `cargo test -p nook-cli` | 732 passed and 25 failed in `all`, and 1 failed in the program: there was no `ssh`, or they need a normal user |
| The failed tests again, as a normal user and with OpenSSH installed (all of `host`, `update`, `tell`, `e2e_script`, the program, and `nook-client`, and the 11 of `nook-core` by name) | passed |
| `cargo test -p nook-cli --test all --locked e2e_script -- --include-ignored`, as a normal user | passed, 5 of 5, with the one that runs every case |
| `gui/`: `cargo test --workspace --exclude nook-app`, and `-p nook-app-model` by itself | passed, but for two tests of `nook-app-link` that need a normal user and passed as one |

The new test of Codex was shown to fail without the count of the reviews, without the check of the kind of the event, and without the check for the same answer twice. The other new tests were read and run, but not shown to fail again.

## What is missing or not checked

- The screens in `gui/apps`. The app for the Mac was not built. `nook-app-ffi` does not pass the tokens of a card on to iOS yet.
- The facts "tried" in `docs/agent-behavior.md` come from the earlier session, which ran the real programs against a fake server. This session did not repeat that. It compared the source of Codex (the records of usage) and OpenCode (`usage.ts`, `projector.ts`) with the text, and they agree.
- Codex says nothing if the server gives no usage for an answer. nook cannot see that, so the sum would be exact although that answer is missing.
- Nothing was measured with an account, so there are no real numbers per kind of run yet. That is part of #608.

## Look at this first

1. `crates/nook-agent/src/claude_code/tokens.rs`: the difference of the sums, and when it is exact.
2. `crates/nook-core/src/run/agent.rs` and `run/recovery/left.rs`: that each start of an agent is recorded at most once, before its task leaves Running.
3. `crates/nook-protocol/src/purpose.rs`: the order in which a reason wins, because #608 compares by it.
4. `crates/nook-agent/src/opencode/plugin.js`: the new subscription must never stop a run.
