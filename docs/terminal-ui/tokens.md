# The tokens of a task

nook records how many tokens the agent used in each run, and shows them next to what the run was started for. So you see which task used the most, and for what.

- **On the board,** the top line of a card has the sum of the task, such as `1.3M tokens`. Where there is less room, it is `1.3M`, and a card that is narrower still leaves it out. `2.1M+` means at least that many. In a narrow terminal, where the board is a list, only the details have it.
- **In [the details](details.md),** `Tokens` is under `More`, with the sum in its heading. It has one line for each run, the last one first, below the sum of all runs. Choose one to see its parts.
- **On the command line,** `nook status` has a column `TOKENS` once a task has any, and `nook status <task-id>` has a table with a row for each run. [The JSON output](../status-json/tokens.md) has the same numbers.

```text
│ Tokens  at least 2.1M                      │ │ Total                    1.3M                │
│   All runs                   at least 2.1M │ │ Input                    12k                 │
│   Fix of a review  run 3     at least 850k │ │ Read from the cache      1.2M                │
│   Automatic retry  run 2           unknown │ │ Written to the cache     60k                 │
│ ▸ First run  run 1                    1.3M │ │ Output                   28k                 │
│                                            │ │ Reasoning in the output  unknown             │
│                                            │ │ Cost by the agent        $1.84               │
```

## What a run was started for

| Words | The run |
|---|---|
| `First run` | The first one of the task |
| `Conversation with you` | You talk to the agent, also if it is the first run |
| `Retry`, `Resume` | You asked for it |
| `Automatic retry` | nook [retried it by itself](../resume.md#automatic-retries) after a failure, whatever the run before was for |
| `After the limit of the plan` | nook [resumed it by itself](usage.md#a-task-that-waits-for-its-limit) |
| `Fix of a gate`, `Fix of CI`, `Fix of a review`, `Fix of a conflict`, `Fix of a closed pull request` | The agent was asked [to fix this](fix.md). nook itself asks for the fix of [a conflict before the gates](../task-model.md#a-conflict-with-the-base-branch) |
| `Fix of several things` | More than one of these at once |

## Where the numbers come from

nook reads them once the agent has ended, also if it failed, was stopped, or reached a limit. While the agent runs, they are unknown. They are what the agent says, and nothing is decided from them.

| `kind` of the agent | Where nook reads them | The cost |
|---|---|---|
| `claude-code` | The files of the conversation and of its subagents | What Claude Code says, by the prices of the API. With a plan, you do not pay this |
| `codex` | The files of the conversation and of its subagents | Codex says none |
| `opencode` | What OpenCode tells the plugin of nook while it works | What OpenCode says |
| None, or another one | Nowhere, so they are unknown | |

- **What an agent does not tell is `unknown`, never 0.** A sum with something unknown in it says `at least`.
- **An agent that did not end by itself** may have used more than it wrote down. This is also so if you stopped it, its time was up, a signal ended it, or the daemon stopped or crashed. Its numbers say `at least`.
- **An answer that broke off** may have used tokens that no agent knows, so the numbers of that run say `at least`, also if the agent asked again and got the whole answer.
- **A number without `at least` can still lack a little:** Codex can leave no trace of an answer that broke off right at its beginning, Claude Code leaves none of a summary that broke off and was asked for again, and OpenCode leaves none of a title that it had to ask for twice or of a summary that it had not finished.
- **Counting never holds up a task.** nook reads at most 512 MiB and for at most 2 seconds for a run, and when the daemon starts after a crash, for at most 1 second for all runs together. If that is not enough, the numbers say `at least` or `unknown`.
- **A run that continues a conversation** has only what was used in that run, although the file of the conversation has the earlier runs too.
- **Runs from before nook recorded tokens** are unknown.
- **nook knows no prices.** It shows a cost only if the agent said one.

[Agent behavior](../agent-behavior.md#114-the-tokens-of-a-run) has the details for each agent, with what was tried.
