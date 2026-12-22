# Agents

An agent is a program that writes code, such as Claude Code. Each `[[agent]]` in `nook.toml` gives one a name and says how to start it.

- The first one is used unless you choose another one in the dialog for a new task, or when you run a task again.
- `prompt` is a text around what you write, and `{task}` in it stands for that. In `args`, `{prompt}` stands for the whole text. If the agent works alone, it ends with [what Nook says about notes](notes.md).
- [Talking with an agent](talking.md) needs `interactive_args`.
- An agent in the `nook.toml` of a project replaces the one with the same name in `~/.nook/nook.toml`.

The `nook.toml` that `nook init` creates explains every setting.

## Forbidden commands

Some commands are not for an agent. These are forbidden by default:

| Command | Why |
|---|---|
| `git push` | It leaves the machine before the checks. Nook pushes what passed. |
| `gh`, except what only reads: `view`, `list`, `diff`, `status`, `checks`, the help, and the version | It opens, merges, or closes things on GitHub. |
| `nook`, except what only reads: `status`, `task log`, `task diff`, the help, and the version | An agent could approve its own task. |

Add your own with `[[forbid]]`, in the `nook.toml` of a project or in `~/.nook/nook.toml` for every project:

```toml
[[forbid]]
commands = ["terraform apply *", "npm publish *"]
reason = "Changes something outside the worktree"
```

- **So far, Nook only records the rules.** They are stored with each task when it starts. Nook does not stop a command yet.
- **It prevents mistakes.** It is not a boundary for security, because a script can run the same command without being seen. [The security model](../security-model.md#what-nook-does-not-protect-against) says how to restrict an agent.
- **A command is its first words.** `terraform apply *` and `terraform apply` mean the same, and both match `terraform apply -auto-approve`. A `*` can only be the last word. Words are compared as a whole, so `git push` does not match `git stash push`.
- **Options in front of a word do not count.** `terraform apply` also matches `terraform -chdir=infra apply`. If an option has its value in a word of its own, the rule does not match. Only the options of Git are known, so `git push` also matches `git -C path push`, and an alias for it.
- **Variables and redirections are not compared.** A rule cannot name `X=1` in front of a command, or `> file` behind it.
- **What is not clear is mostly allowed.** In `sh -c "$X"`, Nook cannot know what runs. That is forbidden only if it has the words of a rule, as in `$X push`, and the agent is asked to write it plainly.
- **All rules count.** Those of a project and those in `~/.nook/nook.toml` apply together, so a project cannot take one of yours away.

Only `~/.nook/nook.toml` can turn a default off:

```toml
[forbid_default]
git_push = false
gh = false
nook = false
```
