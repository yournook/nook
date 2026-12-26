# The tasks behind a dropped one

A task that [waits for another one](board.md#a-task-that-waits-for-others) never starts if that one was dropped or cleaned, and neither do the tasks that wait for it. [You decide](../stuck-tasks.md) what happens to all of them at once.

If tasks wait for the one that you drop, a dialog with the ways opens right after the drop. Later, `B` opens the same dialog, on a task that is stuck and, in [the list of the closed tasks](closed-tasks.md), on the one that was dropped or cleaned. So does `:behind`.

The dialog lists every task that is stuck: those that wait for the dropped one itself, and those that wait only through another one. Below them are the three ways, and which tasks each of them changes. The rules are the same as for `nook task behind`, and [its page](../stuck-tasks.md) has them.

| Key | The way | What it changes |
|---|---|---|
| `x` | Do not wait | The tasks that wait for the dropped one itself do not wait for it anymore |
| `w` | Wait for another | The same tasks wait for another task instead, which you choose from the open ones |
| `D` | Drop them all | All of them are dropped, also those that wait only through another one |
| `j`, `k`, `down`, `up`, the wheel | | Scrolls the tasks if there are too many |
| `esc`, or a click outside | Leave them | Nothing. After `w` or `D`, it goes back to the ways |
| A click on `✕` | Leave them | Nothing |

- **`w` lists the open tasks** of the project, the newest first. Type a word of the title, a state, or a number to find one, go to it with `up` and `down`, and press `enter`. A task that is stuck itself is not listed, behind this one or behind another one, because whatever waits for it is stuck too.
- **`D` asks first** and names each task. `enter` drops them.
- **If something is wrong,** the dialog says what, and nothing has changed. If other tasks wait by then, it shows them anew.
- **If you do something else when the offer comes,** for example type to an agent, no dialog opens. The last row names the tasks that are stuck, after what became of the dropped one.
- **Closing the dialog does not take back a way** that you have already chosen. While it says `Asking the daemon…`, `esc` closes it, and the last row says what became of the tasks.
- **If a task is stuck behind several,** `B` on it is about the one with the lowest number first. In the list of the closed tasks, `B` is always about the chosen one.
