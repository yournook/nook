# The risk, the signals, and the decision

These are fields of [one task](../status-json.md#one-task).

`risk`:

| Field | Type | Meaning |
| --- | --- | --- |
| `level` | string | `low`, `medium`, or `high`: the highest level in `rules`, or `low` if it is empty. A task with `high` has a signal `high_risk`. |
| `rules` | array | Every `[[risk.rule]]` that matches a changed file, the highest level first. If the task changed files outside its `scope`, an additional rule with the level `high` lists them, after the other rules with that level. |

Each item of `rules`:

| Field | Type | Meaning |
| --- | --- | --- |
| `level` | string | The level of the rule: `low`, `medium`, or `high`. |
| `reason` | string | The reason given in the rule. For files outside the `scope` of the task, it names the patterns, and that wording can change. |
| `files` | array | The paths of the changed files that the rule matches, or that are outside the `scope` of the task, relative to the root of the repository. |

Each item of `signals`. The items are ordered by kind, then by subject, and then by detail:

| Field | Type | Meaning |
| --- | --- | --- |
| `kind` | string | What was found. `nothing_changed`: the task has the same files as its base commit. `no_gate`: neither `nook.toml` nor `~/.nook/nook.toml` has a gate, so nothing was checked. `gate_not_passed`: a check with `on_fail` `review` did not pass. Its subject is the check. `no_test_ran`: a check passed, but it [ran no test](../terminal-ui/gates.md#gates-that-ran-no-test). Its subject is the check. `protected_file_changed`: the task added, changed, or deleted a file that a `[[protect]]` rule matches, `nook.toml`, or a `.gitattributes`. A rule with `added = false` does not match an added file. Its subject is the file, and each file has one signal. A renamed file counts as a deleted file and an added one. `high_risk`: the task added, changed, or deleted a file that a `[[risk.rule]]` with the level `high` matches, or that is outside the `scope` of the task. Its subject is the file, and each file has one signal. `result_changed`: a check had another outcome in an earlier run, or in this run before the daemon stopped, with the same commit, the same command, and the same environment. Its subject is the check, and each check has one signal, which names the latest earlier run that differs. If the last check that ended before the daemon stopped was killed by a signal, that check is not compared. A check that timed out is compared only if the same check also finished with the same limit, in this run or an earlier one, and did not have `went_on` there. A different gate name or commit of `nook.toml` does not matter. `test_weakened`: a test in Rust, Go, JavaScript, TypeScript, Python, or Ruby was removed, is ignored or skipped, runs only under a new condition, got or lost `#[should_panic]`, or has fewer assertions. Each such test has one signal, and so does each such case of a parameterized Rust test, for example a `#[case]` of rstest. Its subject is the file with the line of the test or the case, in the commit of the task, or in the base commit if the test is no longer there. All tests that moved to another file with the same name and the same code, and are not weaker there, share one signal. Its subject is the moved tests. If a new marker of a file, class, or group, such as `pytestmark` or `xdescribe`, skips Python or Ruby tests or puts them under a condition, all of these tests share one signal, unless there is only one. Its subject is the file with the line of the marker, and `detail` names each test. `test_focused`: a test or a group of tests in a Go, JavaScript, TypeScript, or Ruby file is now focused, such as with `FIt` or `FDescribe` of Ginkgo, `it.only` of Jest, or `fit` of RSpec, so the tests that are not focused do not run. Each has one signal. Its subject is the file with the line of the test or the group. `tests_not_compared`: the tests of a changed file in one of these languages could not be read, for example because it is not valid code. Its subject is the file. `ref_changed`: a branch or tag other than the task branch was created, deleted, or moved while the agent or the checks ran, in this run or an earlier one. Commits in another worktree do not count, unless they are on the default branch. A branch that [moved forward to what GitHub has](../security-model.md#what-nook-protects) does not count either, but is in `pulled`. All refs share one signal, whose `detail` says who probably changed them. If that differs between the runs, there is one signal for each answer. Its subject is the ref, or the refs if there are several. A Git setting has a signal of its own, and is named only if it changed in an earlier run, because the run in which it changes ends in `error`. `note_left`: the agent left a note for the user, in this run or in an earlier one, and nobody has approved or rejected the task since. Its subject is the note, and each run has at most one. `agent_unheard`: the agent has a [`kind`](../terminal-ui/agents.md#the-kind-of-an-agent) that tells nook when it starts, but it ended without doing so, in this run or in an earlier one, and nobody has approved or rejected the task since. Its hook did not run, so nook does not know what the agent did. Its subject is the run of the agent, or missing if an older nook recorded it, and each run has at most one. `work_unfinished`: an agent was told that [its time was nearly over](../terminal-ui/agents.md#the-time-limit) and ended, in this run or in an earlier one. Since then, no agent has said that everything is done, and nobody has approved or rejected the task. Its subject is the last run whose agent was told so. `earlier_task_changed`: the commit of a task that this one needs is [no longer the one](../task-model.md#when-an-earlier-task-changes) that this task started from or was updated to. Each such task has one signal, and `detail` names both commits. `base_conflict`: the last changes of the [base branch](../task-model.md#the-base-branch-before-the-gates) conflict with those of the task, so the checks ran without them. Or the branch has the merge, but the conflict is [not solved](../task-model.md#a-conflict-with-the-base-branch) in every file. `detail` names the files, and says if the agent was asked to solve the conflict or why it could not be asked. |
| `subject` | object, or missing | What the signal is about. Missing if it is about the whole task. |
| `detail` | string | What was found, for a person. The wording can change. |

`type` of `subject` determines its other fields:

| `type` | Fields |
| --- | --- |
| `file` | `path`, the path of a file that the task changed, relative to the root of the repository. `line`, the number of a line, counted from 1, or missing if the signal is not about one line. |
| `moved_tests` | `tests`, every test that moved, ordered by its old place. Each has `name`, its name after the modules in the old file, `from`, its place in the base commit, and `to`, its place in the commit of the task. Both have `path`, relative to the root of the repository, and `line`, counted from 1. |
| `check` | `name`, the name of the gate. |
| `ref` | `name`, the full name of a branch, a tag, or a Git setting. `old` and `new`, its values before and after, or null if it did not exist. A branch holds the full hash of a commit, and an annotated tag that of the tag object. An alias holds `ref: ` and the name of the ref that it points to. A Git setting holds a hash of its value, and the default branch holds its name. |
| `refs` | `refs`, every branch and tag that changed, ordered by name. There are always at least two. Each has `name`, `old`, and `new`, as in the type `ref`. |
| `note` | `run`, the run of the agent that left the note. The whole note is in the item of `agent_runs` with the same `run`. |
| `agent` | `run`, the run whose agent the signal is about, as in the item of `agent_runs`. |

The kind of a signal determines the `type` of its subject:

- `nothing_changed`, `no_gate`, `earlier_task_changed`, and `base_conflict` have no subject.
- `gate_not_passed`, `no_test_ran`, and `result_changed` have the type `check`.
- `protected_file_changed`, `high_risk`, and `tests_not_compared` have the type `file` without `line`.
- `test_weakened` has the type `file` with `line`, or `moved_tests`.
- `test_focused` has the type `file` with `line`.
- `ref_changed` has the type `ref` or `refs`.
- `note_left` has the type `note`.
- `agent_unheard` and `work_unfinished` have the type `agent`.

To find the output of a check, take the `step` of the item of `checks` with the same `name` in the last run, and look for it in `logs`.

`decision`:

| Field | Type | Meaning |
| --- | --- | --- |
| `verdict` | string | `approved` or `rejected`. |
| `by` | string | Who decided. `user`: the person who runs nook. |
| `reason` | string or null | Why. Always a string for `rejected`. Null for `approved` if the person gave none. |
| `commit` | string | The commit that was decided about: the one the checks ran against, which is `commit` of the task. |
