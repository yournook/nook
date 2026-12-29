# The runs of the agent

This is a field of [one task](../status-json.md#one-task).

Each item of `agent_runs`:

| Field | Type | Meaning |
| --- | --- | --- |
| `run` | number | The run of the task, from 1. |
| `agent` | string | As the field of `task` with the same name, for this run. |
| `account` | object or null | The [account](../terminal-ui/accounts.md) with which the agent works: `id`, which never changes, and `name`, what it was called when the agent started. Null for the account `default`, for an agent that has no account, and before the agent starts. |
| `has_account` | boolean | Whether the agent has started and is of a kind that can have several accounts, Claude Code, Codex, or OpenCode. If `account` is null then, the account is `default`. |
| [`repositories`](reach.md) | object or null | The repositories of other projects that the agent can read, as Nook found them. Null for a task that reads only its own project, as nearly all do. |
| [`repositories_changed`](reach.md) | array or null | Those of them that were not as before when the agent had ended, or of which Nook does not know that. Null for a task that reads only its own project, and until Nook has compared them. |
| `resumed` | boolean | Whether the task was [resumed](../resume.md) with this run, by the user, by an automatic retry, or by Nook after a usage limit or to solve a conflict before the gates, so that the agent was to go on in the conversation that it had. |
| `prompt`, `agent_prompt` | string or null | As the fields of `task` with the same names, for this run. |
| `added` | object | What Nook [added to the start of the agent](../terminal-ui/agents.md#the-kind-of-an-agent) because of its kind: `args`, the arguments in order, and `variables`, the names of the variables without their values. Both are arrays of strings, and empty if it added nothing or the agent has not started yet. `sandbox` is null if Nook turned on no [sandbox](../terminal-ui/agents.md#the-sandbox), and otherwise an object with `hosts` and `write`, arrays of the hosts in `sandbox_hosts` and the directories in `sandbox_write`, and `localhost`, which is true if `sandbox_localhost` is. |
| `fix` | array | What the agent was to fix, if the user let it fix something or Nook [asked it to solve a conflict](../task-model.md#a-conflict-with-the-base-branch) before the gates, and empty otherwise. `prompt` is then the one that the user confirmed, or that Nook wrote. Each item has a `kind`: `gate_not_passed` or `check_failed` with the `name` of the gate or the check, `conflict` with the `base` branch, for the pull request, `base_conflict` with the `base` branch too, if Nook found the conflict [before the gates](../task-model.md#the-base-branch-before-the-gates), or with a text such as `task 1` in `base` if it is with [a task whose pull request merges by itself](../task-model.md#a-task-whose-pull-request-merges-by-itself), `earlier_conflict` with `tasks`, a text such as `task 1` that names the earlier tasks whose last changes conflict, `changes_requested` with `by`, the people who request them, or `closed`. |
| `last_message` | object or null | The end of what the agent printed. Null before it has ended, if it printed nothing, after `nook task delete-logs`, and for a run in which the user talked to it. |
| `note` | object or null | What the agent [left for the user](../terminal-ui/notes.md) in its last message, or in an earlier one after which it was sent back, or null if it left nothing. It stays when the logs are deleted. |
| `issue` | object or null | The issue that the user [opened on GitHub from the note](../terminal-ui/notes.md#an-issue-from-a-note), with its `number` and `url`, or null if they did not. Nook opens at most one for each note. |
| `session` | string or null | The ID of the conversation of the agent, or null if Nook does not know it. Nook chooses it for Claude Code, and other agents tell it. A run that `nook task resume` started has the ID of the run before. If the agent began another conversation in the same run, the last one. |
| `operations` | object | What the agent [told Nook about its operations](#the-operations). |
| `gates_during` | object or null | The [gates that run before the agent ends](../terminal-ui/gates.md#gates-before-the-agent-ends), or null if the project had none when the agent started, or it has not started yet. `hears` says whether the agent gets their result: `yes`, `no_kind`, it has no `kind`, `no_hook`, Nook cannot send agents of its kind back, or `conversation`, the user talks to it. `sent_back` has one array for each time that the agent was sent back, in order, with the names of the gates that did not pass then. `no_result` has one item for each time that a gate did not finish or could not run then, with the name of the `gate` and the `reason`. |

`last_message` and `note` hold what the agent wrote, which can be wrong. Escape sequences and control characters other than line breaks are removed, but characters that change the direction of text are not. Both have these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `text` | string | The text, at most 16 KiB of a last message and 4 KiB of a note. |
| `is_cut` | boolean | Whether there was more: before a last message, or after the text of a note. |
| `is_complete` | boolean | Only of a note: whether the agent marked its beginning and its end. If not, what is in `text` is a guess. |
| `before_sent_back` | boolean | Only of a note: whether it is from a message after which Nook [sent the agent back](../terminal-ui/gates.md#gates-before-the-agent-ends). `last_message` does not have it then. |

## The operations

An agent [whose kind asks Nook](../terminal-ui/agents.md#the-kind-of-an-agent) says what it is about to do. `operations` has these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `source` | string | Whether Nook hears of the operations: `hook`, the agent asks Nook before each one. `not_started`, the agent has not started. `no_kind`, it has no `kind`. `no_hook`, agents of its kind cannot tell. `unheard`, its hook did not run. |
| `refused` | number | How many operations Nook refused. It stays when the logs are deleted. |
| `last_refused` | array | The last 20 of them at most, in order. Each has the `operation` as below, and `refusal` with `reason` and `instead`, what the agent was told. They stay too. |
| `log` | object or null | The file with all operations of the run. Null for an agent without such a kind, and after `nook task delete-logs`. |

`log` has the `total` number of operations in the file, `is_cut`, which is true if there were more than fit, and `file`, its path.

All of this is what the agent says. It can be wrong or have gaps, and Nook decides nothing from it.

Each line of the file is a JSON object. Its `type` says which other fields it has:

| `type` | Fields |
| --- | --- |
| `operation` | The agent was about to do something. `run`, the run of the task. `number`, its place among the operations of the run, from 1. `at_ms`, when it asked, in milliseconds since 1970. `call`, the ID that the agent gave the operation, or null. `operation`, what it was. `answer`, `allow` or `refuse`. If it was refused, `reason` and `instead`, what the agent was told. The line is there before the agent gets the answer. |
| `ended` | The agent said how an operation ended. `run` and `at_ms` as above. `call`, that of the operation. `end`, `succeeded` or `failed`. An operation that was refused, or during which the agent was stopped, has no such line. |
| `cut` | The file was full, at 64 MiB, and later operations were left out. `message` says so. It is the last line. |

`kind` of `operation` says what it is about:

| `kind` | Field |
| --- | --- |
| `command` | `command`, the command line. It [can contain a secret](../security-model.md#what-nook-protects). |
| `edit` | `paths`, the files that it writes, without what it writes. |
| `read` | `path`, the file, or where it searches. |
| `web` | `target`, the address or what it searches for. |
| `subagent` | `description`, what the agent calls the work of the other agent. |
| `skill` | `name`, the name of the skill. |
| `other` | `name`, the name of a tool that Nook does not know. What the tool got is not kept, because the content of a file can be in it. |

A text of more than 4,096 characters is cut off.
