# The accounts of the agents

`nook account list --json` prints the [accounts](../terminal-ui/accounts.md) of the machine as one JSON object. Its `version` is [the same as in the other output](../status-json.md#version). It contains nothing from a login.

| Field | Type | Meaning |
| --- | --- | --- |
| `accounts` | array | Every account, grouped by kind. The account `default` of a kind comes first in its group. |
| `overrides` | array | What determines the login of agents instead of the chosen account. Empty if nothing does. |
| `scripts` | array | The commands of agents that may choose the login themselves, because their name is not that of the program, such as a script. nook does not know whether they do. Empty if there are none. |

Each item of `accounts`:

| Field | Type | Meaning |
| --- | --- | --- |
| `kind` | string | `claude-code`, `codex`, or `opencode`. |
| `name` | string | The name that the user gave the account, or `default`. It is unique within the kind and can change. |
| `is_chosen` | boolean | Whether new agents use the account. One of each kind is chosen. |
| `running` | number | How many agents are working with the account now. |
| `is_left_over` | boolean | Whether adding or removing the account was not completed. In that case no agent uses it, and it can only be removed. |

Each item of `overrides`:

| Field | Type | Meaning |
| --- | --- | --- |
| `kind` | string | The kind of the agents that it is about. |
| `variable` | string | The name of the variable, never its value. |
| `projects` | array or null | The names of all projects in which it applies, or null if it applies in every project. |
| `is_from_shell` | boolean | Whether it is set in the login shell. If not, the `[env]` of each of the projects sets it. |

There is one item for each variable and place, so a variable can appear twice: once from the login shell, and once from the `[env]` of other projects.

Each item of `scripts`:

| Field | Type | Meaning |
| --- | --- | --- |
| `kind` | string | The kind of the agents that it is about. |
| `command` | string | The command, as it is in the settings. |
| `projects` | array | The names of all projects in which an agent of the kind has this command, each listed once. |
