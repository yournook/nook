# JSON output of `nook status` and `nook task pr`

`nook status --json` prints the tasks of the current project as one JSON object. `nook status <task-id> --json` prints one task with its results. `nook task pr <task-id> --json` prints [the pull request](#the-pull-request-of-nook-task-pr) that has the commits of the task. `nook task history <task-id> --json` prints [when and why a task stopped](status-json/history.md) and `nook account list --json` [the accounts of the agents](status-json/accounts.md). The tests in `status.rs` and `pull_request.rs` in `crates/nook-cli/tests` compare the examples on this page with the real output.

## Version

`version` is the version of the shape, currently 2. It is raised when a field is removed, is renamed, or changes its meaning. New fields, and new values of `state`, `outcome`, `kind`, and `type`, can appear without a new version, so ignore fields that you do not know.

## Errors

If the command fails, for example because the task does not exist, it prints nothing to standard output, prints a message to standard error, and exits with a non-zero code. The exit code of `nook status` does not depend on the state of a task. `nook task pr` fails for a task that is not `passed`.

## All tasks

```json
{
  "version": 2,
  "project": "app",
  "project_name": "Shop API",
  "tasks": [
    {
      "id": 1,
      "branch": "nook/1",
      "state": "failed",
      "reason": "checks failed: \"test\" exited with code 101, \"e2e\" timed out after 600s",
      "waiting_check": null,
      "held_back_by": [],
      "blocked_by": [],
      "about_earlier": null,
      "priority": "normal",
      "turn": null,
      "activity": null,
      "auto_retries": null,
      "next_start": null,
      "start_failed": null,
      "by_hand": null,
      "has_terminal": false,
      "needs_you": {
        "causes": [
          {
            "kind": "gate_failed",
            "text": "a gate did not pass",
            "detail": "checks failed: \"test\" exited with code 101, \"e2e\" timed out after 600s",
            "over_at_ms": null,
            "look_at": [
              {
                "type": "log",
                "name": "test",
                "run": 1,
                "files": [
                  "/home/dev/.nook/projects/app/logs/1/check-1.stdout",
                  "/home/dev/.nook/projects/app/logs/1/check-1.stderr"
                ]
              },
              {
                "type": "log",
                "name": "e2e",
                "run": 1,
                "files": [
                  "/home/dev/.nook/projects/app/logs/1/check-2.stdout",
                  "/home/dev/.nook/projects/app/logs/1/check-2.stderr"
                ]
              }
            ]
          },
          {
            "kind": "pull_request_conflict",
            "text": "the pull request conflicts with its base branch",
            "detail": "main",
            "over_at_ms": null,
            "look_at": [
              {
                "type": "page",
                "url": "https://github.com/yournook/app/pull/40"
              }
            ]
          },
          {
            "kind": "changes_requested",
            "text": "changes were requested on the pull request",
            "detail": "by mika",
            "over_at_ms": null,
            "look_at": [
              {
                "type": "page",
                "url": "https://github.com/yournook/app/pull/40"
              }
            ]
          },
          {
            "kind": "ci_failed",
            "text": "CI failed",
            "detail": "test",
            "over_at_ms": null,
            "look_at": [
              {
                "type": "log",
                "name": "test",
                "run": null,
                "files": [
                  "/home/dev/.nook/projects/app/logs/1/pull-request/2.log"
                ]
              },
              {
                "type": "page",
                "url": "https://github.com/yournook/app/pull/40"
              }
            ]
          }
        ],
        "actions": [
          {
            "kind": "fix",
            "command": "nook task fix 1",
            "does": "gives the agent what is wrong, with the end of the logs",
            "goes_on": true
          },
          {
            "kind": "more_time",
            "command": "nook task recheck 1 --more-time",
            "does": "runs the gates that ran out of time again, with more of it",
            "goes_on": false
          },
          {
            "kind": "retry",
            "command": "nook task retry 1",
            "does": "starts the agent in a new conversation, because it cannot go on: the ID of its last conversation is not known",
            "goes_on": false
          },
          {
            "kind": "recheck",
            "command": "nook task recheck 1",
            "does": "runs the gates again, without the agent",
            "goes_on": false
          },
          {
            "kind": "drop",
            "command": "nook task drop 1",
            "does": "gives the task up, and keeps its branch",
            "goes_on": false
          }
        ]
      },
      "tokens": {
        "total": null,
        "input": null,
        "input_has_cache": false,
        "cache_read": null,
        "cache_written": null,
        "output": null,
        "reasoning": null,
        "cost_micro_usd": null
      },
      "merger": null,
      "merge_holds": [
        {
          "number": 1,
          "what": {
            "by": "unknown"
          }
        },
        {
          "number": 2,
          "what": {
            "by": "unwatched"
          }
        }
      ]
    },
    {
      "id": 2,
      "branch": "feature/login",
      "state": "running",
      "reason": "the worktree is ready",
      "waiting_check": null,
      "held_back_by": [],
      "blocked_by": [],
      "about_earlier": null,
      "priority": "normal",
      "turn": null,
      "activity": null,
      "auto_retries": null,
      "next_start": null,
      "start_failed": null,
      "by_hand": null,
      "has_terminal": false,
      "needs_you": null,
      "tokens": null,
      "merger": null,
      "merge_holds": [
        {
          "number": 16,
          "what": {
            "by": "unknown"
          }
        }
      ]
    }
  ],
  "next": null,
  "issues": null,
  "stop": null,
  "base": {
    "branch": "main",
    "here": "fdc45f2b39e09c11e9dc2da88a5ce0b4be1b25dd",
    "on_github": null,
    "settings": null
  },
  "has_terminal": false
}
```

| Field | Type | Meaning |
| --- | --- | --- |
| `version` | number | The version of the shape. |
| `project` | string | The internal name of the project. It never changes, and it is the name of the project's directories under `~/.nook`. Use it to identify a project. |
| `project_name` | string | The display name of the project. It can change, and other projects may have the same one. |
| `tasks` | array | Every task of the project, ordered by ID. This includes merged, cleaned, and dropped tasks, which the list without `--json` only counts. With `--closed`, only those. |
| `id` | number | The ID of the task. |
| `branch` | string | The branch of the task. |
| `state` | string | `waiting` for other tasks, `queued` for a free slot, `preparing`, `running`, `verifying`, `needs_review`, `passed`, `failed`, `error`, `merged`, `cleaned`, or `dropped`. |
| `reason` | string | Why the task is in that state. For `needs_review`, it has the `detail` of every signal: the first one, and then, if there are others, how many and what they are. For `queued`, it names [space or memory](task-model.md#space-and-memory) only while the machine lacks it. For `dropped`, it has the note of the user, or says that they dropped it, and names the commit with the changes that had not been committed. The wording can change. |
| `waiting_check` | object or null | The check of a `verifying` task that is waiting because [only one exclusive gate](terminal-ui/gates.md#exclusive-gates) runs at a time, or because [memory is short](task-model.md#space-and-memory), or null if none is waiting. The waiting check has not started, so it is not among the `checks` or `logs` of the task. |
| `held_back_by` | array | The tasks that a `waiting` task needs and that are not `passed` or `merged`. Each item has the ID of the `task` and its current `state`. A task that is `cleaned` never passes. Empty for every other task. |
| [`blocked_by`](status-json/issues.md#what-blocks-an-issue) | array | The issues that block the issue of a task [from a label](terminal-ui/issues.md#tasks-from-a-label), as they were when the task started, or as they are now if it has not started. If a task is in `held_back_by` but not here, a person named it. |
| `about_earlier` | string or null | What the user has to know about the [earlier tasks that this one started from](task-model.md#when-an-earlier-task-changes): that one of them now has another commit (with both commits), that its last changes conflict (with the files), or that the pull request waits for them to be merged. Also that the last changes of the [base branch](task-model.md#the-base-branch-before-the-gates) conflict. It is a sentence for a person, and its wording may change. Null if there is nothing to say, if `reason` already says it, and for a task that has not ended or is closed. |
| `priority` | string | The priority that the user or [the labels of its issue](terminal-ui/issues.md#labels-for-the-priority) gave the task: `urgent`, `normal`, or `low`. |
| [`turn`](status-json/turn.md) | object or null | The place of a `waiting` or `queued` task among the tasks that are to start, and whether it needs the user first. Null for every other task. |
| `activity` | object or null | What nook sees of the agent or the check that is running now, or null if neither has started, which includes the time of the setup. |
| [`auto_retries`](status-json/next-start.md) | object or null | How many times nook has retried the task by itself, and how many more retries its settings allow. Null if they allow none. |
| [`next_start`](status-json/next-start.md) | object or null | When and why nook will start a task again by itself after it failed or stopped at a usage limit, or null if it will not. |
| [`start_failed`](status-json/next-start.md) | object or null | Why nook could not start the task by itself when that was due, or null if that did not happen. |
| [`no_resume`](status-json/next-start.md) | string | Why nook does not resume the task by itself. Present only if the task waited for the end of a usage limit and nook does not resume it. |
| [`queued_by`](status-json/next-start.md) | string | Why nook began this run by itself. Present only if it did and the task is `queued` or `waiting`. |
| [`by_hand`](status-json/by-hand.md) | object or null | The commits that the branch of a stopped task has besides `commit`, because somebody committed after the checks. Null if there are none, or if nook has not looked yet. |
| [`needs_you`](status-json/needs-you.md) | object or null | Why the task needs you, where you can see it, and the commands that help, the best one first. Null if it needs nobody, and in the output of any command other than `nook status`. |
| [`tokens`](status-json/tokens.md) | object or null | How many tokens the agents of the task used in all runs together, as far as they told it. Null before the first agent has started. |
| [`merger`](status-json/merger.md) | object or null | Who merges the pull request, nook or you, and why, or who merged it. Null if the settings do not let nook merge by itself and the task is not merged. |
| [`merge_holds`](status-json/merger.md#merge_holds) | array | Everything that keeps nook from merging the task by itself until a person releases it, also if the settings are off. |
| [`next`](status-json/turn.md) | object or null | Next to `tasks`: the task that starts next and why it has not started yet, or null if none is to start. |
| [`issues`](status-json/issues.md) | object or null | Next to `tasks`: how far nook has read the issues of the project, or null if it does not read them or has not tried yet. |
| `stop` | object or null | Next to `tasks`: who [stopped](terminal-ui/projects.md#stopping) the project, why, and when, or null if it is not stopped. |
| `base` | object or null | Next to `tasks`: the base branch here and on GitHub, as far as nook knows. Null if nook cannot read the branch. |
| `has_terminal` | boolean | Next to `tasks`: whether [a terminal of the user](terminal-ui/terminal.md) is open in the clone of the project. In a task: whether one is open in its worktree. |

`base`:

| Field | Type | Meaning |
| --- | --- | --- |
| `branch` | string | The name of the branch. |
| `here` | string | Its last commit here. |
| `on_github` | object or null | Its last `commit` that GitHub named, when nook asked (`asked_at_ms`), how many commits the branch here has that GitHub did not have then (`ahead`), and how many it lacks (`behind`). Null if GitHub has named none yet, or if `take_in_base` is off. |
| `settings` | object or null | Which `nook.toml` counts for [the next task](task-model.md#where-a-task-starts), if the one here does not say the same as the one on GitHub. `from` is `github`, and `newer` says how many commits the `branch` here lacks, or `from` is `here`, and `own` says how many GitHub lacks. |

`stop`:

| Field | Type | Meaning |
| --- | --- | --- |
| `by` | string | `user`, or `nook` if nook stopped the project by itself. |
| `reason` | string or null | Why, or null if the user gave no reason. Its wording may change. |
| `at_ms` | number | When, in milliseconds since 1970 in UTC. |

`activity`, which describes this moment and is not stored:

| Field | Type | Meaning |
| --- | --- | --- |
| `last_output_ms` | number or null | When the agent or the check last printed something, in milliseconds since 1970 in UTC, or null if it has printed nothing yet. Some agents, such as `claude --print`, print nothing until they end. |
| `last_operation_ms` | number or null | When nook last heard that an operation of the agent was starting or had ended, in milliseconds since 1970 in UTC. Null if the agent has reported none, for a check, and in a conversation. The task has been [quiet](terminal-ui/board.md#quiet-or-waiting-for-you) since this or `last_output_ms`, whichever is later. |
| `waits_for_user` | boolean | Whether the agent of a conversation [is waiting for the user](terminal-ui/board.md#whose-turn-it-is). `state` is still `running` then. False if nook cannot tell. |

`waiting_check`:

| Field | Type | Meaning |
| --- | --- | --- |
| `name` | string | The name of the gate. |
| `number`, `total` | number | Which check of the task it is, counted from 1, and how many the task has. |
| `waits_for` | object | The task whose exclusive gate is running now. `task` is its ID. `project` is the internal name of its project, or null if it is in the same project. The value changes when the turn goes to another task that came first. If the check waits because memory is short, the object has only `memory`, which is `true`. |

## One task

```json
{
  "version": 2,
  "project": "app",
  "project_name": "Shop API",
  "task": {
    "id": 1,
    "branch": "nook/1",
    "state": "failed",
    "reason": "checks failed: \"test\" exited with code 101, \"e2e\" timed out after 600s",
    "waiting_check": null,
    "held_back_by": [],
    "blocked_by": [],
    "about_earlier": null,
    "priority": "normal",
    "turn": null,
    "activity": null,
    "auto_retries": null,
    "next_start": null,
    "start_failed": null,
    "by_hand": null,
    "has_terminal": false,
    "needs_you": {
      "causes": [
        {
          "kind": "gate_failed",
          "text": "a gate did not pass",
          "detail": "checks failed: \"test\" exited with code 101, \"e2e\" timed out after 600s",
          "over_at_ms": null,
          "look_at": [
            {
              "type": "log",
              "name": "test",
              "run": 1,
              "files": [
                "/home/dev/.nook/projects/app/logs/1/check-1.stdout",
                "/home/dev/.nook/projects/app/logs/1/check-1.stderr"
              ]
            },
            {
              "type": "log",
              "name": "e2e",
              "run": 1,
              "files": [
                "/home/dev/.nook/projects/app/logs/1/check-2.stdout",
                "/home/dev/.nook/projects/app/logs/1/check-2.stderr"
              ]
            }
          ]
        },
        {
          "kind": "pull_request_conflict",
          "text": "the pull request conflicts with its base branch",
          "detail": "main",
          "over_at_ms": null,
          "look_at": [
            {
              "type": "page",
              "url": "https://github.com/yournook/app/pull/40"
            }
          ]
        },
        {
          "kind": "changes_requested",
          "text": "changes were requested on the pull request",
          "detail": "by mika",
          "over_at_ms": null,
          "look_at": [
            {
              "type": "page",
              "url": "https://github.com/yournook/app/pull/40"
            }
          ]
        },
        {
          "kind": "ci_failed",
          "text": "CI failed",
          "detail": "test",
          "over_at_ms": null,
          "look_at": [
            {
              "type": "log",
              "name": "test",
              "run": null,
              "files": [
                "/home/dev/.nook/projects/app/logs/1/pull-request/2.log"
              ]
            },
            {
              "type": "page",
              "url": "https://github.com/yournook/app/pull/40"
            }
          ]
        }
      ],
      "actions": [
        {
          "kind": "fix",
          "command": "nook task fix 1",
          "does": "gives the agent what is wrong, with the end of the logs",
          "goes_on": true
        },
        {
          "kind": "more_time",
          "command": "nook task recheck 1 --more-time",
          "does": "runs the gates that ran out of time again, with more of it",
          "goes_on": false
        },
        {
          "kind": "retry",
          "command": "nook task retry 1",
          "does": "starts the agent in a new conversation, because it cannot go on: the ID of its last conversation is not known",
          "goes_on": false
        },
        {
          "kind": "recheck",
          "command": "nook task recheck 1",
          "does": "runs the gates again, without the agent",
          "goes_on": false
        },
        {
          "kind": "drop",
          "command": "nook task drop 1",
          "does": "gives the task up, and keeps its branch",
          "goes_on": false
        }
      ]
    },
    "tokens": {
      "total": null,
      "input": null,
      "input_has_cache": false,
      "cache_read": null,
      "cache_written": null,
      "output": null,
      "reasoning": null,
      "cost_micro_usd": null
    },
    "merger": null,
    "merge_holds": [
      {
        "number": 1,
        "what": {
          "by": "unknown"
        }
      },
      {
        "number": 2,
        "what": {
          "by": "unwatched"
        }
      }
    ],
    "worktree": "/home/dev/.nook/worktrees/app/nook-1",
    "agent": "pstack",
    "interactive": false,
    "prompt": "Fix the login",
    "issue": {
      "number": 52,
      "url": "https://github.com/yournook/app/issues/52",
      "title": "Fix the login",
      "body": "It has no limit."
    },
    "issue_change": {
      "state": "open",
      "lost_label": false,
      "has_new_text": false
    },
    "scope": [],
    "agent_prompt": "/pstack:poteto-mode Fix the login",
    "agent_runs": [
      {
        "run": 1,
        "purpose": "first",
        "agent": "pstack",
        "account": null,
        "has_account": false,
        "resumed": false,
        "prompt": "Fix the login",
        "agent_prompt": "/pstack:poteto-mode Fix the login",
        "added": {
          "args": [],
          "variables": [],
          "sandbox": null
        },
        "fix": [],
        "last_message": null,
        "note": null,
        "issue": null,
        "session": null,
        "operations": {
          "source": "no_kind",
          "refused": 0,
          "last_refused": [],
          "log": null
        },
        "tokens": {
          "total": null,
          "input": null,
          "input_has_cache": false,
          "cache_read": null,
          "cache_written": null,
          "output": null,
          "reasoning": null,
          "cost_micro_usd": null
        }
      }
    ],
    "asked": [
      {
        "text": "Fix the login",
        "by": "user",
        "run": 1
      }
    ],
    "start": {
      "commit": "ba5e",
      "contains": []
    },
    "commit": "c0ffee",
    "commits_by_hand": [],
    "has_base_commits": false,
    "worktree_now": {
      "uncommitted": [],
      "more": 0,
      "in_the_way": null,
      "not_known": "the link /home/dev/.nook/worktrees/app cannot be followed: No such file or directory (os error 2); bring back what it leads to, or delete the link if that is gone for good"
    },
    "runs": 1,
    "back_in_run": null,
    "began_again": [],
    "stops": 1,
    "cannot_resume": "the ID of its last conversation is not known",
    "checks": [
      {
        "step": "check-1",
        "run": 1,
        "name": "test",
        "on_fail": "fail",
        "outcome": "failed",
        "exit_code": 101,
        "duration_ms": 12340,
        "commit": "c0ffee",
        "config_commit": "c0f1",
        "env_hash": "e1",
        "timeout_ms": 600000
      },
      {
        "step": "check-2",
        "run": 1,
        "name": "e2e",
        "on_fail": "fail",
        "outcome": "timed_out",
        "exit_code": null,
        "duration_ms": 600000,
        "commit": "c0ffee",
        "config_commit": "c0f1",
        "env_hash": "e1",
        "timeout_ms": 600000
      }
    ],
    "unfinished_checks": [
      {
        "step": "check-3",
        "run": 1,
        "name": "mutants",
        "state": "did_not_run"
      }
    ],
    "limits": [],
    "risk": null,
    "signals": [],
    "decision": null,
    "diff": {
      "base_commit": "ba5e",
      "files": [
        {
          "path": "src/lib.rs",
          "is_new": false,
          "added": 10,
          "deleted": 2
        },
        {
          "path": "logo.png",
          "is_new": true,
          "added": null,
          "deleted": null
        }
      ],
      "skips_ci": false
    },
    "pull_request": {
      "number": 40,
      "url": "https://github.com/yournook/app/pull/40",
      "title": "Fix the login",
      "commit": "c0ffee"
    },
    "pull_request_status": {
      "state": "open",
      "commit": "c0ffee",
      "base": "main",
      "base_commit": "ba5e2",
      "mergeability": {
        "state": "conflict",
        "base_commit": "ba5e2",
        "files": [
          "src/login.rs"
        ]
      },
      "checks": [
        {
          "name": "build",
          "outcome": "passed",
          "url": "https://github.com/yournook/app/actions/runs/1",
          "job": null,
          "proves_nothing": false,
          "log": null
        },
        {
          "name": "test",
          "outcome": "failed",
          "url": "https://github.com/yournook/app/actions/runs/1",
          "job": 2,
          "proves_nothing": true,
          "log": "/home/dev/.nook/projects/app/logs/1/pull-request/2.log"
        }
      ],
      "reviews": [
        {
          "id": "PRR_1",
          "author": "mika",
          "verdict": "changes_requested",
          "is_answered": false
        }
      ],
      "comments": [
        {
          "author": "mika",
          "path": "src/login.rs",
          "line": 12,
          "body": "Why 3?",
          "by_member": true
        }
      ],
      "has_more": false,
      "is_draft": false,
      "rules": "met",
      "checks_registered": true,
      "had_time_for_checks": true,
      "has_checks_to_come": false,
      "has_open_suite": false,
      "is_before_base_moved": false,
      "base_now": null,
      "if_nook_merges": null,
      "merge_queue": {
        "state": "not_queued"
      }
    },
    "pull_request_unreachable": null,
    "push_failed": null,
    "issue_write_failed": null,
    "left_running": [
      {
        "step": "check-1",
        "run": 1,
        "name": "test",
        "processes": [
          {
            "pid": 4242,
            "command": "java GradleDaemon",
            "started": "Fri Dec 25 09:01:02 2026"
          }
        ]
      }
    ],
    "pulled": [],
    "made_by_setup": [],
    "kept_output": [],
    "logs": [
      {
        "step": "agent",
        "run": 1,
        "name": "agent",
        "ended": true,
        "stdout": "/home/dev/.nook/projects/app/logs/1/agent.stdout",
        "stderr": "/home/dev/.nook/projects/app/logs/1/agent.stderr"
      },
      {
        "step": "check-1",
        "run": 1,
        "name": "test",
        "ended": true,
        "stdout": "/home/dev/.nook/projects/app/logs/1/check-1.stdout",
        "stderr": "/home/dev/.nook/projects/app/logs/1/check-1.stderr"
      },
      {
        "step": "check-2",
        "run": 1,
        "name": "e2e",
        "ended": true,
        "stdout": "/home/dev/.nook/projects/app/logs/1/check-2.stdout",
        "stderr": "/home/dev/.nook/projects/app/logs/1/check-2.stderr"
      }
    ]
  }
}
```

`task` has the fields `id`, `branch`, `state`, `reason`, `waiting_check`, `held_back_by`, `blocked_by`, `about_earlier`, `priority`, `turn`, `activity`, `auto_retries`, `next_start`, `start_failed`, `no_resume`, `queued_by`, `by_hand`, `needs_you`, `tokens`, `merger`, and `merge_holds` from the list, and these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `worktree` | string | The worktree directory. It does not exist before the task has started, or after the task was merged, cleaned, or dropped. |
| `agent` | string | The name, in `nook.toml` or `~/.nook/nook.toml`, of the agent of the last run. |
| `interactive` | boolean | Whether the user talks to the agent on a terminal in the last run, as with `nook run --interactive` or in a conversation about a task that has stopped. |
| `prompt` | string or null | What the user wrote for the last run of the agent. For a retry with a text, only that text. For a retry without one, the first prompt again. For a conversation about a task that has stopped, the same as for the previous run. Null if an interactive agent runs without a prompt, and for an [automatic retry](resume.md#automatic-retries). |
| `issue` | object or null | The issue on GitHub that the task was made from, or null if there is none. |
| `issue_change` | object | What has changed on GitHub since the task got the `issue`. nook checks this only while it [reads the issues with the label](terminal-ui/issues.md#tasks-from-a-label), and not after the task is closed. |
| `scope` | array | The patterns of `nook run --scope` for the files that the user expects the task to change, as written. Empty if the user gave none. |
| `agent_prompt` | string or null | The whole text that the agent got in its last run: the `prompt` of the agent with what the user wrote in place of `{task}`, followed by what nook tells an agent that works alone [about notes](terminal-ui/notes.md). For a retry with a text, `{task}` stands for the first prompt, what the user added in earlier retries, and that text, each under a heading. For a conversation about a task that has stopped, what nook told the agent about the task. For a resumed task, what happened since the agent stopped and what the user wrote, without `{task}` and its `prompt`. For an automatic retry, what nook told the agent about the failure. Null before the agent starts, and for an interactive agent without a prompt. |
| [`agent_runs`](status-json/agent-runs.md) | array | Every run of the agent, in order. A recheck has no item. `agent`, `prompt`, and `agent_prompt` above are those of the last item. |
| [`asked`](status-json/asked.md) | array | Each part of what a person asked for, in the order in which it was added, with who wrote it and for which run. |
| `start` | object or null | Where the branch of the task started, or null before nook has created it. |
| `settings_from` | object | Which `nook.toml` of the repository the last run has, in the form of `settings` in `base`. Left out if the one here says the same as the one on GitHub. |
| `commit` | string or null | The commit that the checks verify, or null before it is recorded. Null again when `nook task retry`, `nook task resume`, or a fix starts or queues a new run, when a conversation starts, or when nook asks the agent [to solve a conflict](task-model.md#a-conflict-with-the-base-branch). If a conversation about a passed task or a fix of it ends without changes, the previous commit is back, and so are `risk`, `signals`, `decision`, and `diff`. The same holds for every task if `back_in_run` is not null. |
| [`commits_by_hand`](status-json/by-hand.md) | array | The commits of the task that are not from the agent, or whose origin nook cannot tell. Empty if there are none. |
| [`has_base_commits`](status-json/by-hand.md) | boolean | Whether the task can also have commits of the base branch, because a run continued on a branch that was rebased or that caught up with it. |
| [`worktree_now`](status-json/by-hand.md) | object or null | What is currently not committed in the worktree of a task that has stopped, and what else keeps the checks from running on new commits. Null if there is nothing to say. |
| `runs` | number | How many times the task has run, including the run that is running or queued now. It starts at 1 and goes up by one for each `nook task recheck`, `nook task update`, `nook task retry`, and `nook task resume`, each automatic retry, each resume after a usage limit, each fix, and each conversation about a task that has stopped, even if nothing happened in it. The card on the board shows the same number. |
| `back_in_run` | number or null | The run that `state`, `reason`, and the results of the task are from, if the last run was a conversation in which the user wrote nothing and nothing changed. Null if they are from the last run. |
| `began_again` | array | Why nook began the last run by itself, followed by why it began the checks of that run again [after the daemon stopped unexpectedly](resume.md#after-the-daemon-stopped-unexpectedly). Each is a string for people, and its wording can change. Empty if neither happened. |
| `stops` | number | How many times the task stopped in all its runs, as in [its history](status-json/history.md), which has when and why. |
| `cannot_resume` | string or null | Why [`nook task resume`](resume.md) currently cannot let the agent continue its last conversation, as text for people. Null if it can. nook looks for the record of the conversation and reads the current `nook.toml` each time, so this can change even if the task does not. |
| [`checks`](status-json/checks.md) | array | The checks of every run that have ended, ordered by run and then in the order they ran. Those with `on_fail` `review` run after the others, and only if the others passed. |
| [`unfinished_checks`](status-json/checks.md) | array | The checks of every run that have no result, ordered by run and then in the order they run, which is after the `checks` of the same run. All checks of a run are listed from the moment the first one is about to start, as they are in the configuration of that run. |
| `limits` | array | The time limits that the user set, with `nook task recheck --more-time` or in the terminal UI, for gates of this task that did not finish. Each item has the `name` of the gate and its `timeout_ms`, the last one that the user gave it. They replace `timeout` in `nook.toml` in the later runs of this task. Empty if the user set none. |
| [`risk`](status-json/judgment.md) | object or null | How much harm the changes do if they are wrong, as judged in the last run. Null if a check with `on_fail` `fail` did not pass, or if the checks have not ended. |
| [`signals`](status-json/judgment.md) | array | Why a person has to look at the task although no check failed it, as found in the last run. A new run starts with none. Empty if nothing was found, if a check with `on_fail` `fail` did not pass, or if the checks have not ended. |
| [`decision`](status-json/judgment.md) | object or null | What a person decided about the task with `nook task approve` or `nook task reject`, or null if nobody did. It stays after the task is merged, cleaned, or dropped. Null again after a retry or a fix and during a conversation, because it was about the earlier commit. |
| `diff` | object or null | The changes of all runs of the task, or null before they are recorded. Null again when a retry or a fix starts or is queued, or a conversation starts. |
| [`pull_request`](status-json/pull-request.md) | object or null | The pull request that nook opened or pushed to last, or null if there is none. |
| [`pull_request_status`](status-json/pull-request.md) | object or null | What GitHub last said about `pull_request`, or null if it has not answered yet. A problem with the pull request does not change `state`. |
| [`pull_request_unreachable`](status-json/pull-request.md) | object or null | Why there is no news from GitHub about `pull_request`, or null if GitHub answered the last time that nook asked. |
| [`push_failed`](status-json/pull-request.md) | object or null | Why nook could not push the task or open its pull request [on its own](terminal-ui/pull-requests.md), or null if that did not happen. Null again after the next push to a pull request and after the next run. |
| `issue_write_failed` | string or null | Why nook could not write the state of the task [to its issue](terminal-ui/issues.md#the-state-of-a-task-on-its-issue), or null if it could or if it does not write there. nook tries again, and `state` does not change. |
| [`left_running`](status-json/left-running.md) | array | The steps of every run that left something running when they ended, in the order in which they ended. Empty if nook noticed nothing. |
| `pulled` | array | The branches that moved forward to what the remote has while the agent or the checks of a run were running, so they are [no signal](security-model.md#what-nook-protects). Ordered by run and then by name. If a run had a second agent, because the conversation of the first one was gone, the branches pulled during the first one come first. Each item has the `name` of the ref, such as `refs/heads/main`, and the commits `old` and `new`. Empty if there are none. |
| [`made_by_setup`](status-json/made-by-setup.md) | array | What the setup made and Git does not ignore, sorted by path. Empty if there is nothing. |
| `kept_output` | array | The paths of what nook [took out of the worktree and does not delete](terminal-ui/kept-output.md), because it cannot tell whether you need it. They stay after the task is closed. Empty if there is nothing, or once you have moved or deleted it. |
| `logs` | array | The existing logs of every run, in the order the steps ran. Empty after `nook task delete-logs`, and for a closed task once 20 more were closed. |

`start`:

| Field | Type | Meaning |
| --- | --- | --- |
| `commit` | string | The commit that the branch started at, or the last one that the task has taken in since. |
| `first` | string | The commit that the branch started at, if the task has taken in newer ones of the base branch since. `base` is about this one then. Left out otherwise. |
| `contains` | array | The IDs of the tasks whose changes are in that commit, because [this task needs them](task-model.md#where-a-task-starts). Empty if it needs none. |
| `base` | object | Why it started there, if `commit` is one of the base branch: the `branch`, and `from`. With `from` `github`, `newer` is how many commits the branch here lacked, and `is_from_now` says whether GitHub answered for this start. With `from` `only_on_github`, there is no such branch here, and `is_from_now` says the same. With `from` `here`, `why` is `no_answer`, `own_commits` (with their `count`), `not_on_github`, `no_branch`, or `turned_off`. Left out otherwise. |

`diff`:

| Field | Type | Meaning |
| --- | --- | --- |
| `base_commit` | string | The commit that the changes are counted against: the one that the task started from, or the newest commit of the base branch on GitHub that has been merged into the task since. |
| `skips_ci` | boolean or null | Whether the message of a commit since `base_commit` tells GitHub to run no checks, as with `[skip ci]`. Null if nobody can tell, because a message names an encoding other than UTF-8, has a NUL, or is not UTF-8, or if an older nook recorded the changes, because it did not look. |
| `files` | array | Every changed file. |
| `path` | string | The path of the file, relative to the root of the repository. |
| `is_new` | boolean | Whether the task added the file. A renamed file counts as a deleted file and a new one. |
| `added`, `deleted` | number or null | The number of added and deleted lines, or null for a binary file. |

`issue`, as the agent gets it. It dates from when the task was created. Only a task from a label gets a later text, and only until it starts:

| Field | Type | Meaning |
| --- | --- | --- |
| `number` | number | Its number in the repository. |
| `url` | string | Its page on GitHub. |
| `title` | string | Its title. |
| `body` | string | Its text, without control characters. Empty if it had none. |

`issue_change`:

| Field | Type | Meaning |
| --- | --- | --- |
| `state` | string | `open`, `closed`, `not_planned` if it was closed as not planned or as a duplicate, or `gone` if it was deleted or moved to another repository. |
| `lost_label` | boolean | Whether the issue has lost the label since. It stays true if the issue gets the label again. |
| `has_new_text` | boolean | Whether its title or its text differs from the one in `issue`. |
| `new_blockers` | array | The issues that began to block it only after the task started, each with its `number` and its `repository`. The task does not wait for them. Missing if there are none. |
| `lost_blockers` | array | The same for the issues in `blocked_by` that no longer block it. |

Each item of `logs`:

| Field | Type | Meaning |
| --- | --- | --- |
| `step` | string | In the first run, `setup`, `agent`, `check-<number>`, counted from 1, or `teardown`. In a later run, the same after `run-<run>/`, such as `run-2/agent`. If the daemon stopped during the checks and the next one ran them again, the new ones have `pass-2/` before `check-<number>`, such as `run-2/pass-2/check-1`, and `pass-3/` the next time. A recheck has only checks, and a retry has `setup` only if it prepared the worktree again. Both also have `setup` if nook had [removed build output](security-model.md#what-nook-protects) before. The value is unique among the steps of the task. |
| `run` | number | The run that the step belongs to, counted from 1. |
| `name` | string | The name of the gate for a check, and `setup`, `agent`, or `teardown` otherwise. A check that has just started can briefly have its `step` here. |
| `ended` | boolean | Whether the step has ended, so that its files no longer change. True for every step of an earlier run. |
| `stdout`, `stderr` | string | The files that hold the output of the step, at most 64 MiB each. A file that was cut off at the limit ends with the line `[nook: output over the limit of 64 MiB was cut off here]`. If [a second setup](security-model.md#what-nook-protects) writes to the file, at most 48 MiB of the first one stay, and `[nook: output over 48 MiB was cut off here, to leave room for what follows]` marks the place. |

## The pull request of `nook task pr`

```json
{
  "version": 2,
  "project": "app",
  "project_name": "Shop API",
  "task": {
    "id": 1,
    "branch": "nook/1",
    "state": "passed",
    "reason": "every check passed",
    "waiting_check": null,
    "held_back_by": [],
    "blocked_by": [],
    "about_earlier": null,
    "priority": "normal",
    "turn": null,
    "activity": null,
    "auto_retries": null,
    "next_start": null,
    "start_failed": null,
    "by_hand": null,
    "has_terminal": false,
    "needs_you": null,
    "tokens": {
      "total": null,
      "input": null,
      "input_has_cache": false,
      "cache_read": null,
      "cache_written": null,
      "output": null,
      "reasoning": null,
      "cost_micro_usd": null
    },
    "merger": null,
    "merge_holds": [
      {
        "number": 7,
        "what": {
          "by": "unwatched"
        }
      }
    ]
  },
  "pull_request": {
    "number": 1,
    "url": "https://github.com/yournook/app/pull/1",
    "title": "Fix the login",
    "commit": "c0ffee"
  }
}
```

`task` has the same fields as an item of `tasks` in [the list](#all-tasks). `pull_request` has the fields of `pull_request` of [one task](#one-task). It is the new pull request, or the open one that the commits went to. `title` is its title on GitHub. If the pull request was already open, that is not the one from `--title`.
