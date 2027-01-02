# How nook decides

Answers to what people ask first: who decides whether a task passed, what an agent can get around, and when nook asks you. [The security model](security-model.md) and [the rules of a task](task-model.md) have every detail.

## How does nook make an agent keep to the gates?

It doesn't ask the agent to. nook runs the [gates](terminal-ui/gates.md) itself, after the agent has ended:

1. The agent ends.
2. nook commits what it changed, and [takes in the base branch](task-model.md#the-base-branch-before-the-gates) if that has moved on GitHub.
3. nook runs each gate on exactly that commit. Exit code 0 is a pass.
4. nook looks for [what a person should see](#when-does-a-task-need-me).
5. Only then does nook push the branch and open the pull request.

"All tests pass" in the agent's last message changes nothing. Neither does a `nook.toml` that the agent rewrote: the gates come from the one that is committed to the default branch, and the change itself needs a person.

A pass belongs to one commit. Before each gate, nook compares every file with the commit, and an approval is refused if the branch has moved since.

The states of a task and what leads from one to the next are [a single table](task-model.md), with a proof that no task becomes Passed without its gates or a person.

## Does an AI take part in the decision?

No. The same commit, results, and settings always lead to the same decision, and it costs no tokens:

- A gate is a command of yours, and its exit code decides.
- A protected or risky file is found by its path.
- A weakened test is found by reading the tests before and after the change, and counting what they check.
- The reasons and the actions on the screen are fixed sentences with the facts filled in.

An AI works only outside of this: the agent that does the task or a [fix](terminal-ui/fix.md), or that solves a conflict, and [the lead](lead.md) that you talk to. What an agent changes goes through all gates again.

If you want the opinion of an AI too, make it a gate. With `on_fail = "review"`, an objection doesn't fail the task, but asks you.

## How does nook know that the agent is done?

nook starts the agent as its own process, so the system tells it at once when that process ends, and with which exit code. Nothing is polled.

- **A task that runs alone:** the agent works through its prompt and exits. That is the end.
- **[A conversation](terminal-ui/talking.md):** an answer isn't the end. It ends when you finish it, or when the agent exits.
- **An agent that doesn't end:** nook stops it after the `timeout` of its `[[agent]]`. [It is told before](terminal-ui/agents.md#the-time-limit), so that it can end by itself. Its work then counts as unfinished until it says that everything is done.

GitHub is another machine, so nook asks it about the checks and reviews of a pull request again and again, about once a minute.

## What if the agent commits by itself?

It may. nook doesn't watch for commits. It compares where the branch stands at the end with the commit that the task started from. The agent's own commits and what it left uncommitted are judged together as the change of the task.

If the agent moved another branch or a tag instead, the task [needs a person](security-model.md#what-nook-protects).

## What if it pushes, or opens a pull request?

nook prevents both:

- **`git push`** goes to an address that doesn't exist, also in a script that the agent starts. The error says that nook pushes after the checks passed.
- **`gh`** is refused before it runs, except for commands that only read. This works for Claude Code, Codex, and OpenCode, which [ask nook before each operation](security-model.md#what-an-agent-is-refused).

These stop mistakes, not an agent that wants to get around them. It can remove the variables that redirect the push, or call GitHub from a script. If a pull request of the branch is open when the task passes, nook pushes to that one and doesn't open a second. If the task doesn't pass, nook doesn't look for one.

To be certain, [protect the default branch on GitHub](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-protected-branches/about-protected-branches), and require an approval from an account that the agent can't use.

## When does a task need me?

When a gate failed, the agent failed, or its pull request has a problem. And, even though every gate passed, when one of these is true:

| What nook looks at | The task needs you if |
|---|---|
| The files | A [`[[protect]]`](security-model.md#what-nook-protects) rule matches one, a `[[risk.rule]]` with `level = "high"` does, or one is outside the scope of the task |
| The tests | One was removed, is skipped, or checks less. One is focused, so that the others don't run. Or they can't be read |
| The gates | There is none, one ran no test, one with `on_fail = "review"` didn't pass, or one gave another result on the same commit before |
| Git | Nothing changed, another branch or a tag moved, or the change conflicts with the base branch |
| The agent | It left [a note](terminal-ui/notes.md) for you, or it never told nook that it had started. Or it ended because its time was nearly over, and [did not say that everything is done](terminal-ui/agents.md#the-time-limit) |
| Earlier tasks | One that this task [started from](task-model.md#where-a-task-starts) has changed since |

The risk isn't a score. The highest rule that matches decides, so nook can always name the rule and the files.

The card and the details say which of these it is, with the files and the tests, and what you can do. Those actions come from the same rules that accept or refuse a command. Only the text of a note is the agent's own. It can hold a task back, and never make it pass.

## Does nook merge?

Not unless you turn it on. By default, nook opens the pull request, follows its checks and reviews, and [merges when you press `m`](terminal-ui/pull-requests.md#merge-or-close-it) or run `nook task merge`.

You can [let nook merge](terminal-ui/pull-requests.md#let-nook-merge), which both your own settings and the `nook.toml` of the project have to ask for. Even then, it merges only what every gate and every check passed, what a person asked for, and what no person had to look at or changed by hand. For everything else, it says why you merge it.

## What can't nook see?

- **Whether the change is what you meant.** If the tests pass and no rule matches, a wrong solution passes too. Read the change in the pull request.
- **Whether your gates are good.** Weak tests stay weak. Add a rule for the files where a mistake would hurt most.
- **An agent that attacks you.** nook is [not a sandbox](security-model.md#what-nook-does-not-protect-against): the agent and the gates run as your user.
