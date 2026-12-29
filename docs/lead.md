# The lead of a project

Each project has a **lead**: an agent that belongs to no task and answers questions about the project. Ask it about the code, or think a task through with it before you make one. There is nothing to set up.

```console
$ nook lead
```

It shows the terminal of the lead, like [a conversation about a task](terminal-ui/talking.md). It takes no slot from the tasks. Ask it for a task, and it [makes one](#making-a-task). So far, the lead is only on the command line, not in the terminal UI, and a group has no lead yet.

| Command | What it does |
| --- | --- |
| `nook lead` | Talks with the lead of the current project. |
| `nook lead clear` | Ends the conversation, also if the lead works. The next talk begins a new one. |
| `nook lead list` | Lists the conversations with the lead of the current project. |
| `nook lead log [number]` | Prints what was on the screen in a conversation, or in the last one. Use `nook lead log 2 \| less -R` for a long one. |
| `nook lead status` | Shows how the leads of all projects stand, with `--json` [as JSON](status-json/lead.md). |

## Making a task

Tell the lead what you want, for example "make a task for that". It writes the title and the prompt, and Nook puts the task into the queue of the project. There is no question before. The lead is told to say this line then:

```text
+ task 24 for app · Retry failed uploads · queued
```

The end of `nook lead` names each task that was made while you were there, also if the lead does not say so or the conversation was cleared meanwhile. `nook lead status` and `nook lead clear` name those of the whole conversation. `nook status 24` says `from the lead of app` for it.

- **It is a task like any other.** It waits for a slot, for space on the disk, or for a project that is [stopped](terminal-ui/projects.md#stopping). Its gates run, and the rules of the project decide about it. If it is not what you meant, cancel it with `nook task drop 24`.
- **The lead chooses only the title and the prompt,** and not the agent, the priority, or the branch. It makes tasks only for its own project. The agent of the task sees nothing of your conversation, so the lead has to write everything into the prompt.
- **It can make a task only while it answers a message of yours,** and at most 10 for one message. After you broke an answer off, it can make one again with your next message. A message that you send while it still answers begins an answer of its own after that one, and it can make tasks then too. It may not count anymore if you broke the first answer off, and neither does your last message if a hook of your own sends the lead back to work after its answer. The lead is told so if it asks for a task then: send another message. So that no turn begins without you, Nook gives the lead [no tool](#which-agent-it-is) that schedules a prompt, and turns off work in the background. [What Nook cannot rule out](security-model.md#what-nook-does-not-protect-against) is in the security model.
- **It can make none if all hooks of Claude Code are turned off,** for example with `disableAllHooks` in the settings. Only a hook tells Nook of your message. The lead is told that reason if it asks for a task, and [so are you](#it-changes-nothing).
- **If a task cannot be made, the lead is told why, and there is none.** That is so, for example, for a prompt of more than 120 KiB, for one that begins with `-` or `/`, because the agent of the task could take it for an option or a command, and for a title of more than 256 characters or of several lines.
- **No task is made twice** if the daemon is killed or the connection breaks while the lead asks for it. If the lead cannot find out whether there is a task, it is told to say so, and `nook lead status` shows it.

Text in the repository can also bring the lead to make a task. [The security model](security-model.md#what-nook-does-not-protect-against) says what that can do.

## Leaving and coming back

- **`ctrl+g q` leaves the lead,** and it goes on. `nook lead` comes back to the same screen, also from another terminal. Several terminals can show it at the same time.
- **Its program ends 10 minutes after the last terminal left it,** but not in the middle of an answer, also if that waits for a permission or for your choice. The next talk starts it again and goes on in the same conversation. If that is not possible, a new conversation begins, and Nook says why.
- **An answer is over once Claude Code says so.** If you break the answer off or say no to a question for a permission, it is over once the screen has rested and you have done nothing in the terminal for 10 seconds, because a message of yours that was waiting can start the next answer at once. This needs Claude Code 2.1.335. An older version says at each start that it does not know the hook `Interrupt`: choose `Continue`, or update it. Nook can miss the end all the same, for example if a hook of your own refuses your message. Then the program may end after one hour without a word from Claude Code, a screen that shows work, or a key. The time in which the machine sleeps does not count. Nook then says that the last answer may not be complete.
- **If you update Nook, the new version starts only once the answer of the lead is over,** as with a task that runs. If you do not want to wait, go to the lead with `nook lead`, or end the conversation with `nook lead clear`. If the commands already have the new version and cannot reach the lead, `nook daemon stop` ends it, together with the tasks that run.
- **`nook lead status` says whether the lead is `working`, `waiting`, has `answered`, or `needs you`** for a permission or a choice. That can be wrong for a while, and nothing else depends on it.
- **If the daemon stops or is killed,** the program of the lead ends too. The next talk goes on in the same conversation. Nook says that the program ended. An answer that was not complete is lost, and after a kill Nook cannot tell whether there was one. What the lead had changed is kept as below.

If Nook could not stop a program of the lead, `nook lead status` and the end of `nook lead` say that it may still run, until it has ended. The next talk, `nook lead clear`, and the removal of the project try again to stop it, and are refused if that fails. The error names its process group, so that you can end it yourself.

## Which agent it is

The lead is the first `[[agent]]` of the project with `kind = "claude-code"`. Codex and OpenCode cannot be the lead yet. If a project has no other agent, `nook lead` says so, and you can add one to `~/.nook/nook.toml` for every project.

Claude Code asks once whether you trust the folder when you talk with the lead for the first time. The folder is the copy of the next section.

The lead has the [sandbox](terminal-ui/agents.md#the-sandbox) of Claude Code, also if the agent has no `sandbox = true`. On Linux, that needs `bwrap` and `socat`.

- **Of the tools that Claude Code brings, Nook gives it only those to read, to search, to ask you, and to use subagents:** `Agent` (`Task` in some versions), `AskUserQuestion`, `Bash`, `Glob`, `Grep`, `Read`, `ToolSearch`, `WebFetch`, and `WebSearch`. It gets none to use a skill by itself, to write to another session, or to plan a prompt in the cloud. The tools of your MCP servers are to stay. Nobody has [tried this list with the real program](agent-behavior.md#113-the-lead-of-a-project) yet. If the `interactive_args` of the agent have a `--tools` of their own, the lead has only the tools that are in both lists. With `--restricted`, it has `Bash` and `WebFetch` only if that `--tools` names them.
- **Its commands can write nowhere,** not even into the temporary directory. That holds whatever `sandbox_write`, `--add-dir`, or a rule for `Edit` in your settings open. The next points name what does not hold to that. A command that needs to write a file, such as a build, fails.
- `sandbox_hosts` and `sandbox_localhost` are open for it as for tasks.
- **The settings files of Claude Code can open more: your own, and the `.claude/settings.json` that is committed in the repository.** The copy has that file too. Claude Code adds the lists of both to those of Nook. So commands in `sandbox.excludedCommands` run outside of the sandbox and can write, and hosts in `sandbox.network.allowedDomains` and sockets in `allowUnixSockets` are open. So is every socket with `allowAllUnixSockets`. Claude Code asks you before it runs an excluded command, unless a rule in one of these files allows it.
- **The hooks in these files run outside of the sandbox,** as in your own sessions of Claude Code. So look at the `.claude/settings.json` of a repository that you do not know before you talk with its lead.

## What it reads

**The lead is given a copy of the branch that a new task starts from,** in `~/.nook/leads/<project>/copy`. That is the default branch, or the `base` in the `[worktree]` of `nook.toml`. Nook makes it when you first talk with the lead, and removes it with the project. It borrows the history from your clone, so it takes little more than the space of the files.

- **It does not have what you have not committed, and no other branch.** Commit something to that branch, or paste it, if the lead has to know it.
- It does not have the files of submodules. A file in Git LFS is only its pointer.
- **Before each of your messages, Nook brings the copy to the last commit** and tells the lead which one it sees, unless its last answer [is not over yet](#leaving-and-coming-back). Then the lead is told that, and gets the commit with a later message. If the update is not possible, the lead goes on with the old commit, and both of you are told why.
- If somebody deleted the copy, Nook makes it again and says so. A program of the lead that worked in it ends, and the next talk goes on in the same conversation.
- **Your clone must have the files of the last commit.** Nook downloads nothing for the lead, so in a clone from `git clone --filter`, Git must have fetched them before, for example with `git switch` to that branch.

**That is what it is given, and not all that it can read.** Commands of Claude Code can read other files in your home folder, and your MCP servers work for the lead as in your own sessions. Nook does not keep it from that, see [the security model](security-model.md#what-nook-does-not-protect-against).

It also gets what you have written for all your work, such as `~/.claude/CLAUDE.md`. Nook turns the automatic memory of Claude Code off for it, so that it neither gets nor leaves notes outside of the conversation. Nobody has [tried with the real program](agent-behavior.md#113-the-lead-of-a-project) yet whether it still writes some.

## It changes nothing

The lead is told to change nothing. It has no tools for editing files, its Git does not push, and the sandbox keeps its commands from writing. That does not stop everything, for example not an MCP server of yours. So Nook also compares the copy with the commit after each answer, before each update, and when the program has ended. A directory without a file in it is no change, as for Git: Claude Code itself makes some of them.

**What the lead changed is taken away, kept, and shown to you:**

```text
Nook took away what the lead changed: src/main.rs; it is kept in /home/me/.nook/leads/app/conversations/2/changes/1/files, and Git does not see .git.kept there
```

That directory has everything that was in the copy then. To use a change, take it from there, or let the lead make a task for it.

**Git finds no repository in there,** because one that the lead has written could run a program as soon as somebody calls `git status`. So each `.git` is called `.git.kept`, also that of a repository in a directory further down, and each `HEAD` next to the objects of a repository is called `HEAD.kept`. If a name is taken, a number follows. The files of the change can be read without that. If you need the history in there, look for programs in the `config` and in `hooks` of that repository first, and then give both their names back.

Claude Code itself can write in the copy too. It keeps answers of yours in `.claude/settings.local.json`: a permission that it has to remember for the project, or whether to use a server of the `.mcp.json` in the repository. Such a file can also give rights, so Nook takes it away like any other change, and Claude Code asks again the next time its program starts. If a change names that file or `.claude/`, Nook also says that it can be yours. Put a permission that has to stay into your own `~/.claude/settings.json`.

**Something that ran as another user can leave a directory that Nook cannot open or move,** for example a `docker` command. Nook keeps the change all the same, and says below it what it could not look at or rename. Git can find a repository there, so do not run Git in it before you have looked. If something cannot be moved by itself, Nook moves the rest of the copy as a whole into a directory `copy` in the change. If the copy itself is of another user by then, it becomes `~/.nook/leads/<project>/copy.kept` instead. A program of the lead that worked in it ends then, and the next talk goes on in the same conversation.

If Nook cannot keep a change at all, for example because the disk is full, it leaves the copy as it is and the lead does not go on until that works.

If a new conversation begins because the last one could not go on, Nook says where the changes of that one are. The new one does not get them.

**If all hooks of Claude Code are turned off,** with `disableAllHooks` in the settings or with `--safe-mode` or `--bare` in the `interactive_args`, Nook hears nothing from the lead. It says so once you have sent a message, brings the copy up to date only when the program starts, and finds a change only when the program has ended. **The lead can make no tasks then,** because Nook cannot know that you sent a message. After that, `nook lead` says at the start that it heard nothing from an earlier program, and does not offer tasks, until a hook of a later program says something. The same happens if you end the program at the question whether you trust the folder, and then nothing is wrong. After a kill of the daemon, Nook may know of the silence only with your next message. To have tasks again, allow hooks, end the program with `/exit`, and go to the lead again. That begins a new conversation, because Nook does not know where the silent program kept the last one. You can also [make the task yourself](first-task.md).

## Earlier conversations

`nook lead clear` ends a conversation. Nook keeps what was on its screen, up to 64 MiB, without a time limit, and also after the project was removed. The conversations are in `~/.nook/leads/<project>/conversations`, each in a directory with its number, together with what the lead changed in it. Delete such a directory if you need the space, but not that of the conversation that goes on.

Nothing of a conversation comes into the next one, or into that of another project. If you remove a project and later add one with the same name, `nook lead list` also shows the conversations of the first one. Its lead gets nothing of them.

## When it does not start

- **The project is [stopped](terminal-ui/projects.md#stopping).** Start it again first.
- **The agent has no `interactive_args`.** [Talking with an agent](terminal-ui/agents.md) needs them, and the error says what to add.
- **An agent calls it.** Only a person can use these commands, so an agent of a task cannot read what you said to the lead with them.

Nook does not remove a project while its lead is in the middle of an answer. Go to it with `nook lead`, or end the conversation with `nook lead clear`.
