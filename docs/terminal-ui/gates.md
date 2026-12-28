# Gates

A gate is a command that judges a change, such as the tests of your project. You give it a name and write it into `nook.toml` as a `[[gate]]`. It passes if it exits with code 0. Only that result counts, not what the agent reports.

| `on_fail` | If the gate does not pass |
|---|---|
| `"fail"`, the default | The task is Failed |
| `"review"` | The task is Needs review, and you judge the result. These gates run only after all the others passed |

- A task without any gate is Needs review, because nothing was checked.
- A task can be Needs review although every gate passed, for example because it changed nothing, changed a protected file, or removed or focused a test, or because the agent left [a note](notes.md). Each such reason is a signal in the details.
- `~/.nook/nook.toml` has settings for every project. If the `nook.toml` of a project has any `[[gate]]`, only those run.
- `c` runs the gates again on the same commit, or on [the commits that you added](by-hand.md) since, and `f` lets the agent [fix what did not pass](fix.md).

## Gates that did not finish

A gate that reaches its `timeout` is stopped, and what it found by then does not count. The card, the details, and `nook status` say so, such as `mutants did not finish in 45m`, and the question of an approval says it too.

`c` then asks whether the gates that did not finish get more time. The field has one line for each, with its name and twice its last limit, such as `mutants 90m`. Change a limit there with `s`, `m`, or `h`, up to `168h`. `enter` runs only those gates again, on the same commit with these limits, and the other gates keep their results. An empty field runs every gate again instead.

- The limit is for this task only, and `nook.toml` stays as it is. The details show it with the result, such as `with your limit 90m`. A gate that kept its result says `from run 1`.
- The next run gets the files of the stopped run in `NOOK_STOPPED_CHECK_DIR`, next to `NOOK_CHECK_DIR`, if the commit, the command, and the environment are the same. A gate that can goes on from where it stopped. One that ignores it starts from the beginning.
- A gate must only copy from `NOOK_STOPPED_CHECK_DIR`, and never change or move what is in it. If the gate is interrupted before it ends, the next run gets the same files again.
- A gate that timed out and then passes with more time gets no signal for a changed result, as a flaky check would. Neither does one that passes with the same limit, if it had left files in its `NOOK_CHECK_DIR`: Nook takes it that the gate went on from them and only finished. But if the gate had also finished from the beginning within the limit at which it was stopped, on the same commit, the timeout itself is a changed result, and the task needs review.
- A gate that runs out of time again asks again. `nook task recheck --more-time` does the same as `c`, and `--limit mutants=2h` gives a limit.

## Gates that have not run

From the moment when the gates begin, the box below the board, the details, and `nook status <id>` name all of them in the order in which they run:

```
gates  ✓ fmt  ✓ clippy  ⠹ test 1m 20s  · mutants
```

| In the box | Meaning |
|---|---|
| `· mutants` | It has not run yet |
| `· mutants waits` | It is its turn, but it [waits for another task](#exclusive-gates). The details say for which one |
| `- mutants did not run` | It will not run in this run, because a gate before it failed the task, or because the run was stopped |

- **The names are those of the run.** If you change `nook.toml` while the gates run, only a later run has the new ones.
- **If there is no room in the box,** the gates that passed are left out first, and then those that have not run. `+2 more` says how many are missing.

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

At most one exclusive gate runs at a time, over all projects. The default is `false`.

- **It waits for its turn.** The gates start in the order in which they began to wait. The card, the details, and `nook status` say what a gate waits for, such as `mutants waits for task 19`, or `mutants waits for task 19 of web` if that task is in another project.
- **Its `timeout` counts from its start,** not while it waits.
- **The task stays Verifying and keeps its slot.** `s` stops it, and its gate never starts. If you stop the daemon, the task ends in an error, like one whose gate runs, and `c` runs its gates again. If the daemon stops unexpectedly, the next one [runs them again by itself](../resume.md#after-the-daemon-stopped-unexpectedly).
- **It does not reserve the machine.** Other programs, the agents, and the gates without `exclusive` go on at the same time.

While [memory is short](../task-model.md#space-and-memory), the next gate of any task waits in the same way, also without `exclusive`: `test waits for memory`. It starts when there is enough again, or when nothing else of Nook works. An exclusive gate lets others take their turn while it waits for memory, and then waits for a turn again.

## Gates before the agent ends

An agent that broke the formatting finds out only after it ended, and a retry starts again. Give a fast gate `during = true`, and it also runs when the agent is about to end:

```toml
[[gate]]
name = "fmt"
command = "cargo fmt --all --check"
timeout = "1m"
during = true
```

If the gate does not pass, the agent is told which one it was and how its output ended, and goes on. The default is `false`. If no gate of the project has it, nothing is different for any agent.

- **It does not decide about the task.** After the agent has ended, every gate runs on the commit, as if none had run before.
- **An agent is sent back at most 3 times in one run.** After that, it ends without another check. This has nothing to do with `[retry]`, and a retry can send its agent back 3 times again.
- **The gate sees the files as they are in the worktree,** also those that nobody has committed or that Git ignores. So it can pass here and not afterwards. A file that it writes into the worktree becomes part of the change, so take a command that only looks, such as `cargo fmt --check`.
- **`NOOK_DIFF` is the diff of these files,** also of new ones, against the same commit as for the checks. Files that Git ignores are not in it, nor what the commit would leave out, such as the copies that Nook made. So the gates that `nook init` writes work here too. Nook makes the diff once each time that the agent is about to end, and changes nothing in the repository for it. If that fails, no gate runs, the agent ends, and the details say why.
- **No gate runs once a Git setting changed** since the agent started, because Git could run a program from it outside of the sandbox. The agent ends without being told, and the task ends in an error, [as after every such change](../security-model.md#what-nook-protects).
- **A note of the agent is not lost.** If the message with which it was about to end has [a note](notes.md), Nook keeps it before it sends the agent back.
- **Its time belongs to the agent.** It counts toward the `timeout` of the `[[agent]]`, so give the agent more time if these gates are not fast. All of them together get 5 minutes each time, with the time to make the diff and the wait of an [exclusive gate](#exclusive-gates) for its turn, and none gets more than its own `timeout`. If the diff takes longer, for example because a Git filter hangs, no gate runs, the agent ends, and the details say so.
- **It does not wait for memory.** Its agent works already and would only lose time. So it starts also while [memory is short](../task-model.md#space-and-memory).
- **It never keeps an agent from ending.** A gate that ran out of time or could not run says nothing to the agent, but the results of the others still count. The details name it with the reason, because it can use up the time of the agent each time. If the daemon does not answer or the project is stopped, the agent ends without any result.
- **Nothing goes on after the agent.** If the agent is stopped or runs out of time, the gate that runs is stopped with it, and so is Git with its filters while it makes the diff. If one of them cannot be stopped, the task ends in an error, because it could still change or read the files.
- **It runs outside of [the sandbox](agents.md#the-sandbox) of the agent,** like every gate.

The details of a task and `nook status <id>` say how often the agent was sent back and by which gates, such as `sent back 2 times by fmt, lint; fmt`. A gate without a result comes after that, such as `No result of lint: it did not finish in 1m`.

Only Claude Code gets the result, and only if it works alone:

| Agent | Why it does not get the result |
|---|---|
| Codex | It tells when it is about to end, but nobody has tried what an answer does then |
| OpenCode | Its plugin has no known way to send it back |
| Without a `kind` | Nook does not know how to tell it |
| In [a conversation](talking.md) | It ends its turn after each answer to you, so the gates would run each time |

The details say so for such an agent. It ends as before, and the gates run afterwards.
