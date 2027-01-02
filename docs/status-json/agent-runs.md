# The runs of the agent

This is a field of [one task](../status-json.md#one-task).

Each item of `agent_runs`:

| Field | Type | Meaning |
| --- | --- | --- |
| `run` | number | The run of the task, counted from 1. |
| `purpose` | string | What the run was started for. `first`, or `talk` if the user talks to the agent, also in the first run. `retry` and `resume` if the user asked for it. `auto_retry` and `after_limit` if nook [did it by itself](../resume.md), whatever the run before was for. `fix_gate`, `fix_ci`, `fix_review`, `fix_conflict`, or `fix_closed` for what is in `fix`, and `fix_several` for more than one of these. |
| `agent` | string | The same as the field of `task` with this name, for this run. |
| `account` | object or null | The [account](../terminal-ui/accounts.md) that the agent works with: `id`, which never changes, and `name`, what it was called when the agent started. Null for the account `default`, for an agent that has no account, and before the agent starts. |
| `has_account` | boolean | Whether the agent has started and is of a kind that can have several accounts: Claude Code, Codex, or OpenCode. If this is true and `account` is null, the account is `default`. |
| `resumed` | boolean | Whether the agent was to continue its conversation, because the task was [resumed](../resume.md) with this run. False for a new conversation, also if the old one was to go on and nook had to begin a new one instead, such as after `--or-retry`. A `purpose` of `resume` is `retry` then. It is always true for `resume` and always false for `first` and `retry`, and can be either for the others. The user, an automatic retry, or nook can resume a task. nook does so after a usage limit, or to solve a conflict before the gates. |
| `prompt`, `agent_prompt` | string or null | The same as the fields of `task` with these names, for this run. |
| `added` | object | What nook [added to the start of the agent](../terminal-ui/agents.md#the-kind-of-an-agent) because of its kind: `args`, the arguments in order, and `variables`, the names of the variables without their values. Both are arrays of strings, and empty if nook added nothing or the agent has not started yet. `sandbox` is null if nook did not turn on a [sandbox](../terminal-ui/agents.md#the-sandbox). Otherwise it is an object with `hosts` and `write`, arrays of the hosts in `sandbox_hosts` and the directories in `sandbox_write`, and `localhost`, which is true if `sandbox_localhost` is. |
| `fix` | array | What the agent was asked to fix, if the user let it fix something or nook [asked it to solve a conflict](../task-model.md#a-conflict-with-the-base-branch) before the gates, and empty otherwise. If it is not empty, `prompt` is the one that the user confirmed or that nook wrote. Each item has a `kind`: `gate_not_passed` or `check_failed` with the `name` of the gate or the check; `conflict`, for the pull request, with the `base` branch; `base_conflict`, if nook found the conflict [before the gates](../task-model.md#the-base-branch-before-the-gates), also with the `base` branch; `earlier_conflict` with `tasks`, a text such as `task 1` that names the earlier tasks whose last changes conflict; `changes_requested` with `by`, the people who request them; or `closed`. |
| `last_message` | object or null | The end of what the agent printed. Null before the agent has ended, if it printed nothing, once the logs are deleted, and for a run in which the user talked to it. |
| `note` | object or null | What the agent [left for the user](../terminal-ui/notes.md) in its last message, or null if it left nothing. It stays when the logs are deleted. |
| `issue` | object or null | The issue that the user [opened on GitHub from the note](../terminal-ui/notes.md#an-issue-from-a-note), with its `number` and `url`, or null if they did not. nook opens at most one for each note. |
| `session` | string or null | The ID of the conversation of the agent, or null if nook does not know it. nook chooses it for Claude Code. Other agents report it. A run started by `nook task resume` has the ID of the previous run. If the agent began another conversation in the same run, this is the last one. |
| `operations` | object | What the agent [told nook about its operations](#the-operations). |
| [`tokens`](tokens.md) | object or null | How many tokens the agent used in this run, as far as it told them. Null before it has started. |

`last_message` and `note` hold what the agent wrote, which can be wrong. nook removes escape sequences and control characters other than line breaks, but not characters that change the direction of text. Both have these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `text` | string | The text, at most 16 KiB of a last message and 4 KiB of a note. |
| `is_cut` | boolean | Whether there was more text: before that of a last message, or after that of a note. |
| `is_complete` | boolean | Only for a note: whether the agent marked its beginning and its end. If not, `text` is a guess. |

## The operations

An agent [whose kind asks nook](../terminal-ui/agents.md#the-kind-of-an-agent) reports what it is about to do. `operations` has these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `source` | string | Whether nook hears about the operations. `hook`: the agent asks nook before each one. `not_started`: the agent has not started. `no_kind`: it has no `kind`. `no_hook`: agents of its kind cannot report them. `unheard`: its hook did not run. |
| `refused` | number | How many operations nook refused. It stays when the logs are deleted. |
| `last_refused` | array | At most the last 20 of them, in order. Each has the `operation` as below, and `refusal` with `reason` and `instead`, what the agent was told. They stay too. |
| `log` | object or null | The file with all operations of the run. Null for an agent without such a kind, and once the logs are deleted. |

`log` has the `total` number of operations in the file, `is_cut`, which is true if there were more than fit, and `file`, its path.

All of this is reported by the agent. It can be wrong or have gaps, and nook bases no decision on it.

Each line of the file is a JSON object. Its `type` says which other fields it has:

| `type` | Fields |
| --- | --- |
| `operation` | The agent was about to do something. `run`, the run of the task. `number`, its place among the operations of the run, counted from 1. `at_ms`, when it asked, in milliseconds since 1970. `call`, the ID that the agent gave the operation, or null. `operation`, what it was. `answer`, `allow` or `refuse`. If it was refused, `reason` and `instead`, what the agent was told. The line is written before the agent gets the answer. |
| `ended` | The agent reported how an operation ended. `run` and `at_ms` as above. `call`, that of the operation. `end`, `succeeded` or `failed`. There is no such line for an operation that was refused, or during which the agent was stopped. |
| `cut` | The file was full, at 64 MiB, and later operations were left out. `message` says so. It is the last line. |

`kind` of `operation` says what it is about:

| `kind` | Field |
| --- | --- |
| `command` | `command`, the command line. It [can contain a secret](../security-model.md#what-nook-protects). |
| `edit` | `paths`, the files that it writes, without the content. |
| `read` | `path`, the file, or where it searches. |
| `web` | `target`, the address or what it searches for. |
| `subagent` | `description`, what the agent calls the work of the other agent. |
| `skill` | `name`, the name of the skill. |
| `other` | `name`, the name of a tool that nook does not know. The input of the tool is not kept, because it can contain the content of a file. |

A text of more than 4,096 characters is cut off.
