# The lead of a project or a group

Each project has a **lead**: an agent that belongs to no task and answers questions about the project. Ask it about the code, or think a task through with it before you make one. Each [group](terminal-ui/groups.md) has a lead of its own too, which reads all projects of the group. There is nothing to set up.

```console
$ nook lead
$ nook lead --group shop
```

It shows the terminal of the lead, like [a conversation about a task](terminal-ui/talking.md). It takes no slot from the tasks. Ask it for a task, and it [makes one](#making-a-task). Ask it for something that needs several, and it [drafts a plan](#a-plan-of-several-tasks). Ask it which issues to work on, and it [suggests tasks from them](#tasks-from-issues). If you let it, it also [deals with small things](#small-things) for which tasks stop. In the terminal UI, press `i` in the list of projects, or `i` and then `p` or `g` on the board: [Talking with the lead](terminal-ui/lead.md).

| Command | What it does |
| --- | --- |
| `nook lead` | Talks with the lead of the current project. |
| `nook lead clear` | Ends the conversation, also if the lead works. The next talk begins a new one. |
| `nook lead list` | Lists the conversations with the lead of the current project. |
| `nook lead log [number]` | Prints what was on the screen in a conversation, or in the last one. Use `nook lead log 2 \| less -R` for a long one. |
| `nook lead may` | Shows what the lead [may do without being asked](#what-it-may-do-without-being-asked). With `--issues` or `--needs-you`, it changes that. |
| `nook lead plan [number]` | Shows [a plan](#a-plan-of-several-tasks) that the lead has drafted, and creates its tasks if you agree. |
| `nook lead suggestions` | Shows the [tasks that the lead suggests from issues](#tasks-from-issues), with the whole text of each issue and each prompt. |
| `nook lead status` | Shows how the leads of all projects and groups stand, with `--json` [as JSON](status-json/lead.md). |

**With `--group shop`, each of them is about the lead of the group `shop`,** from any directory. `nook lead status --group shop` shows only that one. What this page says about the lead of a project holds for that of a group too, except for [what is different](#the-lead-of-a-group).

## Making a task

Tell the lead what you want, for example "make a task for that". It writes the title and the prompt, and Nook puts the task into the queue of the project. There is no question before. The lead is told to say this line then:

```text
+ task 24 for app · Retry failed uploads · queued
```

The end of `nook lead` names each task that was made while you were there, also if the lead does not say so or the conversation was cleared meanwhile. `nook lead status` and `nook lead clear` name those of the whole conversation. `nook status 24` says `from the lead of app` for it.

- **It is a task like any other.** It waits for a slot, for space on the disk, or for a project that is [stopped](terminal-ui/projects.md#stopping). Its gates run, and the rules of the project decide about it. If it is not what you meant, cancel it with `nook task drop 24`.
- **The lead chooses only the title and the prompt,** and not the agent, the priority, or the branch. The lead of a project makes tasks only for that project, and [that of a group](#the-lead-of-a-group) for each project of the group. The agent of the task sees nothing of your conversation, so the lead has to write everything into the prompt.
- **It can make a task only while it answers a message of yours,** and at most 10 for one message. After you broke an answer off, it can make one again with your next message. A message that you send while it still answers begins an answer of its own after that one, and it can make tasks then too. It may not count anymore if you broke the first answer off, and neither does your last message if a hook of your own sends the lead back to work after its answer. The lead is told so if it asks for a task then: send another message. So that no turn begins without you, Nook gives the lead [no tool](#which-agent-it-is) that schedules a prompt, and turns off work in the background. [What Nook cannot rule out](security-model.md#what-nook-does-not-protect-against) is in the security model.
- **It can make none if all hooks of Claude Code are turned off,** for example with `disableAllHooks` in the settings, or if you have not [trusted the hooks in Codex](#a-lead-with-codex). Only a hook tells Nook of your message. The lead is told that reason if it asks for a task, and [so are you](#it-changes-nothing).
- **If a task cannot be made, the lead is told why, and there is none.** That is so, for example, for a prompt of more than 120 KiB, for one that begins with `-` or `/`, because the agent of the task could take it for an option or a command, and for a title of more than 256 characters or of several lines.
- **No task is made twice** if the daemon is killed or the connection breaks while the lead asks for it. If the lead cannot find out whether there is a task, it is told to say so, and `nook lead status` shows it.

Text in the repository can also bring the lead to make a task. [The security model](security-model.md#what-nook-does-not-protect-against) says what that can do.

## A plan of several tasks

If what you want needs several tasks, tell the lead that, for example "plan the reminders as several tasks". It drafts a plan: a [file of tasks](task-files.md) with their prompts and with what each one waits for. **No task is created before you agree.** There is nothing to turn on for this.

`nook lead plan` shows the plan, then the tasks in the order in which they start, and asks. Do this in another terminal, or leave the lead first:

```console
$ nook lead plan
plan 1 of the lead of app for app

[[task]]
name = "table"
prompt = "Add the table for reminders"

[[task]]
name = "api"
prompt = "Use the table in the API"
after = ["table"]

the plan has 8 lines

order  name   priority  waits for  title
1      table  normal    -          Add the table for reminders
2      api    normal    table      Use the table in the API
Create 2 tasks? [Y/n]
```

- **If you agree, all of its tasks are created, or none.** Nook checks the plan again first. If something in it is not possible anymore, for example because you took an agent out of `nook.toml`, it says why and creates nothing. If that is so before it asks you, it asks whether to turn the plan down instead, so that the plan does not wait for ever. Two terminals that agree at the same time create the tasks only once. `nook status` says `from the lead of app` for each task.
- **If a task is for an [issue](task-files.md#what-a-task-can-have), you see the whole text of the issue too,** because its agent gets that text. If the text changes after you have seen it, nothing is created, and you can look again. The line with the number of lines tells you whether the beginning is out of sight.
- **If you say no, nothing is created,** and the lead is told so with your next message. Tell it what to change, and it drafts another plan. `nook lead plan 1` asks you again if you change your mind.
- **A later plan for the same project takes the place of an earlier one** to which you have not agreed. So nothing is created in two versions. The earlier one can still be read by its number.
- **`nook lead status` names each plan that waits for you** in the conversation that goes on and in the last one before it that had plans, with the command that shows it, such as `nook lead plan 1 --conversation 2`. `nook lead` names them when you come to the lead, and at its end those that are new. Without a number, `nook lead plan` shows the first one of the conversation that waits, or else the last one.
- **If the conversation is over,** for example after `nook lead clear`, its plans still wait. Nook goes on naming those of the last earlier conversation that had plans, until you decide, and `nook lead plan` shows them until the next conversation begins. The plans of older ones can still be read and agreed to with that command. If you remove a project, the plans of its lead are not for a later project of the same name.
- **To change a plan yourself,** let Nook write it into a file: `nook lead plan > plan.toml`. Then `nook run --file plan.toml` creates the tasks from it, as tasks of yours. Without a terminal, nobody is asked, and only the file is printed.

Nook checks a plan when the lead drafts it, and tells the lead each mistake with its line. Such a plan is not kept, so you see only one that can be created at that moment. A plan can use every key of a [file of tasks](task-files.md#what-a-task-can-have), and it counts as one of the 10 tasks that the lead can make for one message. The lead of a group drafts a plan for each project, and the agents of its tasks [read the other projects](#the-lead-of-a-group) too. If the agent of a task cannot be given other repositories, the lead is told so, and `nook lead plan` warns you before it asks. The rest of [what holds for a single task](#making-a-task) holds for a plan: the lead can draft one only while it answers a message of yours, and no plan is there twice if the daemon is killed meanwhile.

## Tasks from issues

Ask the lead which issues can begin, for example "which issues should we do next?". It reads the open issues of the project on GitHub and suggests at most 5 tasks. **No task is made before you choose it.** There is nothing to turn on, and the lead does not look at the issues before you ask, unless you [let it](#what-it-may-do-without-being-asked).

```text
The lead suggests tasks from the issues of app. `nook lead suggestions` shows the whole text of each. Type only the numbers of those that you want to it, such as `1`, and Nook adds them:
1 · #52 · Retry failed uploads · Nothing blocks it. · for: Uploads survive a short loss of the network. · done when: A test cuts the connection and the upload ends.
2 · #57 · written by eve, who may not write to the repository as far as Nook knows · Show the retries · It changes the same file as #52. · for: People see why an upload is slow. · done when: The list names the number of retries.
left out #53: it does not say when it is done
```

Type `1 2` or `1,2` to the lead and press Enter, and nothing else in that message. Nook adds these tasks and tells the lead, and the notes of `nook lead` and `nook lead status` say so too. The list also stands there until each of its tasks is made.

**`nook lead suggestions` shows everything that the agent of each task would get:** the whole text of the issue as the lead has read it, and the whole prompt. Run it in another terminal, for a project in its directory. Do that before you choose an issue that says `written by`: it counts only because somebody put the label on it, and its text is that of somebody who may not write to the repository. If the text changes after the lead has read it, no task is made.

**Nook decides which issues the lead gets, and not the lead.** Anybody can write an issue in a public repository, and its text can try to steer the lead. So an issue counts only if it is open, if there was never a task for it, and if one of these is true:

- Somebody wrote it who may write to the repository.
- Such a person has put the label on it that `task` under `[github.issues]` in `nook.toml` names, which is `nook` if you set none. The label must still be there, and it must be newer than the last change of the title and of the text. After a change, take the label off and put it on again. With `sync = true` under `[github.issues]`, Nook also [makes tasks from the label itself](terminal-ui/issues.md#tasks-from-a-label), without the lead.

Being a member of the organization is not enough: Nook asks GitHub for the rights of each of these people. **If GitHub does not say, or cannot read an issue whole, that issue does not count,** and `nook lead status` names it with the reason. GitHub may tell that only to somebody who can write to the repository. The lead hears the numbers of the issues that do not count, but not their text.

- **Every task says what it is for and when it is done.** Nook refuses a list in which that is missing, or the reason. It is in the prompt of the task, after what the lead wrote. The agent of the task also gets the text of the issue.
- **For each issue that it leaves out, the lead has to say why.** You see that below the list, also if it suggests nothing.
- **Tasks that would change the same files wait for each other** if the lead says so. Nook refuses an order in which they would wait in a circle. If you choose a task but not the one that it comes after, it is not added, unless that one is a task already. A task can also come after tasks that are there already, which Nook names to the lead together with the issues.
- **A task waits for the issues that block its own on GitHub,** as [one from the label](terminal-ui/issues.md#tasks-from-a-label) does: for each open one under "Blocked by" that has a task, or gets one from the same choice. If one has none, or if somebody dropped its task, the blocked issue is not added, and Nook names the one that blocks it. That also holds if somebody added it after the lead read the issue. Nook looks at this only when you choose: later changes on GitHub do not change what the task waits for.
- **Nook looks at each issue again when you choose it.** It adds none for an issue that is closed, that changed after the lead read it, that does not count anymore, or that is a task by now. The others are added all the same, those of one project together in one step: if the daemon is killed meanwhile, all of them are there or none. What is not there is still in the list, and you can type the numbers again. A task is not added either if it comes after one that was dropped, because it would wait for ever.
- **One issue never gets two tasks this way,** also if the label makes one at the same moment. If you dropped its task, make the next one yourself, with `nook run --issue 52`.
- **Only what you type to the lead chooses.** Nook reads it from the keys that reach the terminal, and the program of the lead has to say within 30 seconds that it got just these numbers. So a number that you type into a menu chooses nothing, and neither do numbers with other words, also in another line of the message. They have to be typed after the last answer, so that you have seen the list. Nook adds nothing and has the lead tell you to type them again if you pasted them, if you used an arrow key or a key that erases more than one character or the row, if they are other digits than `0` to `9`, if you began to type them before the last answer, or right after a command such as `/model`. Numbers that answer a question of its program, such as one for a permission, choose nothing.
- **While a list waits, a message that is only a number is a choice.** If you mean something else by it, write a word too. A task that you did not want can be cancelled with `nook task drop`.
- **A later list takes the place of an earlier one for the same project.** The numbers go on, so an old number never means a new task. If the conversation is over, its lists are gone: ask again.

The lead can suggest only while it answers a message of yours, and a list counts as one of the [10 tasks](#making-a-task) that it can make for one message. Nook reads the oldest 500 open issues, and tells the lead if there are more. An issue of more than about 48 KiB is not given to the lead, which is told to say so. The lead of a group suggests a list for each project, and you can choose from several lists with one message. This was not tried with the real programs yet.

## What it may do without being asked

A lead does nothing by itself until you let it. You decide that for each project and each group:

```console
$ nook lead may --issues suggest
the lead of app may, without being asked
issues     suggest tasks
needs you  off
           never merges, approves, or drops
```

| `--issues` | What happens if an issue is new or has changed |
| --- | --- |
| `off` | Nothing. This is the default. |
| `suggest` | The lead writes [a list of tasks](#tasks-from-issues), from which you choose as always. |
| `add` | The lead writes the same list, and Nook adds its tasks itself. |

`--needs-you small-things` lets the lead look at tasks that stopped and need somebody, and [deal with small things](#small-things) there. `nook lead may` without an option shows how both stand. In the terminal UI, both are in the dialog that [changes a project](terminal-ui/projects.md) or [a group](terminal-ui/groups.md).

**Only a person can change this.** Nook refuses it from every agent, also from the lead, and no file in a repository can turn it on. If you turn it off, that counts at once: what the lead asks for after that is refused, and what it still had to add is not added. The same holds for a list that the lead is making while you change `suggest` to `add` or back: Nook refuses it and tells the lead of the issues again. Tasks that are there already go on. If you turn it on again, the lead begins anew, and hears of all issues that are no task.

**When Nook wakes the lead.** It looks at the issues, and at [the tasks that stopped](#small-things), every 5 minutes, and right after you turn on what the lead may do about them. If there is something new, it starts the program of the lead with a message of its own, in the conversation that goes on. The rules for [which issues count](#tasks-from-issues) are the same.

- **It never comes between you and the lead.** While a program of the lead runs, also one that waits for you, Nook tells it nothing. A program that nobody uses [ends by itself](#leaving-and-coming-back), and Nook looks again after that. If you come to the lead while it answers Nook, you talk with the same program.
- **The lead hears of each issue once,** and again if its title, its text, or what blocks it has changed. An issue for which there was ever a task is not new, whatever becomes of it. Nook also tells the lead nothing about a project that is [stopped](terminal-ui/projects.md#stopping).
- **An issue counts as told once it is in a list of the lead,** also as one that it leaves out, and also in a list that you asked for. There are two exceptions. One that the lead leaves out only because 5 tasks fill the list comes back once there is room: with `add`, when Nook has added the others and fewer than 5 wait for their start, and with `suggest`, when you have chosen from the list. One whose task Nook wanted to add and could not make comes back once.
- **Nook starts the lead at most twice for nothing.** If no list with something new comes of that, for example because GitHub did not answer the lead or because an issue is too long to be given to it, Nook stops and says so in the notes of `nook lead`. It tells the lead only of what is new after that. A task that stopped for which the lead takes no step, and that it does not leave to you either, counts the same way. `nook lead clear` lets it begin anew. If you break the answer off, Nook does not tell the lead the same again.
- **A new conversation knows nothing of the one before.** So after `nook lead clear`, Nook tells the lead of all issues that are no task. What was still to be added from the old conversation is not added, and the lead lists it anew.
- **This message is not one of yours.** The lead can make a list for it, and no [single task](#making-a-task) and no [plan](#a-plan-of-several-tasks). It is told what may be done, and to ask nothing that it needs an answer to.

**When Nook adds tasks itself:**

- **At most 5 tasks that a lead has added by itself wait for their start,** counted over all its lists and projects. The others are added when one of these has started or is gone. Until then, you can still choose them yourself, and what you choose has no such limit.
- **None is added near the limit of your plan,** which is where [the last row of the board](terminal-ui/usage.md) marks it. The same holds for waking the lead. Nook looks at the accounts that new agents use, also if the conversation of the lead is with another one. While you let a lead do something, Nook asks for the usage also if no terminal UI is open. If an agent cannot tell its usage, Nook goes on without it.
- **Nook looks at each issue again before that,** as when you choose it. If the issue has changed, its task is left out, and the lead hears of the issue again. If GitHub does not answer, Nook tries it again.
- **A list that you asked for is yours.** Nook adds nothing of it before you choose, also if the lead lists the same issues again by itself. The same holds for a task that comes after one of these. Issues that had no room in it wait until you have chosen.
- **A promise outlives a later list.** If the lead makes another list while tasks of an earlier one still wait for room, Nook goes on with those that the new list does not name, and the notes name them. If a list that you asked for names them, they are yours to choose, and the notes say that Nook does not add them anymore.

`nook lead`, `nook lead status`, and [the notes in the terminal UI](terminal-ui/lead.md#the-notes) say what the lead did by itself, when, and why, with what is new since somebody looked last:

```text
12:41  + task 24 for app · Retry failed uploads · queued · from #52 · Nothing blocks it.
12:51  left out #53: it does not say when it is done
```

Nook keeps the last 200 of these for each lead. `nook status 24` says `from the lead of app by itself`, and `nook task history 24` [says from which issue and why](task-history.md#what-the-entries-say). If the lead has answered or added something while you were away, [its mark](terminal-ui/lead.md#the-marks-in-the-list) is `●`. If something keeps Nook from going on, such as GitHub that does not answer, the notes say that too, until it works again. Without a conversation, `nook lead status` says it.

**Talk with the lead once before you turn this on.** Claude Code asks you then whether you trust the folder, and Codex whether you trust the hooks of Nook. Nobody is there to answer that when Nook starts the program.

The lead uses [the model that it has when you talk with it](#which-agent-it-is), because it goes on in the same conversation. If its `interactive_args` have no `{prompt}`, Nook cannot wake it, and the notes say so. This holds for Codex too.

Text in an issue can still steer the lead, and with `add`, nobody looks at a task before its agent works. [The security model](security-model.md#what-nook-does-not-protect-against) says what that can do. This was not tried with the real programs yet.

## Small things

A task that stopped waits for you, and often what it needs is small: the network was away, or a gate found a line that is too long. The lead can deal with that by itself. **This is off until you turn it on for the lead of that project or group.** Nothing in a repository can turn it on, and neither can the lead.

```console
$ nook lead may --needs-you small-things
the lead of app may, without being asked
issues     off
needs you  deal with small things
           never merges, approves, or drops
```

[As for the issues](#what-it-may-do-without-being-asked), Nook then looks every 5 minutes, and wakes the lead if a task has stopped that the lead has not dealt with. A task that it has left to you wakes it again only if the task stops for something else. While you talk with the lead, you can also ask it yourself, for example "deal with what has stopped".

The lead reads why the task stopped, the end of its logs, and its changes. Then it takes the step that Nook offers for that, or leaves the task to you. **Nook decides what is small, and not the lead:**

| Why the task stopped | What the lead may do |
| --- | --- |
| The worktree could not be prepared, the agent ended with an error, or the daemon stopped | Start the agent again, like `nook task retry`, with everything that you have asked it for |
| A gate did not pass | Send the agent back to it, like `nook task fix`, with what the lead found out |
| A task that this one started from has other changes now | Bring them in and run the gates again, like `nook task update` |

**Everything else is for you.** That is so for each task that is to be reviewed, for example because of a protected file, a removed test, or a high risk, for one that you stopped or rejected, for one that ran out of time or reached a limit, for one whose gates could not run, for one whose pull request needs something, and for the question of an agent. If a task has several causes, all of them have to be small, and the same step has to help.

The lead also gets no step in these cases:

- You made commits on the branch of the task. If you make some while a step of the lead still waits for a slot, the step gives way to them.
- The task is a conversation with you, or you talked with its agent last.
- The task changed a setting of Git, or Nook could not find out whether it did, or a process of its last run may still be there.
- Nook has [stopped the automatic retries](terminal-ui/stopped-retries.md) of the project.
- A gate did not pass or a run failed, but Nook already knows something that you have to look at in any case: a changed protected file, a high risk, a note of the agent, or a change to another branch or repository.

**The lead can never approve, reject, merge, or drop a task, or answer a permission.** Nook has no way for it to ask for that.

- **The lead acts at most twice on one task,** over the whole life of the task. A retry, a restart of the daemon, and `nook lead clear` do not change that number, and the lead of the project and that of its group count together. What you do yourself does not count.
- **It can act only on the task as it has read it.** If you did something with the task meanwhile, or if it went on, nothing happens, and the lead has to read it again.
- **If you turn it off, the lead takes no step anymore,** also if it is in the middle of an answer. A task that it has started goes on.
- **No step is taken twice** if the daemon is killed or the connection breaks while the lead asks for it. A step is recorded together with the run that it starts, or not at all.

You see what it did, with its reason:

- `nook lead` and `nook lead status` have a line with the time for each thing that it did in this conversation, such as `↻ task 18 sent back to the agent: the lint gate failed`, or `left task 19 to you: the test needs a password`. They stand together with [the tasks that it added](#what-it-may-do-without-being-asked).
- [The history of the task](task-history.md) says `↻ retried  by the lead, 1 of 2: the network was away`.
- **What it found out about a task that it leaves to you** stands with the reasons of the task, in `nook status 19` and in its details in the terminal UI, until the task goes on or needs you for something else, such as another job that failed on GitHub. The lead wrote it and can be wrong.

What a log, a change, or another agent says can try to steer the lead. Nook gives it that as data, between marks that nobody who wrote it can know. It can still be led to a wrong step, but only to one that Nook offers. [The security model](security-model.md#what-nook-does-not-protect-against) says what is left. The lead gets at most the last 8 KiB of a log, 24 KiB of all logs, and the first 16 KiB of the changes. This was not tried with the real programs yet.

## The lead of a group

The lead of a group answers questions about several repositories at once, such as whether `app` still calls something that `api` has removed. It is another agent than the leads of its projects: each has its own copies, its own conversation, and its own tasks, and nothing of one comes into another. A project and a group can have the same name.

**What it reads.** It is given one copy [as below](#what-it-reads) for each project of the group, one beside the other. Before each of your messages, Nook brings each copy to the last commit of its own branch, and tells the lead the commit of each.

- **A project that cannot be read does not keep it from the others.** That is so if you have moved the clone, if there is no commit, or if `nook.toml` has a mistake. The lead is told which project is missing and why, and so are you, when you go to it and in `nook lead status`. Once the project can be read, it is there with your next message. The lead does not start if it can read none.
- **A slow repository does not hold up your message for long.** Nook waits at most 20 seconds for all repositories to say what their last commits are, and at most 45 seconds until all copies are up to date. Then the lead goes on with those that are older, and is told which ones they are. They get their commit with a later message.
- **If Nook [cannot keep a change](#it-changes-nothing) in one copy,** that copy stays as it is, and the lead is told that it cannot read that project until this works. It goes on with the others.
- **It works with a stopped project too.** It reads that one, and a task for it waits until you start the project again.

**A task is for one project.** The lead chooses the project and says which one, and you can tell it otherwise before or after. Its agent [reads the other projects of the group](terminal-ui/reach.md) too, which `nook status 24` shows as `reads api, app`. If the agent of that project cannot be given other repositories, the task is made without them, and the lead is told so.

**If the projects of the group change:**

| What happens | What becomes of the lead |
| --- | --- |
| A project joins | It is there when the program of the lead starts the next time, and the lead is told that it is new. Before that, the lead makes no task in it. The conversation goes on. |
| A project leaves, or is removed from Nook | The conversation ends at once, also in the middle of an answer, because it knows that project. It is kept like one that you have cleared. The next talk begins a new one and says why. The copy of that project is deleted, and what the lead changed in it is kept. |
| The group is removed, or its last project leaves | The conversation ends, and all copies are deleted. What was said and changed stays in `~/.nook/leads/groups/<ID of the group>`. A new group gets a lead of its own, also with the same name. |
| The group or a project gets another name | Nothing changes. |

**Which agent it is.** The first `[[agent]]` with `kind = "claude-code"` or `kind = "codex"` in `~/.nook/nook.toml`. If there is none, it is that of the first project of the group that has one, in the order in which you added the projects. To choose, put the agent that you want first in `~/.nook/nook.toml`. It counts from the next start of the program on, and goes on in the same conversation [if it can](#which-agent-it-is). If the agent comes from a project that cannot be read now, the conversation waits for that project.

**Which settings count.** The program starts in the directory above the copies, which is no repository. So that nothing of one project holds for the others:

- It gets only the `[env]` of `~/.nook/nook.toml`, and that of no project. A relative path in the `command` of an agent begins at that directory, so it does not find a program in a repository.
- What a `[[forbid]]` of any project refuses is refused for all of them. While a project cannot be read, the rules that Nook read there last hold. A project cannot turn off a rule for the lead, only `~/.nook/nook.toml` can.
- **A `.mcp.json`, and the settings and hooks in a `.claude/`, that are committed in one of the repositories do not count.** Claude Code reads these from the directory in which it starts. Your own in `~/.claude` count as ever.
- **A `CLAUDE.md` of a repository is not there at the start.** Claude Code can read one in a directory below once it reads a file there, so its text can come into the conversation then, and can also steer what the lead says of the other projects. Nook cannot keep it from that.

The last two were [tried once with the real program](agent-behavior.md#113-the-lead-of-a-project), on macOS.

**What it writes beside the copies is taken away too,** such as a `CLAUDE.md` or a `.claude/` there, because Claude Code would read it at the next start. That includes [the answers of yours](#it-changes-nothing) that Claude Code keeps there. A directory of another user, which Nook cannot take away, gets another name there, such as `.claude.kept`, and Nook says which.

## Leaving and coming back

- **`ctrl+g q` leaves the lead,** and it goes on. `nook lead` comes back to the same screen, also from another terminal. Several terminals can show it at the same time.
- **Its program ends 10 minutes after the last terminal left it,** but not in the middle of an answer, also if that waits for a permission or for your choice. The next talk starts it again and goes on in the same conversation. If that is not possible, a new conversation begins, and Nook says why.
- **An answer is over once Claude Code says so.** If you break the answer off or say no to a question for a permission, it is over once the screen has rested and you have done nothing in the terminal for 10 seconds, because a message of yours that was waiting can start the next answer at once. This needs Claude Code 2.1.335. An older version says at each start that it does not know the hook `Interrupt`: choose `Continue`, or update it. Nook can miss the end all the same, for example if a hook of your own refuses your message. Then the program may end after one hour without a word from Claude Code, a screen that shows work, or a key. The time in which the machine sleeps does not count. Nook then says that the last answer may not be complete.
- **If you update Nook, the new version starts only once the answer of the lead is over,** as with a task that runs. If you do not want to wait, go to the lead with `nook lead`, or end the conversation with `nook lead clear`. If the commands already have the new version and cannot reach the lead, `nook daemon stop` ends it, together with the tasks that run.
- **`nook lead status` says whether the lead is `working`, `waiting`, has `answered`, or `needs you`** for a permission or a choice. That can be wrong for a while, and nothing else depends on it.
- **If the daemon stops or is killed,** the program of the lead ends too. The next talk goes on in the same conversation. Nook says that the program ended. An answer that was not complete is lost, and after a kill Nook cannot tell whether there was one. What the lead had changed is kept as below.

If Nook could not stop a program of the lead, `nook lead status` and the end of `nook lead` say that it may still run, until it has ended. The next talk, `nook lead clear`, and the removal of the project try again to stop it, and are refused if that fails. The error names its process group, so that you can end it yourself.

## Which agent it is

The lead is the first `[[agent]]` of the project with `kind = "claude-code"` or `kind = "codex"`, in the order of the file. [That of a group](#the-lead-of-a-group) is the first of `~/.nook/nook.toml`. OpenCode cannot be the lead yet. If a project has no other agent, `nook lead` says so, and you can add one to `~/.nook/nook.toml` for every project.

**The lead uses the model of its agent.** It starts with the `interactive_args`, and a task that runs by itself starts with the `args`. So to give the lead another model than your tasks, name it only in the `interactive_args`, such as `["--model", "sonnet", "--", "{prompt}"]`. It counts from the next start of the program on. [A conversation about a task](terminal-ui/talking.md) starts with the `interactive_args` too. If that must keep its model, write an `[[agent]]` of its own for the lead and put it first. Tasks that name no agent take the first one too, so name the other one for them, for example with `nook run --agent`.

**A conversation belongs to the kind of agent with which it began.** If the first agent is of another kind later, the next talk begins a new conversation and says why. The old one is [kept](#earlier-conversations). An agent of the same kind goes on in it.

What this page says is about Claude Code, unless it names another agent. [A lead with Codex](#a-lead-with-codex) says what is different there.

Claude Code asks once whether you trust the folder when you talk with the lead for the first time. The folder is the copy of the next section.

The lead has the [sandbox](terminal-ui/agents.md#the-sandbox) of Claude Code, also if the agent has no `sandbox = true`. On Linux, that needs `bwrap` and `socat`.

- **Of the tools that Claude Code brings, Nook gives it only those to read, to search, to ask you, and to use subagents:** `Agent` (`Task` in some versions), `AskUserQuestion`, `Bash`, `Glob`, `Grep`, `Read`, `ToolSearch`, `WebFetch`, and `WebSearch`. It gets none to use a skill by itself, to write to another session, or to plan a prompt in the cloud. The tools of your MCP servers stay. This was [tried with the real program](agent-behavior.md#113-the-lead-of-a-project). If the `interactive_args` of the agent have a `--tools` of their own, the lead has only the tools that are in both lists. With `--restricted`, it has `Bash` and `WebFetch` only if that `--tools` names them.
- **Its commands can write nowhere,** not even into the temporary directory. That holds whatever `sandbox_write`, `--add-dir`, or a rule for `Edit` in your settings open. The next points name what does not hold to that. A command that needs to write a file, such as a build, fails.
- `sandbox_hosts` and `sandbox_localhost` are open for it as for tasks.
- **The settings files of Claude Code can open more: your own, and for the lead of a project the `.claude/settings.json` that is committed in the repository.** The copy has that file too. Claude Code adds the lists of both to those of Nook. So commands in `sandbox.excludedCommands` run outside of the sandbox and can write, and hosts in `sandbox.network.allowedDomains` and sockets in `allowUnixSockets` are open. So is every socket with `allowAllUnixSockets`. Claude Code asks you before it runs an excluded command, unless a rule in one of these files allows it.
- **The hooks in these files run outside of the sandbox,** as in your own sessions of Claude Code. So look at the `.claude/settings.json` of a repository that you do not know before you talk with its lead.

## A lead with Codex

It works as this page says, with the differences below. It needs Codex 0.180.0 or later. Nook asks the program for its version at each start and refuses an older one, also if your `command` is a script. A start that is refused gives up no conversation, also not that with another agent: update Codex, or go back to that agent, and the lead goes on. Once the program of the new agent has started, the conversation with the other one is over, also if that program ends at once, for example because of a mistake in its settings. It is kept, but the lead does not go on in it.

**Nobody has tried a lead with the real Codex yet.** What is here comes from the source and the documentation of Codex, and [its own section](agent-behavior.md#210-the-lead) says what comes from where.

**You have to trust five hooks of Nook.** Codex runs only the hooks that you trust, and says nothing about the others. The [agents of tasks](terminal-ui/agents.md#codex) have two of them, `session_start` and `pre_tool_use`. The lead also has `user_prompt_submit`, `interrupt`, and `stop`. If `config.toml` does not have the trust for all five as they are now when the program starts, `nook lead` says so and names the file `trust.toml` with the lines for it. It says so until Nook has heard of a message, of an operation, and of the end of an answer, also if you have trusted them meanwhile. Put them into `config.toml` in place of those with the same names, such as the two of the tasks: Codex cannot read a file that has a name twice. `nook lead` says that too after the path of the program `nook` has changed. Codex can also ask you itself at its start. After you have added the lines, end the program in Codex, or with `nook lead clear`, and go to the lead again. Until Nook hears of your messages:

- The lead can make no tasks, because Nook cannot know that you sent a message.
- Its copy is brought up to date only when its program starts.
- What it changes can be found only when its program has ended.
- `nook lead` and `nook lead status` say so once you have sent a message.

**If you trust only some of them,** Nook does without the others:

- Without `pre_tool_use`, it refuses nothing that the lead does, neither a patch nor what a `[[forbid]]` names. The sandbox still holds.
- Without `interrupt`, it does not hear that you broke an answer off, and the lead counts as `working` as in the next point. Once Nook has heard of a message, of an operation, and of the end of an answer, it does not name the missing hooks again before the next start of the program, so it can be silent about this one.
- Without `stop`, it does not hear that an answer is over. The lead then counts as `working` until nothing has happened for one hour. Until then, its copy gets no later commit, and what it changes is found only when its program has ended. It also can make no tasks, because Nook could not tell whether it still answers your message.
- Whichever hook is missing, the lead can make its first task only after Nook has heard of the end of an answer: until then, Nook does not know that it would hear of one. Say again after the first answer that you want the task.

**Its sandbox is always `read-only`.** In it, its commands can write nowhere, and reach neither the network nor `localhost`. On Linux, that needs `bwrap`. `sandbox_write`, `sandbox_hosts`, and `sandbox_localhost` open nothing for it, because nobody has tried how Codex opens a host and still writes nowhere.

**Codex never asks you whether a command may leave the sandbox.** Such a command fails instead, so no single key lets one out. You can still change that yourself, where Codex lets you choose its permissions while it runs. Then commands can write wherever you can, and Nook finds only what they change in the copy. It holds until the program ends: at its next start, the lead has the read-only sandbox again.

**Your command rules of Codex can open the sandbox, and Nook cannot turn them off.** Codex keeps them in `~/.codex/rules`, also when you have once told it not to ask again about a command. A command that such a rule allows runs outside of the sandbox without a question: it can write wherever you can, and reach the network. For the lead of a project, so do the rules in the `.codex/rules` of its repository if you trust the folder. Look through these rules before you talk with a lead, and take out what a lead must not do. What a `[[forbid]]` names is refused also if such a rule allows it, once you have trusted `pre_tool_use`. Codex does not ask Nook about what the lead types into a command that still runs, though. So do not allow a shell or another program that takes commands, such as `bash` or `python3`.

**Nook decides about some of your `interactive_args`:**

| What is in there | What becomes of it |
| --- | --- |
| `--sandbox`, `--ask-for-approval`, `--add-dir`, `--cd`, `--yolo`, and the other options that turn off the sandbox or the trust of hooks. With `-c`, everything below `sandbox_mode`, `sandbox_workspace_write`, `approval_policy`, `permissions`, `default_permissions`, and `memories`, and the features `hooks` and `network_proxy`, also with `--enable` and `--disable`. | The lead does not get it. |
| `--model`, `--oss`, `--local-provider`, `--search`, `--no-alt-screen`, and `--no-daemon`. With `-c`, everything below `developer_instructions`, `model`, `model_provider`, `model_providers`, `model_reasoning_effort`, `model_reasoning_summary`, `model_verbosity`, and `tui`, all of `hooks.state` in one table, and one server such as `mcp_servers.mine`. | The lead gets it. |
| Everything else, such as `--profile`, another feature, or another key with `-c` | The lead does not start, and the error names it. |

Agents of tasks with the same `[[agent]]` still get all of it. Settings in your `config.toml` are not looked at like that, but what Nook decides comes before them.

**What it knows:**

- **It neither gets nor leaves memories.** Nook turns off that feature of Codex for it, as it does with Claude Code.
- It gets your own `AGENTS.md` in `~/.codex`, and the settings, the hooks that you trust, and the MCP servers in your `config.toml`. The MCP servers do not run in the sandbox.
- **The lead of a project gets what is committed in its repository:** the `AGENTS.md`, and the `.codex/` with settings, hooks, and MCP servers if you trust the folder. Nook gives its own settings in the arguments of Codex, which come before those of a repository. Look at the `.codex/` of a repository that you do not know before you trust the folder. The folder is the copy, so an answer for your clone does not count for it.
- **The lead of a group gets no `.codex/` and no `AGENTS.md` of a repository at the start,** because Codex starts in the directory above the copies, which is no repository. It can still read an `AGENTS.md` as a file, and its text can steer it then.

**What else is different:**

- **It has all tools that Codex brings,** because Codex has no option that names them. What a tool does with a command is in the sandbox, and Nook refuses each patch.
- **Nook does not see a search on the web,** and says nothing about it.
- **Codex can ask you something at its first start:** whether you trust the folder, to log in, to trust hooks, or to update. The terminal shows the question, and you answer it there. That is no answer of the lead. If you end the program at such a question, `nook lead` can say at the next start that it heard nothing. Nothing is wrong then.
- **Codex chooses the ID of a conversation itself,** and Nook learns it from the first hook that runs. If Nook has not heard it, for example because the daemon was killed before or because you trust none of the hooks, the next talk begins a new conversation and says that the ID is not known. Nook never lets Codex go on with "the last one".
- **If an answer fails,** for example at a usage limit, Nook knows of no hook that says so. The lead then counts as `working` for Nook until your next message is answered or until nothing has happened for one hour. An update of Nook waits for that. `nook lead clear` ends it at once. The same happens if an agent that the lead has started goes on after the answer.
- **A message that you send while the lead still answers** can become a part of that answer. Nook does not know which is so.

The secret with which Nook knows the lead is only in its environment. The arguments of Codex, which other users of the computer can list, have only the names of the variables. Nook writes nothing into your `config.toml`.

## What it reads

**The lead is given a copy of the branch that a new task starts from,** in `~/.nook/leads/projects/<project>/copies/<project>`. That of a group has them in `~/.nook/leads/groups/<ID of the group>/copies`. That branch is the default branch, or the `base` in the `[worktree]` of `nook.toml`. Nook makes it when you first talk with the lead, and removes it with the project. It borrows the history from your clone, so it takes little more than the space of the files.

- **It does not have what you have not committed, and no other branch.** Commit something to that branch, or paste it, if the lead has to know it.
- It does not have the files of submodules. A file in Git LFS is only its pointer.
- **Before each of your messages, Nook brings the copy to the last commit** and tells the lead which one it sees, unless its last answer [is not over yet](#leaving-and-coming-back). Then the lead is told that, and gets the commit with a later message. If the update is not possible, the lead goes on with the old commit, and both of you are told why.
- If somebody deleted the copy, Nook makes it again and says so. A program of the lead that worked in it ends, and the next talk goes on in the same conversation. The lead of a group works in the directory above its copies, so its program ends only if that is gone.
- **Your clone must have the files of the last commit.** Nook downloads nothing for the lead, so in a clone from `git clone --filter`, Git must have fetched them before, for example with `git switch` to that branch.

**That is what it is given, and not all that it can read.** Commands of Claude Code can read other files in your home folder, and your MCP servers work for the lead as in your own sessions. Nook does not keep it from that, see [the security model](security-model.md#what-nook-does-not-protect-against).

It also gets what you have written for all your work, such as `~/.claude/CLAUDE.md`. Nook turns the automatic memory of Claude Code off for it, so that it neither gets nor leaves notes outside of the conversation. Nobody has [tried with the real program](agent-behavior.md#113-the-lead-of-a-project) yet whether it still writes some.

## It changes nothing

The lead is told to change nothing. It has no tools for editing files, its Git does not push, and the sandbox keeps its commands from writing. That does not stop everything, for example not an MCP server of yours. So Nook also compares the copy with the commit after each answer, before each update, and when the program has ended. A directory without a file in it is no change, as for Git: Claude Code itself makes some of them.

**What the lead changed is taken away, kept, and shown to you:**

```text
Nook took away what the lead changed: src/main.rs; it is kept in /home/me/.nook/leads/projects/app/conversations/2/changes/1/files, and Git does not see .git.kept there
```

That directory has everything that was in the copy then. To use a change, take it from there, or let the lead make a task for it.

**Git finds no repository in there,** because one that the lead has written could run a program as soon as somebody calls `git status`. So each `.git` is called `.git.kept`, also that of a repository in a directory further down, and each `HEAD` next to the objects of a repository is called `HEAD.kept`. If a name is taken, a number follows. The files of the change can be read without that. If you need the history in there, look for programs in the `config` and in `hooks` of that repository first, and then give both their names back.

Claude Code itself can write in the copy too. It keeps answers of yours in `.claude/settings.local.json`: a permission that it has to remember for the project, or whether to use a server of the `.mcp.json` in the repository. Such a file can also give rights, so Nook takes it away like any other change, and Claude Code asks again the next time its program starts. If a change names that file or `.claude/`, Nook also says that it can be yours. Put a permission that has to stay into your own `~/.claude/settings.json`.

**Something that ran as another user can leave a directory that Nook cannot open or move,** for example a `docker` command. Nook keeps the change all the same, and says below it what it could not look at or rename. Git can find a repository there, so do not run Git in it before you have looked. If something cannot be moved by itself, Nook moves the rest of the copy as a whole into a directory `copy` in the change. If the copy itself is of another user by then, it gets another name beside where it was instead, such as `app.kept`, and Nook says which. A program of the lead that worked in it ends then, and the next talk goes on in the same conversation.

If Nook cannot keep a change at all, for example because the disk is full, it leaves the copy as it is and the lead does not go on until that works.

If a new conversation begins because the last one could not go on, Nook says where the changes of that one are. The new one does not get them.

**If all hooks of Claude Code are turned off,** with `disableAllHooks` in the settings or with `--safe-mode` or `--bare` in the `interactive_args`, Nook hears nothing from the lead. It says so once you have sent a message, brings the copy up to date only when the program starts, and finds a change only when the program has ended. **The lead can make no tasks then,** because Nook cannot know that you sent a message. After that, `nook lead` says at the start that it heard nothing from an earlier program, and does not offer tasks, until a hook of a later program says something. The same happens if you end the program at the question whether you trust the folder, and then nothing is wrong. After a kill of the daemon, Nook may know of the silence only with your next message. To have tasks again, allow hooks, end the program with `/exit`, and go to the lead again. That begins a new conversation, because Nook does not know where the silent program kept the last one. You can also [make the task yourself](first-task.md).

## Earlier conversations

`nook lead clear` ends a conversation. Nook keeps what was on its screen, up to 64 MiB, without a time limit, and also after the project was removed. The conversations are in `~/.nook/leads/projects/<project>/conversations`, and those of a group in `~/.nook/leads/groups/<ID of the group>/conversations`, each in a directory with its number, together with what the lead changed in it, the plans that it drafted, and the tasks that it suggested. In the terminal UI, `v` lists them [with the closed tasks](terminal-ui/closed-tasks.md#the-conversations-with-a-lead). Delete such a directory if you need the space, but not that of the conversation that goes on.

Nothing of a conversation comes into the next one, or into that of another project or group. If you remove a project and later add one with the same name, `nook lead list` also shows the conversations of the first one. Its lead gets nothing of them.

## When it does not start

- **The project is [stopped](terminal-ui/projects.md#stopping).** Start it again first. This does not hold for the lead of its group.
- **The lead of a group can read none of its projects,** or its conversation needs [the agent](#the-lead-of-a-group) of a project that cannot be read now. The error says why. `nook lead clear --group shop` begins anew with another agent.
- **The agent has no `interactive_args`.** [Talking with an agent](terminal-ui/agents.md) needs them, and the error says what to add.
- **The lead is Codex, and that is too old, or its `interactive_args` have an option that Nook does not know.** [A lead with Codex](#a-lead-with-codex) says which version it needs and what the options can be. To use another agent, put its `[[agent]]` in front of that of Codex.
- **An agent calls it.** Only a person can use these commands, so an agent of a task cannot read what you said to the lead with them.

Nook does not remove a project while its lead is in the middle of an answer. Go to it with `nook lead`, or end the conversation with `nook lead clear`. The lead of its group does not keep the project: [its conversation ends](#the-lead-of-a-group).
