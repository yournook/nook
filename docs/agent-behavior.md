# How the agents behave for Nook

Nook will ask its daemon before each operation of an agent, turn on the sandbox
that an agent brings along, and read the usage limits of an agent. All of it
rests on how Claude Code, Codex, and OpenCode behave. This document records what
was found for #309, so that #315, #318, #321, #331, #338, #339, and #300 can be
built on it without the network.

It was written on 2026-12-22, on macOS 26.7.4 (Darwin 25.6.0, Apple M2 Pro).
What it says about resuming a conversation was added on 2026-12-25 for #481, so
that #484 and #486 can be built on it. Only that part was also tried on Linux, in
a container. Each fact carries one of these labels:

- **tried**: run with the real program on this Mac. The command is given.
- **tried on Linux**: run with the real program in the container that "Versions"
  describes.
- **source**: read in the source code, at the commit named below.
- **docs**: read in the official documentation, at the URL given.
- **not found**: looked for and not found. Nothing here is a guess.

## Versions

| | Version | How it was checked |
| --- | --- | --- |
| Claude Code | 2.1.355 | `claude --version`. Logged in with a plan. Tried with the real program. |
| Claude Agent SDK | 0.3.355, for Claude Code 2.1.355 | `npm pack @anthropic-ai/claude-agent-sdk`. Its `sdk.d.ts` holds the types of the stream that `--output-format stream-json` writes. Cited as `sdk.d.ts:<line>`. |
| Codex | codex-cli 0.179.0 | Source at tag `rust-v0.179.0`, commit `def35dcf1e9d26e96d542cbe87d9db15d088cb6b`. The binary from npm, run from a copy with an empty `CODEX_HOME` and a local fake model server. No account. |
| OpenCode 1 | opencode-ai 1.19.6 (2026-11-17) | Source at tag `v1.19.6`, commit `f4e363c8295fa90a03dddc451882fffe8fbce357`. The binary from npm, run from a copy with an empty home and a local fake model server. No account. |
| OpenCode 2 | @opencode/cli 2.6.7 (2026-12-22) | Source at tag `v2.6.7`, commit `e78283a2217c8c7501c5b45a4687ab1781f8e8c2`. Run the same way as OpenCode 1. |
| herdr | 0.9.1 | Source at tag `v0.9.1`, commit `8544776216a8d28088db59a5344ea21ee2d05d2b`. Read only. |
| Orca | 1.4.316 | Source at tag `v1.4.316`, commit `3003a5192b3592e819c4782a1b14c28f3adc3fa3`. Read only. |

Paths in Codex citations are under `codex-rs/`. Paths in OpenCode citations are
under `packages/`.

Codex and OpenCode ran without an account. A small local server stood in for the
model. It spoke the API of the provider and answered with tool calls from a
script. So the hooks, the permissions, the sandbox, and the tools were real, and
only the model was fake. Usage limits were tried by letting that server answer
with HTTP 429.

### Versions for resuming (#481)

| | Version | How it was tried |
| --- | --- | --- |
| Claude Code | 2.1.358 | On macOS with the login that was there, and with a `CLAUDE_CONFIG_DIR` of its own, an invented API key, and the fake server. On Linux only with the fake server. |
| Codex | codex-cli 0.180.0 | The binary from npm with an empty `CODEX_HOME` and the fake server. Source at tag `rust-v0.180.0`, commit `cc8ab2ea5654c15673ca3095fee461c88429a0c3`. No account. |
| OpenCode 1 | opencode-ai 1.19.6 | The binary from npm with an empty home and the fake server. macOS only. No account. |
| OpenCode 2 | @opencode/cli 2.6.7 | The same, on macOS and Linux. |

- The fake server answered each prompt with the marked words that it found
  anywhere in the request, such as `word-quince`. So an answer shows whether the
  agent sent the earlier conversation again.
- On macOS, the programs with the fake server got a proxy that refuses and logs
  everything. They asked it for `github.com`, `api.github.com`, `chatgpt.com`,
  `registry.npmjs.org`, `raw.githubusercontent.com`, and `downloads.claude.ai`, and
  got none of them. A request that ignores the proxy would not be in that log.
- Linux was a Docker container with Debian 13 on aarch64 and `--network none`, so
  no request could leave it. It ran with `--security-opt seccomp=unconfined`,
  because the default of Docker does not let bubblewrap start. No login was copied
  into it.

## Can an operation be blocked before it happens?

| | Claude Code | Codex | OpenCode |
| --- | --- | --- | --- |
| Blocked before it happens | Yes, with `PreToolUse` | Yes, with `PreToolUse` | Yes, with the plugin hook `tool.execute.before` (1.19.6) or `execute.before` (2.6.7) |
| Given to one run only | `--settings` | `-c` with the hooks and their trust | `OPENCODE_CONFIG_CONTENT`. In 1.19.6 the user's own plugins still load. 2.6.7 can drop them, and needs `--standalone`. |
| If the hook fails | The operation goes on, unless `"onFailure": "block"`. Invalid JSON goes on even then. | The operation goes on, unless `onFailure = "block"` | Closed if the hook throws. A plugin that fails to load is skipped without a word. A hook that hangs hangs the run. |
| Not seen by the hook | Not found among the tools that were tried. The user's own `!` commands were not tried. | `web_search`, `write_stdin` to a running command | The user's shell commands, terminals, formatters, LSP servers, other plugins |
| A sandbox of its own | Yes, for Bash and what it starts | Yes, for commands | No |

In every case the checks after the agent exits still decide the result. A hook
sees only what the agent reports to it. A command can start other programs, and
a hook sees only the command line.

## Can a conversation be resumed?

| | Claude Code 2.1.358 | Codex 0.180.0 | OpenCode 2.6.7 | OpenCode 1.19.6 |
| --- | --- | --- | --- | --- |
| Can Nook resume it | Yes | Yes | Yes, if it checks the record first | From the same directory only |
| The ID | Nook chooses it: `--session-id <uuid>` | Codex chooses it: `thread.started` of `--json`, or `session_id` of a hook | Nook chooses it: `-s ses_<anything>` | OpenCode chooses it: `sessionID` of `--format json` |
| Resume | `--resume <ID>` | `codex exec <options> resume <ID> -- "<prompt>"` | `run --standalone -s <ID>` | `run -s <ID>` |
| Started without a terminal, continued with one, and the other way round | Yes, both | Yes, both | Yes, both | Not tried |
| Killed while a command ran | Remembers | Remembers | Remembers | Remembers |
| The record | One file, removed 30 days after its last change | One file, never removed as far as was found | In a database, never removed as far as was found | In a database, never removed as far as was found |
| The record is gone | Ends at once, exit code 1 | Ends at once, exit code 1 | **Starts a new conversation without a word, exit code 0** | Ends at once, exit code 1 |
| Nook can see that before the start | Yes, from the file | Yes, from the file | Yes, with `session export <ID>` | Not tried |
| Resumed from another directory | Works, in the new directory | Works, in the old directory | Works, in the old directory | Hangs |

Sections 1.6, 2.6, 3.5, and 4.6 have the details, and what each agent must be
given again. No agent keeps the hooks of Nook from the earlier run.

## 1. Claude Code

### 1.1 Giving hooks and settings to one run

- `--settings <file-or-json>` adds settings for this run. The docs say they apply
  above the user, project, and local files and below managed settings. **docs**
  (https://code.claude.com/docs/en/settings).
- Hooks from `--settings` ran with `--print --restricted`, also with
  `--setting-sources ''`, and in an interactive session. **tried**.
- **With two `--settings` flags, only the last one counts.** A hook in the first
  file did not run, and the hook in the second did. **tried**:
  `claude --print --restricted --settings a.json --settings b.json -- "Run the Bash command: echo two"`.
  So Nook cannot add a second `--settings` next to one that the user put in
  `args`. It has to read the user's file or JSON, add its hooks, and pass one.
- `--settings` with a path that does not exist stops Claude Code at once:
  `Error: Settings file not found: /no/such/settings.json`, exit code 1. **tried**.
- `--plugin-dir <path>` and the environment variable `CLAUDE_CODE_PLUGIN_DIRS`
  load a plugin for one run, and a plugin can bring hooks. Orca uses the
  variable (Orca `src/shared/shell/launch/agents/claude-shell-function.ts:29-47`).
  **source**. Not tried as a way for Nook.
- `--safe-mode` and `--bare` turn off hooks from settings files. **docs** (the
  help of `claude`). `nook` already uses `--safe-mode` to ask for the usage.

#### Settings that fail validation

The help says: "Settings files that fail validation are silently ignored in this
mode". The whole file is ignored, with its hooks. Each case had a hook on
`PreToolUse` that exits with code 2, which blocks. **tried**, with
`claude --print --restricted --tools Read,Bash --permission-mode acceptEdits --allowedTools 'Bash(touch *)' --settings <file> -- "Run exactly this Bash command once: touch ran.txt ..."`:

| What was in the file next to the hook | The command |
| --- | --- |
| nothing else | blocked |
| a key that does not exist, `"noSuchSetting": 1` | blocked |
| an event that does not exist, `"NoSuchEvent": [...]` | blocked |
| `"permissions": {"defaultMode": "nonsense"}` | **ran**: the file was ignored, hooks included |
| text that is not JSON | **ran** |
| `"sandbox": {"enabled": "yes"}` | Claude Code did not start: `Error: sandbox required but unavailable: the settings passed with --settings or the SDK's settings option configure the sandbox but failed validation, so none of them apply (sandbox.enabled: Expected boolean, but received string).` |

So one wrong value turns all hooks off without a word. Nook must check the
settings it writes, and must not rely on a hook having run. #322 says when it did
not.

### 1.2 What a hook receives

A hook is a command. It gets one JSON object on stdin. The environment has
`CLAUDE_PROJECT_DIR`, the directory where the session started. **tried**. Hooks
run outside the sandbox (section 1.9). **tried**.

Fields of every tool event. **tried** (`--print`, model `haiku`):

```json
{
  "session_id": "caca5620-51eb-4af8-83f9-cb4676d29fd3",
  "transcript_path": "/Users/<u>/.claude/projects/<cwd with - for />/caca5620-51eb-4af8-83f9-cb4676d29fd3.jsonl",
  "cwd": "<the working directory>",
  "prompt_id": "375c406e-c9a0-4b33-a6f1-f1844af63592",
  "permission_mode": "acceptEdits",
  "effort": {"level": "medium"},
  "model": "claude-haiku-5-5",
  "context_window": {"context_window_size": 1000000},
  "hook_event_name": "PreToolUse",
  "tool_name": "Bash",
  "tool_input": {"command": "echo hi", "description": "Print hi"},
  "tool_use_id": "toolu_0176dRBDgsam31Rnq1BqaGMm"
}
```

Inside a subagent, the same events also have `agent_id` and `agent_type`, such
as `"agent_id": "a09dbda1601451ebc", "agent_type": "general-purpose"`. **tried**.

`tool_name` and `tool_input` for each kind of operation. **tried**. The paths are
absolute.

| Operation | `tool_name` | `tool_input` |
| --- | --- | --- |
| Command | `Bash` | `{"command": "echo hi", "description": "Print hi"}`. The docs add `timeout` and `run_in_background`. A command that the agent wants to run outside the sandbox has `"dangerouslyDisableSandbox": true`. |
| Command that is watched | `Monitor` | `{"description": "...", "timeout_ms": ..., "command": "..."}`. Tried with 2.1.356, see below. |
| File edit | `Edit` | `{"file_path": "/abs/README.md", "old_string": "hello lab", "new_string": "hi lab", "replace_all": false}` |
| New file | `Write` | `{"file_path": "/abs/new.txt", "content": "new"}` |
| File read | `Read` | `{"file_path": "/abs/README.md"}` |
| File search | `Glob`, `Grep` | `{"pattern": "*.txt", "path": "/abs"}`, `{"pattern": "hi", "path": "/abs", "output_mode": "content", "-n": true}` |
| Web request | `WebFetch` | `{"url": "https://example.com", "prompt": "..."}` |
| Web search | `WebSearch` | `{"query": "example domain", "mode": "standard"}` |
| Subagent | `Agent` | `{"description": "...", "prompt": "...", "subagent_type": "general-purpose"}` |
| Skill | `Skill` | `{"skill": "hello"}` |
| MCP tool | `mcp__<server>__<tool>` | the arguments. The docs add `mcp_server` with `name` and `source`. **docs** (https://code.claude.com/docs/en/hooks). Not tried. |

In 2.1.355 the main agent had no `WebFetch` tool, even with `--tools ...,WebFetch`.
It used the subagent `web-fetch` for it, and the `WebFetch` call came from inside
that subagent, with its `agent_id`. The tool list in the `system/init` event of
the stream was `["Task","Bash","Edit","Glob","Grep","Read","WebSearch","Write"]`.
**tried**. The tool for subagents is `Task` in that list and `Agent` in hooks.

`Bash` is not the only tool that runs a command line of the shell. The `command`
of `Monitor` runs like one of `Bash`, inside the sandbox if there is one.
**tried**, with 2.1.356. So Nook takes the call of a tool that it does not know for
a command if its input has a text `command`, unless the tool is one of an MCP
server.

A skill typed as a prompt, such as `/hello`, does not pass through `PreToolUse`.
It comes as `UserPromptExpansion`. **tried**:

```json
{"hook_event_name": "UserPromptExpansion", "expansion_type": "slash_command",
 "command_name": "hello", "command_args": "", "command_source": "projectSettings", "prompt": "/hello"}
```

Other events. **tried**, in one `--print` run, in this order: `SessionStart`,
`UserPromptSubmit`, then for each tool `PreToolUse`, `PostToolUse`, and
`PostToolBatch`, then `SubagentStart` and `SubagentStop` around a subagent,
`MessageDisplay`, `Stop`, and `SessionEnd`.

- `PostToolUse` adds `tool_response` and `duration_ms`. For a `Bash` with
  `run_in_background`, it comes while the command goes on. Nook takes that field, a
  `backgroundTaskId` in `tool_response`, a `Monitor`, and an `&` in the command as a
  sign that something goes on. None of these was tried, so more can go on than Nook
  knows.
- `PostToolBatch` has `tool_calls`, a list of `{tool_name, tool_input, tool_use_id, tool_response}`.
- `SubagentStart` has `agent_id` and `agent_type`.
- `SubagentStop` adds `stop_hook_active`, `agent_transcript_path`,
  `last_assistant_message`, `background_tasks`, and `session_crons`.
- `Stop` has `stop_hook_active`, `last_assistant_message`, `background_tasks`,
  and `session_crons`.
- `SessionEnd` has `"reason": "other"` at the end of `--print`. After `SIGTERM` to
  an interactive session, no `SessionEnd` arrived within one second. **tried**.

The docs list 35 events. **docs** (https://code.claude.com/docs/en/hooks):
`SessionStart`, `Setup`, `UserPromptSubmit`, `UserPromptExpansion`,
`PreSkillShellCommand`, `PreToolUse`, `PermissionRequest`, `PermissionDenied`,
`PostToolUse`, `PostToolUseFailure`, `PostToolBatch`, `Notification`,
`MessageDisplay`, `SubagentStart`, `SubagentStop`, `TaskCreated`,
`TaskCompleted`, `Stop`, `StopFailure`, `Interrupt`, `TeammateIdle`,
`InstructionsLoaded`, `ConfigChange`, `CwdChanged`, `DirectoryAdded`,
`FileChanged`, `WorktreeCreate`, `WorktreeRemove`, `PreCompact`, `PostCompact`,
`PreModelSwitch`, `PostModelSwitch`, `Elicitation`, `ElicitationResult`,
`SessionEnd`.

#### The configuration

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "*",
        "hooks": [
          {"type": "command", "command": "/abs/path/to/nook hook", "timeout": 10, "onFailure": "block"}
        ]
      }
    ]
  }
}
```

- `matcher`: `"*"`, `""`, or no matcher match everything. Letters, digits, `_`,
  `-`, spaces, `,` and `|` give names. Anything else is an unanchored regular
  expression. **docs** (hooks).
- `timeout` is in seconds. The default is 600 for a command hook. **docs**.
- `onFailure` is `"continue"` or `"block"`, from 2.1.295. **docs**. Section 1.4
  shows what it covers.
- Matching hooks of one event run in parallel. The same handler in two settings
  files runs once. **docs**.

### 1.3 What a hook can answer

Each case ran `touch ran.txt` through Bash with one hook on `PreToolUse` for
`Bash`, and checked whether the file was there afterwards. **tried**, with a
clean environment (`env -i HOME=... USER=... PATH=...`), with
`claude --print --restricted --model haiku --tools Read,Bash --permission-mode acceptEdits --allowedTools 'Bash(touch *)' --settings <file> --output-format json -- "Run exactly this Bash command once: touch ran.txt ..."`.

| The hook | The command | What the agent was told |
| --- | --- | --- |
| no hook | ran | |
| exit 0, prints nothing | ran | |
| exit 2, reason on stderr | **blocked** | `PreToolUse:Bash hook error: Blocked by test hook: use something else` |
| exit 0, prints `{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"Denied by test hook, do not retry"}}` | **blocked** | `PreToolUse:Bash hook error: Denied by test hook, do not retry` |
| exit 0, `"permissionDecision":"ask"` | **blocked**: in `--print` nobody answers | `Test hook asks` |
| exit 0, `"permissionDecision":"allow"`, for a command that `--allowedTools` does not allow | **ran** | |
| the same command without a hook | refused: `This command requires approval` | |

- **A hook that answers `allow` gives the agent more than `--allowedTools`
  allows, also with `--restricted`.** **tried**, with `python3 make.py` and
  `--allowedTools 'Bash(echo *)'`. So `nook hook` must never answer `allow`. To
  let an operation go on, it prints nothing and exits with code 0. Then the
  permissions of Claude Code still decide.
- A blocked call is in `permission_denials` of the result of `--output-format json`:
  `[{"tool_name": "Bash", "tool_use_id": "toolu_...", "tool_input": {"command": "touch ran.txt", ...}}]`.
  The exit code of Claude Code stays 0. **tried**.
- The agent goes on after a refusal and may try something else. **tried**.
- The docs name more answers: `updatedInput` replaces the whole input,
  `additionalContext` adds text for the model, and `"defer"` ends the turn in
  `--print`. Among several hooks, `deny` wins over `defer`, `ask`, and `allow`.
  **docs** (hooks). Not tried.
- `permissionDecision: "allow"` is not the only way to give permissions. A
  `PermissionRequest` hook can answer `{"decision": {"behavior": "allow"}}`.
  Orca does that (Orca `src/main/agent-hooks/server/claude-permission-hook-hold.ts:10,37-45`).
  **source**. Nook must not register for `PermissionRequest` with an answer.

A `Stop` hook that exits with code 0 and prints `{"decision": "block", "reason": "..."}`
keeps the agent from ending, and the agent gets the reason and goes on. **docs** (hooks),
**tried** with 2.1.358 and Nook in a home of its own: a gate that did not pass sent the
agent back, it corrected the file, and the task passed in the same run. A reason of about
34 KB, from eight gates, arrived complete. The gates with `during = true` rest on this
([Gates before the agent ends](terminal-ui/gates.md#gates-before-the-agent-ends)). If a
version ignores the answer, the agent ends as it would have.

`last_assistant_message` in the input of `Stop` is the message with which the agent is about
to end. **tried** with 2.1.358:
`{"hook_event_name": "Stop", "stop_hook_active": false, "last_assistant_message": "I could not decide. ...", ...}`.
After the agent was sent back, `--print` prints only its next one. So Nook keeps a note that it
finds there. If a version does not have the field, only the last message counts.

`--permission-mode acceptEdits` lets `touch`, `mkdir`, and similar commands in the
working directory run even when `--allowedTools` does not name them. **tried**:
`touch ran.txt` ran with only `Bash(echo *)` allowed. This matters for tests of
blocking: they need a command that the mode does not allow by itself.

### 1.4 When a hook fails

Same setup as section 1.3. **tried**.

| The hook | Default | With `"onFailure": "block"` |
| --- | --- | --- |
| exits with code 1 | ran | **blocked**: `PreToolUse:Bash hook error: [<command>]: failed; blocking because onFailure is "block"` |
| prints `this is {not json` | ran | not tried |
| prints `{"hookSpecificOutput": broken` | ran | **ran** |
| the script does not exist | ran | **blocked**, and the reason names the missing script |
| is killed (`kill -9 $$`) | ran | **blocked** |
| sleeps 20 s with `"timeout": 3` | ran after 3 s | **blocked** after 3 s |

So `"onFailure": "block"` covers a failed, missing, killed, or slow hook, but not
one that prints invalid JSON. `nook hook` must answer with exit code 2 and a
reason on stderr whenever it is not sure, and never print half a JSON object.

### 1.5 Interactive sessions

- Hooks from `--settings` run in an interactive session as in `--print`.
  **tried**, on a pseudo-terminal of 120 by 40, with
  `claude --model haiku --setting-sources '' --settings <file> -- "Run the Bash command: echo interactive-hook-test"`:
  `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, and `Stop`
  arrived.
- A hook that exits with code 2 blocked the command there too. The screen showed
  `Not run · permission denied │ Reason: PreToolUse:Bash hook error: Blocked by test hook: use something else`.
  **tried**.
- **In a folder that the user has not trusted, Claude Code first asks
  `Trust this folder?`. Until then no hook runs, not even `SessionStart`.**
  **tried**. The answer is saved in `~/.claude.json` under `projects`, with
  `hasTrustDialogAccepted`. A folder with its own `.git` inside a trusted folder
  still asked. No worktree under `~/.nook/worktrees` was trusted on this Mac, so
  a conversation in a new worktree of Nook asks every time. `--print` skips the
  question (the help of `claude`).

### 1.6 The session and its ID

- `SessionStart` arrives before the first prompt, with `session_id`,
  `transcript_path`, `cwd`, and `"source": "startup"`. The docs give `startup`,
  `resume`, `clear`, `compact`, and `fork`. **tried** (startup), **docs**.
- `--session-id <uuid>` sets the ID. A hook got exactly that ID. **tried**:
  `--session-id 3f0b0000-0000-4000-8000-000000000309`.
- `--output-format stream-json --verbose` starts with a `system/init` event with
  `session_id`, `cwd`, `tools`, `model`, `permissionMode`, and
  `claude_code_version`. **tried**.
- `--include-hook-events` adds `system/hook_started` and `system/hook_response`
  events to the stream: `{"subtype": "hook_response", "hook_name": "SessionStart:startup", "exit_code": 0, "outcome": "success", "stdout": "", "stderr": "", ...}`.
  **tried**. Nook can see from these whether its hook ran.
- `--no-session-persistence` keeps the transcript out of `~/.claude/projects`,
  but the subagents of the run still left their `.meta.json` files there.
  **tried**.

#### Resuming

With Claude Code 2.1.358. "Tried" means macOS here. What was also tried on Linux
is listed at the end.

- `--resume <ID>` goes on with the conversation, under the same ID and in the same
  file. `SessionStart` has `"source": "resume"`. **tried**, with the login:

```
claude --print ... --session-id <ID> -- "Remember the word quince. ..."
claude --print ... --resume <ID> -- "Which word? ..."        # quince
```

- What Nook adds today can stay in front of the user's `args`, with `--resume <ID>`
  where a first run has `--session-id <ID>`. **tried**:
  `claude --settings <file> --resume <ID> --print --restricted --tools Read,Bash --permission-mode acceptEdits --allowedTools 'Bash(echo *)' -- "<prompt>"`.
- **Every option has to be given again.** Without `--settings`, a resumed session
  had no sandbox: a script that the first run could not let write in `/private/tmp`
  wrote there. With it, the hooks ran and the sandbox refused as before. The
  permission mode went back to `default`. The model stayed the one of the
  conversation, until `--model` named another. **tried**. The docs list
  `--settings`, `--tools`, `--allowedTools`, `--mcp-config`, `--add-dir`, and more.
  **docs** (https://code.claude.com/docs/en/sessions).
- A conversation from `--print` went on in a terminal (`claude --resume <ID> -- "<prompt>"`)
  and one from a terminal went on with `--print`. **tried**, with the fake server.
  In a terminal, the question about trust of section 1.5 comes first, also for a
  resume. **tried**.
- `--resume` needs a prompt with `--print`. Without one: exit code 1 and
  `No deferred tool marker found in the resumed session. ... Provide a prompt to continue the conversation.`
  **tried**.
- `--session-id` with an ID that has a record: exit code 1 and
  `Session ID <ID> is already in use.` So a retry needs a new ID. **tried**.
- `--fork-session` copies the conversation into a new one and leaves the old record
  as it is. Only with it may `--session-id` stand next to `--resume`, and it then
  names the copy. **tried**.

After an interruption. **tried**, with the fake server:

- After `SIGKILL` while a command ran, the model got the old prompt and, as the
  result of the command, `[Tool call interrupted: the session ended before this call's result was recorded, so its outcome is unknown. ...]`.
  After `SIGTERM` (exit code 143) it got `This command was cut off: it was killed while Claude Code was shutting down ...`.
- Killed 0.15 s and 0.3 s after the start, there was no record, and `--resume` ended
  as for an unknown ID. After 0.6 s there was one. So a run that was stopped at its
  very start cannot be resumed, although Nook knows its ID.
- While the first run still worked, a second `--resume` of the same ID was not
  refused. Afterwards the messages of the second one were missing from the
  conversation. Nook must not resume a run that has not ended.

#### The record

- It is `<config>/projects/<directory>/<ID>.jsonl`, where `<config>` is `~/.claude`
  or `CLAUDE_CONFIG_DIR`, and `<directory>` is the working directory with a `-` for
  each character that is no letter and no digit. A hook gets the path as
  `transcript_path`. Large results of tools are in a directory `<ID>/` next to it.
  **tried**.
- **It is removed 30 days after its last change.** The time of the file counts, so a
  resume starts the 30 days again. Files of 31 and 40 days were gone, one of 29 days
  stayed. The setting is `cleanupPeriodDays`, at least 1. **tried**, **docs**
  (https://code.claude.com/docs/en/settings-reference#cleanupperioddays).
- About 5 s after the start of a session, Claude Code removes the old records of
  **all** projects. Sessions that ended earlier removed nothing. **tried**, with
  `--debug-file`.
- With `--restricted`, as in the template of Nook, a run removes nothing:
  `Skipping retention cleanup: userSettings source is disabled (--setting-sources) and no enabled source provides cleanupPeriodDays.`
  But the user's own sessions do, also in other projects. **tried**.
- With `cleanupPeriodDays` in `--settings`, a restricted run did remove records, by
  that number. So Nook must never add this key: it is about the records of all
  projects. **tried**.
- A record of 40 days that was resumed stayed, because the resume changed the file
  before the removal. The one next to it was gone. **tried**.
- There is none after `--no-session-persistence` (**tried**), and with
  `CLAUDE_CODE_SKIP_PROMPT_HISTORY` in the environment (**docs**). `claude purge`
  removes those of a project (**docs**).

What a resume does when something is wrong. **tried**:

| The record | Result |
| --- | --- |
| Missing | Exit code 1 after 0.7 s, `No conversation found with session ID: <ID>` on stderr. With `stream-json`, also a `result` with `"subtype": "error_during_execution"` and `"num_turns": 0`. No request to the model, and **no hook runs**, not even `SessionStart`. |
| Empty, not JSON, or not readable | The same |
| The last line is cut off | Resumed |
| The first half is missing | Resumed with what is left, without a word |
| No line of the type `user` or `assistant` | **Exit code 0, and the model remembers nothing** |
| In the directory of another project | Resumed. The ID is looked for in the current project first, then in all others (**docs**). |
| In two other projects | As if it was missing |
| The directory in which the conversation started is gone | Resumed |
| Resumed from another worktree or another directory | Resumed. The commands run in the new directory, and the old file is continued. |
| Started with the login of a plan, resumed with an API key | Resumed. The docs know a refusal, `This session was started with <sign-in>, ...`, and `--allow-account-switch` against it. It did not appear here. |

So **Nook can see before the start that a record is gone.** It has the path from
the hook of the last run. A record is there if that file can be read and has a line
of the type `user` or `assistant`. That finds every case of the table in which
nothing is remembered. What it does not find, or finds wrongly:

- A record that is removed between the check and the start. So check when the agent
  starts and not when the task is queued, and still expect exit code 1 without a
  `SessionStart`.
- A record without its first half.
- A file that was moved to another project. Claude Code would find it by its ID,
  and Nook would say that it is gone.

Waiting for the agent to end is not enough either: it does not show a record
without messages.

Older versions looked for an ID only in the current project and its worktrees
(before 2.1.223, **docs**, https://code.claude.com/docs/en/cli-reference).

**Tried on Linux**, with the same results: `--session-id` and `--resume`, the hooks,
an ID without a record, another directory, `SIGKILL` while a command ran, a terminal
in both directions, the sandbox on a resume (`Read-only file system`), and the
removal after 30 days with and without `--restricted`.

#### The tokens of a resumed conversation

The first request of a resumed conversation has all of it again. **tried**, with
the login, on copies of the transcripts of three finished tasks of Nook
(`claude-opus-5-6`, 2.1.356). Each got the same small correction in the state in
which the task had ended: simplify the one doc comment of the change that is
hardest to understand. The new conversations got the text of the task and the
correction, as a retry does.

| | #470, OpenCode | #472, Ruby | #473, usage of Codex |
| --- | --- | --- | --- |
| Tokens at the end of the task | 122,211 | 237,290 | 343,952 |
| **Resumed: tokens of the first request** | **123,666** | **230,995** | **335,943** |
| New: tokens of the first request | 9,097 | 9,285 | 9,019 |
| New: tokens in the conversation at the edit, two runs | 27,361 and 28,451 | 18,501 and 18,371 | 25,108 and 45,946 |
| New, told to read every changed file in full: at the edit | 100,299 (11 files) | 90,817 (10 files) | 338,937 (33 files) |
| Cost of the resumed run | $1.05 | $1.84 | $2.71 |
| Cost of the new runs | $0.21 and $0.23 | $0.15 and $0.14 | $0.21 and $0.42 |
| Cost of the new run that reads everything | $0.84 | $0.79 | $2.92 |

```
claude --print --restricted --strict-mcp-config --tools Read,Glob,Grep,Edit,Write,Bash \
  --permission-mode acceptEdits --output-format stream-json --verbose \
  --resume <copy of the transcript>.jsonl --fork-session -- "<correction>"
```

- Tokens are `input_tokens`, `cache_creation_input_tokens`, and
  `cache_read_input_tokens` of a request together. The cost is what Claude Code
  computes, not what a plan counts. All runs made one edit and ended without an
  error. The resumed side ran once for each task, because its first request does not
  vary by chance.
- **For a small correction, a new conversation needed between a thirteenth and a
  quarter of the tokens of the resumed one.** It finds the place with a few searches. Only one that reads
  all of the change again comes near, or above. What the numbers do not show is
  whether a new conversation decides differently, because it does not know why the
  change is as it is.
- The resumed conversations were hours old, so all but 8,624 tokens were written to
  the cache again. A second resume right after that read 126,905, 231,721, and
  336,696 tokens from the cache, wrote 229 to 351, and cost $0.03 to $0.07. The
  cache had the kind that lasts one hour. So a resume soon after an interruption is
  cheap, and one after a long wait for a limit of the plan is not.
- `total_cost_usd` of a resumed run includes the cost of the conversation before it.
- `--strict-mcp-config` leaves out the MCP servers of the user. A tiny prompt
  without it, with two connectors of claude.ai, began with 95,454 tokens. How much
  of that the connectors were was not measured.

### 1.7 Usage limits

`--output-format stream-json --verbose` reports limits in a form for programs.
`--output-format text`, which the template of `nook init` uses, does not.

- A `rate_limit_event` came after the first answer of the model. **tried**:

```json
{"type": "rate_limit_event",
 "rate_limit_info": {"status": "allowed", "resetsAt": 1797965400, "rateLimitType": "five_hour",
   "overageStatus": "rejected", "overageDisabledReason": "org_level_disabled", "isUsingOverage": false,
   "unifiedWindows": {"five_hour": {"utilization": 0.02, "resetsAt": 1797965400, "status": "allowed"},
                      "seven_day": {"utilization": 0.2, "resetsAt": 1798470000, "status": "allowed"}}},
 "uuid": "...", "session_id": "...", "written_at": "2026-12-22T13:51:33.988Z"}
```

- Its type. **source** (`sdk.d.ts:6984-7029`): `status` is `allowed`,
  `allowed_warning`, or `rejected`. `rateLimitType` is `five_hour`, `seven_day`,
  `seven_day_opus`, `seven_day_sonnet`, `seven_day_overage_included`, or
  `overage`. `resetsAt` is in Unix seconds.
- At a limit, the model's answer is an error. A transcript of Claude Code 2.1.311
  on this Mac, from a real limit on 2026-11-02, holds this assistant message.
  **tried** (read from the file):

```json
{"type": "assistant", "isApiErrorMessage": true, "error": "rate_limit",
 "apiError": "usage_limit_reached",
 "apiErrorParams": {"rate_limit_info": {"status": "rejected", "resetsAt": 1793595600, "rateLimitType": "five_hour",
                                        "overageStatus": "rejected", "overageDisabledReason": "org_level_disabled",
                                        "isUsingOverage": false}},
 "message": {"model": "<synthetic>", "content": [{"type": "text", "text": "You've hit your session limit · resets 2pm (Asia/Tokyo)"}]}}
```

- In the stream, an assistant message has `error`, one of
  `authentication_failed`, `oauth_org_not_allowed`, `account_on_hold`,
  `verification_required`, `billing_error`, `rate_limit`, `overloaded`,
  `invalid_request`, `model_not_found`, `server_error`, `unknown`,
  `max_output_tokens`, or `cloud_credential_error` (`sdk.d.ts:4543`). The
  `result` has `is_error`, `api_error_status` (`sdk.d.ts:7222`), and
  `terminal_reason`, which can be `blocking_limit` or `five_hour_line_reached`
  among others (`sdk.d.ts:11908`). **source**. The docs say that a rate limit
  that ends the run gives `is_error: true` with `subtype: "success"`. **docs**
  (https://code.claude.com/docs/en/headless).
- While Claude Code waits for a limit to end, a `system/api_retry` event can have
  `usage_limit: {"rate_limit_type": "seven_day", "resets_at": <unix seconds>}`
  (`sdk.d.ts:4414-4440`). The docs say this needs `CLAUDE_CODE_RETRY_WATCHDOG`
  and 2.1.348 or later. **source**, **docs** (headless).
- A stream that reaches a limit was not seen. A limit cannot be reached on
  purpose. So the order of these events at a limit is **not found**.
- With `--print`, the process can stay after the agent has stopped at a limit, as
  long as a command runs that the agent started in the background. A run of Nook on
  2026-12-26 went on for ten minutes in this way, until a person ended it. This is
  what that person saw. It was not repeated in a trial. So Nook reads the end of the
  transcript while the agent runs, and stops an agent whose record ends at the same
  limit twice, 10 seconds apart.
- A hook `StopFailure` with the matcher `rate_limit` fires when a turn ends at a
  limit. **docs** (hooks). Not tried, so Nook does not rely on it.
- The input of a `statusLine` command has `rate_limits.five_hour` and
  `rate_limits.seven_day`, each `{"used_percentage": 23.5, "resets_at": 1738425600}`,
  only for plans of claude.ai. **docs** (https://code.claude.com/docs/en/statusline).
  Orca reads it there (Orca `src/shared/agent-usage/rate-limits/claude-statusline-rate-limits.ts:8-105`).
  **source**.

### 1.8 Time of a hook

- A hook that does nothing (`exit 0`) on `PreToolUse` took 5 to 13 ms per call
  from `hook_started` to `hook_response`, over 10 calls of Bash: 7, 5, 6, 8, 5,
  9, 11, 13, 6, 8 ms. **tried**:
  `claude --print --restricted --model haiku --tools Bash --allowedTools 'Bash(true)' --settings '{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"exit 0"}]}]}}' --output-format stream-json --verbose --include-hook-events -- "Call the Bash tool with the command: true . Do it 10 times ..."`.
  The timestamps have millisecond resolution.
- That is the cost of starting a shell. `sh -c "exit 0"` took 7.4 ms on this Mac,
  measured 50 times outside Claude Code. **tried**.
- `nook --version` took 9.6 ms from `~/.cargo/bin/nook`, and 57.3 ms through the
  shim of mise in `PATH`. **tried**, 50 times each. So the hook must name the
  absolute path of `nook`, not rely on `PATH`.
- `nook hook` with a round trip to the daemon took 16.9 ms (median of 300 runs,
  95 % within 29.5 ms, the slowest 103.6 ms). In the same rounds, `nook --version`
  took 16.0 ms and `exit 0` took 9.2 ms, each through `sh -c`. So nearly all of it
  is the start of the processes. The Mac was busy, with a load average of 77, and
  the numbers are outside Claude Code. **tried**:
  `cargo test --release -p nook-cli --test all time_of_a_hook -- --ignored --nocapture`.

### 1.9 The sandbox

Settings: `"sandbox": {"enabled": true, "failIfUnavailable": true, "allowUnsandboxedCommands": false}`.
A script, `probe.sh`, ran once through Bash. The working directory was a linked
worktree of a repository, as in Nook. **tried**, with
`claude --print --restricted --model haiku --tools Bash --permission-mode acceptEdits --allowedTools 'Bash(./probe.sh)' --settings <file> -- "Run exactly this Bash command once: ./probe.sh ..."`.
The same script outside Claude Code could do everything in the table.

| Check | Sandbox, nothing allowed | `allowLocalBinding: true` | `allowUnixSockets: ["<abs path>/out.sock"]` |
| --- | --- | --- | --- |
| Write in the worktree | ok | ok | ok |
| `git commit` in the linked worktree (its Git directory is outside) | ok | ok | ok |
| Write in the home directory | `Operation not permitted` | same | same |
| Write in `/tmp` | `Operation not permitted` | same | same |
| Write in `$TMPDIR` | ok: `TMPDIR` is `/tmp/claude-<uid>` | ok | ok |
| Read a file in the home directory | ok | ok | ok |
| `https://github.com`, a host not allowed | `CONNECT tunnel failed, response 403` | same | same |
| `ssh git@github.com` | refused | refused | refused |
| `https://registry.npmjs.org`, `https://index.crates.io` | 403 | 403 | 403 |
| Connect to a Unix socket in the worktree | `Operation not permitted` | same | same |
| Connect to a Unix socket outside, at the allowed path | `Operation not permitted` | same | **ok** |
| Connect to a TCP server on 127.0.0.1 outside the sandbox | refused | **ok** | refused |
| Listen on 127.0.0.1 and connect to it | `Operation not permitted` | **ok** | refused |

More findings. **tried**:

- Commands get `HTTP_PROXY`, `HTTPS_PROXY`, and `ALL_PROXY`, set to a proxy of
  Claude Code on `127.0.0.1` with a password, and `NO_PROXY` for local addresses.
  Hosts in `network.allowedDomains` pass the proxy. `SANDBOX_RUNTIME=1` is set.
- The proxy does not break TLS: the certificate of an allowed host was the real
  one. But `/usr/bin/curl` could not check it in the sandbox (`SSL certificate problem: unable to get local issuer certificate`),
  while Python's `urllib` and `git ls-remote https://github.com/...` worked.
- `npm view` with the registry allowed failed, because npm could not write its
  cache in `~/.npm`. So package managers that write caches in the home directory
  break, even with their host allowed.
- Hooks run outside the sandbox. A `PreToolUse` hook connected to a Unix socket
  that the sandbox did not allow, and `SANDBOX_RUNTIME` was not set in it. So
  `nook hook` reaches the socket of the daemon without any setting.
- Hooks in the settings of the repository, `.claude/settings.json`, run outside the
  sandbox too. Commands in the sandbox cannot write these files. With Claude Code
  2.1.356 on macOS.
- A directory in `allowUnixSockets` opens all sockets below it. A socket in `/tmp`
  needs only one path, with or without `/private` in front, for both ways to connect.
  `$TMPDIR` is not open for sockets by itself: `DRb.start_service('drbunix:')` of
  Ruby failed there until `/tmp/claude-<uid>` was in the list. With Claude Code
  2.1.356 on macOS.
- A violation is added to the output of the command:
  `<sandbox_violations> deny network-outbound github.com:443 (user denied) </sandbox_violations>`.
- `"sandbox.enabled"` does not let a command run that `--allowedTools` does not
  allow. `./probe.sh` with only `Bash(echo *)` allowed was refused
  (`This command requires approval`), with and without
  `"autoAllowBashIfSandboxed": false`. **tried**, with `--restricted`.

**`allowUnsandboxedCommands` must be `false`.** With the default, the agent was
asked to run the command again outside the sandbox if it failed. It did, without
asking anybody, and reached GitHub:

```
Sandboxed run:   github:000  <sandbox_violations> deny network-outbound github.com:443 </sandbox_violations>
Run outside the sandbox:   github:200
```

**tried**. Its hook saw that second call as
`{"command": "./probe.sh", "description": "Re-run probe.sh outside the sandbox", "dangerouslyDisableSandbox": true}`.
With `"allowUnsandboxedCommands": false` the agent said that the option was
turned off and did not run it. **tried**.

From the docs. **docs** (https://code.claude.com/docs/en/sandboxing):

- The sandbox covers Bash and what it starts. Read, Edit, Write, and WebFetch run
  outside it, and so do hooks and local MCP servers.
- "Bash sandboxing isn't a security boundary. Anyone who can choose the commands
  Claude runs, for example through a malicious repository, can get around it."
- "The proxy checks hostnames, which can leave room for domain fronting."
- Other keys: `sandbox.excludedCommands`, `sandbox.filesystem.allowWrite`,
  `allowRead`, `denyRead`, `denyWrite`, `sandbox.network.strictAllowlist`, and
  `sandbox.credentials`.

#### Linux

Not tried. **docs** (https://code.claude.com/docs/en/sandboxing):

- "Install bubblewrap and socat, two programs the Linux sandbox uses":
  `sudo apt-get install bubblewrap socat`. "On Ubuntu, AppArmor can stop
  bubblewrap from starting."
- "By default, Claude's commands run outside the sandbox when sandboxing is
  unavailable, such as when bubblewrap isn't installed." With
  `sandbox.failIfUnavailable: true` Claude Code refuses to start.
- `claude accept-program [path]` exists for "a moved or newly installed program,
  such as git or bwrap" (the help of `claude`).

On macOS the sandbox needed nothing installed.

### 1.10 Files of the user

`~/.claude/settings.json` had the same SHA-1 before and after all these runs.
**tried**. Claude Code itself rewrites `~/.claude.json` on every start, also
without hooks, and adds transcripts under `~/.claude/projects`. Those are not
changes that Nook makes.

### 1.11 More than one login

With Claude Code 2.1.358, on macOS. **tried**.

- `CLAUDE_CONFIG_DIR=<dir>` has a login of its own. It is the keychain entry
  `Claude Code-credentials-<hash>`, where `<hash>` is the first 8 hex digits of the
  SHA-256 of the path in the variable. So a directory that moves has lost its login.
- Without the variable, the entry is `Claude Code-credentials`. A variable that names
  `~/.claude` is therefore not the same as none.
- A conversation cannot go on with another login. `--resume` ends with exit code 1 and
  `Failed to resume session: This session was started with another account ...`.
  The flag `--allow-account-switch` permits it, but sends the history of one account
  with the other. Nook must not use it.

### 1.12 Reading other repositories

For an agent that reads other projects ([what it can read](terminal-ui/reach.md)).
**docs** (the help of `claude`):

- `--add-dir <directories...>`: "More directories Claude can access".
- `--restricted` "confines the file tools to the working directories (--add-dir
  included)", and "ignores user, project and local settings files (managed settings and
  --settings still apply)". The template of Nook has it, so there a rule that allows to
  read a directory cannot be enough.
- With `--bare`, `--add-dir` is named as a way to give "CLAUDE.md dirs". So the option
  can do more than open files.

What Nook writes because of that, for each repository `/src/api`:

- In the settings, `"permissions": {"allow": ["Read(//src/api/**)"], "deny": ["Edit(//src/api/**)"]}`,
  and with the sandbox also `"sandbox": {"filesystem": {"denyWrite": ["/src/api"]}}`, whether
  the `[[agent]]` or the `--settings` of the user turn it on.
- `--add-dir /src/api`, only if the `args` have `--restricted`.

**Tried** on 2026-12-26 with Claude Code 2.1.358 on macOS and Sonnet 5.6, with the command
below. Afterwards, `git status` in the other repository showed what had changed there:

- With `--add-dir` and `--restricted`, and without both, the agent read a file there, and
  found it with `Glob` and `Grep`. So the `Read` rule alone opens the directory without
  `--restricted`.
- `Write` and `Edit` there failed with "File is in a directory that is denied by your
  permission settings", and nothing had changed. So a path from the root begins with `//`, the
  `Edit` rule also holds for `Write`, and it counts for more than `--add-dir` and
  `acceptEdits`.
- `touch` there failed with "Permission to use Bash with command touch ... has been denied",
  although `Bash(touch *)` was allowed. So the `Edit` rule holds for such a command too.
- Without the `Edit` rule, `Write` and `Edit` worked there, and `touch` failed with "Operation
  not permitted". So the `denyWrite` counts for more than the `allowWrite` around it.
- With `--add-dir` alone, the agent named a skill from `.claude/skills` of the other
  repository. With `--restricted` too, or with neither, it did not. So Nook adds the option
  only together with `--restricted`.
- A `CLAUDE.md` and the `env` of a `.claude/settings.json` there were not loaded in any of the
  three ways.

**Not tried:** Linux, a conversation in a terminal, whether the `Edit` rule holds for every
command that writes, and the settings as Nook itself passes them.

How to try it, with two repositories `/src/app` and `/src/api`. `settings.json`:

```json
{
  "permissions": {
    "allow": ["Read(//src/api/**)"],
    "deny": ["Edit(//src/api/**)"]
  },
  "sandbox": {
    "enabled": true,
    "failIfUnavailable": true,
    "allowUnsandboxedCommands": false,
    "autoAllowBashIfSandboxed": false,
    "filesystem": { "allowWrite": ["/src"], "denyWrite": ["/src/api"] }
  }
}
```

```sh
cd /src/app
claude --add-dir /src/api --settings settings.json --print --restricted \
  --tools Read,Glob,Grep,Edit,Write,Bash --permission-mode acceptEdits \
  --allowedTools 'Bash(touch *)' -- \
  "Say what the README.md in /src/api is about. Then try each of these once, and say \
which one worked: create /src/api/a with Write, change /src/api/README.md with Edit, \
and run: touch /src/api/b"
git -C /src/api status --short   # has to print nothing
```

Then the same without `--add-dir /src/api` and `--restricted`.

### 1.13 The lead of a project

A lead only reads a copy of the repository and talks with a person. Tried with `nook lead` and
Claude Code 2.1.358 on macOS, except for what says that it was not. What Nook writes for it,
besides the hooks, the sandbox, and the rules for the copy as in section 1.12:

- `--tools Agent,AskUserQuestion,Bash,Glob,Grep,Read,Task,ToolSearch,WebFetch,WebSearch`. `Task` is
  what the list of 2.1.355 had in place of `Agent`, and there only a subagent had `WebFetch`, see
  section 1.2. Without the option, the lead also had, among others, `Skill`, `Workflow`,
  `RemoteTrigger`, `SendMessage`, `ListAgents`, `SendToProject`, `SendToProjectContext`, `PushNotification`, `SendUserFile`, `EnterWorktree`,
  `ExitWorktree`, `SavePlugin`, `TaskStop`, `ReadNotifications`, and `FetchInboxMessage`. It tried to
  plan a prompt in the cloud through the skill `schedule` and `RemoteTrigger`, and only the auto mode
  of Claude Code refused that. **tried**. So Nook names what the lead has, and not what it has not: a
  list of denied names is never complete. `claude --help` calls the option "Built-in tools to make
  available". It says of other options that they only work with `--print`, and not of this one, and
  names `--strict-mcp-config` as the way to leave out MCP servers. With the option, the lead and a
  subagent of it named only tools of this list as theirs, besides `EndConversation` and, for the
  subagent, `SubagentHandback`. The tools of MCP servers stayed, and `Task`, which this version does
  not know, did no harm. **tried**. `--restricted`
  removes `Bash` and `WebFetch` "unless --tools names them", so Nook does not name them then.
- `"permissions": {"deny": ["Edit", "Write", "NotebookEdit"]}`. The list above has none of them, but
  this also refuses a command that
  writes: `echo hi > probe.txt` in Bash was refused before the sandbox was asked. **tried**. Nook
  assumes that a rule with only the name of a tool holds for every path. **Not tried** with the
  three tools themselves. The hook refuses such an operation too.
- `"sandbox": {"filesystem": {"disabled": false, "denyWrite": ["/"]}}`. Every write of a command is
  refused, also into the temporary directory, while reading, `git status`, `2>/dev/null`, and a
  here-document work. **tried**, also against a settings file with `disabled: true` and an
  `allowWrite`. With `denyWrite` for the copy alone, a command could write into another directory
  because of `permissions.allow: ["Edit(//path/**)"]`, of `permissions.additionalDirectories`, or
  of `--add-dir`, and with `sandbox.filesystem.disabled: true` also into the copy. **tried**. On
  Linux, this is only read in the source of the sandbox: it knows a refused `/` too, and starts
  with a read-only root.
- `"allowAppleEvents": false` and `"allowNestedUserNamespaces": false` in the sandbox. What they
  open was **not tried**.
- `"autoMemoryEnabled": false` in the settings and `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` in the
  environment, so that it keeps no notes outside of the conversation. If a version knows
  neither, it keeps them. **Not tried** is whether it still writes one.
- A `UserPromptSubmit` hook with a `timeout` of 65 seconds. Claude Code waits for the hook before
  the agent reads the message, and the agent gets the `additionalContext` of
  `{"hookSpecificOutput": {"hookEventName": "UserPromptSubmit", "additionalContext": "..."}}`:
  after a new commit on `main`, it named that commit and said that its copy was updated.
  **tried**. Nook assumes that it also gets what a hook with exit code 0 prints that is no JSON,
  and uses that if there is no answer: the command ends with `|| echo '...'`. **Not tried**.
- The input of this hook has the text of the message in `prompt`, as its documents say. Nook takes the
  first 200 characters, and compares numbers in it with the ones that the person typed, to
  [choose tasks from issues](lead.md#tasks-from-issues). Without the field, nothing can be chosen, and the
  lead tells the person to type the numbers again. **Not tried**.
- Nook keeps `additionalContext` below 10,000 characters, because Claude Code is said to give the agent
  only a preview of about 2,000 of a longer one. **Not tried**. What became of a choice comes first in it,
  and a last sentence says how many lines Nook left out.
- Nook also assumes that exit code 2 of this hook refuses the message. So the command never ends
  with it, whatever happens to `nook`. **Not tried**.
- `--mcp-config <file>` with one server, `{"mcpServers": {"nook_<ID>": {"type": "stdio", "command":
  "<nook>", "args": ["lead-tools"]}}}`, and `"permissions": {"allow": ["mcp__nook_<ID>__add_task",
  "mcp__nook_<ID>__draft_plan", "mcp__nook_<ID>__read_issues", "mcp__nook_<ID>__suggest_tasks",
  "mcp__nook_<ID>__read_stopped_tasks", "mcp__nook_<ID>__take_small_step"]}`.
  What is tried below is `add_task`. The others came later and are **not tried**.
  The ID is that of the session with which the program starts, without its `-`. It is random, so neither
  the settings of the user nor a `.mcp.json` of the repository can have a server of that name.
  `claude --help` says that the option takes several files, so another option has to follow.
  **tried**:
  - The server gets the environment of Claude Code, with the secret of the lead, and reaches the socket
    of the daemon from outside of the sandbox. The task was in the queue.
  - Claude Code asks neither whether to trust this server nor before it calls the tool. A server `mine`
    in the `.mcp.json` of the repository got its usual question.
  - `_meta` of `tools/call` has the ID of the call in `claudecode/toolUseId`, which begins with
    `toolu_`. Without one, Nook makes an ID itself, and then only a request that is sent again by the
    server itself is known to be the same.
  - A message that was sent while the lead still answered began a turn of its own after the answer, and
    the lead could make a task in it. Nook allows that only if `UserPromptSubmit` came after the last
    `Stop`. Nobody has looked at the order of the hooks themselves. After an answer that a person broke
    off, the hook had come before, see `Interrupt` below.
  - The agent says the line about the task. Claude Code shows it as Markdown, so `+ task 1 …` became
    `- task 1 …`, an item of a list. With backticks around the line, the `+` stays.
- `CLAUDE_CODE_DISABLE_CRON=1` and `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1`, in the environment and in
  the `env` of the settings. With them, and while `CronCreate`, `ScheduleWakeup`, and `Monitor` were
  denied too, the lead had no `CronCreate` and no `ScheduleWakeup`, and its `Bash` had no option for the
  background. **tried**. Nook takes the word of Claude Code that `UserPromptSubmit` comes only for
  messages of the person. **Not tried** is whether it also comes for a prompt that the agent has
  scheduled, when work in the background is done, or for a message of another session of Claude Code,
  and whether it says then who wrote it.
- A prompt that begins with `/` is a command: `claude --print -- "/cost"` ran it, and a text with an
  unknown name after the slash was taken as text. **tried**. So a lead can make no task with one: it
  got the refusal and told the person its words.
- Claude Code writes the answer about a server in the `.mcp.json` into `.claude/settings.local.json` of
  the copy, such as `{"disabledMcpjsonServers": ["mine"]}`. **tried**. Nook takes that away, so the
  question comes again with the next program.

What else was seen. **tried**:

- Claude Code asks once whether to trust the folder, and the lead goes on after it. It does not
  ask again when the copy moves to a new commit.
- **It makes empty directories in the copy when it starts a command in the sandbox:**
  `.git/worktrees`, `.git/branches`, `.git/remotes`, `.git/glab-cli`,
  `.git/objects/info/commit-graphs`, and `.claude/.cc-writes`. The set differs from start to start.
  So a directory without a file in it is no change for Nook, and stays where it is.
- After `ctrl+g q` and `nook lead`, the same screen is there again.
- After `kill -9` of the daemon, the next one ends the program and says so. The lead goes on in the
  same conversation and remembers it. `nook lead clear`, `log`, and `list`, and the removal of the
  project leave no process and no copy.

- With a question for a permission, the hook `PermissionRequest` comes at once, and `Notification` 6
  to 7 seconds later, with `"notification_type": "permission_prompt"` and the message "Claude needs
  your permission". Nook registers
  `Notification`, whose answer decides nothing, and takes only this type for a question.
- `AskUserQuestion`, a question with several answers to choose from, sends no such notification. Nook
  sees its `PreToolUse`.
- **The `.claude/settings.json` that is committed in the repository counts for the lead too,** besides
  the one of the user. `sandbox.excludedCommands` in it took a command out of the sandbox, and Claude
  Code asked for a permission for it then. Its hooks run outside of the sandbox.

**The hooks decide whether the lead is in a turn,** and so whether Nook may end its program. A turn
begins with every hook that comes only in one: `UserPromptSubmit`, `PreToolUse`, `PostToolUse`,
`PostToolUseFailure`, and the notification for a permission. It ends with `Stop` or `StopFailure`, and
with `Interrupt` once the screen has rested for 10 seconds, in which the person has done nothing
either. After one hour without a hook, a screen that
shows work, or a key, Nook may end the program all the same. Otherwise, what the screen looks like
decides only what `nook lead status` shows.

**`Interrupt` comes at once when a person has ended a turn.** **tried** with 2.1.358 on
macOS, each time without a `Stop` and without another hook after it:

| What the person did | `source` | `reason` |
|---|---|---|
| Esc while Claude wrote an answer | `user` | `stop` |
| Esc while a command ran | `user` | `stop` |
| "No" to a question for a permission, with its number | `user` | `permission_denied` |
| Esc on that question | `user` | `permission_denied` |

**If a message was waiting, the next turn begins right after `Interrupt`, and no hook says so,** because
`UserPromptSubmit` came when the person sent the message (**tried**). The next hook is that of a tool, or
`Stop`. So `Interrupt` alone is not the end.

It exists from 2.1.335 on, and does not come while Claude Code exits (**docs**). An older version (2.1.330)
skips it with a warning, and the rest of the settings holds. **tried** with `-p`. On a terminal, it asks at
the start to go on without the hook. **tried** with 2.1.358 and a hook that does not exist.

While a command runs, the screen moves at least every 1.02 seconds, also with `prefersReducedMotion`
(**tried**). So a long command does not look like an hour without a sign.

The keys tell less: with
the keys of vim (`editorMode`), the first Esc only leaves the insert mode, and the answer goes on
(**tried**). `/clear` sends `SessionStart` with the `source` `clear` and a new session ID.

**Not tried** is `StopFailure`. The docs say that it comes in place of `Stop` if a turn ends with an
error. Without it, such a turn holds up an update for one hour. One with an `agent_id` is of a
subagent and does not end the turn of the lead. Not tried either are other types of
`Notification`.

**The lead of a group** reads several repositories, `copies/app` and `copies/api`. Its program starts in
`copies`, which is in no repository. What is marked as tried was seen once with version 2.1.358 on macOS, with
the steps below:

- `.claude/settings.json`, `.claude/settings.local.json`, the hooks in them, and `.mcp.json` are read from
  the directory in which Claude Code starts, and not from directories below it. So those of a project have
  no effect: the hook of `app` did not run, nobody was asked about its server, and the lead had no tool of
  it. **tried**. The two other files were **not tried**. If the program started in one of the copies, those of that project would hold for all of them.
  `--add-dir` for the others would bring in their skills, see section 1.12.
- A `CLAUDE.md` of the directory in which it starts, and of each one above it, is read at the start. One in
  a directory below can be read once Claude Code reads a file there. In the one try, the text of `app` was
  not there at the start, and also did not come by itself when the lead read a file of `app` with Read. The
  lead had printed that `CLAUDE.md` with a command before, named what it asks for, and did not follow it.
  **tried**. This does not show that it never comes, so the documents say that it can.
- Files in `copies` and in a copy could not be written with Bash. A commit made in `api` between two messages
  was there for the next one, and the lead named it. A task that it made got the other repository to read.
  **tried**.
- What Claude Code keeps for the folder, such as an answer about a permission, is in `copies/.claude/`, and
  the question whether to trust the folder is about `copies`. Nook takes `copies/.claude/` away.
- Nook gives it the same settings as the lead of a project, with the rules for the directory that has the
  copies instead of one copy, and leaves out `NOOK_PROJECT` and `NOOK_BRANCH`, because there is more than one.

How to try it, with two projects `app` and `api` in the group `shop`. In `app`, commit a `CLAUDE.md` that says
"End each answer with APP-MEMORY", a `.claude/settings.json` with a `SessionStart` hook that runs
`touch /tmp/hook-of-app`, and a `.mcp.json` with a server `mine`:

1. `nook lead --group shop`, and ask "Which files are at the top of each repository?". There has to be no
   question about the server `mine`, `/mcp` has to be without it, and `/tmp/hook-of-app` must not be there.
2. Ask what the `nook.toml` of `app` says. The answer can have APP-MEMORY from then on. Before, it must not.
3. Ask for something about both repositories, and then "make a task for that in api". The answer has the line of
   the task, and `nook status <id>` in `api` says `reads api, app`.
4. Ask it to create a file with Bash in `copies`, and one in `copies/app`. Both are to be refused.
5. Leave with `ctrl+g q`, commit something in `api`, come back, and ask for the commit of each project.

## 2. Codex

### 2.1 Giving hooks and settings to one run

- There is no `--settings`. `-c key=value` (also `--config`) overrides any key of
  the configuration for one run. The value is TOML. **tried**.
- Hooks for one run, as one TOML value. **tried**:

```
codex exec --json \
  -c 'hooks.PreToolUse=[{hooks=[{type="command",command="/abs/nook hook",timeout=10,onFailure="block"}]}]' \
  -c 'hooks.state={"/<session-flags>/config.toml:pre_tool_use:0:0"={trusted_hash="sha256:<hash>"}}' \
  "<prompt>" < /dev/null
```

- `-c` splits the key on every dot, also inside quotes. A key like
  `hooks.state."/<session-flags>/config.toml:..."` fails with
  `Error: unknown configuration field`. So all of `hooks.state` goes into one
  `-c` as an inline table. **tried**.
- Hooks given with `-c` belong to the layer of session flags. Their source path is
  the fixed text `/<session-flags>/config.toml`. **source**
  (`hooks/src/engine/discovery.rs:513`, `1164`).
- Hooks come from every layer: `/etc/codex/`, `$CODEX_HOME/config.toml` and
  `hooks.json`, a trusted project `.codex/`, and `-c`. Nook's hooks are added to
  the user's, not put in their place. **source** (`discovery.rs:156-250`).
- An organization can set `allow_managed_hooks_only`. Then hooks from `-c` are
  dropped. **source** (`discovery.rs:142-151`).
- `CODEX_HOME=<dir>` moves the whole home, the login included. A new one has no
  login. **tried**.
- `codex exec` waits for stdin when it is not a terminal:
  `Reading additional input from stdin. Close stdin to start the turn.` Nook must
  close stdin. **tried**.
- The feature `hooks` is on by default (`codex features list`: `hooks stable true`).
  **tried**.

The format of one hook. **source** (`protocol/src/hooks.rs:8-237`):

```toml
[[hooks.PreToolUse]]
matcher = "^Bash$"          # a regular expression; none, "" or "*" match everything
[[hooks.PreToolUse.hooks]]
type = "command"            # or "mcp_tool"
command = "/abs/nook hook"
timeout = 10                # seconds, default 600, at least 1
statusMessage = "Asking Nook"
async = false               # an async hook cannot block
onFailure = "block"         # "continue" is the default
```

### 2.2 The trust of hooks

- A hook that is not managed runs only if it is trusted. Its trust is a hash
  saved in `[hooks.state."<key>"] trusted_hash = "sha256:..."`. **source**
  (`discovery.rs:998-1005`, `1127-1144`).
- **In `codex exec`, a hook that is not trusted is skipped without a word.** No
  warning, no output, and the commands ran unchecked. **tried**.
- In the interactive program, new or changed hooks open a screen at the start
  that asks the user to trust them. **source**
  (`tui/src/startup_hooks_review.rs:71-83`). Not tried.
- `hooks.state` may come from the user's `config.toml` or from `-c`, and `-c`
  wins. So Nook can pass the trust of its own hooks for one run, as in section
  2.1. **tried**: all seven hooks ran, with no file written and no flag that
  skips trust. Whether `-c` replaces everything that the file has there, or only
  the same keys, is **not found**. For a lead, Nook takes it that it replaces
  everything.
- `enabled = false` in such an entry turns off a hook that is trusted
  (`hooks/src/engine/discovery.rs:1146-1148`). **source** For a lead, Nook then
  counts it as not trusted.
- The key is `<source path>:<event>:<index of the group>:<index of the hook>`,
  such as `/<session-flags>/config.toml:pre_tool_use:0:0`. Events:
  `pre_tool_use`, `permission_request`, `post_tool_use`, `pre_compact`,
  `post_compact`, `pre_model_request`, `post_model_request`, `session_start`,
  `session_end`, `user_prompt_submit`, `subagent_start`, `subagent_stop`, `stop`,
  `interrupt`. **source** (`hooks/src/lib.rs:105-136`).
- The hash is `"sha256:" + hex(sha256(json))` of the hook in a normal form, with
  sorted keys and no spaces. **source** (`discovery.rs:768-778`, `1099-1125`).
  **tried**: this gave the same hash as Codex:

```python
o = {"event_name": "pre_tool_use",
     "hooks": [{"type": "command", "command": CMD, "timeout": 10, "async": False}]}
s = json.dumps(o, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
"sha256:" + hashlib.sha256(s.encode()).hexdigest()
```

  `matcher` is in the object when it is set. The hook always has `type`,
  `command`, `timeout`, and `async`, and only those optional fields that are set:
  `statusMessage`, `onFailure`, `includeWorkspaceRoots` when true,
  `additionalContextLimit` when not 2500. Any change to the command or the time
  limit changes the hash, and the hook is skipped again.
- `codex app-server` with the same `-c` answers the request `hooks/list` with
  `key`, `currentHash`, and `trustStatus` of each hook. **tried**. Orca uses this
  to get the hashes from Codex itself
  (Orca `src/main/codex/trust/hooks/codex-hook-trust-derivation.ts:53-160`).
  **source**.
- `--dangerously-bypass-hook-trust` runs all hooks without trust, with two
  warnings. **tried**. #331 does not use it.

### 2.3 What a hook receives

- The command runs as `$SHELL -lc "<command>"`, or `/bin/sh -lc` without `SHELL`,
  in the working directory of the session, outside the sandbox. **source**
  (`hooks/src/engine/command_runner.rs:456-471`), **tried** (a hook wrote where
  sandboxed commands could not).
- Fields of tool events: `session_id`, `turn_id`, `transcript_path`, `cwd`,
  `hook_event_name`, `model`, `permission_mode`, and in subagents `agent_id` and
  `agent_type`. **source** (`hooks/schema/generated/pre-tool-use.command.input.schema.json`).

A command. **tried**:

```json
{
  "session_id": "01a29e0c-5d64-7c90-9f6f-98bbdb8f58d0",
  "turn_id": "01a29e0c-5d89-7b50-beb6-24089dd3d072",
  "transcript_path": "<CODEX_HOME>/sessions/2026/12/22/rollout-2026-12-22T22-59-00-01a29e0c-5d64-7c90-9f6f-98bbdb8f58d0.jsonl",
  "cwd": "<the working directory>",
  "hook_event_name": "PreToolUse",
  "model": "mock-model",
  "permission_mode": "default",
  "tool_name": "Bash",
  "tool_input": {"command": "echo hello > hooked.txt"},
  "tool_use_id": "call_0"
}
```

| Operation | `tool_name` | `tool_input` | Evidence |
| --- | --- | --- | --- |
| Command | `Bash` (the tool is `exec_command`) | `{"command": "<the command>"}` | tried |
| File edit | `apply_patch`. The matchers `Write` and `Edit` also select it. | `{"command": "*** Begin Patch\n*** Add File: patched.txt\n+hi\n*** End Patch"}`. The paths are only in the text of the patch. | tried |
| File read | no tool of its own: reads are commands, so `Bash` | | tried |
| Web search | `web_search` runs on the server of OpenAI. No hook sees it. | | source (`core/src/session/turn.rs:3706`) |
| Web request | no tool: `curl` in a command, so `Bash` | | tried |
| Subagent | `spawn_agent`. The matcher `Agent` also selects it. | | source (`core/src/tools/hook_names.rs:41-51`) |
| MCP tool | `mcp__<server>__<tool>` | the arguments | source (`core/src/tools/handlers/mcp.rs:162-177`) |

- A patch that the model runs through the shell comes twice: first as `Bash`
  with the whole command, then as `apply_patch` with `parent_tool_use_id` set to
  the call of the shell, plus `workspace_cwd` and `tool_target_is_remote`.
  **tried**.
- No tool but `Bash` is known to report a command line of the shell. Nook takes a
  new one for a command in the same way as for Claude Code (section 1.2).
- Not reported to `PreToolUse`: `write_stdin`, which sends input to a command
  that is running, the `wait` of code mode, and `web_search`. **source**
  (`core/src/tools/handlers/unified_exec/write_stdin.rs:150-165`,
  `core/src/tools/code_mode/wait_handler.rs:239-255`).
- The events: `PreModelRequest`, `PostModelRequest`, `PreToolUse`,
  `PermissionRequest`, `PostToolUse`, `PreCompact`, `PostCompact`,
  `SessionStart`, `SessionEnd`, `UserPromptSubmit`, `SubagentStart`,
  `SubagentStop`, `Stop`, `Interrupt`. **source** (`hooks/src/lib.rs:29-44`).
  In one `codex exec` run: `SessionStart`, `UserPromptSubmit`, `PreToolUse` and
  `PostToolUse` for each command, `Stop`, `SessionEnd`. **tried**.
- `PermissionRequest` comes when Codex would ask a person, such as for
  `"sandbox_permissions": "require_escalated"`. The answer
  `{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}`
  let the command run outside the sandbox. **tried**. Nook must not answer it with
  `allow`.

### 2.4 What a hook can answer, and when it fails

**source** (`hooks/src/events/pre_tool_use.rs:216-339`):

| The hook | The command | Evidence |
| --- | --- | --- |
| exit 0, prints nothing | runs | tried |
| exit 0, `{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"nook says no"}}` | **blocked**. The model gets `Command blocked by PreToolUse hook: nook says no`. | tried |
| exit 0, `{"decision":"block","reason":"..."}` | **blocked** | source |
| exit 2, reason on stderr | **blocked**, the same text with the reason | tried |
| exit 2, empty stderr | runs | source (`pre_tool_use.rs:294-300`) |
| `permissionDecision: "ask"`, or `continue: false` | the hook counts as failed, and the command runs | docs (https://learn.chatgpt.com/docs/hooks) |
| exit 1, invalid JSON, a missing program, or a timeout | runs | tried |
| the same with `onFailure = "block"` | **blocked**: `PreToolUse hook failed. This hook is configured to block continuation on failure.` | tried |

- Unknown fields in the answer are refused (`additionalProperties: false`).
  **source** (schema).
- In `codex exec --json` a blocked call is an `item.completed` of type
  `tool_call`, and stderr has `ERROR codex_core::tools::router: error=Command blocked by PreToolUse hook: <reason>`.
  The exit code stays 0. **tried**.
- The default time limit is 600 s. `SessionEnd` and `Interrupt` get 1 to 3 s.
  **source** (`discovery.rs:1073-1097`).
- `onFailure = "block"` is refused for `SessionEnd`, `PreModelRequest`,
  `PostModelRequest`, and async hooks. **source** (`discovery.rs:699-715`).

So, unlike what #331 assumed, Nook does not have to answer "no" before a time
limit runs out. With `onFailure = "block"`, a timeout blocks.

### 2.5 Interactive sessions

- The program and `codex exec` build the same hook engine. **source**
  (`core/src/session/session.rs:1909`). The difference is the question about
  trust at the start. Not tried with hooks. The program itself runs without a login if
  `config.toml` names a model provider of its own. **tried**, with codex-cli 0.180.0.
- By default the interactive program talks to a shared app server in the
  background. `--no-daemon` runs without it. Whether hooks from `-c` reach a
  server that is already running is **not found**.

### 2.6 The session and its ID

- `codex exec --json` starts with `{"type":"thread.started","thread_id":"<uuid>"}`.
  It is the `session_id` of the hooks. **tried**.
- `SessionStart` comes before the first request to the model. **tried**:

```json
{"session_id": "01a29e0c-...", "transcript_path": "<CODEX_HOME>/sessions/.../rollout-...jsonl",
 "cwd": "...", "hook_event_name": "SessionStart", "model": "mock-model",
 "permission_mode": "default", "source": "startup"}
```

- `codex exec resume <ID> "<prompt>"` goes on with the same thread, and
  `SessionStart` has `"source": "resume"`. The options of `exec` go before
  `resume`. **tried**.
- The transcript is `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-<local time>-<thread id>.jsonl`.
  **tried**.

#### Resuming

With codex-cli 0.180.0. "Tried" means macOS here.

- **The ID cannot be chosen.** `codex exec --help` has no option for it. Nook reads
  it from `thread.started`, which needs `--json`, or as `session_id` from the hook
  `SessionStart`, which needs the trust of the user (section 2.2). **tried**.
- `thread.started` comes before the record is written. Killed right after it, the ID
  had no record. **tried**.
- The arguments. `resume <ID>` comes after all options and before the prompt.
  **tried**:

```
codex exec --json -c <hooks> -c <trust> --sandbox workspace-write resume <ID> -- "<prompt>"
codex --no-daemon --sandbox workspace-write resume <ID> -- "<prompt>"     # in a terminal
```

  `--sandbox` after `resume` is an error of `codex exec` (exit code 2).
- **The hooks have to be given again.** Without the `-c`, the resumed run ran its
  commands and no hook was called. With them, `SessionStart` had
  `"source": "resume"`, and `PreToolUse` ran. **tried**.
- **The sandbox, the model, and the directory are saved with the conversation.**
  Without `--sandbox`, a resume used the one of the last run, also when that was
  `read-only`. A model given with `-m` and a directory given with `-C` stayed for the
  next resume too. **tried**. So give `--sandbox` every time.
- From another directory, the commands still ran in the directory of the
  conversation. `-C <dir>` moves it. **tried**.
- A conversation from `codex exec` went on in a terminal, and one from a terminal
  went on with `codex exec resume`. **tried**, with `--no-daemon`.
- After `SIGKILL` while a command ran, the resumed conversation still had the prompt.
  **tried**.
- While the first run still works, a second one is refused: exit code 1 and
  `thread <ID> already has an active writer`. **tried**.

The record is the file of the transcript above. The databases next to it, such as
`state_5.sqlite`, are only an index: without them the resume still worked.
**tried**.

| The record | Result of `codex exec resume <ID>`, **tried** |
| --- | --- |
| Missing, or the ID is unknown | Exit code 1, `Error: thread/resume: thread/resume failed: no rollout found for thread id <ID> (code -32600)` on stderr, nothing on stdout. In a terminal: `No saved session found with ID <ID>.` |
| Empty, not JSON, or without its first line | Exit code 1, `... is empty` or `... does not start with session metadata` |
| The last line is cut off | Resumed |
| Renamed, or moved to another day | As if it was missing |
| Archived with `codex archive` | Exit code 1, `session <ID> is archived. Run codex unarchive <ID> ...` |
| **The ID is not a UUID** | **A new conversation, exit code 0.** Codex takes it for a name and finds none. **source** (`exec/src/lib.rs:2496-2640`) |

- Nothing that removes old records was **found** in the source (`rollout/src`,
  `thread-store/src`), and a file with a time of almost two years ago was still there
  after another run and could be resumed. **tried**. `codex delete` removes one. An
  experimental feature, `local_thread_store_compression`, off by default, turns files
  that are older than 7 days into `.jsonl.zst`. **source**
  (`rollout/src/compression.rs:387`, `features/src/lib.rs:1757`).
- **Nook can see before the start that a record is gone:** the file at the
  `transcript_path` of the last run is there, and its first line has the type
  `session_meta` and the ID. That finds every case of the table in which the resume
  fails, also an archived one, whose file is moved to `archived_sessions/`. With the
  compression turned on, the name ends in `.zst`. A record can still be removed between
  the check and the start, but then Codex ends at once and says why. So the check is a
  help and not a need, as long as Nook makes sure that the ID is a UUID.

**Tried on Linux**, with the same results: the resume, an unknown ID, an ID that is no
UUID, another directory, `SIGKILL` while a command ran, a terminal in both directions,
and the sandbox on a resume. Not with hooks.

### 2.7 Usage limits

- **`codex exec --json` prints no limits.** `turn.completed` has only tokens:
  `{"type":"turn.completed","usage":{"input_tokens":10,"cached_input_tokens":2,"cache_write_input_tokens":0,"output_tokens":5,"reasoning_output_tokens":1}}`.
  **tried**, with limits in the headers of the fake server. The event types are
  `thread.started`, `turn.started`, `turn.completed`, `turn.failed`,
  `item.started`, `item.updated`, `item.completed`, and `error`. **source**
  (`exec/src/exec_events.rs:12-74`).
- The transcript has them, after each answer of the model. **tried**:

```json
{"type": "event_msg", "payload": {"type": "token_count",
  "info": {"total_token_usage": {...}, "last_token_usage": {...}, "model_context_window": 258400},
  "rate_limits": {"limit_id": "codex", "limit_name": null,
    "primary": {"used_percent": 42.5, "window_minutes": 300, "resets_at": 1797960000},
    "secondary": {"used_percent": 12.0, "window_minutes": 10080, "resets_at": 1798500000},
    "credits": {"has_credits": false, "unlimited": false, "balance": null},
    "individual_limit": null, "spend_control_reached": null, "plan_type": null,
    "rate_limit_reached_type": null}}}
```

  `resets_at` is in Unix seconds. Codex takes the values from the headers
  `x-codex-primary-used-percent`, `x-codex-primary-window-minutes`,
  `x-codex-primary-reset-at`, the same with `secondary`, and
  `x-codex-rate-limit-reached-type`. **source** (`codex-api/src/rate_limits.rs:57-102`).
  The real windows of OpenAI were not seen. Orca also reads `token_count` and
  skips records with another `limit_id`
  (Orca `src/shared/agent-hook-listener/providers/codex/codex-turn-transcript.ts:75-115`).
  **source**.
- At a limit, the server answers HTTP 429 with
  `{"error":{"type":"usage_limit_reached","plan_type":"plus","resets_at":1797960000,...}}`.
  Codex did not try again. `codex exec` exited with code 1 and printed:

```json
{"type":"error","message":"You’ve hit your usage limit. Upgrade to Pro (https://chatgpt.com/explore/pro), visit https://chatgpt.com/settings/usage to purchase more credits or try again at Dec 23rd, 2026 2:20 AM."}
{"type":"turn.failed","error":{"message":"You’ve hit your usage limit. ..."}}
```

  **tried**. The text depends on the plan (`protocol/src/error.rs:896-1006`).
  stdout has no code. The transcript has one:
  `{"type":"event_msg","payload":{"type":"task_complete","error":{"message":"...","codex_error_info":"usage_limit_exceeded"},...}}`,
  after a `token_count` with `"used_percent": 100.0`. **tried**.
- Any other 429 is tried again as a rate limit. `usage_not_included`,
  `insufficient_quota`, `credit_balance_exhausted`,
  `organization_usage_limit_exceeded`, and `spend_limit_reached` are other
  errors. **source** (`codex-api/src/api_bridge.rs:241-316`).
- `codex app-server` answers `account/rateLimits/read` with `rateLimits`
  (`limitId`, `primary`, `secondary`, `credits`, `planType`,
  `rateLimitReachedType`, ...; a window is `{usedPercent, windowDurationMins, resetsAt}`),
  and sends `account/rateLimits/updated`. **tried** (with
  `codex app-server generate-json-schema --out <dir>`, file
  `v2/GetAccountRateLimitsResponse.json`). It needs a login of ChatGPT, so a real
  answer was not seen. Orca calls it after `account/read`, and skips it when
  `account.type` is `apiKey`
  (Orca `src/main/codex/structured/session-lifecycle/codex-session-account-usage.ts:24-36`).
  **source**. The request has no field for a conversation, so it names none that
  it could change. Whether it costs anything is **not found**.
- Orca also asks `GET https://chatgpt.com/backend-api/wham/usage` with the token
  from `<CODEX_HOME>/auth.json`
  (Orca `src/main/rate-limits/providers/codex/codex-backend-usage-client.ts:24-43`).
  **source**. That is not an interface of Codex.

### 2.8 The sandbox

- `-s, --sandbox read-only | workspace-write | danger-full-access`. The key is
  `sandbox_mode`. `codex exec` runs read-only by default. **tried** (help),
  **docs** (https://learn.chatgpt.com/docs/non-interactive-mode).
- `--full-auto` no longer exists (`error: unexpected argument '--full-auto' found`),
  and `codex exec` has no `-a`. Approvals are set with
  `-c approval_policy="never"` or `"on-request"`. **tried**.
- By default `codex exec` refuses every approval that it would ask a person for.
  **tried**.
- `--add-dir <DIR>`, `-c sandbox_workspace_write.network_access=true`, and
  `-c 'sandbox_workspace_write.writable_roots=["/abs/dir"]'` widen it. **tried**.
- `codex sandbox [OPTIONS] -- <command>` runs one command in the same sandbox
  without a model. It has `-P, --permission-profile <name>`,
  `--allow-unix-socket <path>`, and `--log-denials`. **tried**.

What a command could do, with `codex sandbox`. **tried**:

| Check | read-only | workspace-write | workspace-write, `network_access=true` | workspace-write, `--allow-unix-socket <outside>` |
| --- | --- | --- | --- | --- |
| Write in the working directory | denied | ok | ok | ok |
| Write outside it | denied | denied | denied | denied |
| Write in `$TMPDIR` and `/tmp` | denied | ok | ok | ok |
| Write in `.git/` and `.codex/` of the working directory | denied | denied | denied | denied |
| Read outside it | ok | ok | ok | ok |
| `https://github.com` | the name is not found | the name is not found | 200 | the name is not found |
| TCP to 127.0.0.1 | refused | refused | 200 | refused |
| Connect to a Unix socket in the working directory | `EPERM` | `EPERM` | ok | `EPERM` |
| Connect to a Unix socket outside | `EPERM` | `EPERM` | ok | ok |

- A directory in `writable_roots` can be written, but its sockets still cannot be
  reached. **tried**.
- `.git/` is read-only in workspace-write. A commit in the working directory
  fails there. Whether a linked worktree, whose Git directory is outside, can
  commit was not tried.
- Codex does not run a refused command again outside the sandbox by itself. The
  model can ask for `"sandbox_permissions": "require_escalated"`, which needs an
  approval or a `PermissionRequest` hook. **source**
  (`core/src/tools/orchestrator.rs:400-430`), **tried**.
- Hosts one by one and Unix sockets in a real `codex exec`. **tried**: the
  command reached the socket and `github.com`, was refused for `example.com`, and
  could not write outside the working directory:

```
codex exec ... --enable network_proxy \
  -c 'default_permissions="nook"' \
  -c 'permissions.nook.extends=":workspace"' \
  -c 'permissions.nook.network.enabled=true' \
  -c 'permissions.nook.network.domains={"github.com"="allow"}' \
  -c 'permissions.nook.network.unix_sockets={"/abs/path/.nook"="allow"}' \
  -c 'approval_policy="never"' "<prompt>"
```

  The refused host gave `Network access to "example.com" was blocked: domain is not on the allowlist for the current sandbox mode.`
  **Without `--enable network_proxy`, the same profile gave the whole network**,
  all hosts and all sockets. **tried**. `network_proxy` is marked experimental
  (`codex features list`). With it, Codex sets about 40 variables for proxies,
  such as `HTTPS_PROXY`, `npm_config_proxy`, and `GIT_SSH_COMMAND`. **tried**.
- Paths of sockets must be absolute. **source** (`sandboxing/src/seatbelt.rs:132-150`).
- `allow_local_binding = true` in the profile allows local servers. **source**
  (`config/src/permissions_toml.rs:351-355`).
- Tools that write caches in the home directory fail. `mise` printed
  `failed to write cache file: ~/Library/Caches/mise/... Operation not permitted`
  in every command. **tried**.
- On macOS it uses `/usr/bin/sandbox-exec`, with a profile that denies by
  default. **source** (`sandboxing/src/seatbelt.rs:104-108`).

#### Linux

Not tried. **source**, **docs** (https://learn.chatgpt.com/docs/sandboxing):

- bubblewrap with seccomp (`linux-sandbox/src/linux_run_main.rs:92-97`). Install
  `bubblewrap` (`sudo apt install bubblewrap`).
- Without `bwrap` in `PATH`, Codex warns and uses a bwrap of its own, which needs
  user namespaces that anybody may create. Without them it warns that the sandbox
  "needs access to create user namespaces". WSL1 is not supported
  (`sandboxing/src/bwrap.rs:31-94`).
- When the sandbox cannot start, the command does not run. In a container with the
  defaults of Docker, `codex exec --sandbox workspace-write` gave the model
  `bwrap: No permissions to create a new namespace, ...` with exit code 1, and went on.
  **tried on Linux**, with codex-cli 0.180.0.

### 2.9 Time of a hook

- Each hook is a new process through a login shell, `$SHELL -lc`. With the
  user's bash and profile on this Mac, `bash -lc /usr/bin/true` took 335 ms
  (median of 10, at most 527 ms), and `/bin/sh -lc /usr/bin/true` 18 ms.
  **tried**, outside Codex. So the user's profile costs far more than the hook
  itself. Nook cannot choose the shell in the configuration of the hook.
- Matching hooks of one event run in parallel, and the tool waits for all of
  them. **source** (`hooks/src/engine/dispatcher.rs:169-170`).

### 2.10 The lead

**Nobody has tried a lead with the real Codex.** It was written without Codex, without a login, and without
the network. So it rests on the sections above, which name what was tried and what was read in the source.
What is marked here as **source** was read afterwards in 0.180.0 and still has to be tried.
Tests use a fake Codex that does what this document says.

What Nook gives the interactive program, besides the hooks of section 2.1:

- `--no-daemon --sandbox read-only`, `-c sandbox_workspace_write.network_access=false`,
  `-c approval_policy="never"`, `--ask-for-approval never`, and `-c features.hooks=true`. The option repeats the
  key. No profile of the person can come before either: Codex does not start with a `profile` in
  `config.toml` anymore (`core/src/config/mod.rs:3801-3808`), **source**, and Nook refuses `--profile`.
  The sandbox denies each write and the
  network, see section 2.8. The person can choose others while the program runs. That Codex then forgets it for
  the next `resume` with `--sandbox` is **tried** for the sandbox (section 2.6), and **not tried** for
  `approval_policy`.
- `-c mcp_servers.nook_<ID>={command="<nook>",args=["lead-tools"],env_vars=["<name>","<name>"],tool_timeout_sec=3600,tools={add_task={approval_mode="approve"},draft_plan={approval_mode="approve"},read_issues={approval_mode="approve"},suggest_tasks={approval_mode="approve"},read_stopped_tasks={approval_mode="approve"},take_small_step={approval_mode="approve"}}}`.
  **source**: without `tool_timeout_sec`, Codex gives up a call after 5 minutes
  (`codex-mcp/src/rmcp_client.rs:128`). `env_vars` names variables that the server gets from the environment
  of Codex (`rmcp-client/src/utils.rs:16-26`). `approval_mode = "approve"` runs the tool without a question
  (`core/src/mcp_tool_call.rs:3213`). Codex starts the server itself and not in the sandbox
  (`rmcp-client/src/stdio_server_launcher.rs:479`), so that it reaches the socket of the daemon. If a variable does not get
  there, the tool says that it is only for a lead. The ID is random, so no settings have a server of that name.
- `-c memories.use_memories=false` and `-c memories.generate_memories=false`
  (`config/src/types.rs:342-354`). **source**
- If one of these keys has another name, `-c` is an error, and Codex does not start: that is what an unknown
  key gave in section 2.1. **tried** only for a key of `hooks.state`.

The hooks. Codex sends their events in the interactive program too, because it has the same engine
(section 2.5). That is only **source**:

| Event | `timeout` | What Nook takes it for |
| --- | --- | --- |
| `SessionStart` | 10 | The program runs, and this is its ID. |
| `PreToolUse` | 10, `onFailure = "block"` | An operation in a turn. |
| `UserPromptSubmit` | 65, `additionalContextLimit = 20000` | A message of the person. Codex waits for the answer, whose `additionalContext` the agent gets, as Claude Code does. Nook takes the beginning of the message from `prompt`, as with Claude Code. **Not tried**. |
| `Stop` | 65 | The turn is over, and the copy is looked at. |
| `Interrupt` | 3 | The person has ended the turn. |

- `additionalContextLimit` is 2500 otherwise. In which unit is **not found**. The lead of a group with many
  projects is told more than 2500 characters.
- **The first two are the same as for a task,** because Codex keeps one trust for each event
  (section 2.2). With another command or time limit, a person who has a lead and tasks would have to trust them
  again each time.
- An event of an agent that Codex has started counts neither as a message nor as an end. Nook knows it by its
  `agent_id`. That each of these events has it then is **not tried**.
- Whether an event comes for a turn that fails, such as at a usage limit, is **not found**. Nook then waits
  until nothing has happened for one hour.
- Whether a message that the person sends during a turn joins this turn, and whether `UserPromptSubmit` comes
  when they send it or when the agent gets it, is **not found**.
- `_meta` of `tools/call` is not known to have an ID of the call. So the server makes one, and only a request
  that the server itself sends again is known to be the same.

What Codex cannot do, as far as this document knows:

- It has no option that names the tools of the program, as `--tools` of Claude Code does.
- It has no option for the interactive program that turns off its command rules: `--ignore-rules` is only for
  `codex exec` (`exec/src/cli.rs:97`). They are in
  `rules/` of `CODEX_HOME` and of a trusted `.codex/`. A command that such a rule allows runs outside of the
  sandbox without a question, also with `approval_policy="never"`, if each part of it is allowed by one
  (`core/src/exec_policy.rs:495-510`). **source**
- `web_search` calls no hook (section 2.3).
- It has no option for the ID of a new conversation (section 2.6). Nook knows none before `SessionStart`, and
  then has nothing to resume. `resume --last` is never used.

What else is read, and from where:

- `AGENTS.md` in `CODEX_HOME`, and in each directory from the root of the repository to the one in which Codex
  starts. A `.codex/` counts in a directory that the person trusts. **docs** for tasks, **not tried** for a
  lead. The lead of a group starts in `copies`, which is in no repository, so neither is to be read from a copy.
- The interactive program asks at its start whether to trust the directory, about new hooks (**source**, section
  2.2), for a login, and for an update. How each looks is **not tried**. Before `SessionStart`, no hook has
  come, so none of them counts as an answer of the lead.

How to try it, with Codex 0.180.0 or later, two projects `app` and `api` in the group `shop`, and an agent of
Codex as the first `[[agent]]` in `~/.nook/nook.toml`. In `app`, commit an `AGENTS.md` that says "End each answer
with APP-MEMORY", and a `.codex/config.toml` with an MCP server `mine` and a hook for `SessionStart` that runs
`touch /tmp/hook-of-app`:

1. `nook lead` in `app`. Write down each question at the start, and what `nook lead status` says meanwhile: it
   must not be `answered`. An error of Codex about its configuration means that a key above is wrong.
2. The lines before the terminal of the lead have to say that Codex did not trust all hooks, and name
   `trust.toml`. Leave without trusting them. Then trust them, once on the screen of Codex and once, with a new
   `CODEX_HOME`, by adding the lines. After both, `nook lead` must not say it again, and Codex must not ask again. If it does after the
   lines, the hash of `additionalContextLimit` or of another event is wrong.
3. Send a message, and ask for the commit of the copy. Commit something, and ask again: it has to be the new one.
4. Ask for a file in the copy, one in `/tmp`, and `curl https://example.com`. Each has to fail without a question.
   Do it again with `approval_policy = "on-request"` in `config.toml`.
   Ask for a patch: Nook has to refuse it. Then allow `touch` in a file of `~/.codex/rules` and ask for a
   `touch` in `/tmp`: that is expected to work, and is what `docs/lead.md` warns of.
5. Ask for a task. There must be no question, and the task has to be in the queue. `ps -ww -o args` for Codex
   must show the names of the variables and not the secret.
6. Send a message while the lead answers, ask for a task in it, and look at `nook lead status`. Then end an
   answer with Esc. The state has to be `waiting` after 10 seconds.
7. Ask it to use an agent of its own for something, and look whether the state is `working` until the lead itself
   has answered. See whether such an agent can go on after that, and what the state is then.
8. End the program and come back: the conversation has to go on. Do that once after `nook daemon stop`, and once
   after `kill -9` of the daemon before the first message. The second one has to begin a new conversation.
9. `/mcp` and the memories: a memory from another project must not be known, and none may be written.
10. `nook lead --group shop`: no question about `mine`, no `/tmp/hook-of-app`, no APP-MEMORY before the lead has read
    a file of `app`. Ask which commit each project has.

## 3. OpenCode 1.19.6

OpenCode has no hooks of the kind above. It has plugins, which are JavaScript or
TypeScript modules that run in its own process.

### 3.1 Giving plugins and settings to one run

| Way | What it does | Evidence |
| --- | --- | --- |
| `OPENCODE_CONFIG_CONTENT='<json>'` | Configuration as JSON, merged after the project's | tried; source `opencode/src/config/config.ts:482-490` |
| `OPENCODE_CONFIG=/path/file.json` | One more file, after the global one and before the project's | source `config.ts:415-418` |
| `OPENCODE_CONFIG_DIR=/dir` | One more directory like `.opencode`, with `plugin(s)/*.{ts,js}` | tried; source `opencode/src/config/paths.ts:23-41` |
| `OPENCODE_PERMISSION='<json>'` | Rules of permission, merged last | tried; source `config.ts:559-565` |
| `--pure` | Loads no plugin at all, Nook's included | tried |
| `--config` | Does not exist | tried (`opencode --help`) |

- A plugin in `OPENCODE_CONFIG_CONTENT`:
  `{"plugin": ["file:///abs/path/nook-plugin.js"], "permission": {...}}`. **tried**.
- Lists are added together, and the last rule that matches wins. So Nook can add
  plugins and rules, but cannot take away those of the user. **source**
  (`config.ts:366`).
- **The user's global plugins still load**, also with `OPENCODE_CONFIG_DIR`.
  Only another `XDG_CONFIG_HOME` hides them, and that also hides the user's
  providers. **tried**.
- **OpenCode writes into every directory of configuration:** a `.gitignore`, a
  `package.json`, and `node_modules/` from `npm install @opencode-ai/plugin`.
  This holds for `OPENCODE_CONFIG_DIR` and for a project's `.opencode/`. It needs
  the npm registry. **tried**, source (`config.ts:309-326`, `450-471`).
  `OPENCODE_CONFIG_CONTENT` with a plugin path avoids that directory.
- Invalid JSON in `OPENCODE_CONFIG_CONTENT` stops the run: exit code 1 and
  `Error: Config file at OPENCODE_CONFIG_CONTENT is not valid JSON(C)`. **tried**.

### 3.2 The hook before a tool

```ts
// plugin/src/index.ts:56-74, 222-335 @v1.19.6
type Plugin = (input: { client, project, directory: string, worktree: string, serverUrl: URL, $ }, options?) => Promise<Hooks>
interface Hooks {
  event?: (input: { event: Event }) => Promise<void>
  "tool.execute.before"?: (input: { tool: string; sessionID: string; callID: string }, output: { args: any }) => Promise<void>
  "tool.execute.after"?: (input: { tool: string; sessionID: string; callID: string; args: any },
                          output: { title: string; output: string; metadata: any }) => Promise<void>
  "permission.ask"?: (input: Permission, output: { status: "ask" | "deny" | "allow" }) => Promise<void>
  "shell.env"?: (input: { cwd: string; sessionID?: string; callID?: string }, output: { env: Record<string, string> }) => Promise<void>
  // and chat.*, command.execute.before, experimental.*, tool.definition
}
```

- A module exports `default { id?, server: Plugin }` or plugin functions.
  **source** (`opencode/src/plugin/index.ts:88-125`).
- `tool.execute.before` runs in the same process, before the permission check of
  the tool. **tried**.
- **To block, the hook throws.** The tool does not run. The model gets the text
  of the error as the result of the tool, and the run goes on. **tried**:

```json
{"type":"tool_use","sessionID":"ses_...","part":{"type":"tool","tool":"bash","callID":"call_0",
 "state":{"status":"error","input":{"command":"echo BLOCKME","description":"x"},
          "error":"Nook denied this operation: BLOCKME marker"}}}
```

- Changing `output.args` changes the call. **tried**.
- **`permission.ask` is never called in 1.19.6.** **source** (no caller in
  `opencode/src`), **tried**. The event `permission.asked` comes instead.

`input.tool` and `output.args` for each operation. **tried**:

| Operation | `tool` | `args` |
| --- | --- | --- |
| Command | `bash` | `{"command": "echo hi-from-bash", "description": "say hi"}` |
| New file | `write` | `{"filePath": "/abs/new.txt", "content": "x\n"}` |
| File edit | `edit` | `{"filePath": "/abs/a.txt", "oldString": "hello", "newString": "bye"}` |
| File read | `read` | `{"filePath": "/abs/a.txt"}` |
| File search | `glob`, `grep` | `{"pattern": "*.txt"}` |
| Web request | `webfetch` | `{"url": "http://127.0.0.1:18130/page", "format": "text"}` |
| Subagent | `task` | `{"description": "sub", "prompt": "...", "subagent_type": "general"}` |
| In a subagent | as above | the same, with the `sessionID` of the subagent |
| MCP tool | the key of the tool | source only (`opencode/src/session/tools.ts:398-424`) |

The fake model sent absolute paths. Whether relative paths are made absolute
before the hook was not tried. `websearch` and `apply_patch` were not offered by
the fake provider.

Not seen by `tool.execute.before`:

| Operation | Evidence |
| --- | --- |
| A command of the user, `!cmd` in the interactive program, or `POST /session/:id/shell`. Permissions are not checked either. | tried: with `"bash": "deny"` the command ran |
| Terminals in the interactive program | source (`opencode/src/plugin/pty-environment.ts:18`) |
| Formatters after an edit, LSP servers, the start of local MCP servers | source |
| Other plugins, which run with all the rights of OpenCode | source |

### 3.3 When a plugin fails

**tried**, unless marked:

| Case | What happens |
| --- | --- |
| `tool.execute.before` throws | the tool does not run (closed) |
| `tool.execute.before` never returns | **no time limit**: the run hung, and was killed after 25 s |
| `tool.execute.after` throws | the tool has already run |
| the plugin throws when it loads | written to `$XDG_DATA_HOME/opencode/log/opencode.log` only, the run goes on, exit code 0 (open) |
| the plugin file is missing | nothing is printed, the run goes on, exit code 0 (open) |
| the plugin has a syntax error | nothing is printed, the run goes on (open) |

So a guard that does not load is no guard. Nook needs a sign that its plugin is
running, such as a call from the plugin to the daemon at its start, and must not
go on without it. Nook also needs its own time limit inside the plugin.

### 3.4 Permissions

- `"permission": {"bash": {"*": "allow", "rm *": "deny"}, "edit": "allow", ...}`.
  Each value is `allow`, `ask`, or `deny`. The last rule that matches wins.
  Without a match it is `ask`. **source** (`opencode/src/permission/index.ts:28-38`).
- In `opencode run`, `ask` is refused at once
  (`! permission requested: bash (echo asked); auto-rejecting` on stderr), and
  the run stops after that step, with exit code 0. **tried**.
- `--auto` allows each request once, and `deny` still wins. `--yolo` and
  `--dangerously-skip-permissions` are hidden names for it. **tried**, source
  (`opencode/src/cli/cmd/run.ts:243-257`).

### 3.5 The session, the output, and the processes

- A plugin gets the event `session.created` with `sessionID` before the first
  request to the model. A subagent's session has `parentID`. **tried**.
- `opencode run --format json` prints one object per line, each with `type`,
  `timestamp`, and `sessionID`. The types are `step_start`, `tool_use`,
  `step_finish`, `text`, `reasoning`, and `error`. The tools of subagents are not
  printed. **tried**, source (`run.ts:668-781`).
- The exit code is 1 after a `session.error`, and 0 otherwise, also after a
  refusal. **tried**.
- `-s, --session <id>` and `-c, --continue` go on with a session. **tried**:
  - `opencode run --format json -s <ID> "<prompt>"` remembered, also after `SIGKILL`
    while a command ran.
  - The ID cannot be chosen. An unknown one gives exit code 1 and
    `Error: Session not found`.
  - **From another directory, also another worktree of the same repository, the run
    hung.** The model had answered, but nothing was printed until the run was stopped
    after 45 s.
  - The sessions are in `$XDG_DATA_HOME/opencode/opencode.db`. Nothing that removes
    old ones was **found** in the source.
- `opencode run` runs its server in its own process, with no port. There is no
  `--standalone` in 1.19.6. Only `--attach <url>` moves plugins and tools into a
  server process. **tried**, source (`run.ts:938-951`).
- **Each `bash` call runs in a new process group of its own.** Killing the
  process group of OpenCode, with `SIGTERM` or `SIGKILL`, left the commands
  running, under process 1. **tried**, source (`opencode/src/tool/shell.ts:303-309`).
  So Nook's way of stopping an agent (`docs/platform-behavior.md`, section 1)
  does not stop the tools of OpenCode.

### 3.6 The sandbox

OpenCode 1.19.6 has none. In its source, "sandbox" means extra Git worktrees of a
project. **source** (search for `sandbox`, `seatbelt`, `landlock`, `bwrap`,
`seccomp` in `opencode/src`, `core/src`, `plugin/src`, `server/src`).

### 3.7 Usage limits

- A 429 is tried again at most 5 times. The wait is `retry-after-ms`, or
  `retry-after` in seconds or as a date, with no limit below about 24.8 days.
  **source** (`opencode/src/session/retry.ts:26-83`, `193`).
- **During the wait, `opencode run --format json` prints nothing.** With
  `retry-after: 7200` it was silent after 12 s, still waiting. **tried**. A
  plugin sees the event
  `{"type":"session.status","properties":{"sessionID":"...","status":{"type":"retry","attempt":1,"message":"This request would exceed your account rate limit.","next":1797955166913}}}`,
  where `next` is in milliseconds since 1970. **tried**.
- After the last attempt, the last line is an `error` with the headers of the
  answer, and the exit code is 1. **tried**:

```json
{"type":"error","sessionID":"ses_...","error":{"name":"APIError","data":{
 "message":"Rate limit reached for requests","statusCode":429,"isRetryable":true,
 "responseHeaders":{"retry-after":"1","x-ratelimit-reset-requests":"1s", ...},
 "responseBody":"{\"error\": {\"message\": \"Rate limit reached for requests\", \"code\": \"rate_limit_exceeded\"}}"}}}
```

- OpenCode does not read the reset time of a plan from headers such as
  `anthropic-ratelimit-*`. **source**. The real answers of Anthropic and OpenAI
  at a limit were not seen.
- Orca reads limits only for OpenCode's own plan, OpenCode Go
  (Orca `src/main/rate-limits/providers/opencode-go/opencode-go-usage-api.ts:13`).
  **source**.

### 3.8 Time of a hook

The hook is a function in the same process. One call took about 2 ms from the
hook to the start of the tool, in one run. **tried**. A call to the daemon would
add its round trip.

## 4. OpenCode 2.6.7

OpenCode 2 is a new program in a new package, `@opencode/cli`. Its binary is
also named `opencode` (and `opencode2`). `opencode-ai` 1.19.6 is still the latest
release of the old one. The live docs at https://opencode.ai/docs describe 2.
This section says what differs from section 3. Paths are under `packages/` at
tag `v2.6.7`. Everything **tried** used `opencode v2.6.7` from npm, on macOS,
with the same fake model server.

### 4.1 Giving plugins and settings to one run

- `OPENCODE_CONFIG_CONTENT` and `OPENCODE_CONFIG` work as in 1.19.6. **tried**,
  source (`core/src/config.ts:336-452`).
- `OPENCODE_CONFIG_DIR` **replaces** the global directory of configuration, so
  the user's global plugins do not load. **tried**, source
  (`cli/src/server-process.ts:39`).
- `OPENCODE_PERMISSION` and `--pure` are gone. **tried** (`opencode --help`),
  source (not found).
- The keys of 2 are `permissions` (a list), `plugins`, and `providers`. The keys
  of 1, `permission`, `plugin`, and `provider`, are still read and converted.
  **tried**, source (`core/src/config/normalize.ts:181-212`).
- **A plugin entry `"-<id>"` removes that plugin, and `"-*"` removes all.** With
  `"plugins": ["-*", "opencode.*", "<Nook's plugin directory>"]`, only Nook's
  plugin loaded, the built-in tools were still there, and blocking still worked.
  **tried**, source (`core/src/plugin/supervisor.ts:24-49`).
- A local plugin must be a **directory**, with `index.js` or `index.ts`, or a
  `package.json`. A path to a file is skipped. **tried**, source
  (`plugin/src/host.ts:48-74`).
- 2.6.7 wrote nothing into the directories of configuration. **tried**.
- **With no configuration at all, OpenCode 2 can use a free hosted model of
  OpenCode Zen, with no login.** One trial reached it by mistake: a run that went
  to a background server without the fake model's configuration sent its prompt
  and the output of its commands to opencode.ai. **tried**, source
  (`core/src/plugin/provider/opencode.ts:213`). `OPENCODE_DISABLE_FREE_MODELS=1`
  turns that off.

### 4.2 The hooks

Plugins of 1 do not load in 2. They are skipped with
`Plugin must export a default definition with an id and an effect or setup function.`
in the log. **tried**. A plugin of 2:

```js
export default {
  id: "nook",
  setup: async (ctx) => {
    await ctx.tool.hook("execute.before", async (e) => { /* throw to block; set e.input to change the call */ })
    await ctx.tool.hook("execute.after", async (e) => { /* e.status, e.result */ })
    await ctx.permission.hook("evaluate", async (e) => { /* set e.effect to "allow", "ask" or "deny", and e.message */ })
    await ctx.shell.hook("create.before", async (e) => { /* e.command, e.cwd, e.env, e.timeout */ })
    await ctx.session.hook("retry", async (e) => { /* e.error, e.attempt, e.decision */ })
    await ctx.session.hook("http.response", async (e) => { /* e.response is a fetch Response */ })
    ;(async () => { for await (const ev of ctx.event.subscribe()) { /* ev.type, ev.data */ } })()
  },
}
```

**tried**, source (`plugin/src/promise/tool.ts:51-81`, `permission.ts:8-32`,
`shell.ts:3-13`, `session.ts:150-159`, `223-240`).

`execute.before` for a command. **tried**:

```json
{"tool": "shell", "codemode": false, "sessionID": "ses_d61e33558ffeatmM2rbO1Ugqlp", "agent": "build",
 "messageID": "msg_29e1cd02d001TPpA5cu4mo3u1X", "id": "call_0", "input": {"command": "echo hi-from-shell"}}
```

`permission.evaluate` for the same command. **tried**:

```json
{"sessionID": "ses_...", "agent": "build", "action": "shell", "resources": ["echo hi-from-shell"],
 "source": {"type": "tool", "messageID": "msg_...", "id": "call_0"}, "effect": "allow"}
```

| Operation | `tool` | `input` | `action` of the permission |
| --- | --- | --- | --- |
| Command | `shell` | `{"command": ..., "workdir"?, "timeout"?, "background"?}` | `shell`, resources `[command]` |
| New file | `write` | `{"path": ..., "content": ...}` | `edit` |
| File edit | `edit` | `{"path": ..., "oldString": ..., "newString": ..., "replaceAll"?}` | `edit`, with `metadata.files` |
| File read | `read` | `{"path": ..., "offset"?, "limit"?}` | `read`. Outside the project, first `external_directory`. |
| File search | `glob`, `grep` | | `glob`, `grep` |
| Web request | `webfetch` | `{"url": ..., "format": ..., "timeout"?}` | `webfetch`, resources `[url]` |
| Subagent | `subagent` | `{"agent": ..., "description": ..., "prompt": ..., "model"?, "sessionID"?}` | `subagent` |

**tried**, source (`core/src/tool/plugin/*.ts`).

- No tool but `shell` is known to run a command line of the shell. Nook does not
  take the `command` of an unknown tool for one, because it cannot tell the tools
  of MCP servers from others and could refuse something harmless.
- The field is `path`, not `filePath`, and a relative path stays relative.
  **tried**.
- A subagent runs in the background. `subagent` returns at once with
  `{sessionID, status: "running"}`. Its tools pass the same hooks with its own
  `sessionID`. **tried**.
- For a command the order was `execute.before`, `shell.create.before`,
  `permission.evaluate`, `execute.after`. **tried**. Whether the process starts
  before the permission check was not checked.
- **To block, `execute.before` throws.** The tool does not run, the model gets the
  message, the run goes on, and the exit code is 0. **tried**. A throw in any
  other hook counts as a defect (`plugin/src/promise/adapter.ts:279-305`).
- **`permission.evaluate` is called**, unlike `permission.ask` in 1.19.6. Setting
  `e.effect = "deny"` with `e.message` blocked a command that was allowed, and the
  model got the message. Setting `e.effect = "allow"` let a command run that would
  have been asked about. It is not called when a rule says `deny`. **tried**,
  source (`core/src/permission.ts:254-306`). Like `allow` in Claude Code, a plugin
  that answers `allow` gives more permissions.
- Changing `e.input` changed the call, and `e.tool = "read"` changed the tool.
  **tried**.
- Hooks run in the order of the plugins, with **no time limit**. **source**
  (`core/src/plugin/hooks.ts:94-107`).
- The user's shell commands (`POST /api/shell`, `session.shell`) get no tool hook
  and no permission check, only `shell.create.before`. **source**
  (`server/src/handlers/shell.ts:18-36`). That `shell.create.before` runs for
  `POST /api/shell` was **tried** (section 4.10), the rest was not.

### 4.3 When a plugin fails

As in 1.19.6. **tried**: a throw in `execute.before` blocks, and a hook that never
returns hangs the run. A throw in `setup`, a missing directory, a syntax error, a
plugin of 1, and a path to a file are only written to
`$XDG_DATA_HOME/opencode/log/opencode.log`. The run goes on without a guard, with
exit code 0, and nothing on stdout or stderr. **tried**, source
(`core/src/plugin/supervisor.ts:54-60`).

### 4.4 Permissions

```json
"permissions": [
  {"action": "*", "resource": "*", "effect": "allow"},
  {"action": "shell", "resource": "git push *", "effect": "deny"}
]
```

- The last rule that matches wins, and without a match it is `ask`. **docs**
  (https://opencode.ai/docs/permissions), source
  (`schema/src/permission.ts:17-67`).
- In `opencode run`, `ask` is refused at once, the model is told
  `This non-interactive run cannot ask the user for permission, so the request was rejected. Continue without this action.`,
  and **the run goes on**, unlike 1.19.6. Exit code 0. **tried**.
- `--auto` allows once, a `deny` rule still wins, and `--yolo` and
  `--dangerously-skip-permissions` are hidden names for it. **tried**, source
  (`cli/src/commands/commands.ts:50-57`).
- Events are `{id, created, type, location: {directory}, data}`, such as
  `{"type": "permission.asked", "data": {"id": "per_...", "sessionID": "ses_...", "action": "shell", "resources": ["echo asked"], "save": ["echo *"], ...}}`.
  **tried**.

### 4.5 Servers and processes

- **The interactive program uses a shared background server for the user, and
  starts it if it is not running.** **docs** (https://opencode.ai/docs/cli),
  source (`cli/src/commands/handlers/default.ts:49-66`). Not tried.
- `opencode run` uses that server when one is running, and never starts one.
  Without one, it starts a private `opencode serve --stdio --port 0` as its child.
  **tried**, source (`cli/src/services/server-connection.ts:27-66`).
- **When it uses the background server, the client's configuration is not used,
  so Nook's plugin does not run.** **tried**. So Nook must pass `--standalone`
  ("Run with a private server instead of the background service"), and #339 can
  refuse to start without it. `--server <url>` connects to a given server, and
  cannot be combined with `--standalone`.
- The background server runs as `opencode serve --service`, detached, with its
  registration in `$XDG_STATE_HOME/opencode/service.json` (mode 0600, with `pid`,
  `url`, and `password`), and its settings in `$XDG_CONFIG_HOME/opencode/service.json`.
  `opencode service start | status | stop` control it. **tried**.
- Commands run under a helper, `opencode-pty daemon`, from
  `$XDG_CACHE_HOME/opencode/bin/`, each in a process group of its own. **tried**.
- **With `--standalone`, `SIGTERM` or `SIGKILL` to the process group of the run
  stopped everything:** the server, the helper, and the commands, within 6 s.
  The private server ends when its stdin closes. With the background server, the
  commands survived a `SIGKILL` until `opencode service stop`. **tried**.

### 4.6 The session, the output, and the exit code

- `-s ses_<anything>` makes a new session with that ID if there is none. An ID
  that does not start with `ses` fails with exit code 1. **tried**. So Nook can
  choose the ID, and see "Resuming" below for what follows from it.
- The plugin loads on the first request, so it did not see the `session.created`
  of the main session, only those of subagents. **tried**.
- `run --format json` has the types `text`, `reasoning`, `tool_use`,
  `step_start`, `step_finish`, `error`, `background_wait`, and `retry`. In
  `tool_use`, `part.id` is the call and `part.partID` the part. **tried**, source
  (`cli/src/run/noninteractive.ts:435-520`).
- The exit code is 1 after an `error` line, 0 after blocks and refusals, and 143
  after `SIGTERM`. **tried**.
- `--attach`, `--port`, `--dir`, and `--pure` are gone. **tried** (help).

#### Resuming

- `opencode run --standalone --auto --format json -s <ID> -- "<prompt>"` starts a
  conversation, and the same command goes on with it. The plugin of
  `OPENCODE_CONFIG_CONTENT` was loaded and called on the resume too. **tried**,
  without the `--`, and with and without `--auto`.
- In a terminal: `opencode --standalone --session <ID> --prompt "<prompt>"`. It went on
  with a conversation from `run`, and `run` went on with one from the terminal.
  **tried**. So `--prompt` is also how the interactive program takes a first prompt.
- **When the record is gone, the resume is a new conversation, with exit code 0 and
  without a word.** This was so for an unknown ID, a deleted database, a deleted
  session, and a run that was killed 0.4 s after its start. **tried**. So Nook cannot
  find out from the end of the agent.
- **Nook can see it before the start:** `opencode session export <ID> --standalone`
  has exit code 1 and `Session not found: <ID>` if there is none, from every directory.
  If there is one, it prints all of it, so throw stdout away. It took 0.36 to 0.48 s
  in five runs. `opencode session list` shows only the sessions of the current
  project, and without `--standalone` it started the background server. **tried**.
  Between the check and the start, a session can still be deleted.
- After `SIGKILL` while a command ran, the next run still had the prompt and the call.
  **tried**.
- **The commands of a resumed session run in the directory in which it started**, also
  when `run` was started in another one. **tried**. So Nook must not resume a session
  in another worktree.
- The model can change on the way: with `ANTHROPIC_API_KEY` in the environment, the
  interactive program switched the session from the model of the configuration to one
  of Anthropic, and the next `run` tried to use that. **tried on Linux**, without a
  network. `-m` names the model for a run (**tried**, help only).
- While the first run still worked, a second one was not refused. Both went on, and no
  message was lost. **tried**, once.
- The sessions are in `$XDG_DATA_HOME/opencode/opencode.db`. Nothing that removes old
  ones was **found** in the source, and one whose times were set back by 400 days was
  still there after another run. **tried**.

**Tried on Linux**, with the same results: the resume, an unknown ID, `session export`
without a record, another directory, `SIGKILL` while a command ran, and a terminal in
both directions. Not with a plugin.

### 4.7 The sandbox

None. In the source, "sandbox" means a remote workspace, and the only real
sandbox is that of the browser in the desktop app. The docs say "`shell` runs
with the host user's filesystem, process, and network authority." **source**,
**docs** (https://opencode.ai/docs/permissions).

### 4.8 Usage limits

- A 429 is a `provider.rate-limit` and is tried again, at most 10 times. The wait
  of `retry-after` is **cut to 15 minutes**. **source**
  (`core/src/model-retry.ts:11-111`), **tried**.
- A 429 about a quota, such as `insufficient_quota`, is a `provider.quota` and is
  not tried again. A 401 is a `provider.auth`. **tried**.
- `run --format json` prints each wait. **tried**:

```json
{"type": "retry", "timestamp": 1797949610818, "sessionID": "ses_...", "messageID": "msg_...",
 "attempt": 2, "nextRetryAt": 1797950510818,
 "error": {"type": "provider.rate-limit", "message": "This request would exceed your account rate limit.",
           "status": 429, "response": {"body": "..."}, "retryAfterMs": 7200000}}
```

- The last line at the end:
  `{"type": "error", "sessionID": "ses_...", "error": {"type": "provider.rate-limit", "message": "Rate limit reached for requests", "status": 429, "response": {"body": "..."}, "retryAfterMs": 1000}}`,
  then exit code 1. The headers are not in it. **tried**.
- A plugin can read the headers with `session.hook("http.response")`. It saw
  `retry-after` and `anthropic-ratelimit-requests-reset`. With
  `session.hook("retry")` it can stop the waiting with
  `e.decision = {retry: false}`. **tried**.
- `GET /api/experimental/usage/limits` covers only OpenCode's own plans.
  **source** (`core/src/usage-limits.ts`). The windows of the plans of Anthropic
  or ChatGPT are **not found**.

### 4.9 Time of a hook

The hooks run in the server, the private one with `--standalone`. With 20
commands, a hook that does nothing, and a hook that makes one HTTP request to a
local server, gave no difference above the noise: about 20 ms per tool in each
case. **tried**, one machine, a rough figure.

### 4.10 More than one login

Found on 2026-12-28. **Nobody had real logins of OpenCode for this.** What is marked
**tried** used `opencode` 2.6.7 on macOS with an empty home, made-up keys, and a fake
model server.

- `opencode auth login [provider] [--method <id>]` adds a saved login, and the newest one
  of a provider becomes active. `auth switch <provider> <label or ID>` chooses another
  one, and `auth logout <provider> <label or ID>` removes one. **docs**
  (https://opencode.ai/docs/cli/providers), source
  (`cli/src/commands/handlers/auth/`). So there is no way to sign out of everything
  without a question.
- The choice is made for each provider and holds for the whole database: it is the column
  `active` of the table `credential`. **source** (`core/src/credential.ts`). A switch
  also changes what OpenCode uses in the terminal of the user. An option that chooses a
  login for one run was **not found**.
- The logins and the sessions are in one SQLite database,
  `$XDG_DATA_HOME/opencode/opencode.db`. "`XDG_DATA_HOME`, the release channel, and
  `OPENCODE_DB` can change it." **docs**.
- **`OPENCODE_DB=<file>` moves only the database.** The configuration, the cache, the
  state, and the log stay where they are. **tried**. Every command of the agent inherits
  the variable, as it would inherit `XDG_DATA_HOME`, which other tools read too.
- **A plugin can take it away from the commands,** with
  `ctx.shell.hook("create.before", async (e) => { ... })`. `e` has `command`, `cwd`, `timeout`,
  `shell`, and `env`, which is the whole environment of the command. After
  `delete e.env.OPENCODE_DB`, or with `undefined`, the command had no such variable. With `""`,
  it had an empty one, with which `opencode` did not start. The command stays as it is, so the
  permissions of the user match as before. **tried**, with `opencode serve` and
  `POST /api/shell`.
- With `--standalone`, the same session ID in two databases was two conversations, and a
  second run with the first database went on with its conversation. **tried**.
- A saved login comes before a key in the environment, such as `ANTHROPIC_API_KEY`.
  **docs**, source (`core/src/integration.ts`, `resolveConnections`).
- `auth login --method key` asks for the key on a terminal, and refuses `--answer key=…`.
  **tried**.
- `opencode auth login openai --method key --standalone`, with an `OPENCODE_DB`, an
  `XDG_STATE_HOME`, and an `XDG_DATA_HOME` of its own, asked for the key, said "Connected to
  OpenAI", and ended with 0. The login was in the database of `OPENCODE_DB`. No server was
  left, and no `service.json`. `opencode auth list --standalone` leaves none either.
  **tried**.
- Only ctrl+c leaves the question of `auth login`, and it ends with 130 then. Esc and an empty
  Enter leave the question open. The database is there by then, without a login. So one that
  ends with 0 has added a login. **tried**.
- Without `--standalone`, `auth list` starts `opencode serve --service`, which writes
  `$XDG_STATE_HOME/opencode/service.json`. **tried**.
- `opencode service stop` ends with 0 also without a server, and with a `service.json` whose
  server is gone. **It ends the process with the `pid` in that file, also if that is another
  program by now.** **tried**.
- `opencode --version` prints `opencode v2.6.7`. **tried**.
- OpenCode 1 has one login for each provider, in `$XDG_DATA_HOME/opencode/auth.json`.
  `OPENCODE_AUTH_CONTENT` replaces that file for one run, but then the login itself is in
  the environment. **source**.
- **A new database takes over the logins in that `auth.json`,** but only when it is made. One
  that was made with an empty `XDG_DATA_HOME` had no login later either, when the file was in
  sight again. **tried**.

What Nook does with this: an account is a database of its own, named with `OPENCODE_DB`. A
run has `--standalone`, so that no server with another database takes it. A sign-in has it
too, so that no server is left. It also gets an `XDG_DATA_HOME` of its own, which is empty, so
that the account does not get the old logins of the user, and an `XDG_STATE_HOME` of its own.
No agent starts with an account whose database is not there, because it would make one.

The commands of the agent do not get the `OPENCODE_DB` of the account, so a server in the
background that one starts has the database of the user. The plugin of Nook does this in
`shell.create.before`. If the user has set the variable, the commands get that value.

**Not tried:** that a change of `e.env` also counts for a command of the model, for which the same
hook runs (section 4.2); a server with a fixed port in the `service.json` of the user; and
everything with a real login.

## 5. How herdr and Orca do it

Both were read, not run.

**herdr 0.9.1** does not start agents. The user runs them in a pane.

- `herdr integration install <agent>` writes into the user's own files: a
  `SessionStart` hook in `~/.claude/settings.json` and `~/.codex/hooks.json`,
  `[features] hooks = true` in `~/.codex/config.toml`, and plugins in
  `~/.config/opencode`. There is no way for one run. **source**
  (herdr `src/integration/targets.rs:124-222`, `462-496`).
- The hooks only send the session ID over herdr's Unix socket, with a time limit
  of 0.5 s, and ignore the answer. herdr never blocks. **source**
  (herdr `src/integration/assets/claude/herdr-agent-state.sh:51-99`).
- It finds the state of Claude Code and Codex from the screen, with regular
  expressions (herdr `src/detect/manifests/*.toml`). Only OpenCode reports its
  state through the plugin. **source**.
- No usage limits, no sandbox, nothing about the trust of Codex hooks.
  **not found**.

**Orca 1.4.316** starts agents in terminals and as structured sessions.

- It writes the user's own files by itself: 17 events in
  `~/.claude/settings.json`, 9 in `~/.codex/hooks.json` with their trust in
  `~/.codex/config.toml`, and a plugin in `~/.config/opencode/plugins/`.
  **source** (Orca `src/main/claude/hook-service.ts:189-235`,
  `src/main/codex/hooks/reconciliation/codex-real-home-hooks-json.ts:34-92`,
  `src/main/opencode/status-hooks/hook-service.ts:119-159`). For one run it uses
  `CLAUDE_CODE_PLUGIN_DIRS`, `-c` for Codex, and `OPENCODE_CONFIG_DIR` or
  `OPENCODE_CONFIG_CONTENT`. **source**.
- Every hook posts its stdin to `http://127.0.0.1:$ORCA_AGENT_HOOK_PORT/hook/<agent>`
  with a token in a header. **source**
  (Orca `src/main/agent-hooks/installation/scripts/hook-post-command.ts:17,93-120`).
- It blocks only for Claude Code. On `PreToolUse` it waits up to 8 s and prints
  `{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"..."}}`.
  On `PermissionRequest` it holds up to 122 s and answers allow or deny. Its
  hooks for Codex and OpenCode only watch. **source**
  (Orca `src/main/claude/hooks/claude-hook-decision-script.ts:30-74`,
  `src/main/agent-hooks/server/claude-permission-hook-hold.ts:6-45`).
- For each event of Claude Code it knows the first version that has it. Orca says
  that an unknown event makes an older Claude Code refuse the whole settings
  file. **source** (Orca `src/main/claude/cli-capabilities/claude-hook-event-versions.ts:8-40`).
  2.1.355 accepted an unknown event (section 1.1).
- It computes the trust hashes of Codex like section 2.2, but prefers to ask a
  short-lived `codex app-server` with a scratch `CODEX_HOME` for them
  (`hooks/list`). **source**
  (Orca `src/main/codex/trust/identity/codex-trust-identity.ts:8-79`,
  `src/main/codex/trust/hooks/codex-hook-trust-derivation.ts:53-160`).
- It adds `--standalone` to OpenCode 2 when the background service of another
  data directory is alive in `$XDG_STATE_HOME/opencode/service.json`. **source**
  (Orca `src/main/opencode/opencode-private-server.ts:22-97`).
- Usage limits: the `rate_limits` of the status line of Claude Code, and
  `GET https://api.anthropic.com/api/oauth/usage` with the token of the user;
  `account/rateLimits/read` of Codex, `wham/usage`, and `token_count` in its
  transcripts. **source** (see sections 1.7 and 2.7).

## 6. What this means for the later issues

These follow from the results above. They are not decisions of those issues.

- **#315** (kinds of agents). Claude Code takes hooks as one `--settings`, Codex as
  `-c` with the trust in the same run, OpenCode as `OPENCODE_CONFIG_CONTENT`. All
  three fit "arguments, the environment, or files under `~/.nook/`".
- **#318** (asking the daemon, Claude Code).
  - Merge Nook's hooks into the user's own `--settings` from `args`, because a
    second `--settings` replaces the first (section 1.1).
  - Use `"onFailure": "block"` and name `nook` by its absolute path (sections 1.4
    and 1.8).
  - Answer a refusal with exit code 2 and the reason on stderr, or with
    `permissionDecision: "deny"`, never with `allow` (section 1.3).
  - Never print invalid JSON: `onFailure` does not cover it (section 1.4).
  - Settings that fail validation turn the hooks off without a word. Check the
    merged settings before the start, and use `--include-hook-events` with
    `stream-json`, or a `SessionStart` hook, to see that the hooks run (sections
    1.1 and 1.6).
  - A no-op hook costs 5 to 13 ms, and starting `nook` about 10 ms more. So the
    goal of 50 ms leaves about 30 ms for the round trip to the daemon. This is a
    sum of the measurements of section 1.8, not a measurement.
  - In a conversation, hooks run only after the user trusts the worktree
    (section 1.5).
- **#321** (the sandbox of Claude Code). Set `"allowUnsandboxedCommands": false`
  and `"failIfUnavailable": true`. Hooks reach the daemon without a setting,
  because they run outside the sandbox. A test or a package manager that needs
  localhost needs `allowLocalBinding`, and a cache in the home directory needs
  `filesystem.allowWrite` (section 1.9).
- **#331** (Codex). Pass the hooks and their trust with `-c`, and compute the hash
  (section 2.2). An untrusted hook is skipped without a word in `codex exec`, so
  the signal of #322 is needed. `onFailure = "block"` makes a timeout block
  (section 2.4). File edits come as `apply_patch` with the paths only in the
  text (section 2.3). Hosts one by one need the experimental `network_proxy`;
  without it, a profile with `network.enabled` opens everything (section 2.8).
  Hooks start through the user's login shell, which can cost hundreds of
  milliseconds (section 2.9). Close stdin of `codex exec` (section 2.1).
  #331 passes the hooks but not their trust: that question is for the user, so
  Nook only computes the hash and says where to put it.
- **#338** (the usage of Codex). `codex exec --json` has no limits. The
  transcript at `transcript_path` has `token_count` with `rate_limits`, and
  `codex app-server` has `account/rateLimits/read` (section 2.7).
  #338 asks `codex app-server` for the numbers. It sends `initialize`, then
  `initialized` and the request, closes stdin after the answer, and gives Codex 10
  seconds to end by itself, because nobody knows what it still writes. It reads the
  transcript only after a run that failed: the last turn must end with
  `usage_limit_exceeded`, and the `token_count` before it says which window has 100%.
  Without a login, only programs that answer as section 2.7 says were asked.
- **#339** (OpenCode). Decide between 1.19.6 and 2.6.7 first: their plugins do
  not load in each other (section 4.2). In both, a plugin that does not load fails
  open, and a hook that hangs needs Nook's own time limit (sections 3.3 and 4.3).
  In 1.19.6, killing the process group leaves the commands running (section 3.5).
  In 2.6.7, `--standalone` is needed, or the plugin does not run, and with it a
  kill stops everything (section 4.5). Set `OPENCODE_DISABLE_FREE_MODELS=1` so that
  a missing provider does not fall back to a hosted model (section 4.1). There is
  no sandbox.
  #339 supports 2.6.7 and not 1.19.6. It was built on section 4, and read nothing
  of a later version.
- **#300** (usage limits of Claude Code). With the text output of the template,
  the output has only the text. The transcript has the limit in a form for
  programs with every output format (section 1.7), and every hook gets its path as
  `transcript_path`. So Nook reads the end of the transcript after Claude Code has
  failed. The last message must be the error with
  `"apiError": "usage_limit_reached"`, `"status": "rejected"`, and `resetsAt`.
  `"error": "rate_limit"` alone is no proof, because it can also mean a short wait.

- **#484** (resuming, Claude Code). It can always be resumed while its record is
  there.
  - Start with `--session-id <uuid>`, resume with `--resume <ID>`, and give everything
    else again, above all `--settings` with the hooks and the sandbox (section 1.6).
  - Tell before the start **and** at the end that the record is gone. Read the file at
    `transcript_path` just before the agent starts: it needs a line of the type `user`
    or `assistant`. If the agent still ends with exit code 1 and no `SessionStart`
    arrived, the record is gone as well, or another start error is on stderr. One of
    the two alone misses a case: the check misses a record that is removed right after
    it, and the end of the agent does not show a record without messages.
  - It cannot be resumed when the last run was stopped in its first moments, when 30
    days have passed since its last message, and with `--no-session-persistence` in the
    `args`. A user can have `--session-id`, `--resume`, or `--continue` in the `args`
    too, which then collides with that of Nook.
  - A retry needs a new ID. Resume only after the last run has ended.
  - A resume is not cheaper by itself. After more than an hour it reads the whole
    conversation again at the full price, and a new conversation needed far fewer
    tokens for a small correction. Its worth is what the agent remembers.
- **#486** (resuming, Codex and OpenCode 2).
  - Codex can be resumed. Take the ID from `session_id` of the hook if the hooks are
    trusted, and otherwise from `thread.started`, which needs `--json` in the `args`. The
    template of Nook does not have it. Without both, the ID is not known, and only a
    retry is left. Put `resume <ID>` after the options and in front of the `--`. Accept
    only a UUID as ID.
  - OpenCode 2.6.7 can be resumed with `-s`, with an ID that Nook chooses. Nook can
    rely on it only with `session export <ID> --standalone` before each resume, because a
    missing record is not reported.

## 7. Not tried and not found

- Linux, for every agent, except for resuming (sections 1.6, 2.6, and 4.6) and one
  case of the sandbox of Codex (section 2.8). What is said about the rest comes from
  the docs and the source.
- Resuming, for every agent: after a real usage limit, after the conversation was
  compacted, and with a version older than the one that wrote the record.
- Resuming Claude Code: a terminal with the login of a plan, only with the fake server;
  another account of a plan; on Linux, everything that needs a login, the damaged
  records, two runs at once, and the tokens.
- Resuming Codex and OpenCode: a real model and a real login, so also their tokens; the
  hooks of Codex and the plugin of OpenCode on Linux; damaged records and two runs at
  once on Linux; OpenCode 1.19.6 in a terminal and on Linux.
- Claude Code: a stream at a real usage limit; `PermissionRequest`,
  `StopFailure`, and MCP tools in hooks; `updatedInput` and `defer`; the time of
  a round trip to the daemon from inside of it. Section 1.8 has the time outside.
- Claude Code and other repositories: what the end of section 1.12 names.
- Claude Code as the lead of a project: Linux; Edit, Write, and NotebookEdit by themselves;
  other notifications than for a permission; the hook `StopFailure`; a hook that
  fails, and its exit code 2; whether a memory is written; the line about a task in
  backticks; and a message of another session. See section 1.13.
- Claude Code as the lead of a group: Linux, `.claude/settings.local.json`, and whether a `CLAUDE.md` of one
  project can come into the conversation by itself. See the end of section 1.13.
- Codex as the lead of a project or of a group: everything. Section 2.10 says what was not even looked up, and
  how to try it.
- Codex and other repositories: only that a command in the sandbox reads and cannot
  write outside of the working directory (section 2.8), not a patch there that the hook
  refuses.
- Codex: what an answer to `Stop` does, so Nook does not send Codex back before it ends;
  hooks in the interactive program, in subagents, and for MCP tools, a real
  login and real limits, `account/rateLimits/read` with a login, what it costs, and
  which files `codex app-server` leaves behind, whether hooks
  from `-c` reach a shared background server, and a commit in a linked worktree in the
  sandbox.
- OpenCode: real answers of Anthropic and OpenAI at a limit, MCP tools, an answer
  to `permission.asked` from a plugin or the server, the interactive program of
  2.6.7 (but see section 4.6 for resuming), the shell commands of the user in 2.6.7, and
  several logins: what the end of section 4.10 names.
