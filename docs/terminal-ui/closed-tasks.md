# The closed tasks

`v` lists the tasks that were merged, cleaned, or dropped, with the last one first: how each ended, and why. Of a dropped task, the reason is your note. Their worktrees are gone, but everything that Nook recorded is still there.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up`, `g`, `G`, `ctrl+d`, `ctrl+u` | Moves in the list |
| `enter` | Opens the details with the results and the logs. `q` comes back to the list |
| `t`, `T` | [Resumes or retries](resume.md) a dropped task |
| `B` | Plans [the tasks that wait for a dropped or cleaned task](stuck-tasks.md) again |
| `/` | Finds a closed task, as on the board, or a conversation by its number and whose lead it was with |
| `q`, `v`, `esc` | Goes back to the board |

A click on the chosen task opens it, and one outside closes the list. A merged or cleaned task cannot run again.

## The conversations with a lead

A [conversation with a lead](lead.md) that is over, for example because you cleared it, stands among the tasks where its end is, with a `◆`. The board of a project has those with its own lead, and the board of a group has those with the lead of the group and with the leads of its projects. One of which nobody can tell when it ended is below everything else, without an age.

`enter` opens a conversation. It can be read, and nothing else: nothing goes to a lead, and what acts on a task does nothing there. The keys to scroll are those of a log, `/` finds a text in it, `n` and `N` go to the next and the previous match, and `q` comes back to the list.

What you see is the text that was on the screen of the lead, without its colors. Nook does not record how large the terminal was, and takes the height from the rows that the program went to. So lines can be broken in other places, and some can be there twice or be missing, above all if the size changed. Of a program that uses the whole screen, only what was on it last is there. Of a very long conversation, the beginning is left out, and the window says so. If a recording takes longer than 10 seconds to become text, the window says that instead. [`nook lead log`](../lead.md#earlier-conversations) prints all that Nook recorded.

The list is read when you press `v`. A conversation that is cleared in another terminal after that is there when you open the list again. If the conversations with a lead cannot be listed, the list says of which lead and why.
