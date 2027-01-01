# The lead of a project

The **lead** is an agent you talk to in a project, outside of any task. Ask it about the code, or tell it what you want done. It is an ordinary session of your agent, as if you had started `claude`, `codex`, or `opencode` in the project's directory yourself. nook only displays it and keeps its terminal, so you can leave and come back.

```sh
nook lead        # talks with the lead of the project of this directory
nook lead clear  # ends the conversation, so that the next one is new
```

In the terminal UI, [`i` `p` on the board or `i` in the list of projects](terminal-ui/lead.md) takes you to it.

- **Which agent it is:** the first `[[agent]]` in your settings with `interactive_args`, whatever its kind. nook starts it with these arguments, except those containing `{prompt}`, and with the same `[env]` and [account](terminal-ui/accounts.md) that a task's agent would get.
- **What it may do:** whatever you may do. It works directly in your clone, and nook doesn't put it in a sandbox. That is so even with `sandbox = true` in its `[[agent]]`, because that setting is for tasks. Your protection is the agent's own settings, the questions it asks, and you watching it. [The security model](security-model.md#the-lead-of-a-project) explains what that means.
- **Leaving:** every key goes to the lead except `ctrl+g`. `ctrl+g` `q` leaves it running and takes you back. `ctrl+g` `ctrl+g` sends `ctrl+g`.
- **When it ends:** when you exit its program, clear the conversation, remove the project, or stop the daemon. With Claude Code, the next `nook lead` continues the same conversation, unless your `interactive_args` choose one themselves. Other kinds of agents start a new one. nook keeps no list of earlier conversations.
- **It isn't a task,** so it takes no slot. No gate runs on its changes, and nook doesn't commit them. It doesn't start in a [stopped](terminal-ui/projects.md#stopping) project.

## What it does with nook

It can use the `nook` commands just as you do, such as `nook status`, `nook run "<prompt>"`, `nook run --issue 52`, or `nook task retry 7`. So you can tell it "make this a task" or "split this into three tasks". nook gives Claude Code a few lines about these commands. For any other kind of agent, mention them yourself, for example in its `AGENTS.md`. The tasks it creates are like any other, with their own agent, worktree, and gates.

**Some decisions stay with you.** These are approving, rejecting, merging, closing, or dropping a task, and agreeing to the text of an issue that someone else wrote:

| Agent | What happens |
|---|---|
| Claude Code | nook adds rules to this session's settings that make Claude Code ask you before each of these commands, whatever else you have allowed. You answer yes or no there |
| Claude Code with `--permission-mode dontAsk`, that mode in its `--settings`, or `--print` | It would not ask, so nook refuses the command and shows it to you to run yourself |
| Every other agent | nook knows no way to make it always ask, so it refuses the command and shows it to you to run yourself |

The commands are `nook task approve`, `reject`, `merge`, `close-pr`, and `drop`, and `nook issue agree`. With `nook --host`, only the questions of Claude Code protect you. The daemon on the other machine [doesn't know that an agent is asking](security-model.md#what-nook-protects), so it refuses nothing.
