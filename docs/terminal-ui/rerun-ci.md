# Run the checks on GitHub again

A check of a pull request can end without a result, because its machine was stopped or never came. Then there may be nothing to fix. `c` asks GitHub to run the checks again that did not succeed, on the same commit. The dialog names them, and nothing happens before you press `enter`. The agent does not run, and nothing is committed or pushed.

Nook never runs a check again on its own. Running it until it passes would hide a flaky test.

## Failed, or cut off

| The card says | What it means | What is offered first |
|---|---|---|
| `CI failed: test` | A step of the check failed | `f`, [a fix](fix.md) |
| `CI cut off, no result: test` | No step failed, and the check did not get to its end | `c` |
| `CI cut off 2 times, maybe by the code: test` | The same check was cut off again on the same commit | `f`: the agent gets the log, and how long the check ran each time |

- **Cut off does not say why.** The machine can have had a fault, but the code can also have stopped it, for example a test that ends too many processes or uses all of the memory. This is why the agent is offered first after the second time.
- **You can press both keys.** Only their order changes, after `then`, in the last row, and on the buttons. The board shows them once the daemon has answered [what helps](actions.md#what-helps-first).
- **One check that was cut off is enough** to offer `c` first. Others may have failed only because they need its result, and they run again with it.
- **If some failed and some were cut off,** the card names those that were cut off. The details name all of them.
- **The count is about one commit.** After a new commit, it begins again.
- **Nook asks GitHub for the steps of the job** and does not search the log. If a check was cancelled while a step ran, somebody may have stopped it, or it reached its time limit, which can be the fault of the code. GitHub does not say which, so the check counts as failed, and the details say that it was cancelled. A check also counts as failed if Nook could not read its steps, and the details say so.
- **For a check of another app** than GitHub Actions, Nook only knows whether the app calls it cancelled or out of date. Then it is cut off too, but only the app can run it again. `O` opens the pull request on GitHub.

## After you asked

- **The task waits for the checks,** as after a push: it is in Ready with `▸ checks run`, and comes back to you if one fails again.
- **GitHub needs a moment** to show that the checks run. Until then, the old result does not count. If GitHub still shows it after two minutes, it counts again, and the details say which checks GitHub did not start. While another job of the commit runs, Nook waits longer, because a check may need the result of that job. When a job ends, the two minutes begin anew.
- **The details and `nook status <task-id>` keep a line for each time** that you did this, with the commit, the checks, and how they had ended. So you see it if a check passed only the second time.

## When it is refused

Nook says why, and nothing changes, if:

- a run on GitHub has not ended yet. GitHub runs its failed jobs again only after that
- the pull request has another commit than the task
- no check failed or was cut off, or only those of another app
- the checks were asked to run again already
- GitHub does not say which run any of the checks belongs to
- GitHub refuses, for example because the run is too old or because your login may not do it. The reason is in the words of GitHub

If the checks belong to several runs on GitHub and it refuses only some, the others run again, and Nook names what was refused. A step of a workflow can also make a check of its own, such as a report of the tests. Nook cannot tell which run it belongs to, so it runs the others again and says that it does not know about this one. If the answer of GitHub is lost, Nook says that it does not know whether the checks run. The next answer of GitHub shows it.

## The gates on this machine

`c` also runs [the gates](gates.md) again. A task has at most one button for the key:

| What can run again | What `c` does |
|---|---|
| Only the checks on GitHub | Asks to run them again |
| Only the gates | Asks to run the gates again |
| Both, for example if a gate failed after a retry that changed nothing | Asks about the checks on GitHub. `g` in this dialog changes to the gates |

For a task that needs you, `c` does [what helps first](actions.md#what-helps-first). If that is to run the gates again, it asks about the gates, also if the checks on GitHub can run again too.

`:rerun-ci` and `:recheck` always open their own dialog.

## From the command line

`nook task rerun-ci <task-id>` does what `c` and then `enter` do, and does not ask:

```
$ nook task rerun-ci 12
GitHub runs again for task 12: Try mutants (9), Mutants
```

It returns at once. `nook task recheck` runs the gates on this machine instead.
