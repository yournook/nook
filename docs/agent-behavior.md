# How the agents behave for nook

nook will ask its daemon before each operation of an agent, turn on an agent's
own sandbox, and read its usage limits. All of this depends on how Claude Code,
Codex, and OpenCode behave. This document records what was found for #309, so
that #315, #318, #321, #331, #338, #339, and #300 can be built on it without the
network.

It was written on 2026-12-22, on macOS 26.7.4 (Darwin 25.6.0, Apple M2 Pro).
The parts about resuming a conversation were added on 2026-12-25 for #481, so
that #484 and #486 can be built on them. Only those parts were also tried on
Linux, in a container. Each fact has one of these labels:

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
| Claude Agent SDK | 0.3.355, for Claude Code 2.1.355 | `npm pack @anthropic-ai/claude-agent-sdk`. Its `sdk.d.ts` has the types of the stream that `--output-format stream-json` writes. Cited as `sdk.d.ts:<line>`. |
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
only the model was fake. To try usage limits, that server answered with HTTP 429.

### Versions for resuming (#481)

| | Version | How it was tried |
| --- | --- | --- |
| Claude Code | 2.1.358 | On macOS with the existing login, and also with a separate `CLAUDE_CONFIG_DIR`, an invented API key, and the fake server. On Linux only with the fake server. |
| Codex | codex-cli 0.180.0 | The binary from npm with an empty `CODEX_HOME` and the fake server. Source at tag `rust-v0.180.0`, commit `cc8ab2ea5654c15673ca3095fee461c88429a0c3`. No account. |
| OpenCode 1 | opencode-ai 1.19.6 | The binary from npm with an empty home and the fake server. macOS only. No account. |
| OpenCode 2 | @opencode/cli 2.6.7 | The same, on macOS and Linux. |

- The fake server answered each prompt with the marked words that it found
  anywhere in the request, such as `word-quince`. So an answer shows whether the
  agent sent the earlier conversation again.
- On macOS, the programs with the fake server got a proxy that refuses and logs
  everything. They asked it for `github.com`, `api.github.com`, `chatgpt.com`,
  `registry.npmjs.org`, `raw.githubusercontent.com`, and `downloads.claude.ai`, and
  reached none of them. A request that ignores the proxy would not be in that log.
- Linux was a Docker container with Debian 13 on aarch64 and `--network none`, so
  no request could leave it. It ran with `--security-opt seccomp=unconfined`,
  because Docker's default does not let bubblewrap start. No login was copied
  into it.

### Versions for telling an agent something (#690)

On 2027-01-02, on Linux (x86-64), with the binaries from npm: Claude Code 2.1.358,
codex-cli 0.180.0, and @opencode/cli 2.6.7. Each ran with an empty home, without an
account, with an invented key, and with a local fake model server that wrote down every
request. So these parts show what the program sends to its model, and not what a real
model does with it.

Each was also run by nook itself, with a `timeout` of 24 s: the fake model asked for one
command after the other until a request had the sentence of nook in it. Each run ended by
itself, the gate ran, and the last request had the sentence once.

## Can an operation be blocked before it happens?

| | Claude Code | Codex | OpenCode |
| --- | --- | --- | --- |
| Blocked before it happens | Yes, with `PreToolUse` | Yes, with `PreToolUse` | Yes, with the plugin hook `tool.execute.before` (1.19.6) or `execute.before` (2.6.7) |
| Given to one run only | `--settings` | `-c` with the hooks and their trust | `OPENCODE_CONFIG_CONTENT`. In 1.19.6 the user's own plugins still load. 2.6.7 can drop them, and needs `--standalone`. |
| If the hook fails | The operation goes on, unless `"onFailure": "block"`. Invalid JSON goes on even then. | The operation goes on, unless `onFailure = "block"` | Closed if the hook throws. A plugin that fails to load is skipped silently. A hook that hangs also hangs the run. |
| Not seen by the hook | Not found among the tools that were tried. The user's own `!` commands were not tried. | `web_search`, `write_stdin` to a running command | The user's shell commands, terminals, formatters, LSP servers, other plugins |
| A sandbox of its own | Yes, for Bash and what it starts | Yes, for commands | No |

In every case, the checks after the agent exits still decide the result. A hook
sees only what the agent reports to it. A command can start other programs, but
a hook sees only the command line.

## Can an agent be told something while it works?

nook uses this to say that the time of a run is nearly over. It names the time of day at
which the run ends. Only Claude Code also hears how many minutes are left, because the
others can read it much later. It also asks for a line in the last message that says that
everything is done, which nook looks for in what the agent printed, and for Codex with
`--json` in the last `agent_message`.

| | Claude Code 2.1.358 | Codex 0.180.0 | OpenCode 2.6.7 | OpenCode 1.19.6 |
| --- | --- | --- | --- | --- |
| Can be told | Yes | Yes | Yes | Not looked at. nook does not support it. |
| With | `additionalContext` of `PostToolUse` and `PostToolUseFailure` | `additionalContext` of `PreToolUse` | A text that a plugin adds to the result in `execute.after` | |
| When the model reads it | After the result of the operation | With the result of the operation | In the result of the operation | |
| Blocks or allows something | No | No | No | |
| Sections | 1.3 | 2.4 | 4.2 | |

None of them can be told anything while a command runs, or while the model thinks. An
agent that starts one long command before its time is nearly over hears nothing until
that command ends.

## Can a conversation be resumed?

| | Claude Code 2.1.358 | Codex 0.180.0 | OpenCode 2.6.7 | OpenCode 1.19.6 |
| --- | --- | --- | --- | --- |
| Can nook resume it | Yes | Yes | Yes, if it checks the record first | From the same directory only |
| The ID | nook chooses it: `--session-id <uuid>` | Codex chooses it: `thread.started` of `--json`, or `session_id` of a hook | nook chooses it: `-s ses_<anything>` | OpenCode chooses it: `sessionID` of `--format json` |
| Resume | `--resume <ID>` | `codex exec <options> resume <ID> -- "<prompt>"` | `run --standalone -s <ID>` | `run -s <ID>` |
| Started without a terminal and continued in one, and the other way round | Yes, both | Yes, both | Yes, both | Not tried |
| Killed while a command ran | Remembers | Remembers | Remembers | Remembers |
| The record | One file, removed 30 days after its last change | One file, never removed as far as was found | In a database, never removed as far as was found | In a database, never removed as far as was found |
| The record is gone | Ends at once, exit code 1 | Ends at once, exit code 1 | **Silently starts a new conversation, exit code 0** | Ends at once, exit code 1 |
| nook can see that before the start | Yes, from the file | Yes, from the file | Yes, with `session export <ID>` | Not tried |
| Resumed from another directory | Works, in the new directory | Works, in the old directory | Works, in the old directory | Hangs |

Sections 1.6, 2.6, 3.5, and 4.6 have the details, including what you have to give
each agent again. No agent keeps the hooks of nook from the earlier run.

## 1. Claude Code

### 1.1 Giving hooks and settings to one run

- `--settings <file-or-json>` adds settings for this run. The docs say they apply
  above the user, project, and local files and below managed settings. **docs**
  (https://code.claude.com/docs/en/settings).
- Hooks from `--settings` ran with `--print --restricted`, even with
  `--setting-sources ''`, and in an interactive session. **tried**.
- **With two `--settings` flags, only the last one counts.** A hook in the first
  file did not run, and the hook in the second did. **tried**:
  `claude --print --restricted --settings a.json --settings b.json -- "Run the Bash command: echo two"`.
  So nook cannot add a second `--settings` next to one that the user put in
  `args`. It has to read the user's file or JSON, add its hooks, and pass the
  result as one.
- `--settings` with a path that does not exist stops Claude Code at once:
  `Error: Settings file not found: /no/such/settings.json`, exit code 1. **tried**.
- `--plugin-dir <path>` and the environment variable `CLAUDE_CODE_PLUGIN_DIRS`
  load a plugin for one run, and a plugin can bring hooks. Orca uses the
  variable (Orca `src/shared/shell/launch/agents/claude-shell-function.ts:29-47`).
  **source**. Not tried as a way for nook.
- `--safe-mode` and `--bare` turn off hooks from settings files. **docs** (the
  help of `claude`). `nook` already uses `--safe-mode` to ask for the usage.

#### Settings that fail validation

The help says: "Settings files that fail validation are silently ignored in this
mode". The whole file is ignored, including its hooks. Each case had a hook on
`PreToolUse` that exits with code 2, which blocks. **tried**, with
`claude --print --restricted --tools Read,Bash --permission-mode acceptEdits --allowedTools 'Bash(touch *)' --settings <file> -- "Run exactly this Bash command once: touch ran.txt ..."`:

| What was in the file besides the hook | The command |
| --- | --- |
| nothing else | blocked |
| a key that does not exist, `"noSuchSetting": 1` | blocked |
| an event that does not exist, `"NoSuchEvent": [...]` | blocked |
| `"permissions": {"defaultMode": "nonsense"}` | **ran**: the file was ignored, hooks included |
| text that is not JSON | **ran** |
| `"sandbox": {"enabled": "yes"}` | Claude Code did not start: `Error: sandbox required but unavailable: the settings passed with --settings or the SDK's settings option configure the sandbox but failed validation, so none of them apply (sandbox.enabled: Expected boolean, but received string).` |

So one wrong value silently turns all hooks off. nook must check the settings it
writes, and must not rely on a hook having run. #322 reports when it did not.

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
It used the subagent `web-fetch` instead, and the `WebFetch` call came from inside
that subagent, with its `agent_id`. The tool list in the `system/init` event of
the stream was `["Task","Bash","Edit","Glob","Grep","Read","WebSearch","Write"]`.
**tried**. The tool for subagents is `Task` in that list and `Agent` in hooks.

`Bash` is not the only tool that runs a shell command line. The `command` of
`Monitor` runs like one of `Bash`, inside the sandbox if there is one.
**tried**, with 2.1.356. So if nook does not know a tool and its input has a text
`command`, nook treats the call as a command, unless the tool belongs to an MCP
server.

A skill typed as a prompt, such as `/hello`, does not pass through `PreToolUse`.
It arrives as `UserPromptExpansion`. **tried**:

```json
{"hook_event_name": "UserPromptExpansion", "expansion_type": "slash_command",
 "command_name": "hello", "command_args": "", "command_source": "projectSettings", "prompt": "/hello"}
```

Other events. **tried**, in one `--print` run, in this order: `SessionStart`,
`UserPromptSubmit`, then for each tool `PreToolUse`, `PostToolUse`, and
`PostToolBatch`, then `SubagentStart` and `SubagentStop` around a subagent,
`MessageDisplay`, `Stop`, and `SessionEnd`.

- `PostToolUse` adds `tool_response` and `duration_ms`. For a `Bash` with
  `run_in_background`, it arrives while the command is still running.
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

- `matcher`: `"*"`, `""`, or no matcher at all matches everything. A matcher of
  only letters, digits, `_`, `-`, spaces, `,` and `|` gives names. Anything else
  is an unanchored regular expression. **docs** (hooks).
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
  allows, even with `--restricted`.** **tried**, with `python3 make.py` and
  `--allowedTools 'Bash(echo *)'`. So `nook hook` must never answer `allow`. To
  let an operation go ahead, it prints nothing and exits with code 0. Claude
  Code's own permissions then still decide.
- A blocked call is in `permission_denials` of the result of `--output-format json`:
  `[{"tool_name": "Bash", "tool_use_id": "toolu_...", "tool_input": {"command": "touch ran.txt", ...}}]`.
  The exit code of Claude Code stays 0. **tried**.
- The agent goes on after a refusal and may try something else. **tried**.
- The docs name more answers: `updatedInput` replaces the whole input,
  `additionalContext` adds text for the model, and `"defer"` ends the turn in
  `--print`. Among several hooks, `deny` wins over `defer`, `ask`, and `allow`.
  **docs** (hooks). Only `additionalContext` was tried, see below.
- `permissionDecision: "allow"` is not the only way to grant permissions. A
  `PermissionRequest` hook can answer `{"decision": {"behavior": "allow"}}`.
  Orca does that (Orca `src/main/agent-hooks/server/claude-permission-hook-hold.ts:10,37-45`).
  **source**. nook must not register for `PermissionRequest` with an answer.

**Telling the agent something without a decision.** Two hooks exited with code 0 and
printed `{"hookSpecificOutput":{"hookEventName":"<event>","additionalContext":"<text>"}}`.
**tried on Linux**, as "Versions for telling an agent something" says, with
`claude --print --settings <file>` and commands that succeeded and failed:

| The event | What the model got right after the result of the command |
| --- | --- |
| `PostToolUse` | A message of the role `system`: `PostToolUse:Bash hook additional context: <text>` |
| `PostToolUseFailure` | The same, with `PostToolUseFailure:Bash` |

- The commands ran, and the run went on to its usual end.
- `PreToolUse` takes `additionalContext` too, and the model also reads it only next to
  the result. **docs** (https://code.claude.com/docs/en/hooks). Not tried. nook does not
  use it: a hook after the operation is not late, and cannot block anything.
- The text may have at most 10,000 characters. It should state facts: one that reads like
  an order from outside can look like an attack to the model. **docs** (the same page).
- A hook that runs for a subagent gets an `agent_id`. **docs** (the same page). Whether
  its `additionalContext` reaches the subagent or the agent that started it is not said
  there. nook tells only the agent itself.

`--permission-mode acceptEdits` lets `touch`, `mkdir`, and similar commands in the
working directory run even when `--allowedTools` does not name them. **tried**:
`touch ran.txt` ran with only `Bash(echo *)` allowed. This matters when you test
blocking: you need a command that the mode does not allow by itself.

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
one that prints invalid JSON. Whenever `nook hook` is not sure, it must answer
with exit code 2 and a reason on stderr. It must never print half a JSON object.

### 1.5 Interactive sessions

- Hooks from `--settings` run in an interactive session just as in `--print`.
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
  a conversation in a new worktree of nook asks every time. `--print` skips the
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
  **tried**. nook can see from these whether its hook ran.
- `--no-session-persistence` keeps the transcript out of `~/.claude/projects`,
  but the subagents of the run still left their `.meta.json` files there.
  **tried**.

#### Resuming

With Claude Code 2.1.358. "Tried" means macOS here. What was also tried on Linux
is listed at the end.

- `--resume <ID>` continues the conversation, under the same ID and in the same
  file. `SessionStart` has `"source": "resume"`. **tried**, with the login:

```
claude --print ... --session-id <ID> -- "Remember the word quince. ..."
claude --print ... --resume <ID> -- "Which word? ..."        # quince
```

- What nook adds today can stay in front of the user's `args`, with `--resume <ID>`
  in the place where a first run has `--session-id <ID>`. **tried**:
  `claude --settings <file> --resume <ID> --print --restricted --tools Read,Bash --permission-mode acceptEdits --allowedTools 'Bash(echo *)' -- "<prompt>"`.
- **Every option has to be given again.** Without `--settings`, a resumed session
  had no sandbox: a script that could not write in `/private/tmp` in the first run
  wrote there. With `--settings`, the hooks ran and the sandbox refused as before.
  The permission mode went back to `default`. The model stayed that of the
  conversation, until `--model` named another. **tried**. The docs list
  `--settings`, `--tools`, `--allowedTools`, `--mcp-config`, `--add-dir`, and more.
  **docs** (https://code.claude.com/docs/en/sessions).
- A conversation from `--print` went on in a terminal (`claude --resume <ID> -- "<prompt>"`)
  and one from a terminal went on with `--print`. **tried**, with the fake server.
  In a terminal, the question about trust from section 1.5 comes first, even for a
  resume. **tried**.
- `--resume` needs a prompt with `--print`. Without one: exit code 1 and
  `No deferred tool marker found in the resumed session. ... Provide a prompt to continue the conversation.`
  **tried**.
- `--session-id` with an ID that already has a record: exit code 1 and
  `Session ID <ID> is already in use.` So a retry needs a new ID. **tried**.
- `--fork-session` copies the conversation into a new one and leaves the old record
  as it is. `--session-id` can be used together with `--resume` only if
  `--fork-session` is given too, and it then names the copy. **tried**.

After an interruption. **tried**, with the fake server:

- After `SIGKILL` while a command ran, the model got the old prompt and, as the
  result of the command, `[Tool call interrupted: the session ended before this call's result was recorded, so its outcome is unknown. ...]`.
  After `SIGTERM` (exit code 143) it got `This command was cut off: it was killed while Claude Code was shutting down ...`.
- When a run was killed 0.15 s and 0.3 s after the start, there was no record, and
  `--resume` ended as for an unknown ID. After 0.6 s there was one. So a run that
  was stopped at its very start cannot be resumed, even though nook knows its ID.
- While the first run was still working, a second `--resume` of the same ID was not
  refused. Afterwards the messages of the second run were missing from the
  conversation. nook must not resume a run that has not ended.

#### The record

- It is `<config>/projects/<directory>/<ID>.jsonl`, where `<config>` is `~/.claude`
  or `CLAUDE_CONFIG_DIR`, and `<directory>` is the working directory with a `-` in
  place of each character that is not a letter or a digit. A hook gets the path as
  `transcript_path`. Large tool results are in a directory `<ID>/` next to it.
  **tried**.
- **It is removed 30 days after its last change.** The modification time of the file
  counts, so a resume starts the 30 days again. Files that were 31 and 40 days old
  were gone, and one that was 29 days old stayed. The setting is
  `cleanupPeriodDays`, at least 1. **tried**, **docs**
  (https://code.claude.com/docs/en/settings-reference#cleanupperioddays).
- About 5 s after the start of a session, Claude Code removes the old records of
  **all** projects. Sessions that ended earlier removed nothing. **tried**, with
  `--debug-file`.
- With `--restricted`, as in the template of nook, a run removes nothing:
  `Skipping retention cleanup: userSettings source is disabled (--setting-sources) and no enabled source provides cleanupPeriodDays.`
  But the user's own sessions do, even in other projects. **tried**.
- With `cleanupPeriodDays` in `--settings`, a restricted run did remove records,
  based on that number. So nook must never add this key: it affects the records of
  all projects. **tried**.
- A 40-day-old record that was resumed stayed, because the resume changed the file
  before the removal. The one next to it was gone. **tried**.
- There is no record after `--no-session-persistence` (**tried**), or with
  `CLAUDE_CODE_SKIP_PROMPT_HISTORY` in the environment (**docs**). `claude purge`
  removes those of a project (**docs**).

What a resume does when something is wrong. **tried**:

| The record | Result |
| --- | --- |
| Missing | Exit code 1 after 0.7 s, `No conversation found with session ID: <ID>` on stderr. With `stream-json`, also a `result` with `"subtype": "error_during_execution"` and `"num_turns": 0`. No request to the model, and **no hook runs**, not even `SessionStart`. |
| Empty, not JSON, or not readable | The same |
| The last line is cut off | Resumed |
| The first half is missing | Silently resumed with what is left |
| No line of the type `user` or `assistant` | **Exit code 0, and the model remembers nothing** |
| In the directory of another project | Resumed. The ID is looked for in the current project first, then in all others (**docs**). |
| In two other projects | As if it were missing |
| The directory in which the conversation started is gone | Resumed |
| Resumed from another worktree or another directory | Resumed. The commands run in the new directory, and the old file is continued. |
| Started with the login of a plan, resumed with an API key | Resumed. The docs know a refusal, `This session was started with <sign-in>, ...`, and `--allow-account-switch` against it. It did not appear here. |

So **nook can see before the start that a record is gone.** It has the path from
the hook of the last run. A record is there if that file can be read and has a line
of the type `user` or `assistant`. This check catches every case in the table in
which nothing is remembered. What it misses or gets wrong:

- A record that is removed between the check and the start. So check when the agent
  starts and not when the task is queued, and still expect exit code 1 without a
  `SessionStart`.
- A record without its first half.
- A file that was moved to another project. Claude Code would find it by its ID,
  but nook would say that it is gone.

Waiting for the agent to end is not enough either, because that does not reveal a
record without messages.

Older versions looked for an ID only in the current project and its worktrees
(before 2.1.223, **docs**, https://code.claude.com/docs/en/cli-reference).

**Tried on Linux**, with the same results: `--session-id` and `--resume`, the hooks,
an ID without a record, another directory, `SIGKILL` while a command ran, a terminal
in both directions, the sandbox on a resume (`Read-only file system`), and the
removal after 30 days with and without `--restricted`.

#### The tokens of a resumed conversation

The first request of a resumed conversation contains the whole conversation again.
**tried**, with the login, on copies of the transcripts of three finished tasks of
nook (`claude-opus-5-6`, 2.1.356). Each got the same small correction in the state
in which the task had ended: simplify the one doc comment of the change that is
hardest to understand. The new conversations got the text of the task and the
correction, as in a retry.

| | #470, OpenCode | #472, Ruby | #473, usage of Codex |
| --- | --- | --- | --- |
| Tokens at the end of the task | 122,211 | 237,290 | 343,952 |
| **Resumed: tokens of the first request** | **123,666** | **230,995** | **335,943** |
| New: tokens of the first request | 9,097 | 9,285 | 9,019 |
| New: tokens in the conversation at the edit, two runs | 27,361 and 28,451 | 18,501 and 18,371 | 25,108 and 45,946 |
| New, told to read every changed file in full: at the edit | 100,299 (11 files) | 90,817 (10 files) | 338,937 (33 files) |
| Cost of the resumed run | $1.05 | $1.84 | $2.71 |
| Cost of the new runs | $0.21 and $0.23 | $0.15 and $0.14 | $0.21 and $0.42 |
| Cost of the new run that read everything | $0.84 | $0.79 | $2.92 |

```
claude --print --restricted --strict-mcp-config --tools Read,Glob,Grep,Edit,Write,Bash \
  --permission-mode acceptEdits --output-format stream-json --verbose \
  --resume <copy of the transcript>.jsonl --fork-session -- "<correction>"
```

- Tokens are the sum of `input_tokens`, `cache_creation_input_tokens`, and
  `cache_read_input_tokens` of a request. The cost is what Claude Code computes, not
  what a plan counts. All runs made one edit and ended without an error. The resumed
  side ran once for each task, because its first request does not vary by chance.
- **For a small correction, a new conversation needed between a thirteenth and a
  quarter of the tokens of the resumed one.** It finds the place with a few
  searches. Only one that reads the whole change again comes close to the resumed
  one, or exceeds it. The numbers do not show whether a new conversation decides
  differently, because it does not know why the change is as it is.
- The resumed conversations were hours old, so all but 8,624 tokens were written to
  the cache again. A second resume right after that read 126,905, 231,721, and
  336,696 tokens from the cache, wrote 229 to 351, and cost $0.03 to $0.07. The
  cache was the kind that lasts one hour. So a resume soon after an interruption is
  cheap, but one after a long wait for a limit of the plan is not.
- `total_cost_usd` of a resumed run includes the cost of the conversation before it.
- `--strict-mcp-config` leaves out the user's MCP servers. Without it, and with two
  connectors of claude.ai, a tiny prompt began with 95,454 tokens. How much of that
  came from the connectors was not measured.

### 1.7 Usage limits

`--output-format stream-json --verbose` reports limits in a form that programs can
read. `--output-format text`, which the template of `nook init` uses, does not.

- A `rate_limit_event` arrived after the first answer of the model. **tried**:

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
  on this Mac, from a real limit on 2026-11-02, has this assistant message.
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
- A stream that reaches a limit was not seen, because a limit cannot be reached on
  purpose. So the order of these events at a limit is **not found**.
- With `--print`, the process can stay alive after the agent has stopped at a limit,
  as long as a command that the agent started in the background is running. On
  2026-12-26, a run of nook went on like this for ten minutes, until a person ended
  it. This is what that person saw, and it was not reproduced in a trial. So nook
  reads the end of the transcript while the agent runs, and stops an agent whose
  record ends at the same limit twice, 10 seconds apart.
- A hook `StopFailure` with the matcher `rate_limit` fires when a turn ends at a
  limit. **docs** (hooks). Not tried, so nook does not rely on it.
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
  took 16.0 ms and `exit 0` took 9.2 ms, each through `sh -c`. So nearly all of the
  time goes into starting the processes. The Mac was busy, with a load average of
  77, and the numbers were measured outside Claude Code. **tried**:
  `cargo test --release -p nook-cli --test all time_of_a_hook -- --ignored --nocapture`.

### 1.9 The sandbox

Settings: `"sandbox": {"enabled": true, "failIfUnavailable": true, "allowUnsandboxedCommands": false}`.
A script, `probe.sh`, ran once through Bash. The working directory was a linked
worktree of a repository, as in nook. **tried**, with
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
  that the sandbox did not allow, and `SANDBOX_RUNTIME` was not set in the hook. So
  `nook hook` reaches the socket of the daemon without any setting.
- Hooks in the settings of the repository, `.claude/settings.json`, run outside the
  sandbox too. Commands in the sandbox cannot write these files. With Claude Code
  2.1.356 on macOS.
- A directory in `allowUnixSockets` opens all sockets below it. For a socket in
  `/tmp`, one path is enough, with or without `/private` in front, to connect
  either way.
  `$TMPDIR` is not open for sockets by itself: `DRb.start_service('drbunix:')` of
  Ruby failed there until `/tmp/claude-<uid>` was in the list. With Claude Code
  2.1.356 on macOS.
- A violation is added to the output of the command:
  `<sandbox_violations> deny network-outbound github.com:443 (user denied) </sandbox_violations>`.
- `"sandbox.enabled"` does not allow a command that `--allowedTools` does not
  allow. `./probe.sh` with only `Bash(echo *)` allowed was refused
  (`This command requires approval`), with and without
  `"autoAllowBashIfSandboxed": false`. **tried**, with `--restricted`.

**`allowUnsandboxedCommands` must be `false`.** With the default, the agent was
asked to run the command again outside the sandbox if it failed. The agent did so
without asking anybody, and reached GitHub:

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
**tried**. Claude Code itself rewrites `~/.claude.json` on every start, even
without hooks, and adds transcripts under `~/.claude/projects`. Those are not
changes that nook makes.

### 1.11 More than one login

With Claude Code 2.1.358, on macOS. **tried**.

- `CLAUDE_CONFIG_DIR=<dir>` has a login of its own. It is the keychain entry
  `Claude Code-credentials-<hash>`, where `<hash>` is the first 8 hex digits of the
  SHA-256 of the path in the variable. So a directory that moves loses its login.
- Without the variable, the entry is `Claude Code-credentials`. So setting the variable
  to `~/.claude` is not the same as leaving it out.
- A conversation cannot go on with another login. `--resume` ends with exit code 1 and
  `Failed to resume session: This session was started with another account ...`.
  The flag `--allow-account-switch` permits it, but sends the history of one account
  with the other account. nook must not use it.

### 1.12 The lead of a project

A lead is `claude` with the `interactive_args` of the person, in their clone, plus the following:

- `--append-system-prompt <a few lines on the commands of nook>`.
- `--session-id <ID>` for a new conversation, or `--resume <ID>`, as in section 1.6.
- `--settings <file>` with the settings that the person gave in `--settings`, and rules in
  `permissions.ask` such as `Bash(*nook* task approve *)`. `ASKS_BEFORE` in `crates/nook-core/src/run/lead.rs`
  has all of them.

**docs** (code.claude.com/docs/en/permissions and /permission-modes, read on 2026-12-30):

- Rules are evaluated in the order deny, ask, allow, over all settings files and the command line: "a
  matching ask rule prompts even when a more specific allow rule also matches the same call". A
  `PreToolUse` hook that allows a call does not get around such a rule, and neither does the sandbox, which
  allows its commands by itself. The lists of `--settings` are added to those of the other settings.
- `*` in a rule stands for any text, including spaces. A rule applies to each command in a compound command
  and in a substitution, and also after variables and wrappers such as `timeout` and `nohup`.
- It does not apply to a command that `bash -c '...'`, a script, or another program runs. Such a rule
  "isn't a security boundary".
- `auto`: such a rule falls back to a question. `bypassPermissions`: "Explicit ask rules ... still
  prompt". `dontAsk`: "denies calls matching your explicit `ask` rules". So nook takes every mode but
  `dontAsk` as one that asks. With `--print` nobody can answer.
- A mod that the person has installed can answer a question in their place.

**Not tried:** all of this with the real program and a login. It was also not found since which version
`bypassPermissions` asks. nook reads the mode only from `--permission-mode` and `--settings`. If the person
has `dontAsk` in a settings file, or chooses it while the program runs, Claude Code itself denies the
command.

How to try it: run `nook lead` in a project with a task that needs review, with `Bash(nook *)` in
`permissions.allow` of the person. Ask the lead to approve the task. Claude Code has to ask. Then try the same
with `--permission-mode bypassPermissions` in `interactive_args`, and with `dontAsk`, where the daemon has to
refuse a `nook task approve` in a script.

### 1.13 The lead of a group

A lead of a group is the same `claude`, in a directory of its own, without `--append-system-prompt`, and with
`--add-dir <clone>...` in front.

**tried** with 2.1.358 on 2027-01-01, with `-p`, a separate `CLAUDE_CONFIG_DIR`, an invented API key, and a
server on this Mac that kept each request:

- Loaded from a directory given with `--add-dir`: skills, commands, and subagents.
- Not loaded: `CLAUDE.md`, `CLAUDE.local.md`, `.claude/rules`, hooks, and `.mcp.json`. With
  `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD=1`, `CLAUDE.md`, `CLAUDE.local.md`, and the rules are.
- `--add-dir` takes every value up to the next option, and can be given again.
- **A conversation that goes on keeps its first system prompt.** `--resume <ID> --append-system-prompt <new>`
  sent the text of the first start. With `--system-prompt-snapshot off`, it sent the new one.
- A `CLAUDE.md` or `AGENTS.md` in the directory of the start that has changed is sent again in a
  conversation that goes on, after the old one.
- In a terminal, `claude` asks whether the directory of the start is trusted, and then the same for each
  added directory that is not. The screen says that the answer for an added one "holds this session".
  If all are trusted in `.claude.json`, it asks nothing.

**docs** (code.claude.com/docs/en/permissions and /memory, read on 2027-01-01):

- Of the `settings.json` of an added directory, only `enabledPlugins` and `extraKnownMarketplaces` count.
- `AGENTS.md` is read since 2.1.277, and only if there is no `CLAUDE.md` in the directory or above it. So nook
  writes both.

**Codex, docs** (learn.chatgpt.com, read on 2027-01-01): `--add-dir` gives "additional directories write access
alongside the main workspace", once for each. Outside of a Git repository, only the `AGENTS.md` in the current
directory is read. **not found:** whether the one of an added directory is.

**OpenCode, docs** (opencode.ai/docs, read on 2027-01-01): `external_directory` is allowed by default, and
`AGENTS.md` comes before `CLAUDE.md` in the same directory.

**Not tried:** a conversation with a login. How to try it: put two projects into a group and run `nook lead
--group <name>`. Ask something about both, and then for a task in one of them. Ask it to approve that task:
Claude Code has to ask, also after `cd <clone> &&`.

### 1.14 The tokens of a run

Found on 2027-01-02 for #607, with Claude Code 2.1.358 on Linux x86-64, in a network namespace
without a way out, with an invented API key and a fake server that gave each answer its own
numbers. "Tried" in this section means that.

- Each answer is in the transcript as a line of the type `assistant` with a `timestamp`, and
  `message.usage` has `input_tokens`, `cache_creation_input_tokens`, `cache_read_input_tokens`,
  `output_tokens`, and `output_tokens_details.thinking_tokens`. The three numbers of the input do
  not overlap. The thinking is a part of the output. **tried**.
- **One answer is several lines**, one for each block of its content, with the same `message.id`
  and the same `usage`. So the lines must not be added up. **tried**.
- Without `output_tokens_details` in the answer of the server, the transcript says
  `"thinking_tokens": 0`. **tried**.
- **A subagent has a file of its own**, `<ID>/subagents/agent-<agent ID>.jsonl` next to the
  transcript `<ID>.jsonl`, with the same kind of lines. Its answers are not in the transcript of
  the agent. **tried**.
- The requests that compact a conversation are in neither. Only the sums below have them. **tried**.
- **When Claude Code ends, it adds a line `cost-state` to the transcript**, without a `timestamp`.
  It has `totalCostUSD`, `hasUnknownModelCost`, and `modelUsage`, which has for each model
  `inputTokens`, `cacheCreationInputTokens`, `cacheReadInputTokens`, `outputTokens`, and
  `thinkingTokens`. With subagents and compactions in them, the sums were exactly what the server
  had given. **tried**.
- **These sums are those of the conversation, not of the run.** After a resume, the next
  `cost-state` also had everything of the one before. The difference of the two was what the server
  gave to the second run. **tried**. So is `total_cost_usd` of the `result`, which is the same
  number as `totalCostUSD` and needs `--output-format json` or `stream-json`.
- The `assistant` lines of `stream-json` have only the `output_tokens` with which the answer began,
  such as 1, so nook does not count with them. **tried**.
- **After a SIGTERM** (exit code 143) the line `cost-state` is there, without the answer that was cut
  off. **After a SIGKILL** there is none. The one of the next run then has what the one before had,
  and its own run, but not the killed one. So the difference stays right for that run. **tried**.
- Claude Code also writes `assistant` lines itself, such as for an error. Their `model` is
  `<synthetic>`, their `id` is a UUID, and all of their numbers are 0. **tried**.
- **Each attempt to get an answer has a line `api-request`** with an `id` and a `timestamp`, also in
  the files of subagents. The `assistant` lines of its answer name it as `requestRef`. An attempt
  that failed or broke off and was tried again keeps its line, and no answer names it. The sums have
  only an estimate of what it put out, or nothing of it. The requests that compact a conversation
  have no such line. So one that broke off and was tried again leaves no trace, and its output is
  only estimated in the sums. **tried**.
- **An answer that was cut off can have a line too**, after a SIGINT, or after `esc` in a
  conversation, which then ends with exit code 0 at `/exit`. Its `message.stop_reason` is null, and
  its `usage` is that of its beginning. In whole answers, no line has null there. **tried**.

So nook takes the last `cost-state` of the run without the last one before it. The numbers are exact
if Claude Code ended by itself, no answer came after that line, each `api-request` of the run has a
whole answer, and nook could read everything. Otherwise nook adds up the answers
in the transcript and in those of the subagents, each `message.id` once and only those of this run,
takes the larger one of the two sums, and says "at least". The cost is `totalCostUSD`, which Claude Code computes from the prices of the
API, also for a login with a plan. 0 for the thinking is "unknown".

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
- Hooks given with `-c` belong to the session flags layer. Their source path is
  the fixed text `/<session-flags>/config.toml`. **source**
  (`hooks/src/engine/discovery.rs:513`, `1164`).
- Hooks come from every layer: `/etc/codex/`, `$CODEX_HOME/config.toml` and
  `hooks.json`, a trusted project `.codex/`, and `-c`. nook's hooks are added to
  the user's and do not replace them. **source** (`discovery.rs:156-250`).
- An organization can set `allow_managed_hooks_only`. Then hooks from `-c` are
  dropped. **source** (`discovery.rs:142-151`).
- `CODEX_HOME=<dir>` moves the whole home, including the login. A new one has no
  login. **tried**.
- `codex exec` waits for stdin when it is not a terminal:
  `Reading additional input from stdin. Close stdin to start the turn.` nook must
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
statusMessage = "Asking nook"
async = false               # an async hook cannot block
onFailure = "block"         # "continue" is the default
```

### 2.2 The trust of hooks

- A hook that is not managed runs only if it is trusted. Its trust is a hash
  saved in `[hooks.state."<key>"] trusted_hash = "sha256:..."`. **source**
  (`discovery.rs:998-1005`, `1127-1144`).
- **In `codex exec`, a hook that is not trusted is silently skipped.** There was no
  warning and no output, and the commands ran unchecked. **tried**.
- In the interactive program, new or changed hooks open a screen at the start
  that asks the user to trust them. **source**
  (`tui/src/startup_hooks_review.rs:71-83`). Not tried.
- `hooks.state` may come from the user's `config.toml` or from `-c`, and `-c`
  wins. So nook can pass the trust of its own hooks for one run, as in section
  2.1. **tried**: all seven hooks ran, with no file written and no flag that
  skips trust. Whether `-c` replaces everything that the file has there or only
  the matching keys is **not found**.
- `enabled = false` in such an entry turns off a hook that is trusted
  (`hooks/src/engine/discovery.rs:1146-1148`). **source**
- The key is `<source path>:<event>:<index of the group>:<index of the hook>`,
  such as `/<session-flags>/config.toml:pre_tool_use:0:0`. Events:
  `pre_tool_use`, `permission_request`, `post_tool_use`, `pre_compact`,
  `post_compact`, `pre_model_request`, `post_model_request`, `session_start`,
  `session_end`, `user_prompt_submit`, `subagent_start`, `subagent_stop`, `stop`,
  `interrupt`. **source** (`hooks/src/lib.rs:105-136`).
- The hash is `"sha256:" + hex(sha256(json))` of the hook in a normalized form, with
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
| Web request | no tool of its own: `curl` in a command, so `Bash` | | tried |
| Subagent | `spawn_agent`. The matcher `Agent` also selects it. | | source (`core/src/tools/hook_names.rs:41-51`) |
| MCP tool | `mcp__<server>__<tool>` | the arguments | source (`core/src/tools/handlers/mcp.rs:162-177`) |

- A patch that the model runs through the shell comes twice: first as `Bash`
  with the whole command, then as `apply_patch` with `parent_tool_use_id` set to
  the call of the shell, plus `workspace_cwd` and `tool_target_is_remote`.
  **tried**.
- No tool other than `Bash` is known to report a shell command line. nook recognizes
  a command of a new tool in the same way as for Claude Code (section 1.2).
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
- `PermissionRequest` arrives when Codex would ask a person, such as for
  `"sandbox_permissions": "require_escalated"`. The answer
  `{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}`
  let the command run outside the sandbox. **tried**. nook must not answer it with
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

**Telling the agent something without a decision.** With exit code 0 and
`{"hookSpecificOutput":{"hookEventName":"PreToolUse","additionalContext":"<text>"}}`, and
without `permissionDecision`, the command runs, also with `onFailure = "block"`. The
model gets the text as a message of the role `developer`, just before the output of the
command. **tried on Linux**, with `codex exec --json`, as "Versions for telling an agent
something" says. **source** (`hooks/src/engine/output_parser.rs:122-180`,
`core/src/hook_runtime.rs:964-980`). `PostToolUse` was not tried: nook has no hook there,
and the user would have to trust another one (section 2.2).

- Unknown fields in the answer are refused (`additionalProperties: false`).
  **source** (schema).
- In `codex exec --json` a blocked call is an `item.completed` of type
  `tool_call`, and stderr has `ERROR codex_core::tools::router: error=Command blocked by PreToolUse hook: <reason>`.
  The exit code stays 0. **tried**.
- The default time limit is 600 s. `SessionEnd` and `Interrupt` get 1 to 3 s.
  **source** (`discovery.rs:1073-1097`).
- `onFailure = "block"` is refused for `SessionEnd`, `PreModelRequest`,
  `PostModelRequest`, and async hooks. **source** (`discovery.rs:699-715`).

So, unlike what #331 assumed, nook does not have to answer "no" before a time
limit runs out. With `onFailure = "block"`, a timeout blocks.

### 2.5 Interactive sessions

- The program and `codex exec` build the same hook engine. **source**
  (`core/src/session/session.rs:1909`). The difference is the question about
  trust at the start. Not tried with hooks. The program itself runs without a login if
  `config.toml` names a model provider of its own. **tried**, with codex-cli 0.180.0.
- By default, the interactive program talks to a shared app server in the
  background. With `--no-daemon`, it runs without one. Whether hooks from `-c` reach a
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

- `codex exec resume <ID> "<prompt>"` continues the same thread, and
  `SessionStart` has `"source": "resume"`. The options of `exec` go before
  `resume`. **tried**.
- The transcript is `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-<local time>-<thread id>.jsonl`.
  **tried**.

#### Resuming

With codex-cli 0.180.0. "Tried" means macOS here.

- **The ID cannot be chosen.** `codex exec --help` has no option for it. nook reads
  it from `thread.started`, which needs `--json`, or as `session_id` from the hook
  `SessionStart`, which needs the trust of the user (section 2.2). **tried**.
- `thread.started` comes before the record is written. When Codex was killed right
  after it, the ID had no record. **tried**.
- The arguments. `resume <ID>` comes after all options and before the prompt.
  **tried**:

```
codex exec --json -c <hooks> -c <trust> --sandbox workspace-write resume <ID> -- "<prompt>"
codex --no-daemon --sandbox workspace-write resume <ID> -- "<prompt>"     # in a terminal
```

  `--sandbox` after `resume` is an error of `codex exec` (exit code 2).
- **The hooks have to be given again.** Without the `-c`, the resumed run ran its
  commands and no hook was called. With the hooks, `SessionStart` had
  `"source": "resume"`, and `PreToolUse` ran. **tried**.
- **The sandbox, the model, and the directory are saved with the conversation.**
  Without `--sandbox`, a resume used the sandbox of the last run, even when that was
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
| Renamed, or moved to another day | As if it were missing |
| Archived with `codex archive` | Exit code 1, `session <ID> is archived. Run codex unarchive <ID> ...` |
| **The ID is not a UUID** | **A new conversation, exit code 0.** Codex treats it as a name and finds no match. **source** (`exec/src/lib.rs:2496-2640`) |

- Nothing that removes old records was **found** in the source (`rollout/src`,
  `thread-store/src`), and a file with a time of almost two years ago was still there
  after another run and could be resumed. **tried**. `codex delete` removes one. An
  experimental feature, `local_thread_store_compression`, which is off by default,
  turns files that are older than 7 days into `.jsonl.zst`. **source**
  (`rollout/src/compression.rs:387`, `features/src/lib.rs:1757`).
- **nook can see before the start that a record is gone:** the file at the
  `transcript_path` of the last run is there, and its first line has the type
  `session_meta` and the ID. This check catches every case in the table in which the
  resume fails, including an archived record, whose file is moved to
  `archived_sessions/`. With compression turned on, the name ends in `.zst`. A record
  can still be removed between the check and the start, but then Codex ends at once and
  says why. So the check is helpful but not necessary, as long as nook makes sure that
  the ID is a UUID.

**Tried on Linux**, with the same results: the resume, an unknown ID, an ID that is not a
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
  **source**. The request has no field for a conversation, so it cannot name one
  that it would change. Whether it costs anything is **not found**.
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
- By default, `codex exec` refuses every approval that it would ask a person for.
  **tried**.
- `--add-dir <DIR>`, `-c sandbox_workspace_write.network_access=true`, and
  `-c 'sandbox_workspace_write.writable_roots=["/abs/dir"]'` widen the sandbox. **tried**.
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
| `https://github.com` | name not found | name not found | 200 | name not found |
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
- Individual hosts and Unix sockets can be allowed in a real `codex exec`. **tried**:
  the command reached the socket and `github.com`, was refused for `example.com`, and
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
  **Without `--enable network_proxy`, the same profile opened the whole network**,
  with all hosts and all sockets. **tried**. `network_proxy` is marked experimental
  (`codex features list`). With it, Codex sets about 40 variables for proxies,
  such as `HTTPS_PROXY`, `npm_config_proxy`, and `GIT_SSH_COMMAND`. **tried**.
- Paths of sockets must be absolute. **source** (`sandboxing/src/seatbelt.rs:132-150`).
- `allow_local_binding = true` in the profile allows local servers. **source**
  (`config/src/permissions_toml.rs:351-355`).
- Tools that write caches in the home directory fail. `mise` printed
  `failed to write cache file: ~/Library/Caches/mise/... Operation not permitted`
  in every command. **tried**.
- On macOS, Codex uses `/usr/bin/sandbox-exec`, with a profile that denies by
  default. **source** (`sandboxing/src/seatbelt.rs:104-108`).

#### Linux

Not tried. **source**, **docs** (https://learn.chatgpt.com/docs/sandboxing):

- The sandbox is bubblewrap with seccomp (`linux-sandbox/src/linux_run_main.rs:92-97`).
  Install `bubblewrap` (`sudo apt install bubblewrap`).
- Without `bwrap` in `PATH`, Codex warns and uses its own bwrap, which needs user
  namespaces that anybody may create. Without them, it warns that the sandbox
  "needs access to create user namespaces". WSL1 is not supported
  (`sandboxing/src/bwrap.rs:31-94`).
- When the sandbox cannot start, the command does not run. In a container with
  Docker's defaults, `codex exec --sandbox workspace-write` gave the model
  `bwrap: No permissions to create a new namespace, ...` with exit code 1, and went on.
  **tried on Linux**, with codex-cli 0.180.0.

### 2.9 Time of a hook

- Each hook is a new process through a login shell, `$SHELL -lc`. With the
  user's bash and profile on this Mac, `bash -lc /usr/bin/true` took 335 ms
  (median of 10, at most 527 ms), and `/bin/sh -lc /usr/bin/true` 18 ms.
  **tried**, outside Codex. So the user's profile costs far more than the hook
  itself. nook cannot choose the shell in the configuration of the hook.
- Matching hooks of one event run in parallel, and the tool waits for all of
  them. **source** (`hooks/src/engine/dispatcher.rs:169-170`).

### 2.10 The lead

A lead with Codex is `codex` with the `interactive_args` of the person and nothing else. **docs**
(learn.chatgpt.com/docs/agent-configuration/rules, read on 2026-12-30): a `prefix_rule` with the decision
`prompt` always asks before a command. But rules are only read from `~/.codex/rules` and from
`.codex/rules` of a trusted repository, and no option sets a rule for a single session. nook writes to
neither, so when such a lead sends a decision that belongs to the person, the daemon refuses it.

The same holds for OpenCode. **docs** (opencode.ai/docs/permissions, read on 2026-12-30): `permission.bash`
can have `ask` for a pattern, but the last rule that matches wins, and "Allow always" saves a rule that
comes after it.

### 2.11 The tokens of a run

Found on 2027-01-02 for #607, with codex-cli 0.180.0 on Linux x86-64, without a network and with a
fake server, as in section 1.14. The source is that of tag `rust-v0.180.0`.

- The transcript has a line of the type `token_usage_record` for each answer of the model, with a
  `timestamp`. Its `payload` has `thread_id`, `session_id`, `response_id`, `model`, and `usage` with
  `input_tokens`, `cached_input_tokens`, `cache_write_input_tokens`, `output_tokens`, and
  `reasoning_output_tokens`. **tried**, source (`protocol/src/protocol.rs`).
- **`input_tokens` includes what was read from the cache and what was written to it**, and
  `output_tokens` includes the reasoning. **source** (`codex-api/src/sse/responses.rs`).
- There is no such line for an answer for which the server gave no usage. **source**
  (`core/src/session/mod.rs`, `record_response_token_usage`). If the server gives the usage but not
  the details, Codex writes 0 for them. **source**.
- **`turn.completed` of `codex exec --json` is not about the run after a resume.** The second run
  of a thread printed the sum of both. **tried**. The line `token_count` in the transcript has such a
  sum too. So nook counts the `token_usage_record` of the run.
- Codex tells no cost. **source**.
- **A subagent has a transcript of its own**, in the directory of the day on which it began. The
  `session_id` in its first line, `session_meta`, is that of the agent, and so is the one in its
  `token_usage_record`. A subagent that was forked from the conversation did not get the
  `token_usage_record` of the agent. **tried**.
- `turn.completed` leaves out what subagents used. **tried**.
- **The review of an operation by a model (`guardian`) is an `event_msg` in the transcript of the
  agent.** Its `payload` has the `type` `raw_response_completed`, the `response_id`, `guardian`, and
  `token_usage` with the same numbers as `usage`. Codex writes such an event only for a review.
  **source** (`core/src/session/mod.rs`, `forward_guardian_usage`, and `rollout/src/policy.rs`), not
  tried.
- **A stream that broke off and was tried again is not in the transcript as such.** Codex prints it
  (`Reconnecting... 1/2`, or with `--json` an `error`), but not the first attempt over a WebSocket,
  and it prints the same if it could not even connect. **tried**, source (`rollout/src/policy.rs`).
- But each request whose answer began ends with an `event_msg` whose `payload` has the `type`
  `token_count`, also if the answer broke off or told no usage. So **a `token_count` without a
  `token_usage_record` since the one before is an answer that is missing**. **tried** over HTTP: with
  streams that broke off at different places, without `usage`, and after the last attempt. A request
  that the server refused, such as with the status 500, leaves nothing. Over a WebSocket, the
  `token_count` can come from what the server says about the limits of the plan, so nobody knows
  whether one is there if the connection breaks before that.
- If Codex itself writes the summary of a conversation, it writes a `token_count` before the
  `token_usage_record` of that request, one after it, then the line `compacted`, and one more
  `token_count`. **tried**. If the server writes the summary, `compacted` follows the
  `token_usage_record`. **source** (`core/src/compact_remote_v2.rs`), not tried.
- **After a SIGTERM or a SIGINT, Codex ends by itself with exit code 1.** The transcript then has an
  `event_msg` with the `type` `turn_aborted`. **tried**.

So nook adds up the `token_usage_record` and the reviews of this run in all transcripts below
`sessions` that belong to the conversation, each `response_id` once. The numbers are exact if Codex
ended by itself and was not stopped, no answer is missing, and nook could read everything. nook
reads the transcript of the conversation first and the others after it, and one of those that it
cannot read makes the numbers "at least". What
was read from the cache and what was written to it is taken off the input. 0 for one of these two or
for the reasoning is "unknown". Without one of the first two, the input can have it, which the JSON says
with `input_has_cache`. The total is known all the same.

## 3. OpenCode 1.19.6

OpenCode has no hooks of the kind above. It has plugins, which are JavaScript or
TypeScript modules that run in its own process.

### 3.1 Giving plugins and settings to one run

| Way | What it does | Evidence |
| --- | --- | --- |
| `OPENCODE_CONFIG_CONTENT='<json>'` | Configuration as JSON, merged after the project's | tried; source `opencode/src/config/config.ts:482-490` |
| `OPENCODE_CONFIG=/path/file.json` | An additional file, after the global one and before the project's | source `config.ts:415-418` |
| `OPENCODE_CONFIG_DIR=/dir` | An additional directory like `.opencode`, with `plugin(s)/*.{ts,js}` | tried; source `opencode/src/config/paths.ts:23-41` |
| `OPENCODE_PERMISSION='<json>'` | Permission rules, merged last | tried; source `config.ts:559-565` |
| `--pure` | Loads no plugins at all, not even nook's | tried |
| `--config` | Does not exist | tried (`opencode --help`) |

- A plugin in `OPENCODE_CONFIG_CONTENT`:
  `{"plugin": ["file:///abs/path/nook-plugin.js"], "permission": {...}}`. **tried**.
- Lists are added together, and the last rule that matches wins. So nook can add
  plugins and rules, but cannot remove the user's. **source** (`config.ts:366`).
- **The user's global plugins still load**, even with `OPENCODE_CONFIG_DIR`.
  Only another `XDG_CONFIG_HOME` hides them, and that also hides the user's
  providers. **tried**.
- **OpenCode writes into every configuration directory:** a `.gitignore`, a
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
- **To block, the hook throws.** The tool does not run. The model gets the error
  text as the result of the tool, and the run goes on. **tried**:

```json
{"type":"tool_use","sessionID":"ses_...","part":{"type":"tool","tool":"bash","callID":"call_0",
 "state":{"status":"error","input":{"command":"echo BLOCKME","description":"x"},
          "error":"nook denied this operation: BLOCKME marker"}}}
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

So a guard that fails to load does not protect anything. nook needs a sign that its
plugin is running, such as a call from the plugin to the daemon when it starts, and
must not go on without that sign. nook also needs its own time limit inside the
plugin.

### 3.4 Permissions

- `"permission": {"bash": {"*": "allow", "rm *": "deny"}, "edit": "allow", ...}`.
  Each value is `allow`, `ask`, or `deny`. The last rule that matches wins.
  Without a match it is `ask`. **source** (`opencode/src/permission/index.ts:28-38`).
- In `opencode run`, `ask` is refused at once
  (`! permission requested: bash (echo asked); auto-rejecting` on stderr), and
  the run stops after that step, with exit code 0. **tried**.
- `--auto` allows each request once, and `deny` still wins. `--yolo` and
  `--dangerously-skip-permissions` are hidden aliases for it. **tried**, source
  (`opencode/src/cli/cmd/run.ts:243-257`).

### 3.5 The session, the output, and the processes

- A plugin gets the event `session.created` with `sessionID` before the first
  request to the model. A subagent's session has `parentID`. **tried**.
- `opencode run --format json` prints one object per line, each with `type`,
  `timestamp`, and `sessionID`. The types are `step_start`, `tool_use`,
  `step_finish`, `text`, `reasoning`, and `error`. The tools of subagents are not
  printed. **tried**, source (`run.ts:668-781`).
- The exit code is 1 after a `session.error`, and 0 otherwise, even after a
  refusal. **tried**.
- `-s, --session <id>` and `-c, --continue` continue a session. **tried**:
  - `opencode run --format json -s <ID> "<prompt>"` remembered, even after `SIGKILL`
    while a command ran.
  - The ID cannot be chosen. An unknown one gives exit code 1 and
    `Error: Session not found`.
  - **From another directory, even another worktree of the same repository, the run
    hung.** The model had answered, but nothing was printed until the run was stopped
    after 45 s.
  - The sessions are in `$XDG_DATA_HOME/opencode/opencode.db`. Nothing that removes
    old ones was **found** in the source.
- `opencode run` runs its server in its own process, with no port. There is no
  `--standalone` in 1.19.6. Only `--attach <url>` moves plugins and tools into a
  server process. **tried**, source (`run.ts:938-951`).
- **Each `bash` call runs in its own new process group.** Killing the process
  group of OpenCode, with `SIGTERM` or `SIGKILL`, left the commands running, under
  process 1. **tried**, source (`opencode/src/tool/shell.ts:303-309`).
  So nook's way of stopping an agent (`docs/platform-behavior.md`, section 1)
  does not stop the tools of OpenCode.

### 3.6 The sandbox

OpenCode 1.19.6 has none. In its source, "sandbox" means additional Git worktrees of
a project. **source** (search for `sandbox`, `seatbelt`, `landlock`, `bwrap`,
`seccomp` in `opencode/src`, `core/src`, `plugin/src`, `server/src`).

### 3.7 Usage limits

- A 429 is tried again at most 5 times. The wait is `retry-after-ms`, or
  `retry-after` in seconds or as a date, and is not capped below about 24.8 days.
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

The hook is a function in the same process. In one run, a call took about 2 ms from
the hook to the start of the tool. **tried**. A call to the daemon would add its
round trip.

## 4. OpenCode 2.6.7

OpenCode 2 is a new program in a new package, `@opencode/cli`. Its binary is
also named `opencode` (and `opencode2`). `opencode-ai` 1.19.6 is still the latest
release of the old one. The live docs at https://opencode.ai/docs describe version 2.
This section covers what differs from section 3. Paths are under `packages/` at
tag `v2.6.7`. Everything **tried** used `opencode v2.6.7` from npm, on macOS,
with the same fake model server.

### 4.1 Giving plugins and settings to one run

- `OPENCODE_CONFIG_CONTENT` and `OPENCODE_CONFIG` work as in 1.19.6. **tried**,
  source (`core/src/config.ts:336-452`).
- `OPENCODE_CONFIG_DIR` **replaces** the global configuration directory, so the
  user's global plugins do not load. **tried**, source
  (`cli/src/server-process.ts:39`).
- `OPENCODE_PERMISSION` and `--pure` are gone. **tried** (`opencode --help`),
  source (not found).
- The keys of version 2 are `permissions` (a list), `plugins`, and `providers`. The
  keys of version 1, `permission`, `plugin`, and `provider`, are still read and
  converted.
  **tried**, source (`core/src/config/normalize.ts:181-212`).
- **A plugin entry `"-<id>"` removes that plugin, and `"-*"` removes all.** With
  `"plugins": ["-*", "opencode.*", "<nook's plugin directory>"]`, only nook's
  plugin loaded, the built-in tools were still there, and blocking still worked.
  **tried**, source (`core/src/plugin/supervisor.ts:24-49`).
- A local plugin must be a **directory**, with `index.js` or `index.ts`, or a
  `package.json`. A path to a file is skipped. **tried**, source
  (`plugin/src/host.ts:48-74`).
- 2.6.7 wrote nothing into the configuration directories. **tried**.
- **With no configuration at all, OpenCode 2 can use a free hosted model of
  OpenCode Zen, with no login.** One trial reached it by mistake: a run that went
  to a background server without the fake model's configuration sent its prompt
  and the output of its commands to opencode.ai. **tried**, source
  (`core/src/plugin/provider/opencode.ts:213`). `OPENCODE_DISABLE_FREE_MODELS=1`
  turns that off.

### 4.2 The hooks

Plugins for version 1 do not load in version 2. They are skipped with
`Plugin must export a default definition with an id and an effect or setup function.`
in the log. **tried**. A plugin for version 2:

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

- No tool other than `shell` is known to run a shell command line. nook does not
  treat the `command` of an unknown tool as one, because it cannot tell the tools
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
  model got the message. Setting `e.effect = "allow"` let a command run that
  OpenCode would otherwise have asked about. The hook is not called when a rule says
  `deny`. **tried**, source (`core/src/permission.ts:254-306`). As with `allow` in
  Claude Code, a plugin that answers `allow` gives the agent more permissions.
- **`execute.after` can tell the agent something.** A text that the plugin adds to
  `e.result.content`, such as `{"type": "text", "text": "..."}`, is a part of the result
  that the model gets. A command that exits with an error has the `status` `completed`
  too. **tried on Linux**, as "Versions for telling an agent something" says, source
  (`core/src/tool.ts:288-303`, `plugin/src/promise/adapter.ts:293-305`). If the operation
  as a whole failed, there is an `error` in place of the `result`. **source**. Not tried.
  The plugin of nook then keeps the text for the next operation. If there is none, the
  agent never gets it, although nook has recorded that it was told.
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
plugin for version 1, and a path to a file are only reported in
`$XDG_DATA_HOME/opencode/log/opencode.log`. The run goes on without a guard, with
exit code 0, and with nothing on stdout or stderr. **tried**, source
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
  `--dangerously-skip-permissions` are hidden aliases for it. **tried**, source
  (`cli/src/commands/commands.ts:50-57`).
- Events are `{id, created, type, location: {directory}, data}`, such as
  `{"type": "permission.asked", "data": {"id": "per_...", "sessionID": "ses_...", "action": "shell", "resources": ["echo asked"], "save": ["echo *"], ...}}`.
  **tried**.

### 4.5 Servers and processes

- **The interactive program uses one shared background server per user, and starts it
  if it is not running.** **docs** (https://opencode.ai/docs/cli),
  source (`cli/src/commands/handlers/default.ts:49-66`). Not tried.
- `opencode run` uses that server when one is running, and never starts one.
  Without one, it starts a private `opencode serve --stdio --port 0` as its child.
  **tried**, source (`cli/src/services/server-connection.ts:27-66`).
- **When it uses the background server, the client's configuration is not used,
  so nook's plugin does not run.** **tried**. So nook must pass `--standalone`
  ("Run with a private server instead of the background service"), and #339 can
  refuse to start without it. `--server <url>` connects to a given server and
  cannot be combined with `--standalone`.
- The background server runs as `opencode serve --service`, detached, with its
  registration in `$XDG_STATE_HOME/opencode/service.json` (mode 0600, with `pid`,
  `url`, and `password`), and its settings in `$XDG_CONFIG_HOME/opencode/service.json`.
  `opencode service start | status | stop` control it. **tried**.
- Commands run under a helper, `opencode-pty daemon`, from
  `$XDG_CACHE_HOME/opencode/bin/`, each in its own process group. **tried**.
- **With `--standalone`, `SIGTERM` or `SIGKILL` to the process group of the run
  stopped everything:** the server, the helper, and the commands, within 6 s.
  The private server ends when its stdin closes. With the background server, the
  commands survived a `SIGKILL` until `opencode service stop`. **tried**.

### 4.6 The session, the output, and the exit code

- `-s ses_<anything>` makes a new session with that ID if there is none. An ID
  that does not start with `ses` fails with exit code 1. **tried**. So nook can
  choose the ID. See "Resuming" below for what follows from this.
- The plugin loads on the first request, so it did not see the `session.created`
  event of the main session, only those of subagents. **tried**.
- `run --format json` has the types `text`, `reasoning`, `tool_use`,
  `step_start`, `step_finish`, `error`, `background_wait`, and `retry`. In
  `tool_use`, `part.id` is the call and `part.partID` the part. **tried**, source
  (`cli/src/run/noninteractive.ts:435-520`).
- The exit code is 1 after an `error` line, 0 after blocks and refusals, and 143
  after `SIGTERM`. **tried**.
- `--attach`, `--port`, `--dir`, and `--pure` are gone. **tried** (help).

#### Resuming

- `opencode run --standalone --auto --format json -s <ID> -- "<prompt>"` starts a
  conversation, and the same command continues it. The plugin of
  `OPENCODE_CONFIG_CONTENT` was loaded and called on the resume too. **tried**,
  without the `--`, and with and without `--auto`.
- In a terminal: `opencode --standalone --session <ID> --prompt "<prompt>"`. It
  continued a conversation from `run`, and `run` continued one from the terminal.
  **tried**. So `--prompt` is also how the interactive program takes a first prompt.
- **When the record is gone, the resume silently starts a new conversation, with exit
  code 0.** This happened for an unknown ID, a deleted database, a deleted session,
  and a run that was killed 0.4 s after its start. **tried**. So nook cannot tell from
  how the agent ends.
- **nook can see it before the start:** `opencode session export <ID> --standalone`
  gives exit code 1 and `Session not found: <ID>` if there is none, from every
  directory. If there is one, it prints all of it, so discard stdout. It took 0.36 to 0.48 s
  in five runs. `opencode session list` shows only the sessions of the current
  project, and without `--standalone` it started the background server. **tried**.
  Between the check and the start, a session can still be deleted.
- After `SIGKILL` while a command ran, the next run still had the prompt and the call.
  **tried**.
- **The commands of a resumed session run in the directory in which it started**, even
  when `run` was started in another one. **tried**. So nook must not resume a session
  in another worktree.
- The model can change along the way: with `ANTHROPIC_API_KEY` in the environment, the
  interactive program switched the session from the model of the configuration to an
  Anthropic model, and the next `run` tried to use that. **tried on Linux**, without a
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
sandbox is the one of the browser in the desktop app. The docs say "`shell` runs
with the host user's filesystem, process, and network authority." **source**,
**docs** (https://opencode.ai/docs/permissions).

### 4.8 Usage limits

- A 429 is a `provider.rate-limit` and is tried again, at most 10 times. The wait
  from `retry-after` is **capped at 15 minutes**. **source**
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

The hooks run in the server, which is the private one with `--standalone`. With 20
commands, a hook that does nothing and a hook that makes one HTTP request to a
local server showed no difference above the noise: about 20 ms per tool in each
case. **tried**, on one machine, so this is a rough figure.

### 4.10 More than one login

Found on 2026-12-28. **Nobody had real logins of OpenCode for this.** What is marked
**tried** used `opencode` 2.6.7 on macOS with an empty home, made-up keys, and a fake
model server.

- `opencode auth login [provider] [--method <id>]` adds a saved login, and the newest
  login of a provider becomes active. `auth switch <provider> <label or ID>` chooses
  another one, and `auth logout <provider> <label or ID>` removes one. **docs**
  (https://opencode.ai/docs/cli/providers), source
  (`cli/src/commands/handlers/auth/`). So there is no way to sign out of everything
  without a question.
- The choice is made for each provider and applies to the whole database: it is the
  column `active` of the table `credential`. **source** (`core/src/credential.ts`). So a
  switch also changes what OpenCode uses in the user's terminal. An option that chooses
  a login for one run was **not found**.
- The logins and the sessions are in one SQLite database,
  `$XDG_DATA_HOME/opencode/opencode.db`. "`XDG_DATA_HOME`, the release channel, and
  `OPENCODE_DB` can change it." **docs**.
- **`OPENCODE_DB=<file>` moves only the database.** The configuration, the cache, the
  state, and the log stay where they are. **tried**. Every command of the agent inherits
  the variable, as it would inherit `XDG_DATA_HOME`, which other tools read too.
- **A plugin can remove the variable for the commands,** with
  `ctx.shell.hook("create.before", async (e) => { ... })`. `e` has `command`, `cwd`, `timeout`,
  `shell`, and `env`, which is the whole environment of the command. After
  `delete e.env.OPENCODE_DB`, or with `undefined`, the command had no such variable. With `""`,
  it had an empty one, and `opencode` did not start with that. The command itself does not
  change, so the user's permissions match as before. **tried**, with `opencode serve` and
  `POST /api/shell`.
- With `--standalone`, the same session ID in two databases was two conversations, and a
  second run with the first database continued its conversation. **tried**.
- A saved login takes precedence over a key in the environment, such as `ANTHROPIC_API_KEY`.
  **docs**, source (`core/src/integration.ts`, `resolveConnections`).
- `auth login --method key` asks for the key on a terminal, and refuses `--answer key=…`.
  **tried**.
- `opencode auth login openai --method key --standalone`, with an `OPENCODE_DB`, an
  `XDG_STATE_HOME`, and an `XDG_DATA_HOME` of its own, asked for the key, said "Connected to
  OpenAI", and exited with 0. The login was in the database of `OPENCODE_DB`. No server was
  left behind, and no `service.json`. `opencode auth list --standalone` leaves none either.
  **tried**.
- Only ctrl+c gets you out of the question of `auth login`, which then exits with 130. Esc
  and an empty Enter leave the question open. The database exists by then, without a login.
  So an `auth login` that exits with 0 has added a login. **tried**.
- Without `--standalone`, `auth list` starts `opencode serve --service`, which writes
  `$XDG_STATE_HOME/opencode/service.json`. **tried**.
- `opencode service stop` exits with 0 even without a server, or with a `service.json` whose
  server is gone. **It ends the process with the `pid` in that file, even if that is another
  program by now.** **tried**.
- `opencode --version` prints `opencode v2.6.7`. **tried**.
- OpenCode 1 has one login for each provider, in `$XDG_DATA_HOME/opencode/auth.json`.
  `OPENCODE_AUTH_CONTENT` replaces that file for one run, but then the login itself is in
  the environment. **source**.
- **A new database takes over the logins in that `auth.json`,** but only when it is created.
  One that was created with an empty `XDG_DATA_HOME` did not get a login later either, when
  the file was visible again. **tried**.

What nook does with this: each account has its own database, named with `OPENCODE_DB`. A run
has `--standalone`, so that no server with another database takes it. A sign-in has it too, so
that no server is left behind. A sign-in also gets its own `XDG_STATE_HOME` and its own empty
`XDG_DATA_HOME`, so that the account does not get the user's old logins. No agent starts with
an account whose database is missing, because the agent would create one.

The commands of the agent do not get the `OPENCODE_DB` of the account. So if a command starts a
background server, that server uses the user's database. nook's plugin does this in
`shell.create.before`. If the user has set the variable, the commands get that value.

**Not tried:** whether a change of `e.env` also applies to a command of the model, for which the
same hook runs (section 4.2); a server with a fixed port in the user's `service.json`; and
everything with a real login.

### 4.11 The tokens of a run

Found on 2027-01-02 for #607, with `opencode` 2.6.7 on Linux x86-64, without a network and with a
fake server, as in section 1.14. The source is that of tag `v2.6.7`.

- `run --format json` prints `step_finish` with `part.tokens` and `part.cost` for each answer, but
  only for the session of the agent: those of a subagent and the request for the title are
  missing. **tried**. The template of `nook init` does not ask for this format.
- **A plugin gets all of them**, from `ctx.event.subscribe()`. **tried**:

```json
{"type": "session.step.ended", "data": {"sessionID": "ses_...", "assistantMessageID": "msg_...", "cost": 0.3386,
  "tokens": {"input": 102, "output": 52, "reasoning": 0, "cache": {"read": 1000002, "write": 10002}}}}
{"type": "session.usage.updated", "data": {"sessionID": "ses_...", "cost": 0.395,
  "tokens": {"input": 203, "output": 103, "reasoning": 0, "cache": {"read": 2000003, "write": 20003}}}}
```

- `session.step.ended` is about one answer. `session.usage.updated` follows it and has the sum of
  the session, **also of its earlier runs**, and with the title and the compactions. A subagent has a
  session of its own, and its sum is not in that of the agent. **tried**, source
  (`core/src/session/projector.ts`).
- The parts of `tokens` do not overlap: `input` is without the cache, and `output` without the
  reasoning. **source** (`core/src/session/usage.ts`).
- **OpenCode writes 0 for what the provider does not tell.** **source** (the same file). So a 0 can
  mean "unknown".
- The cost is what the provider says, or else is computed from the prices that OpenCode knows, and
  0 without them. **source** (the same file).
- The same sums are in the table `session` of the database. **source** (`core/src/session/sql.ts`).
- **OpenCode asks for the title beside the first answer, and ends without waiting for it.** What
  the title used is in `session.usage.updated`, and `session.renamed` follows once it is there. If the
  request still runs at the end, neither comes, and the sum is that of the steps. With `--title`,
  there is no such request and no `session.renamed`. **tried**.
- A step that broke off ends with `session.step.failed` without `tokens`, and the next attempt has
  another `assistantMessageID`. After the status 500 of a server, `session.step.started` comes again
  with the same one. **tried**.
- **A request for the title that broke off and was tried again leaves no trace**, and neither does a
  summary that OpenCode writes in the background and that is not ready at the end. **tried** for the
  title, source for the summary.
- Apart from these, the events came before `location.shutdown`, with which OpenCode ends. The plugin gets
  `session.created` for a subagent, but not for the session of the agent, which is there before the
  plugin is. The plugin of nook, in 2.6.7, wrote down a new session and a second run in it, and what
  nook read from that was what the server had given. **tried**.

So the plugin of nook writes these events into `tokens.jsonl` next to itself, and nook takes the last
`session.usage.updated` of each session. If the session can be older than the run (the arguments name
one, or a person talks to the agent), nook takes off the first sum without the steps in front of it.
The title and a compaction before the first answer can be missing then, so the numbers say "at
least". They do so too if a step did not end, told nothing, or was tried again, if the last sum came
before the end of the last step or is less than all steps together, and if the session of the agent
has no `session.renamed` or nothing in its sum beside the steps. So they always do with `--title`. 0
is always "unknown", and without a number about the cache, the input can have it.

## 5. How herdr and Orca do it

Both were read, not run.

**herdr 0.9.1** does not start agents. The user runs them in a pane.

- `herdr integration install <agent>` writes into the user's own files: a
  `SessionStart` hook in `~/.claude/settings.json` and `~/.codex/hooks.json`,
  `[features] hooks = true` in `~/.codex/config.toml`, and plugins in
  `~/.config/opencode`. There is no way to do this for one run only. **source**
  (herdr `src/integration/targets.rs:124-222`, `462-496`).
- The hooks only send the session ID over herdr's Unix socket, with a time limit
  of 0.5 s, and ignore the answer. herdr never blocks. **source**
  (herdr `src/integration/assets/claude/herdr-agent-state.sh:51-99`).
- It works out the state of Claude Code and Codex from the screen, with regular
  expressions (herdr `src/detect/manifests/*.toml`). Only OpenCode reports its
  state through the plugin. **source**.
- Usage limits, a sandbox, and anything about the trust of Codex hooks were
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
- For each event of Claude Code, it knows the first version that has it. Orca says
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
- For usage limits, it reads the `rate_limits` of the status line of Claude Code, and
  `GET https://api.anthropic.com/api/oauth/usage` with the token of the user;
  `account/rateLimits/read` of Codex, `wham/usage`, and `token_count` in its
  transcripts. **source** (see sections 1.7 and 2.7).

## 6. What this means for the later issues

These points follow from the results above. They are not decisions of those issues.

- **#315** (kinds of agents). Claude Code takes hooks as one `--settings`, Codex as
  `-c` with the trust in the same run, OpenCode as `OPENCODE_CONFIG_CONTENT`. All
  three fit "arguments, the environment, or files under `~/.nook/`".
- **#318** (asking the daemon, Claude Code).
  - Merge nook's hooks into the user's own `--settings` from `args`, because a
    second `--settings` replaces the first (section 1.1).
  - Use `"onFailure": "block"` and name `nook` by its absolute path (sections 1.4
    and 1.8).
  - Answer a refusal with exit code 2 and the reason on stderr, or with
    `permissionDecision: "deny"`, never with `allow` (section 1.3).
  - Never print invalid JSON: `onFailure` does not cover it (section 1.4).
  - Settings that fail validation silently turn the hooks off. Check the merged
    settings before the start, and use `--include-hook-events` with `stream-json`,
    or a `SessionStart` hook, to see that the hooks run (sections 1.1 and 1.6).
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
  (section 2.2). `codex exec` silently skips an untrusted hook, so the signal of
  #322 is needed. `onFailure = "block"` makes a timeout block (section 2.4). File
  edits arrive as `apply_patch`, with the paths only in the text (section 2.3).
  Allowing individual hosts needs the experimental `network_proxy`; without it, a
  profile with `network.enabled` opens everything (section 2.8).
  Hooks start through the user's login shell, which can cost hundreds of
  milliseconds (section 2.9). Close stdin of `codex exec` (section 2.1).
  #331 passes the hooks but not their trust: that decision is up to the user, so
  nook only computes the hash and says where to put it.
- **#338** (the usage of Codex). `codex exec --json` has no limits. The
  transcript at `transcript_path` has `token_count` with `rate_limits`, and
  `codex app-server` has `account/rateLimits/read` (section 2.7).
  #338 asks `codex app-server` for the numbers. It sends `initialize`, then
  `initialized` and the request, closes stdin after the answer, and gives Codex 10
  seconds to end by itself, because nobody knows what it still writes. It reads the
  transcript only after a run that failed: the last turn must end with
  `usage_limit_exceeded`, and the `token_count` before it says which window is at 100%.
  Because there was no login, only programs that answer as described in section 2.7
  were asked.
- **#339** (OpenCode). Decide between 1.19.6 and 2.6.7 first: their plugins do
  not load in each other (section 4.2). In both, a plugin that does not load fails
  open, and a hook that hangs needs nook's own time limit (sections 3.3 and 4.3).
  In 1.19.6, killing the process group leaves the commands running (section 3.5).
  In 2.6.7, the plugin does not run without `--standalone`, and with it a kill stops
  everything (section 4.5). Set `OPENCODE_DISABLE_FREE_MODELS=1` so that
  a missing provider does not fall back to a hosted model (section 4.1). There is
  no sandbox.
  #339 supports 2.6.7 and not 1.19.6. It was built on section 4, and nothing of a
  later version was read for it.
- **#300** (usage limits of Claude Code). With the text format of the template,
  the output has only the text. With every output format, the transcript has the
  limit in a form that programs can read (section 1.7), and every hook gets its path
  as `transcript_path`. So nook reads the end of the transcript after Claude Code has
  failed. The last message must be the error with
  `"apiError": "usage_limit_reached"`, `"status": "rejected"`, and `resetsAt`.
  `"error": "rate_limit"` alone is no proof, because it can also mean a short wait.

- **#484** (resuming, Claude Code). It can always be resumed while its record is
  there.
  - Start with `--session-id <uuid>`, resume with `--resume <ID>`, and give everything
    else again, above all `--settings` with the hooks and the sandbox (section 1.6).
  - Check both before the start **and** at the end whether the record is gone. Read the
    file at `transcript_path` just before the agent starts: it needs a line of the type
    `user` or `assistant`. If the agent still ends with exit code 1 and no
    `SessionStart` arrived, the record is gone as well, or another start error is on
    stderr. Either check alone misses a case: the first misses a record that is removed
    right after it, and the end of the agent does not reveal a record without messages.
  - It cannot be resumed when the last run was stopped in its first moments, when 30
    days have passed since its last message, or with `--no-session-persistence` in the
    `args`. A user can also have `--session-id`, `--resume`, or `--continue` in the
    `args`, which then collides with nook's own option.
  - A retry needs a new ID. Resume only after the last run has ended.
  - A resume is not cheaper by itself. After more than an hour, it reads the whole
    conversation again at the full price, and a new conversation needed far fewer
    tokens for a small correction. A resume is worth it for what the agent remembers.
- **#486** (resuming, Codex and OpenCode 2).
  - Codex can be resumed. Take the ID from `session_id` of the hook if the hooks are
    trusted, and otherwise from `thread.started`, which needs `--json` in the `args`. The
    template of nook does not have `--json`. Without either, the ID is not known, and only
    a retry is left. Put `resume <ID>` after the options and before the `--`. Accept
    only a UUID as the ID.
  - OpenCode 2.6.7 can be resumed with `-s`, with an ID that nook chooses. nook can
    rely on it only with `session export <ID> --standalone` before each resume, because a
    missing record is not reported.

## 7. Not tried and not found

- Linux, for every agent, except for resuming (sections 1.6, 2.6, and 4.6) and one
  case of the sandbox of Codex (section 2.8). Everything else said about Linux comes
  from the docs and the source.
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
  a round trip to the daemon from inside Claude Code. Section 1.8 has the time
  outside.
- Telling an agent something while it works: a real model, so also whether it then ends;
  macOS; subagents; and the interactive programs.
- Claude Code as the lead of a project: everything, see section 1.12.
- Codex: what an answer to `Stop` does; hooks in the interactive program, in
  subagents, and for MCP tools; a real login and real limits;
  `account/rateLimits/read` with a login, what it costs, and which files
  `codex app-server` leaves behind; whether hooks from `-c` reach a shared
  background server; and a commit in a linked worktree in the sandbox.
- OpenCode: real answers of Anthropic and OpenAI at a limit, MCP tools, an answer
  to `permission.asked` from a plugin or the server, the interactive program of
  2.6.7 (but see section 4.6 for resuming), the shell commands of the user in 2.6.7, and
  several logins: what the end of section 4.10 names.
