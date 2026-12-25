# The accounts of the agents

`nook account list --json` prints the [accounts](../terminal-ui/accounts.md) of the machine as one JSON object. Its `version` is [that of the other output](../status-json.md#version). Nothing of a login is in it.

| Field | Type | Meaning |
| --- | --- | --- |
| `accounts` | array | Every account, those of one kind together. The account `default` of a kind is the first of them. |
| `overrides` | array | What decides about the login of agents in place of the choice. Empty if nothing does. |

Each item of `accounts`:

| Field | Type | Meaning |
| --- | --- | --- |
| `kind` | string | `claude-code` or `codex`. |
| `name` | string | The name that the user gave the account, or `default`. It is unique within the kind and can change. |
| `is_chosen` | boolean | Whether new agents use the account. One of each kind is chosen. |
| `running` | number | How many agents work with the account now. |
| `is_left_over` | boolean | Whether adding or removing the account did not come to its end. No agent uses it then, and it can only be removed. |

Each item of `overrides`:

| Field | Type | Meaning |
| --- | --- | --- |
| `kind` | string | The kind of the agents that it is about. |
| `variable` | string | The name of the variable, never its value. |
| `project` | string or null | The name of the project whose `[env]` sets it, or null if it is set in the login shell. |
