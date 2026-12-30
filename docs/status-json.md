# JSON output of `nook status` and `nook task pr`

`nook status --json` prints the tasks of the current project as one JSON object. `nook status <task-id> --json` prints one task with its results. `nook task pr <task-id> --json` prints [the pull request](#the-pull-request-of-nook-task-pr) that has the commits of the task. `nook run --file <path> --json` prints [the tasks that it created](task-files.md#json), `nook task history <task-id> --json` [when and why a task stopped](status-json/history.md), `nook project history --json` [when and why a project was stopped](status-json/project-history.md), `nook lead status --json` [how the leads stand](status-json/lead.md), and `nook account list --json` [the accounts of the agents](status-json/accounts.md). The tests in `status.rs` and `pull_request.rs` in `crates/nook-cli/tests` compare the examples on this page with the real output.

## Version

`version` is the version of the shape, now 2. It is raised when a field is removed, is renamed, or changes its meaning. New fields, and new values of `state`, `outcome`, `kind`, and `type`, can appear without a new version, so ignore fields that you do not know.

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
      "from_file": null,
      "by_hand": null,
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
            "kind": "ci_cut_off",
            "text": "CI did not finish",
            "detail": "cut off 2 times, maybe by the code: test",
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
            "kind": "rerun_ci",
            "command": "nook task rerun-ci 1",
            "does": "runs the checks on GitHub again",
            "goes_on": false
          },
          {
            "kind": "drop",
            "command": "nook task drop 1",
            "does": "gives the task up, and keeps its branch",
            "goes_on": false
          }
        ]
      }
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
      "from_file": null,
      "by_hand": null,
      "needs_you": null
    }
  ],
  "next": null,
  "issues": null,
  "stop": null,
  "retry_stop": null,
  "disk": {
    "worktrees": 1,
    "incomplete": 1,
    "bytes": 0,
    "reclaimable_bytes": 0,
    "reclaimable_unknown": 0,
    "oldest_measured_at_ms": null
  }
}
```

| Field | Type | Meaning |
| --- | --- | --- |
| `version` | number | The version of the shape. |
| `project` | string | The internal name of the project. It never changes, and it is the name of the project's directories under `~/.nook`. Use it to identify a project. |
| `project_name` | string | The name that is shown for the project. It can change, and other projects may have the same one. |
| `tasks` | array | Every task of the project, ordered by ID. Merged, cleaned, and dropped tasks are included, although the list without `--json` only counts them. With `--closed`, only those. |
| `id` | number | The ID of the task. |
| `branch` | string | The branch of the task. |
| `state` | string | `waiting` for other tasks, `queued` for a free slot, `preparing`, `running`, `verifying`, `needs_review`, `passed`, `failed`, `error`, `merged`, `cleaned`, or `dropped`. |
| `reason` | string | Why the task is in that state. For `needs_review`, it contains the `detail` of every signal. For `queued`, it names [space or memory](task-model.md#space-and-memory) only while the machine lacks it. For `dropped`, it is the note of the user, or that they dropped it, and the commit with the changes that were not committed before. The wording can change. |
| `waiting_check` | object or null | The check of a `verifying` task that waits because [only one exclusive gate](terminal-ui/gates.md#exclusive-gates) runs at a time, or because [memory is short](task-model.md#space-and-memory), or null if none waits. The check that waits has not started, so it is not among the `checks` or `logs` of the task. |
| `held_back_by` | array | The tasks that a `waiting` task needs and that are not `passed` or `merged`. Each has the ID of the `task` and the `state` that it is in now. A task that is `cleaned` never passes. Empty for every other task. |
| [`blocked_by`](status-json/issues.md#what-blocks-an-issue) | array | The issues that block the issue of a task [from a label](terminal-ui/issues.md#tasks-from-a-label), as they were when it started, or as they are now if it has not. A task in `held_back_by` that is not in here is one that a person named. |
| `about_earlier` | string or null | What the user has to know about the [earlier tasks that this one started from](task-model.md#when-an-earlier-task-changes): that one has another commit now, with both commits, that its last changes conflict, with the files, or that the pull request waits for their merge. Also that the last changes of the [base branch](task-model.md#the-base-branch-before-the-gates) conflict, or that a task that this one [took in](task-model.md#a-task-whose-pull-request-merges-by-itself) changed its mind. It is a sentence for a person, and its wording may change. Null if there is nothing to say, if `reason` says it already, and for a task that has not ended or is closed. |
| `priority` | string | The priority that the user or [the labels of its issue](terminal-ui/issues.md#labels-for-the-priority) gave the task: `urgent`, `normal`, or `low`. |
| [`turn`](status-json/turn.md) | object or null | Where a `waiting` or `queued` task is among those that are to start, and whether it needs the user first. Null for every other task. |
| `activity` | object or null | What Nook sees of the agent or the check that runs now, or null if neither has started, also during the setup. |
| [`auto_retries`](status-json/next-start.md) | object or null | How many times Nook has retried the task by itself, and how many more its settings allow. Null if they allow none. |
| [`next_start`](status-json/next-start.md) | object or null | When and why Nook starts a task again by itself that has failed or stopped at a usage limit, or null if it does not. |
| [`start_failed`](status-json/next-start.md) | object or null | Why Nook could not start the task by itself when that was due, or null if that did not happen. |
| [`no_resume`](status-json/next-start.md) | string | Only if the task waited for the end of a usage limit and Nook does not resume it by itself: why. |
| [`queued_by`](status-json/next-start.md) | string | Only if the task is `queued` or `waiting` and Nook began that run by itself: why. |
| `from_file` | object or null | The [file](task-files.md#giving-a-file-again) that the task was created from: its `path` from the root of the repository, and the `name` of the task in it, or null if it has none. Null if there is no such file, if it is outside of the repository, if the task is from before Nook recorded this, and if the file dropped the task. |
| [`by_hand`](status-json/by-hand.md) | object or null | The commits that the branch of a task that has stopped has besides `commit`, because somebody committed after the checks. Null if there are none, or if Nook has not looked yet. |
| [`needs_you`](status-json/needs-you.md) | object or null | Why the task needs you, where you can see it, and the commands that help, the best one first. Null if it needs nobody, and in the answer of any command other than `nook status`. |
| [`next`](status-json/turn.md) | object or null | Next to `tasks`, the task that starts next and why it has not started yet, or null if none is to start. |
| [`issues`](status-json/issues.md) | object or null | Next to `tasks`, how far Nook has read the issues of the project, or null if it does not read them, or has not tried yet. |
| `stop` | object or null | Next to `tasks`, that the project is [stopped](terminal-ui/projects.md#stopping), or null if it is not. |
| [`retry_stop`](status-json/next-start.md) | object or null | Next to `tasks`, that the [automatic retries of the project are stopped](terminal-ui/stopped-retries.md), or null if they are not. A task has a field of this name only if this holds back its next start. |
| [`disk`](status-json/disk.md) | object or null | Next to `tasks`, what the worktrees of all tasks of the project take on the disk. Also with `--closed`, it is about all of them. Null if Nook could not find the worktrees. |

`stop`:

| Field | Type | Meaning |
| --- | --- | --- |
| `by` | string | `user`, or `nook` if Nook stopped the project by itself. |
| `reason` | string or null | Why, or null if the user gave no reason. Its wording may change. |
| `at_ms` | number | When, in milliseconds since 1970 in UTC. |

`activity`, which is about this moment. Nook does not keep it:

| Field | Type | Meaning |
| --- | --- | --- |
| `last_output_ms` | number or null | When it last printed something, in milliseconds since 1970 in UTC, or null if it has printed nothing yet. Some agents, such as `claude --print`, print nothing until they end. |
| `last_operation_ms` | number or null | When Nook last heard that an operation of the agent starts or has ended, in milliseconds since 1970 in UTC. Null if the agent has told of none, for a check, and in a conversation. The task is [quiet](terminal-ui/board.md#quiet-or-waiting-for-you) since the later one of this and `last_output_ms`. |
| `waits_for_user` | boolean | Whether the agent of a conversation [waits for the user](terminal-ui/board.md#whose-turn-it-is). `state` is `running` nevertheless. False if Nook cannot tell. |

`waiting_check`:

| Field | Type | Meaning |
| --- | --- | --- |
| `name` | string | The name of the gate. |
| `number`, `total` | number | Which check of the task it is, from 1, and how many the task has. |
| `waits_for` | object | The task whose exclusive gate runs now. `task` is its ID, and is missing if `nook init` is trying the gates of a project. `project` is the internal name of its project, or null if it is in the same project. It changes when the turn goes to another task that came first. If the check waits because memory is short, the object has only `memory`, which is `true`. |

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
    "from_file": null,
    "by_hand": null,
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
          "kind": "ci_cut_off",
          "text": "CI did not finish",
          "detail": "cut off 2 times, maybe by the code: test",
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
          "kind": "rerun_ci",
          "command": "nook task rerun-ci 1",
          "does": "runs the checks on GitHub again",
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
    "reach": null,
    "by_lead": null,
    "agent_prompt": "/pstack:poteto-mode Fix the login",
    "agent_runs": [
      {
        "run": 1,
        "agent": "pstack",
        "account": null,
        "has_account": false,
        "repositories": null,
        "repositories_changed": null,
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
        "gates_during": null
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
      "not_known": "the link /home/dev/.nook/worktrees/app cannot be followed: No such file or directory (os error 2); bring back what it leads to, or delete the link if that is gone for good",
      "push_waits": null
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
      ]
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
          "log": null
        },
        {
          "name": "test",
          "outcome": "cut_off",
          "url": "https://github.com/yournook/app/actions/runs/1",
          "job": 2,
          "log": "/home/dev/.nook/projects/app/logs/1/pull-request/2.log",
          "job_end": {
            "run": 1,
            "how": "cut_off",
            "step": "Run the tests",
            "seconds": 754,
            "cut_off_before": [
              731
            ]
          }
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
      "checks_registered": true
    },
    "pull_request_unreachable": null,
    "ci_reruns": [],
    "closing_rules": [],
    "drop_rules": [],
    "takes_a_comment": false,
    "rule_put_off": null,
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
    "disk": null,
    "conflicts": {
      "looked_at_ms": null,
      "not_known": "Nook has not looked since its daemon started",
      "with": []
    },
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

`task` has the fields `id`, `branch`, `state`, `reason`, `waiting_check`, `held_back_by`, `blocked_by`, `about_earlier`, `priority`, `turn`, `activity`, `auto_retries`, `next_start`, `start_failed`, `no_resume`, `queued_by`, `from_file`, `by_hand`, and `needs_you` from the list, and these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `worktree` | string | The worktree directory. It does not exist before the task has started or after the task was merged, cleaned, or dropped. |
| `agent` | string | The name of the agent of its last run, in `nook.toml` or `~/.nook/nook.toml`. |
| `interactive` | boolean | Whether the user talks to the agent on a terminal in its last run, as with `nook run --interactive` or in a conversation about a task that has stopped. |
| `prompt` | string or null | What the user wrote for the last run of the agent. For a retry with a text, only that text, and for a retry without one, the first prompt again. For a conversation about a task that has stopped, the same as for the run before. Or null if an interactive agent runs without a prompt, and for an [automatic retry](resume.md#automatic-retries). |
| `issue` | object or null | The issue on GitHub that the task was made from, or null if there is none. |
| `issue_change` | object | What has changed on GitHub since the task got the `issue`. Nook looks only while it [reads the issues with the label](terminal-ui/issues.md#tasks-from-a-label), and not after the task is closed. |
| `scope` | array | The patterns of `nook run --scope` for the files that the user expects the task to change, as written. Empty if the user gave none. |
| [`reach`](status-json/reach.md) | object or null | The projects that the agents of the task can read, or null if that is only its own, as for nearly every task. |
| [`by_lead`](status-json/lead.md#the-task-of-a-lead) | object or null | The [lead](lead.md#making-a-task) that made the task, or null if none did. |
| `agent_prompt` | string or null | The whole text that the agent got in its last run: the `prompt` of the agent with what the user wrote in place of `{task}`, then what Nook tells it about [the other projects](terminal-ui/reach.md) that it reads, if there are any, and then what Nook tells an agent that works alone [about notes](terminal-ui/notes.md). For a retry with a text, `{task}` stands for the first prompt, what the user added in earlier retries, and that text, each under a heading. For a conversation about a task that has stopped, what Nook told the agent about the task. For a resumed task, what happened since the agent stopped and what the user wrote, without `{task}` and its `prompt`. For an automatic retry, what Nook told the agent about the failure. Null before the agent starts, and for an interactive agent without a prompt. |
| [`agent_runs`](status-json/agent-runs.md) | array | Every run of the agent, in order. A run that is a recheck has no item. `agent`, `prompt`, and `agent_prompt` above are those of the last item. |
| [`asked`](status-json/asked.md) | array | Each part of what a person asked for, in the order in which it was added, with who wrote it and for which run. |
| `start` | object or null | Where the branch of the task started, or null before Nook has created it. |
| `commit` | string or null | The commit that the checks verify, or null before it is recorded. Null again when `nook task retry`, `nook task resume`, or a fix starts or queues a new run, a conversation starts, or Nook asks the agent [to solve a conflict](task-model.md#a-conflict-with-the-base-branch). If a conversation about a passed task or a fix of it ends and nothing changed, it is the one from before again, and so are `risk`, `signals`, `decision`, and `diff`. The same holds for every task if `back_in_run` is not null. |
| [`commits_by_hand`](status-json/by-hand.md) | array | The commits of the task that are not from the agent, or of which Nook cannot tell. Empty if there are none. |
| [`has_base_commits`](status-json/by-hand.md) | boolean | Whether the task can also have commits of the base branch, because a run went on with a branch that was rebased or that caught up with it. |
| [`worktree_now`](status-json/by-hand.md) | object or null | What is not committed in the worktree of a task that has stopped, and what else keeps the checks from running on new commits, as of now. Null if there is nothing to say. |
| `runs` | number | How many times the task has run, counting the one that runs or is queued now. 1 at first, and one more for each `nook task recheck`, each `nook task update`, each `nook task retry`, each `nook task resume`, each automatic retry, each resume after a usage limit, each fix, and each conversation about a task that has stopped, also if nothing happened in it. The card on the board shows the same number. |
| `back_in_run` | number or null | The run that `state`, `reason`, and the results of the task are from, if the last run was a conversation in which the user wrote nothing and nothing changed. Null if they are from the last run. |
| `began_again` | array | Why Nook began the last run by itself, and then why it began the checks of that run again [after the daemon stopped unexpectedly](resume.md#after-the-daemon-stopped-unexpectedly). Each is a string for people, whose wording can change. Empty if neither happened. |
| `stops` | number | How many times the task stopped in all its runs, as in [its history](status-json/history.md), which has when and why. |
| `cannot_resume` | string or null | Why [`nook task resume`](resume.md) cannot let the agent go on in its last conversation now, for people. Null if it can, also for a task in the queue whose [automatic retry is held back](terminal-ui/stopped-retries.md#retrying-one-task). Nook looks for the record of the conversation and reads the present `nook.toml` each time, so this can change without a change of the task. |
| [`checks`](status-json/checks.md) | array | The checks that have ended in every run, ordered by run and then in the order they ran. Those with `on_fail` `review` run after the others, and only if the others passed. |
| [`unfinished_checks`](status-json/checks.md) | array | The checks that have no result in every run, ordered by run and then in the order they run, which is after the `checks` of the same run. A run has all of its checks from the moment when the first one is about to start, as they are in the configuration of that run. |
| `limits` | array | The limits that the user gave gates of this task that did not finish, with `nook task recheck --more-time` or in the terminal UI. Each item has the `name` of the gate and its `timeout_ms`, the last one that the user gave it. They apply to the later runs of this task in place of `timeout` in `nook.toml`. Empty if the user gave none. |
| [`risk`](status-json/judgment.md) | object or null | How much harm the changes do if they are wrong. As judged in the last run. Null if a check with `on_fail` `fail` did not pass, or if the checks have not ended. |
| [`signals`](status-json/judgment.md) | array | Why a person has to look at the task although no check failed it, as found in the last run. A new run starts with none. Empty if nothing was found, if a check with `on_fail` `fail` did not pass, or if the checks have not ended. |
| [`decision`](status-json/judgment.md) | object or null | What a person decided about the task with `nook task approve` or `nook task reject`, or null if nobody did. It stays after the task is merged, cleaned, or dropped. Null again after a retry or a fix and while a conversation goes on, because it was about the earlier commit. |
| `diff` | object or null | The changes of all runs of the task, or null before they are recorded. Null again when a retry or a fix starts or is queued, or a conversation starts. |
| [`pull_request`](status-json/pull-request.md) | object or null | The pull request that Nook opened or pushed to last, or null if there is none. |
| [`pull_request_status`](status-json/pull-request.md) | object or null | What GitHub said about `pull_request` last, or null if it has not answered yet. A problem of the pull request does not change `state`. |
| [`pull_request_unreachable`](status-json/pull-request.md) | object or null | Why GitHub does not say anything new about `pull_request`, or null if it answered the last time that Nook asked. |
| [`ci_reruns`](status-json/pull-request.md) | array | Each time that the user had checks of the pull request [run again on GitHub](terminal-ui/rerun-ci.md), the first one first. It stays when the checks have passed since, and after a later commit. Empty if that never happened. |
| [`closing_rules`](status-json/pull-request.md) | array | What [the rules about a closed pull request](terminal-ui/closed-pull-requests.md) did, the first one first: each time that one dropped the task or had it done again, or would have and left it to a person. It stays after a retry and after the task is closed. Empty if that never happened. |
| [`drop_rules`](status-json/pull-request.md) | array | The rules that Nook looks for because the pull request was closed, nobody has decided about it, and nothing runs in the task. One with `refused` true cannot drop the task anymore. Empty if that is not so. |
| `takes_a_comment` | boolean | Whether Nook does the task again if somebody with rights writes [`/nook retry`](terminal-ui/closed-pull-requests.md#do-the-task-again-with-a-comment) on the closed pull request now. False if a comment did that before, or if a person has to decide first. |
| `rule_put_off` | string or null | What keeps the rules about a closed pull request from deciding now, for people: GitHub could not say something, a drop or a retry did not work or would have had to wait, or Nook could not record that a drop was refused. Nook tries again. It can also be there while something runs in the task and `drop_rules` is empty. Null if nothing does. |
| [`push_failed`](status-json/pull-request.md) | object or null | Why Nook could not push the task or open its pull request [on its own](terminal-ui/pull-requests.md), or null if that did not happen. Null again after the next push to a pull request and after the next run. |
| `issue_write_failed` | string or null | Why Nook could not write the state of the task [to its issue](terminal-ui/issues.md#the-state-of-a-task-on-its-issue), or null if it could or if it does not write there. It can be about an earlier issue that the task has left, and then names it. Nook tries again, and `state` does not change. |
| [`left_running`](status-json/left-running.md) | array | The steps of every run that left something running when they ended, in the order in which they ended. Empty if Nook noticed nothing. |
| `pulled` | array | The branches that moved forward to what the remote has while the agent or the checks of a run went on, so that they are [no signal](security-model.md#what-nook-protects). Ordered by run and then by name. If a run had a second agent, because the conversation of the first one was gone, the branches that were pulled during the first one come first. Each item has the `name` of the ref, such as `refs/heads/main`, and the commits `old` and `new`. Empty if there are none. |
| [`made_by_setup`](status-json/made-by-setup.md) | array | What the setup made and Git does not ignore, sorted by path. Empty if there is nothing. |
| [`disk`](status-json/disk.md) | object or null | What the worktree of the task took on the disk when Nook measured it last, or null if it has none or was not measured yet, also not since Nook removed output from it. |
| [`conflicts`](status-json/conflicts.md) | object or null | What is known about conflicts of the task with other tasks and with the base branch, or null if it has nothing that could conflict. |
| `kept_output` | array | The paths of what Nook [took out of the worktree and does not delete](terminal-ui/disk.md#what-nook-took-out-and-keeps), because it cannot tell whether you need it. It stays after the task is closed. Empty if there is nothing, also once you have moved it away or deleted it. |
| `logs` | array | The logs that exist in every run, in the order the steps ran. Empty after `nook task delete-logs`, and for a closed task once 20 more were closed. |

`start`:

| Field | Type | Meaning |
| --- | --- | --- |
| `commit` | string | The commit that the branch started at. |
| `contains` | array | The IDs of the tasks whose changes that commit has, because [this one needs them](task-model.md#where-a-task-starts). Empty if it needs none. |

`diff`:

| Field | Type | Meaning |
| --- | --- | --- |
| `base_commit` | string | The commit that the changes are counted against: the one that the task started from, or the newest one of the base branch on GitHub that was merged into the task since. |
| `files` | array | Every changed file. |
| `path` | string | The path of the file, relative to the root of the repository. |
| `is_new` | boolean | Whether the task added the file. A renamed file is a deleted and a new one. |
| `added`, `deleted` | number or null | The number of added and deleted lines, or null for a binary file. |

`issue`, as the agent gets it. It is from when the task was created. Only a task from a label gets a later text, and only until it starts:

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
| `lost_label` | boolean | Whether it has lost the label since. It stays true if the issue gets the label again. |
| `has_new_text` | boolean | Whether its title or its text is another one than in `issue`. |
| `new_blockers` | array | The issues that block it only since the task started, each with its `number` and its `repository`. The task does not wait for them. Missing if there are none. |
| `lost_blockers` | array | The same for the issues in `blocked_by` that do not block it any more. |

Each item of `logs`:

| Field | Type | Meaning |
| --- | --- | --- |
| `step` | string | `setup`, `agent`, `check-<number>`, counted from 1, or `teardown`, in the first run. In a later run, the same after `run-<run>/`, such as `run-2/agent`. If the daemon stopped during the checks and the next one ran them again, the new ones have `pass-2/` before `check-<number>`, such as `run-2/pass-2/check-1`, and `pass-3/` the next time. A recheck has only checks, and a retry has `setup` only if it prepared the worktree again. Both also have `setup` if Nook had [removed build output](security-model.md#what-nook-protects) before. It is unique among the steps of the task. |
| `run` | number | The run that the step belongs to, from 1. |
| `name` | string | The name of the gate for a check, and `setup`, `agent`, or `teardown` otherwise. For a moment, a check that has just started can have its `step` here. |
| `ended` | boolean | Whether the step has ended, so that its files no longer change. Every step of an earlier run has. |
| `stdout`, `stderr` | string | The files that hold the output of the step, at most 64 MiB each. A file that was cut off there ends with the line `[nook: output over the limit of 64 MiB was cut off here]`. If [a second setup](security-model.md#what-nook-protects) writes to the file, at most 48 MiB of the first one stay, and `[nook: output over 48 MiB was cut off here, to leave room for what follows]` marks the place. |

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
    "from_file": null,
    "by_hand": null,
    "needs_you": null
  },
  "pull_request": {
    "number": 1,
    "url": "https://github.com/yournook/app/pull/1",
    "title": "Fix the login",
    "commit": "c0ffee"
  }
}
```

`task` has the same fields as an item of `tasks` in [the list](#all-tasks). `pull_request` has the fields of `pull_request` of [one task](#one-task). It is the new pull request, or the open one that the commits went to. `title` is the title that it has on GitHub, which is not that of `--title` if the pull request was open before.
