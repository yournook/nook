# Handover for #690: tell an agent that its time is nearly over

## What changed

- **An agent with a kind hears that its time is nearly over**, once in each run, together with the
  result of an operation: how many minutes are left, what state the worktree should be in, and that
  it should end. Claude Code, Codex, and OpenCode 2 can all be told. If the agent ends by itself,
  the gates run as usual.
- **The reason of a run that its limit ended names the last three operations**, the latest first:
  `the agent timed out after 3600s; what it did last, the latest first: command "cargo test" (no end
  reported), edit "src/a.rs", command "make" (failed)`. Because it is in the reason, it is in the
  details, in `nook status`, in `reason` and `needs_you.causes[].detail` of the JSON, in the history,
  and in what the next agent of the task is told. It is translated into ja, es, fr, and de.
- **Protocol, additive only:** `can_be_told` in the message of an agent, and `news` in
  `operation_answered`. A missing `answer` is still an error, and blocks the operation.
- **Documents:** `docs/agent-behavior.md` (who can be told, with what, and how it was tried),
  `docs/terminal-ui/agents.md` ("The time limit"), `docs/security-model.md`, `docs/resume.md`,
  `docs/how-nook-decides.md`, and `docs/status-json/needs-you.md`.

## What I decided, and why

- **When:** in the last sixth of the limit, at least 1 and at most 15 minutes, and never more than
  half of the limit. With the default of 1 hour, that is 10 minutes. What an agent has to do at its
  end doesn't grow with a longer limit.
- **Claude Code hears it from `PostToolUse` and `PostToolUseFailure`**, not from `PreToolUse`. The
  model reads either only next to the result, and a hook after the operation cannot block anything.
- **Codex hears it from `PreToolUse`**, the hook that nook has already. Another hook would have to
  be trusted by every user again.
- **OpenCode** asks nook before an operation, and the plugin adds the text to the result.
- **The sentence says what is so and why, and asks.** The documentation of Claude Code says that
  text that reads like an order from outside can look like an attack to the model.
- **A subagent isn't told.** It would end, and the agent of the task would not know why.
- **A conversation isn't told.** Its limit counts only the time in which nothing happens, and a
  person is there. Its reason names the last operations all the same.
- **"More time" is a new run today**, and a new run is told again. Nothing in nook extends a run that
  works. `Asking::ends_in` can be called again for a new end, and the agent then hears it once more.
- **The last operations are kept in memory**, not read from the list on the disk, because that list
  stops at 64 MiB and would then name old ones.
- **Text of the agent is untrusted:** on one line, at most 100 characters for each operation, without
  escape sequences, and in quotes that it cannot end.
- **A command line in the reason stays** after `nook task delete-logs`, as refused operations do
  already. It can contain a secret. `docs/security-model.md` says so.

## What I ran

On Linux (x86-64). Some tests fail as root, so the tests ran as another user, and the few that need
something of the root account (its Rust toolchain, the ownership of the repository) as root.

- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings`: clean.
- **Every test of the workspace passed**, in one of these two ways. `nook-core`: 2411 unit tests and 271
  others. `nook-cli`: 766 in the binary `all`, where 57 failed at first. All of those came from this
  machine and passed once it was right: no `ssh`, hard links to a binary of another user, a umask of
  002, and no `cargo` for that user.
- `cargo test -p nook-cli --test all --locked e2e_script -- --include-ignored`: 5 passed, and every one
  of the 30 cases ended as expected, `ssh` too.
- `gui/` without `nook-app`: clippy clean, every test passed.
- **The real agents, without an account:** nook ran Claude Code 2.1.358, Codex 0.180.0, and OpenCode
  2.6.7 from npm with a `timeout` of 24 s, each with an empty home, an invented key, and a fake model
  server on this machine. The fake model asked for commands until it read the sentence. Each run ended
  by itself, the gate passed, and the last request had the sentence once. Codex ran with
  `--dangerously-bypass-hook-trust` in place of the trust of a user.
- Not run: the ignored tests that only measure time or need the real `cargo-mutants`.

## What is missing

- **No real model was asked**, so nobody knows yet how well one follows the sentence.
- **An agent that waits for one long command hears nothing** until that command ends. I found
  no way around this in any of the three.
- **Nothing was run on macOS,** and the app for the Mac was not built. It shows the reason as it is.
- **That a subagent of Claude Code has an `agent_id`** comes from the documentation. I did not try it.
- If the answer of the daemon gets lost on its way to the agent, the sentence is not repeated.
- An operation that the agent's own permissions refused is marked `no end reported`, because Claude
  Code tells nook of no end for it.

## Look at first

1. `crates/nook-core/src/run/operation/ending.rs`: when it is said, and the words.
2. `crates/nook-core/src/run/operation/latest.rs`: how text of the agent gets into the reason.
3. `Hooks::hear` in `crates/nook-core/src/run/operation.rs`, and `ask` in `crates/nook-cli/src/hook.rs`:
   a refusal always wins over the sentence.
4. `crates/nook-agent/src/opencode/plugin.js`, the only part that is not Rust.
5. The two new tests for every kind in `crates/nook-cli/tests/hook.rs`.
