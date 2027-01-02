# The review of a task that waits for you

If you open a task that needs you, you see the review: what there is to look at, why, and what shows it. Nothing else is there, so that you can decide. `w` shows [all details](details.md) instead, for this task and the next ones, until you press it again or leave `nook`.

| Key | What it does |
|---|---|
| `enter` | Does [what comes next](#what-enter-does), which the filled button in the last row names |
| `j`, `k`, `down`, `up` | Goes to the next or the previous thing to look at, or scrolls what shows it if that has the keys |
| `l`, `right` | Gives the keys to what shows it |
| `h`, `left` | Gives the keys back to the list |
| `ctrl+d`, `ctrl+u` | Scrolls it by half of its height |
| `n`, `N` | If the changes have the keys: goes to the line of the next or the previous reason |
| `L` | Chooses a line for [a note](#notes-on-lines) |
| `x` | Settles the note on the chosen line |
| `a`, `r`, `i`, `f`, and the others | [Does something with the task](actions.md) |
| `w` | Shows all details |
| `q`, `esc` | Goes one step back, and then to the board |

- **The list** has one entry for [each thing that there is to look at](../task-model.md#what-there-is-to-look-at), such as a file or a gate, with all reasons that are about it. `●` marks one that you have not looked at, and `○` one that you have. In a narrow terminal, there is no list, and `2 of 5` says where you are.
- **Beside it** are the reasons for the chosen one, the path of the file or the name of the gate, and then the changes or the log. If the reasons are about several lines, each has its line, such as `:24`. Click it to go there.
- **Where else the file is named.** Below the changes of a file are the first lines in which you, or the agent, named it: in what was asked, and in the last message or the note of the agent. nook only looks for the name of the file. If nobody named it, it says so.
- **What you have looked at** is [kept by the daemon](../task-model.md#what-was-seen), so your other windows and devices show the same.

## What `enter` does

The filled button in the last row is the best next step:

1. If you wrote a note since the last run, it rejects the task with your notes, after you have confirmed it in the dialog.
2. If there is something that you have not looked at, it goes there, and says how much is left.
3. Otherwise, it is [what helps first](actions.md#what-helps-first), such as `Approve all 5`. The dialog asks you first.

The keys of the other ways are beside it, and they work at any time.

## Notes on lines

Write down what is wrong where you see it. The agent gets [every note that is not settled](../task-model.md#notes-on-lines) with the next rejection, with the file and the line.

1. Press `L` while the changes of a file are shown, in the review or in all details. A line is marked. Choose another one with `j` and `k`, or click it.
2. Press `enter`, write the note, and press `enter` again. It is now below its line.
3. Press `r` to reject the task. The dialog lists the notes that go along, so you need not write a reason. Scroll them with `up` and `down` as long as you have written none.

- **Change a note** with `enter` on its line. If you delete the whole text, the note is gone.
- **Settle a note** with `x` on its line, or on the note in all details, where `Your notes on lines` has all of them. It does not go along anymore. `x` on a settled note in that list opens it again.
- **Leave the lines** with `esc`.
- A commit and a log have no lines for notes, because their lines are not those of the change that you decide about.
