# The lead of a project or a group

The **lead** is an agent you talk to in a project, outside of any task. Ask it about the code, or tell it what you want done. It is an ordinary session of your agent, as if you had started `claude`, `codex`, or `opencode` in the project's directory yourself. [A group of projects](#the-lead-of-a-group) can have one too. nook only displays it and keeps its terminal, so you can leave and come back.

```sh
nook lead        # talks with the lead of the project of this directory
nook lead clear  # ends the conversation, so that the next one is new

nook lead --group shop        # talks with the lead of the group shop
nook lead clear --group shop
```

In the terminal UI, [`i` `p` and `i` `g` on the board, or `i` in the list of projects](terminal-ui/lead.md), take you to it.

- **Which agent it is:** the first `[[agent]]` in your settings with `interactive_args`, whatever its kind. nook starts it with these arguments, except those containing `{prompt}`, and with the same `[env]` and [account](terminal-ui/accounts.md) that a task's agent would get.
- **What it may do:** whatever you may do. It works directly in your clone, and nook doesn't put it in a sandbox. That is so even with `sandbox = true` in its `[[agent]]`, because that setting is for tasks. Your protection is the agent's own settings, the questions it asks, and you watching it. [The security model](security-model.md#the-lead-of-a-project-or-a-group) explains what that means.
- **Leaving:** every key goes to the lead except `ctrl+g`. `ctrl+g` `q` leaves it running and takes you back. `ctrl+g` `ctrl+g` sends `ctrl+g`.
- **When it ends:** when you exit its program, clear the conversation, remove the project, stop the daemon, or [update](install.md#update-it) nook, which starts the daemon again. What you typed and didn't send is lost then. After an update, a lead that is working goes on until it is quiet. With Claude Code, the next `nook lead` continues the same conversation, unless your `interactive_args` choose one themselves. Other kinds of agents start a new one. nook keeps no list of earlier conversations.
- **It isn't a task,** so it takes no slot. No gate runs on its changes, and nook doesn't commit them. It doesn't start in a [stopped](terminal-ui/projects.md#stopping) project.

## What it does with nook

It can use the `nook` commands just as you do, such as `nook status`, `nook run "<prompt>"`, `nook run --issue 52`, or `nook task retry 7`. So you can tell it "make this a task" or "split this into three tasks". nook gives Claude Code a few lines about these commands. For any other kind of agent, mention them yourself, for example in its `AGENTS.md`. The tasks it creates are like any other, with their own agent, worktree, and gates.

**Some decisions stay with you.** These are approving, rejecting, merging, closing, or dropping a task, letting nook [merge it by itself](terminal-ui/pull-requests.md#let-nook-merge) again, and agreeing to the text of an issue that someone else wrote:

| Agent | What happens |
|---|---|
| Claude Code | nook adds rules to this session's settings that make Claude Code ask you before each of these commands, whatever else you have allowed. You answer yes or no there |
| Claude Code with `--permission-mode dontAsk`, that mode in its `--settings`, or `--print` | It would not ask, so nook refuses the command and shows it to you to run yourself |
| Every other agent | nook knows no way to make it always ask, so it refuses the command and shows it to you to run yourself |

**A project that nook stopped** can only be started by you, because [what the lead did](security-model.md#what-nook-protects) can be the reason. nook refuses `nook project start` to every lead then, and shows it to you.

The commands are `nook task approve`, `reject`, `merge`, `close-pr`, `drop`, and `hold-merge --release`, and `nook issue agree`. For a release, the question shows a command with numbers, such as `nook task hold-merge 1 --release 7,9`. It ends exactly the reasons with these numbers, which the lead finds in `nook status <task-id> --json`. Without numbers, the command changes nothing there and prints what holds the task back, with the number of each reason. So read that before you answer yes. With `nook --host`, only the questions of Claude Code protect you. The daemon on the other machine [doesn't know that an agent is asking](security-model.md#what-nook-protects), so it refuses nothing. The other commands name only the task, so if the task runs again before you answer yes, your answer counts for the new run.

## The lead of a group

The lead of a [group](terminal-ui/groups.md) works in all of its projects. Ask it how two of them fit together, or let it make a task in the right one. Everything above applies to it, except for the following:

- **Where it runs:** in a directory that nook keeps for the group, `~/.nook/groups/<id>`. It stays the same when you rename the group, so the conversation goes on. It is no repository, and the lead can put files of its own there. It has to be a real directory: if there is a symlink in its place, or in place of a file that nook writes there, the lead doesn't start, and nook leaves what the link leads to as it is.
- **Which agent it is:** the first one with `interactive_args` in your own settings, `~/.nook/nook.toml`, with the `[env]` of that file. The `nook.toml` of a project doesn't count, because it says nothing about the other projects.
- **What it knows:** nook writes the names of the projects, the paths of their clones, and the lines about `nook` into `CLAUDE.md` and `AGENTS.md` in that directory, again at each start. They say that a task belongs to exactly one project, and that the lead names the project before it changes something there.
- **What it can reach:** the clones themselves, not copies. nook gives Claude Code and Codex their paths with `--add-dir`. OpenCode needs no argument for that.
- **What it doesn't get from the projects:** Claude Code loads only the skills, commands, subagents, and plugins of these clones. It doesn't load their `CLAUDE.md`, hooks, MCP servers, or permissions, and nook tells it to read the `CLAUDE.md` or `AGENTS.md` of a project before it works there. Claude Code also asks whether you trust the directory, and each clone that you never trusted before.
- **A project that is [stopped](terminal-ui/projects.md#stopping),** or whose clone can't be found, is left out, and the lead is told why. If that leaves no project, the lead doesn't start.
- **If the group changes while it runs,** that counts from its next start. The terminal UI then shows which projects it was started with, and `nook lead --group` says it when you leave. To start it again, exit its program and go back to it. With Claude Code, the conversation goes on.
- **If the group is gone,** because you remove it or its last project leaves, the conversation ends. nook refuses that while the lead is working. The dialog in the terminal UI says it before. Files that the lead put into its directory stay.
