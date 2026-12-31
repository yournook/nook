# The accounts of the agents

`nook account list --json` prints the [accounts](../terminal-ui/accounts.md) of the machine as one JSON object. Its `version` is [that of the other output](../status-json.md#version). Nothing of a login is in it.

| Field | Type | Meaning |
| --- | --- | --- |
| `accounts` | array | Every account, those of one kind together. The account `default` of a kind is the first of them. |
| `overrides` | array | What decides about the login of agents in place of the choice. Empty if nothing does. |
| `scripts` | array | The commands of agents that may choose the login themselves, because their name is not that of the program, such as a script. nook does not know whether they do. Empty if there is none. |

Each item of `accounts`:

| Field | Type | Meaning |
| --- | --- | --- |
| `kind` | string | `claude-code`, `codex`, or `opencode`. |
| `name` | string | The name that the user gave the account, or `default`. It is unique within the kind and can change. |
| `is_chosen` | boolean | Whether new agents use the account. One of each kind is chosen. |
| `running` | number | How many agents work with the account now. |
| `is_left_over` | boolean | Whether adding or removing the account did not come to its end. No agent uses it then, and it can only be removed. |

Each item of `overrides`:

| Field | Type | Meaning |
| --- | --- | --- |
| `kind` | string | The kind of the agents that it is about. |
| `variable` | string | The name of the variable, never its value. |
| `projects` | array or null | The names of all projects in which it counts, or null if it counts in every project. |
| `is_from_shell` | boolean | Whether it is set in the login shell. If not, the `[env]` of each of the projects sets it. |

There is one item for each variable and place, so a variable can be there twice: once from the login shell, and once from the `[env]` of other projects.

Each item of `scripts`:

| Field | Type | Meaning |
| --- | --- | --- |
| `kind` | string | The kind of the agents that it is about. |
| `command` | string | The command, as it is in the settings. |
| `projects` | array | The names of all projects in which an agent of the kind has this command, each once. |
