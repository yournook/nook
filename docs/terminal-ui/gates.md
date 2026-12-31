# Gates

A gate is a command that judges a change, such as the tests of your project. You give it a name and write it into `nook.toml` as a `[[gate]]`. It passes if it exits with code 0. Only that result counts, not what the agent reports.

| `on_fail` | If the gate does not pass |
|---|---|
| `"fail"`, the default | The task is Failed |
| `"review"` | The task is Needs review, and you judge the result. These gates run only after all the others passed |

- A task without any gate is Needs review, because nothing was checked.
- A task is Needs review if a gate passed but [ran no test](#gates-that-ran-no-test).
- A task can be Needs review even though every gate passed, for example because it changed nothing, changed a protected file, or removed or focused a test, or because the agent left [a note](notes.md). Each such reason is a signal in the details.
- `~/.nook/nook.toml` has settings for every project. If the `nook.toml` of a project has any `[[gate]]`, only those run.
- `c` runs the gates again on the same commit, or on [the commits that you have added](by-hand.md) since. `f` lets the agent [fix what didn't pass](fix.md).

## Gates that ran no test

`cargo test logn` passes even though the name has a typo, because no test matches it. So nook reads what a gate printed when it passes. If a test runner says there that it ran no test, and none says that it ran one, the task is Needs review: `The gate "test" ran no test`. A run that skipped every test counts too.

- **nook knows the output of** `cargo test`, `go test`, pytest, `unittest`, Django, RSpec, Minitest, Rails, test-unit, Jest, Vitest, Mocha, and the test runner of Node. Other gates, such as a linter, never get this signal.
- **Some runners fail by themselves** if they find no test, such as nextest, pytest, Jest, and Vitest. If you tell one to pass in that case, for example with `--passWithNoTests`, nook says nothing.
- **nook says nothing if it isn't sure.** That is the case for `cargo test --quiet`, for a gate with only doctests, for skipped tests in Go, `unittest`, and RSpec, and for a filter of Node that matches no test. It is also the case if the output doesn't show the summary of the runner, or if the gate printed more than 1 MiB.

## Gates that did not finish

When a gate reaches its `timeout`, nook stops it, and what it found by then doesn't count. The card, the details, and `nook status` say so, such as `mutants did not finish in 45m`, and the question of an approval says it too.

`c` then asks whether the gates that did not finish get more time. The field has one line for each, with its name and twice its last limit, such as `mutants 90m`. You can change a limit there with `s`, `m`, or `h`, up to `168h`. `enter` runs only those gates again, on the same commit with these limits, and the other gates keep their results. If you empty the field, every gate runs again instead.

- The limit applies to this task only, and `nook.toml` stays as it is. The details show it with the result, such as `with your limit 90m`. A gate that kept its result says `from run 1`.
- The next run gets the files of the stopped run in `NOOK_STOPPED_CHECK_DIR`, next to `NOOK_CHECK_DIR`, if the commit, the command, and the environment are the same. A gate that supports this continues from where it stopped. One that ignores it starts from the beginning.
- A gate must only copy from `NOOK_STOPPED_CHECK_DIR`, and never change or move what is in it. If the gate is interrupted before it ends, the next run gets the same files again.
- A flaky check gets a signal for a changed result. A gate that timed out and then passes with more time gets none. Neither does one that passes with the same limit, if it had left files in its `NOOK_CHECK_DIR`: nook assumes that the gate continued from them and only finished. There is one exception. If the gate had also finished from the beginning within the limit at which it was stopped, on the same commit, the timeout itself is a changed result, and the task needs review.
- If a gate runs out of time again, `c` asks again. `nook task recheck --more-time` does the same as `c`, and `--limit mutants=2h` sets a limit.

## Gates that have not run

As soon as the gates begin, the details and `nook status <id>` name all of them in the order in which they run.

| In the details | Meaning |
|---|---|
| `· mutants` | It hasn't run yet |
| `· mutants waits for task 12` | It is its turn, but it [waits for another task](#exclusive-gates) |
| `- mutants`, `Did not run` | It won't run in this run, because a gate before it failed the task, or because the run was stopped |

- **The names are those of the run.** If you change `nook.toml` while the gates run, only a later run has the new ones.

## Exclusive gates

Heavy gates that run at the same time slow each other down until they run out of time. Give such a gate `exclusive = true`:

```toml
[[gate]]
name = "mutants"
command = 'cargo mutants --in-diff "$NOOK_DIFF" --output "$NOOK_CHECK_DIR"'
timeout = "45m"
on_fail = "review"
exclusive = true
```

At most one exclusive gate runs at a time, across all projects. The default is `false`.

- **It waits for its turn.** The gates start in the order in which they began to wait. The card, the details, and `nook status` say what a gate waits for, such as `mutants waits for task 19`, or `mutants waits for task 19 of web` if that task is in another project.
- **Its `timeout` counts from its start,** not while it waits.
- **The task stays Verifying and keeps its slot.** If you stop it with `s`, its gate never starts. If you stop the daemon, the task ends in an error, like one whose gate is running, and `c` runs its gates again. If the daemon stops unexpectedly, the next one [runs them again by itself](../resume.md#after-the-daemon-stopped-unexpectedly).
- **It doesn't reserve the machine.** Other programs, the agents, and the gates without `exclusive` keep running at the same time.

While [memory is short](../task-model.md#space-and-memory), the next gate of any task waits in the same way, even without `exclusive`: `test waits for memory`. It starts when there is enough again, or when nothing else of nook is running. An exclusive gate lets others take their turn while it waits for memory, and then waits for a turn again.
