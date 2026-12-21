# Agents

An agent is a program that writes code, such as Claude Code. Each `[[agent]]` in `nook.toml` gives one a name and says how to start it.

- The first one is used unless you choose another one in the dialog for a new task, or when you run a task again.
- `prompt` is a text around what you write, and `{task}` in it stands for that. In `args`, `{prompt}` stands for the whole text. If the agent works alone, it ends with [what Nook says about notes](notes.md).
- [Talking with an agent](talking.md) needs `interactive_args`.
- An agent in the `nook.toml` of a project replaces the one with the same name in `~/.nook/nook.toml`.

The `nook.toml` that `nook init` creates explains every setting.
