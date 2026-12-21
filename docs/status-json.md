# JSON output of `nook status` and `nook task pr`

`nook status --json` prints the tasks of the current project as one JSON object. `nook status <task-id> --json` prints one task with its results. `nook task pr <task-id> --json` prints [the pull request](#the-pull-request-of-nook-task-pr) that has the commits of the task. The tests in `status.rs` and `pull_request.rs` in `crates/nook-cli/tests` compare the examples on this page with the real output.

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
      "activity": null
    },
    {
      "id": 2,
      "branch": "feature/login",
      "state": "running",
      "reason": "the worktree is ready",
      "waiting_check": null,
      "activity": null
    }
  ]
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
| `state` | string | `queued`, `preparing`, `running`, `verifying`, `needs_review`, `passed`, `failed`, `error`, `merged`, `cleaned`, or `dropped`. |
| `reason` | string | Why the task is in that state. For `needs_review`, it contains the `detail` of every signal. For `dropped`, it is the note of the user, or that they dropped it, and the commit with the changes that were not committed before. The wording can change. |
| `waiting_check` | object or null | The check of a `verifying` task that waits because [only one exclusive gate](terminal-ui.md#exclusive-gates) runs at a time, or null if none waits. The check that waits has not started, so it is not among the `checks` or `logs` of the task. |
| `activity` | object or null | What Nook sees of the agent or the check that runs now, or null if neither has started, also during the setup. |

`activity`, which is about this moment. Nook does not keep it:

| Field | Type | Meaning |
| --- | --- | --- |
| `last_output_ms` | number or null | When it last printed something, in milliseconds since 1970 in UTC, or null if it has printed nothing yet. Some agents, such as `claude --print`, print nothing until they end. |
| `waits_for_user` | boolean | Whether the agent of a conversation [waits for the user](terminal-ui.md#whose-turn-it-is). `state` is `running` nevertheless. False if Nook cannot tell. |

`waiting_check`:

| Field | Type | Meaning |
| --- | --- | --- |
| `name` | string | The name of the gate. |
| `number`, `total` | number | Which check of the task it is, from 1, and how many the task has. |
| `waits_for` | object | The task whose exclusive gate runs now. `task` is its ID. `project` is the internal name of its project, or null if it is in the same project. It changes when the turn goes to another task that came first. |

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
    "activity": null,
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
    "scope": [],
    "agent_prompt": "/pstack:poteto-mode Fix the login",
    "agent_runs": [
      {
        "run": 1,
        "agent": "pstack",
        "prompt": "Fix the login",
        "agent_prompt": "/pstack:poteto-mode Fix the login",
        "fix": [],
        "last_message": null,
        "note": null,
        "issue": null
      }
    ],
    "commit": "c0ffee",
    "runs": 1,
    "back_in_run": null,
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
          "added": 10,
          "deleted": 2
        },
        {
          "path": "logo.png",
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
          "outcome": "failed",
          "url": "https://github.com/yournook/app/actions/runs/1",
          "job": 2,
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
      "checks_registered": true
    },
    "pull_request_unreachable": null,
    "push_failed": null,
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

`task` has the fields `id`, `branch`, `state`, `reason`, `waiting_check`, and `activity` from the list, and these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `worktree` | string | The worktree directory. It does not exist before the task has started or after the task was merged, cleaned, or dropped. |
| `agent` | string or null | The name of the agent of its last run, in `nook.toml` or `~/.nook/nook.toml`, or null if the task was created before Nook recorded it and has not started since. |
| `interactive` | boolean | Whether the user talks to the agent on a terminal in its last run, as with `nook run --interactive` or in a conversation about a task that has stopped. |
| `prompt` | string or null | What the user wrote for the last run of the agent. For a retry with a text, only that text, and for a retry without one, the first prompt again. For a conversation about a task that has stopped, the same as for the run before. Or null if an interactive agent runs without a prompt, or if the task was created before Nook recorded it. |
| `issue` | object or null | The issue on GitHub that the user started the task from, or null if there is none. |
| `scope` | array | The patterns of `nook run --scope` for the files that the user expects the task to change, as written. Empty if the user gave none. |
| `agent_prompt` | string or null | The whole text that the agent got in its last run: the `prompt` of the agent with what the user wrote in place of `{task}`, and then what Nook tells an agent that works alone [about notes](terminal-ui.md#what-the-agent-tells-you). For a retry with a text, `{task}` stands for the first prompt, what the user added in earlier retries, and that text, each under a heading. For a conversation about a task that has stopped, what Nook told the agent about the task. Null before the agent starts, for an interactive agent without a prompt, and for a task that ran before Nook recorded it. |
| `agent_runs` | array | Every run of the agent, in order. A run that is a recheck has no item. `agent`, `prompt`, and `agent_prompt` above are those of the last item. |
| `commit` | string or null | The commit that the checks verify, or null before it is recorded. Null again when `nook task retry` or a fix starts or queues a new run, or a conversation starts. If a conversation about a passed task or a fix of it ends and nothing changed, it is the one from before again, and so are `risk`, `signals`, `decision`, and `diff`. The same holds for every task if `back_in_run` is not null. |
| `runs` | number | How many times the task has run, counting the one that runs or is queued now. 1 at first, and one more for each `nook task recheck`, each `nook task retry`, each fix, and each conversation about a task that has stopped, also if nothing happened in it. The card on the board shows the same number. |
| `back_in_run` | number or null | The run that `state`, `reason`, and the results of the task are from, if the last run was a conversation in which the user wrote nothing and nothing changed. Null if they are from the last run. |
| `checks` | array | The checks that have ended in every run, ordered by run and then in the order they ran. Those with `on_fail` `review` run after the others, and only if the others passed. |
| `unfinished_checks` | array | The checks that have no result in every run, ordered by run and then in the order they run, which is after the `checks` of the same run. A run has all of its checks from the moment when the first one is about to start, as they are in the configuration of that run. A run from before Nook recorded them has none. |
| `limits` | array | The limits that the user gave gates of this task that did not finish, with `nook task recheck --more-time` or in the terminal UI. Each item has the `name` of the gate and its `timeout_ms`, the last one that the user gave it. They apply to the later runs of this task in place of `timeout` in `nook.toml`. Empty if the user gave none. |
| `risk` | object or null | How much harm the changes do if they are wrong. As judged in the last run. Null if a check with `on_fail` `fail` did not pass, if the checks have not ended, or if the task was checked before Nook recorded it. |
| `signals` | array | Why a person has to look at the task although no check failed it, as found in the last run. A new run starts with none. Empty if nothing was found, if a check with `on_fail` `fail` did not pass, or if the checks have not ended. |
| `decision` | object or null | What a person decided about the task with `nook task approve` or `nook task reject`, or null if nobody did. It stays after the task is merged, cleaned, or dropped. Null again after a retry or a fix and while a conversation goes on, because it was about the earlier commit. |
| `diff` | object or null | The changes of all runs of the task, or null before they are recorded. Null again when a retry or a fix starts or is queued, or a conversation starts. |
| `pull_request` | object or null | The pull request that Nook opened or pushed to last, or null if there is none. |
| `pull_request_status` | object or null | What GitHub said about `pull_request` last, or null if it has not answered yet. A problem of the pull request does not change `state`. |
| `pull_request_unreachable` | object or null | Why GitHub does not say anything new about `pull_request`, or null if it answered the last time that Nook asked. |
| `push_failed` | object or null | Why Nook could not push the task or open its pull request [on its own](terminal-ui.md#pull-requests), or null if that did not happen. Null again after the next push to a pull request and after the next run. |
| `logs` | array | The logs that exist in every run, in the order the steps ran. Empty after `nook task delete-logs`. |

Each item of `agent_runs`:

| Field | Type | Meaning |
| --- | --- | --- |
| `run` | number | The run of the task, from 1. |
| `agent`, `prompt`, `agent_prompt` | string or null | As the fields of `task` with the same names, for this run. |
| `fix` | array | What the agent was to fix, if the user let it fix something in the terminal UI, and empty otherwise. `prompt` is then the one that the user confirmed. Each item has a `kind`: `gate_not_passed` or `check_failed` with the `name` of the gate or the check, `conflict` with the `base` branch, `changes_requested` with `by`, the people who request them, or `closed`. |
| `last_message` | object or null | The end of what the agent printed. Null before it has ended, if it printed nothing, after `nook task delete-logs`, and for a run in which the user talked to it. |
| `note` | object or null | What the agent [left for the user](terminal-ui.md#what-the-agent-tells-you) in its last message, or null if it left nothing. It stays when the logs are deleted. |
| `issue` | object or null | The issue that the user [opened on GitHub from the note](terminal-ui.md#an-issue-from-a-note), with its `number` and `url`, or null if they did not. Nook opens at most one for each note. |

`last_message` and `note` hold what the agent wrote, which can be wrong. Escape sequences and control characters other than line breaks are removed, but characters that change the direction of text are not. Both have these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `text` | string | The text, at most 16 KiB of a last message and 4 KiB of a note. |
| `is_cut` | boolean | Whether there was more: before a last message, or after the text of a note. |
| `is_complete` | boolean | Only of a note: whether the agent marked its beginning and its end. If not, what is in `text` is a guess. |

Each item of `checks`:

| Field | Type | Meaning |
| --- | --- | --- |
| `step` | string | The step that ran the check, such as `check-1`, or `run-2/check-1` in the second run. It is unique among the steps of the task. The item of `logs` with the same `step`, if it exists, holds its output. |
| `run` | number | The run that the check belongs to, from 1. |
| `name` | string | The name of the gate in `nook.toml` or `~/.nook/nook.toml`. |
| `on_fail` | string | What happens if the check does not pass. `fail`: the task fails. `review`: a person has to look at the task. |
| `outcome` | string | `passed`, `failed`, or `timed_out`. |
| `exit_code` | number or null | The exit code, or null if the check timed out or was killed by a signal. |
| `duration_ms` | number | How long the check ran, in milliseconds. |
| `commit` | string | The commit that the check ran against. |
| `config_commit` | string | The commit that the `nook.toml` of the repository was read from, or that has none. `~/.nook/nook.toml` is in no commit. It can differ from `base_commit` of `diff`, for example when `worktree.base` is set. |
| `env_hash` | string | A hash of the environment that the check ran with. |
| `timeout_ms` | number | Only if it is known: the limit that the check ran with, in milliseconds. A check that reached it has the `outcome` `timed_out`. Missing for a check from before Nook recorded it. |
| `taken_from` | number | Only if the check did not run in this run: the run whose result it keeps. When the user gives gates more time, the others keep the results that they had on the same commit, command, and environment. |

Each item of `unfinished_checks`:

| Field | Type | Meaning |
| --- | --- | --- |
| `step` | string | The step that runs the check, as in an item of `checks`. A check that was never started has no item in `logs`. |
| `run` | number | The run that the check belongs to, from 1. |
| `name` | string | The name of the gate in the `nook.toml` or `~/.nook/nook.toml` that the run uses. |
| `state` | string | Why it has no result. `running`: it runs now. `stopped`: it was started, and the run ended before it did. `waiting`: it is the `waiting_check`. `to_come`: its turn comes later. `did_not_run`: it was never started and will not be in this run, because an earlier check with `on_fail` `fail` did not pass, or because the run was stopped. |

`risk`:

| Field | Type | Meaning |
| --- | --- | --- |
| `level` | string | `low`, `medium`, or `high`: the highest level in `rules`, or `low` if it is empty. A task with `high` has a signal `high_risk`. |
| `rules` | array | Every `[[risk.rule]]` that matches a changed file, the highest level first. If the task changed files outside its `scope`, they are in one more rule with the level `high`, after the other rules with that level. |

Each item of `rules`:

| Field | Type | Meaning |
| --- | --- | --- |
| `level` | string | The level of the rule: `low`, `medium`, or `high`. |
| `reason` | string | The reason of the rule. For files outside the `scope` of the task, it names the patterns. The wording of that can change. |
| `files` | array | The paths of the changed files that the rule matches, or that are outside the `scope` of the task, relative to the root of the repository. |

Each item of `signals`. They are ordered by kind, then by subject, and then by detail:

| Field | Type | Meaning |
| --- | --- | --- |
| `kind` | string | What was found. `nothing_changed`: the task has the same files as its base commit. `no_gate`: neither `nook.toml` nor `~/.nook/nook.toml` has a gate, so nothing was checked. `gate_not_passed`: a check with `on_fail` `review` did not pass. Its subject is the check. `protected_file_changed`: the task added, changed, or deleted a file that a `[[protect]]` rule matches, or `nook.toml`. Its subject is the file, and each file has one signal. A renamed file counts as a deleted and an added one. `high_risk`: the task added, changed, or deleted a file that a `[[risk.rule]]` with the level `high` matches, or that is outside the `scope` of the task. Its subject is the file, and each file has one signal. `result_changed`: a check had another outcome in an earlier run, with the same commit, the same command, and the same environment. Its subject is the check, and each check has one signal, which names the latest earlier run that differs. The name of the gate and the commit of `nook.toml` do not count. `test_weakened`: a Rust test was removed, is ignored, runs only under a condition, got or lost `#[should_panic]`, or has fewer assertions. Each test has one signal. Its subject is the file with the line of the test, in the commit of the task, or in the base commit if the test is not there any more. `tests_not_compared`: the tests of a changed Rust file could not be read, for example because it is not valid Rust. Its subject is the file. `ref_changed`: a branch or tag other than the task branch was created, deleted, or moved while the agent or the checks ran, in this run or an earlier one. Commits in another worktree do not count, unless they are on the default branch. Its subject is the ref. A Git setting is named only if it changed in an earlier run, because the run in which it changes ends in `error`. `note_left`: the agent left a note for the user, in this run or in an earlier one, and nobody has approved or rejected the task since. Its subject is the note, and each run has at most one. |
| `subject` | object, or missing | What the signal is about. Missing if it is about the whole task. |
| `detail` | string | What was found, for a person. The wording can change. |

`type` of `subject` says which other fields it has:

| `type` | Fields |
| --- | --- |
| `file` | `path`, the path of a file that the task changed, relative to the root of the repository. `line`, the number of a line from 1, or missing if the signal is not about one line. |
| `check` | `name`, the name of the gate. |
| `ref` | `name`, the full name of a branch, a tag, or a Git setting. `old` and `new`, what it held before and after, or null if it did not exist. A branch holds the full hash of a commit, and an annotated tag that of the tag object. An alias holds `ref: ` and the name of the ref that it points to. A Git setting holds a hash of its value, and the default branch holds its name. |
| `note` | `run`, the run of the agent that left the note. The whole note is in the item of `agent_runs` with the same `run`. |

`nothing_changed` and `no_gate` have no subject, `gate_not_passed` and `result_changed` have one of the type `check`, `protected_file_changed`, `high_risk`, and `tests_not_compared` have one of the type `file` without `line`, `test_weakened` has one of the type `file` with `line`, `ref_changed` has one of the type `ref`, and `note_left` has one of the type `note`. To find the output of a check, take the `step` of the item of `checks` with the same `name` in the last run, and look for it in `logs`.

`decision`:

| Field | Type | Meaning |
| --- | --- | --- |
| `verdict` | string | `approved` or `rejected`. |
| `by` | string | Who decided. `user`: the person who runs Nook. |
| `reason` | string or null | Why. Always a string for `rejected`. Null for `approved` if the person gave none. |
| `commit` | string | The commit that was decided about: the one the checks ran against, which is `commit` of the task. |

`diff`:

| Field | Type | Meaning |
| --- | --- | --- |
| `base_commit` | string | The commit that the changes are counted against: the one that the task started from, or the newest one of the base branch on GitHub that was merged into the task since. |
| `files` | array | Every changed file. |
| `path` | string | The path of the file, relative to the root of the repository. |
| `added`, `deleted` | number or null | The number of added and deleted lines, or null for a binary file. |

`pull_request`:

| Field | Type | Meaning |
| --- | --- | --- |
| `number` | number | Its number in the repository. |
| `url` | string | Its page on GitHub. |
| `title` | string | Its title when Nook last pushed to it. |
| `commit` | string | The commit that Nook pushed last. If it is not `commit` of the task, the pull request lacks the last commits. |

`pull_request_status`, which Nook updates about once a minute while the pull request is open:

| Field | Type | Meaning |
| --- | --- | --- |
| `state` | string | `open`, `merged`, or `closed`. `closed` is without a merge. |
| `commit` | string | The last commit of the pull request. If `state` is `open` and it is not `commit` of `pull_request`, somebody else pushed to the branch. While GitHub has not noticed a push of Nook yet, it is the commit that Nook pushed. |
| `base` | string | The branch that it is to be merged into. |
| `base_commit` | string or null | The last commit of that branch, or null if the branch is gone. |
| `mergeability` | object | Whether it can be merged. `state` is `clean`, `conflict`, or `unknown` while GitHub has not decided. A `conflict` also has `base_commit`, the commit of the base branch that it conflicts with, and `files`, the paths in conflict, or null if Nook could not find them out. |
| `checks` | array | Every check of the last commit, also those that GitHub does not require. Each has a `name`; an `outcome`, which is `running`, `running_again` after it failed, `passed`, or `failed`; a `url` or null; `job`, the number of its job in GitHub Actions or null; and `log`, the file with the end of the log of a failed job, or null. |
| `reviews` | array | The last opinion of every person who can write to the repository. Each has the `id` of the review, its `author`, a `verdict`, which is `approved` or `changes_requested`, and `is_answered`, whether Nook has pushed since. |
| `comments` | array | The comments of reviews that are not resolved, and those of the conversation. Each has an `author`, a `path` and a `line` or null, a `body`, and `by_member`, which is whether the author is the owner, a member, or a collaborator of the repository, and false if GitHub did not say so yet. |
| `has_more` | boolean | Whether GitHub has more checks, reviews, or comments than these. |
| `is_draft` | boolean | Whether it is a draft, which GitHub does not merge. |
| `rules` | string | What the rules of the repository say about a merge of `commit`, apart from the checks and conflicts: `met`; `needs_approval` if a required approval is missing; `behind` if the branch has to be up to date with `base` and is not; `blocked` for another rule, such as a required check that has not passed; or `unknown` while GitHub has not decided. |
| `checks_registered` | boolean | Whether GitHub has registered the checks of `commit`: it lists one, or two minutes have passed since Nook pushed the commit, or since GitHub first named it if somebody else pushed it. Until then, a commit without checks may only not have them yet. |

The pull request can be merged now if it is open, has `commit` of the task, has no check that runs or failed, no conflict, and no changes that are requested, if `checks_registered` is true, `is_draft` false, and `rules` is `met`. The terminal UI and `nook status` say this in words, such as `✓ ready to merge`, `✓ checks passed, draft`, or `has other commits, ✓ checks passed`. Nook does not merge the commits of somebody else, because no gate checked them.

`pull_request_unreachable`:

| Field | Type | Meaning |
| --- | --- | --- |
| `last_answer_ms` | number | When GitHub answered last, in milliseconds since 1970 in UTC. |
| `detail` | string | Why there is no newer answer. |

`push_failed`:

| Field | Type | Meaning |
| --- | --- | --- |
| `commit` | string | The commit of the task that its pull request lacks. |
| `detail` | string | The reason. It says so if the push is done and only the pull request is missing. |

`issue`, as it was when the user started the task, in the terminal UI or with `nook run --issue`. Later changes on GitHub are not in it:

| Field | Type | Meaning |
| --- | --- | --- |
| `number` | number | Its number in the repository. |
| `url` | string | Its page on GitHub. |
| `title` | string | Its title. |
| `body` | string | Its text, without control characters. Empty if it had none. |

Each item of `logs`:

| Field | Type | Meaning |
| --- | --- | --- |
| `step` | string | `setup`, `agent`, or `check-<number>`, counted from 1, in the first run. In a later run, the same after `run-<run>/`, such as `run-2/agent`. A recheck has only checks, and a retry has `setup` only if it prepared the worktree again. It is unique among the steps of the task. |
| `run` | number | The run that the step belongs to, from 1. |
| `name` | string | The name of the gate for a check, and `setup` or `agent` otherwise. The same as `step` for a check that an older Nook ran and that has no result. |
| `ended` | boolean | Whether the step has ended, so that its files no longer change. Every step of an earlier run has. |
| `stdout`, `stderr` | string | The files that hold the output of the step, at most 64 MiB each. A file that was cut off there ends with the line `[nook: output over the limit of 64 MiB was cut off here]`. |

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
    "activity": null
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
