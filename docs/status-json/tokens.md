# The tokens of the agents

These are fields of [each task](../status-json.md#all-tasks) and of [each run of the agent](agent-runs.md).

`tokens` of a run is what its agent used, with the agents that it started itself. `tokens` of a task is the sum of all its runs. It is null before the first agent has started. The agent says these numbers, so they can be wrong, and nook bases no decision on them. [How nook gets them](../terminal-ui/tokens.md#where-the-numbers-come-from) depends on the agent.

Each field is null if nothing is known about it. Otherwise it is an object:

| Field | Type | Meaning |
| --- | --- | --- |
| `count` | number | How many it is as far as nook knows. |
| `is_exact` | boolean | Whether that is all, as far as nook can tell. If not, it is at least `count`, because something unknown belongs to it, such as a run whose agent told nothing. |

An unknown number is never given as 0.

| Field | Type | Meaning |
| --- | --- | --- |
| `total` | object or null | All tokens: `input`, `cache_read`, `cache_written`, and `output` together. It can be known when its parts are not. |
| `input` | object or null | What the agent sent to the model and what was neither read from the cache nor written to it. |
| `cache_read` | object or null | What was read from the cache of the provider. |
| `cache_written` | object or null | What was written to the cache of the provider. |
| `output` | object or null | What the model wrote, with its reasoning. |
| `reasoning` | object or null | The part of `output` that was reasoning. |
| `cost_micro_usd` | object or null | What the agent says that it cost, in millionths of a US dollar. nook knows no prices. With a plan, you do not pay this. |
