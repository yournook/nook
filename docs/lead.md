# The lead of a project

Each project has a **lead**: an agent that belongs to no task and answers questions about the project. Ask it about the code, or think a task through with it before you make one. There is nothing to set up.

```console
$ nook lead
```

It shows the terminal of the lead, like [a conversation about a task](terminal-ui/talking.md). It takes no slot from the tasks. So far, the lead is only on the command line, not in the terminal UI. It cannot make a task for you yet, and a group has no lead yet.

| Command | What it does |
| --- | --- |
| `nook lead` | Talks with the lead of the current project. |
| `nook lead clear` | Ends the conversation, also if the lead works. The next talk begins a new one. |
| `nook lead list` | Lists the conversations with the lead of the current project. |
| `nook lead log [number]` | Prints what was on the screen in a conversation, or in the last one. Use `nook lead log 2 \| less -R` for a long one. |
| `nook lead status` | Shows how the leads of all projects stand, with `--json` [as JSON](status-json/lead.md). |

## Leaving and coming back

- **`ctrl+g q` leaves the lead,** and it goes on. `nook lead` comes back to the same screen, also from another terminal. Several terminals can show it at the same time.
- **Its program ends 10 minutes after the last terminal left it,** but never in the middle of an answer. The next talk starts it again and goes on in the same conversation. If that is not possible, a new conversation begins, and Nook says why.
- **If the lead asks you something in the middle of an answer,** such as for a permission, `nook lead status` says `needs you`. The lead then waits for you as long as it takes. It can say the same until your next message if an answer has failed, for example at a usage limit, if you answered such a question with no, or if you pressed Esc right after you had sent a message. Nook cannot tell these apart. If the lead asks nothing, press Esc there, and it counts as done.
- **If you update Nook, the new version starts only once the lead is done,** as with a task that runs. A lead that needs you holds that up too. Answer it, or break the answer off with Esc. If the commands already have the new version and cannot reach the lead, `nook daemon stop` ends it, together with the tasks that run.
- **If the daemon stops or is killed,** the program of the lead ends too. The next talk goes on in the same conversation. Nook says that the program ended. An answer that was not complete is lost, and after a kill Nook cannot tell whether there was one. What the lead had changed is kept as below.

If Nook cannot stop a program of the lead that is over for it, the next talk is refused, and so are `nook lead clear` and the removal of the project. The error names its process group, so that you can end it yourself.

## Which agent it is

The lead is the first `[[agent]]` of the project with `kind = "claude-code"`. Codex and OpenCode cannot be the lead yet. If a project has no other agent, `nook lead` says so, and you can add one to `~/.nook/nook.toml` for every project.

Claude Code asks once whether you trust the folder when you talk with the lead for the first time. The folder is the copy of the next section.

The lead has the [sandbox](terminal-ui/agents.md#the-sandbox) of Claude Code, also if the agent has no `sandbox = true`. On Linux, that needs `bwrap` and `socat`.

- **Its commands can write nowhere,** not even into the temporary directory. That holds whatever `sandbox_write`, `--add-dir`, or your own settings open. A command that needs to write a file, such as a build, fails.
- `sandbox_hosts` and `sandbox_localhost` are open for it as for tasks.
- **Your own settings files of Claude Code can open more.** Claude Code adds their lists to those of Nook. So commands in `sandbox.excludedCommands` run outside of the sandbox and can write, and hosts in `sandbox.network.allowedDomains` and sockets in `allowUnixSockets` are open. So is every socket with `allowAllUnixSockets`.

## What it reads

**The lead is given a copy of the branch that a new task starts from,** in `~/.nook/leads/<project>/copy`. That is the default branch, or the `base` in the `[worktree]` of `nook.toml`. Nook makes it when you first talk with the lead, and removes it with the project. It borrows the history from your clone, so it takes little more than the space of the files.

- **It does not have what you have not committed, and no other branch.** Commit something to that branch, or paste it, if the lead has to know it.
- It does not have the files of submodules. A file in Git LFS is only its pointer.
- **Before each of your messages, Nook brings the copy to the last commit** and tells the lead which one it sees, unless the lead still works. If you break off an answer with Esc, Nook takes the lead for working until its screen was still for 10 seconds. If the update is not possible, the lead goes on with the old commit, and both of you are told why.
- If somebody deleted the copy, Nook makes it again and says so. A program of the lead that worked in it ends, and the next talk goes on in the same conversation.
- **Your clone must have the files of the last commit.** Nook downloads nothing for the lead, so in a clone from `git clone --filter`, Git must have fetched them before, for example with `git switch` to that branch.

**That is what it is given, and not all that it can read.** Commands of Claude Code can read other files in your home folder, and your MCP servers work for the lead as in your own sessions. Nook does not keep it from that, see [the security model](security-model.md#what-nook-does-not-protect-against).

It also gets what you have written for all your work, such as `~/.claude/CLAUDE.md`. Nook turns the automatic memory of Claude Code off for it, so that it neither gets nor leaves notes outside of the conversation. Nobody has [tried with the real program](agent-behavior.md#113-the-lead-of-a-project) yet whether it still writes some.

## It changes nothing

The lead is told to change nothing. Its tools for editing files are turned off, its Git does not push, and the sandbox keeps its commands from writing. That does not stop everything, for example not an MCP server of yours. So Nook also compares the copy with the commit after each answer, before each update, and when the program has ended. A directory without a file in it is no change, as for Git: Claude Code itself makes some of them.

**What the lead changed is taken away, kept, and shown to you:**

```text
Nook took away what the lead changed: src/main.rs; it is kept in /home/me/.nook/leads/app/conversations/2/changes/1/files, and Git does not see .git.kept there
```

That directory has everything that was in the copy then. To use a change, take it from there, or make a task for it.

**Git finds no repository in there,** because one that the lead has written could run a program as soon as somebody calls `git status`. So each `.git` is called `.git.kept`, also that of a repository in a directory further down, and each `HEAD` next to the objects of a repository is called `HEAD.kept`. If a name is taken, a number follows. The files of the change can be read without that. If you need the history in there, look for programs in the `config` and in `hooks` of that repository first, and then give both their names back.

Claude Code itself can write in the copy too, for example into `.claude/settings.local.json` if you let it remember a permission for the project. Nook takes that away like any other change, so Claude Code asks again. Put a permission that has to stay into your own `~/.claude/settings.json`.

If Nook cannot keep a change, for example because the disk is full, it leaves the copy as it is and the lead does not go on until that works.

**If your settings turn off all hooks of Claude Code,** Nook hears nothing from the lead. It says so, brings the copy up to date only when the program starts, and finds a change only when the program has ended.

## Earlier conversations

`nook lead clear` ends a conversation. Nook keeps what was on its screen, up to 64 MiB, without a time limit, and also after the project was removed. The conversations are in `~/.nook/leads/<project>/conversations`, each in a directory with its number, together with what the lead changed in it. Delete such a directory if you need the space, but not that of the conversation that goes on.

Nothing of a conversation comes into the next one, or into that of another project. If you remove a project and later add one with the same name, `nook lead list` also shows the conversations of the first one. Its lead gets nothing of them.

## When it does not start

- **The project is [stopped](terminal-ui/projects.md#stopping).** Start it again first.
- **The agent has no `interactive_args`.** [Talking with an agent](terminal-ui/agents.md) needs them, and the error says what to add.
- **An agent calls it.** Only a person can use these commands, so an agent of a task cannot read what you said to the lead with them.

Nook does not remove a project while its lead works or asks you something. Wait for the answer, answer it, or clear the conversation.
