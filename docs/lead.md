# The lead of a project

The **lead** is an agent that you talk with in a project, outside of any task: ask it about the code, or tell it what you want done. It is an ordinary session of your agent, as if you had started `claude`, `codex`, or `opencode` in the directory of the project yourself. Nook only shows it and keeps its terminal, so that you can leave and come back.

```sh
nook lead        # talks with the lead of the project of this directory
nook lead clear  # ends the conversation, so that the next one is new
```

In the terminal UI, [`i` `p` on the board and `i` in the list of projects](terminal-ui/lead.md) go to it.

- **Which agent it is:** the first `[[agent]]` in your settings that has `interactive_args`, of any kind. It starts with these, without what has `{prompt}` in it, and with the `[env]` and [the account](terminal-ui/accounts.md) that an agent of a task would get.
- **What it may do:** what you may do. It works in your clone and not in a copy, and Nook gives it no sandbox, also with `sandbox = true` in its `[[agent]]`, which is for tasks. The settings of the agent, its questions, and you in front of it are the protection. [The security model](security-model.md#the-lead-of-a-project) says what that means.
- **Leaving:** every key goes to it but `ctrl+g`. `ctrl+g` `q` leaves it, and it goes on. `ctrl+g` `ctrl+g` sends `ctrl+g`.
- **Its end:** it ends when you end its program, clear the conversation, remove the project, or stop the daemon. With Claude Code, the next `nook lead` goes on in the same conversation, unless your `interactive_args` choose one themselves. With other kinds, it begins a new one. Nook keeps no list of earlier conversations.
- **It takes no slot,** and it is no task: no gate runs on what it changes, and Nook commits nothing of it. In a [stopped](terminal-ui/projects.md#stopping) project, it does not start.

## What it does with Nook

It can use the commands of `nook` as you do, such as `nook status`, `nook run "<prompt>"`, `nook run --issue 52`, `nook run --file tasks.toml`, or `nook task retry 7`. So tell it "make this a task" or "split this into three tasks". Claude Code is told in a few lines that these commands are there. Tell another kind of agent yourself, for example in its `AGENTS.md`. A task that it makes is one like every other, with its own agent, worktree, and gates.

**It asks you before a decision that is yours.** These are to approve, reject, merge, close, or drop a task, and to agree to the text of an issue by somebody else:

| Agent | What happens |
|---|---|
| Claude Code | Nook adds rules to the settings of this session that make Claude Code ask you before each of these commands, whatever else you have allowed. You say yes or no there |
| Claude Code with `--permission-mode dontAsk`, that mode in its `--settings`, or `--print` | It would not ask, so Nook refuses the command and names it for you to run |
| Every other agent | Nook knows of no way to make it always ask, so it refuses the command and names it for you to run |
`nook lead clear` ends a conversation. Nook keeps what was on its screen, up to 64 MiB, without a time limit, and also after the project was removed. The conversations are in `~/.nook/leads/projects/<project>/conversations`, and those of a group in `~/.nook/leads/groups/<ID of the group>/conversations`, each in a directory with its number, together with what the lead changed in it, the plans that it drafted, and the tasks that it suggested. Delete such a directory if you need the space, but not that of the conversation that goes on.

The commands are `nook task approve`, `reject`, `merge`, `close-pr`, and `drop`, `nook issue agree`, and `nook run --file` with `--yes`, because a changed file can drop tasks.
