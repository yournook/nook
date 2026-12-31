# The checks

These are fields of [one task](../status-json.md#one-task).

If the daemon stops while the checks of a run are going on, and the next one [runs them again](../resume.md#after-the-daemon-stopped-unexpectedly), both fields and `logs` have only what belongs to the new checks. The files with the output of the earlier ones stay where they were.

Each item of `checks`:

| Field | Type | Meaning |
| --- | --- | --- |
| `step` | string | The step that ran the check, such as `check-1`, or `run-2/check-1` in the second run, or `pass-2/check-1` if the checks of the first run ran again. A check with `taken_from` has the step of the run in which it ran. The item of `logs` with the same `step`, if it exists, holds its output. |
| `run` | number | The run that the check belongs to, from 1. |
| `name` | string | The name of the gate in `nook.toml` or `~/.nook/nook.toml`. |
| `on_fail` | string | What happens if the check does not pass. `fail`: the task fails. `review`: a person has to look at the task. |
| `outcome` | string | `passed`, `failed`, or `timed_out`. |
| `exit_code` | number or null | The exit code, or null if the check timed out or was killed by a signal. |
| `duration_ms` | number | How long the check ran, in milliseconds. |
| `commit` | string | The commit that the check ran against. |
| `config_commit` | string | The commit that the `nook.toml` of the repository was read from, or that has none. `~/.nook/nook.toml` is in no commit. It can differ from `base_commit` of `diff`, for example when `worktree.base` is set. |
| `env_hash` | string | A hash of the environment that the check ran with. |
| `timeout_ms` | number | The limit that the check ran with, in milliseconds. A check that reached it has the `outcome` `timed_out`. |
| `taken_from` | number | Only if the check did not run in this run: the run whose result it keeps. When the user gives gates more time, the others keep the results that they had on the same commit, command, and environment. |
| `went_on` | boolean | Only if it is true: the check got [files that it had left](../terminal-ui/gates.md#gates-that-did-not-finish) when it was stopped at its limit before. nook takes it that the check did only the rest of its work, so that it finished does not show that its limit is enough. |
| `ran_no_test` | boolean | Only if it is true: the check passed, but it [ran no test](../terminal-ui/gates.md#gates-that-ran-no-test), as far as its output says. |

Each item of `unfinished_checks`:

| Field | Type | Meaning |
| --- | --- | --- |
| `step` | string | The step that runs the check, as in an item of `checks`. A check that was never started has no item in `logs`. |
| `run` | number | The run that the check belongs to, from 1. |
| `name` | string | The name of the gate in the `nook.toml` or `~/.nook/nook.toml` that the run uses. |
| `state` | string | Why it has no result. `running`: it runs now. `stopped`: it was started, and the run ended before it did. `waiting`: it is the `waiting_check`. `to_come`: its turn comes later. `did_not_run`: it was never started and will not be in this run, because an earlier check with `on_fail` `fail` did not pass, or because the run was stopped. |
