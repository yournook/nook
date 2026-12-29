# Every stop and start of a task

If a task has stopped at least once, [its details](details.md) have a heading near the end of the list, such as `history  stopped 3 times`. Its item `every stop and start` shows when and why the task stopped, why it went on, and what its agent was told then:

```text
09:31  ✗ stopped     test: exit code 101
09:32  ↻ retried     by itself, 1 of 2
       told: the log of the gate
09:50  ‖ stopped     limit of the plan
12:00  ↻ went on     the limit is over
12:41  ✓ gates passed
12:55  ✓ approved    by you
```

These are the entries that `nook task history` prints. [When and why a task stopped](../task-history.md#what-the-entries-say) says what each one means. [The history of a project](../project-history.md) is only on the command line.

- **The oldest is first, and the end is in view.** Give the text the keys with `l` to scroll, and find something in it with `/`. The last 200 entries are there, and the first line says how many older ones are not shown.
- **In a narrow terminal, the reason is on the next line,** as in a terminal of 60 columns. No entry is cut.
- **It follows the task.** When something happens to the task, the text is read again. If its end is in view, you see the new entry. Otherwise the text stays where you are.
- **It is read only while you look at it.** `Reading…` is there until the daemon has answered. `Could not read it` says why there is none. If only the last entries could not be read, the text stays, and a line above it says so. Nook tries again after some seconds, and when something happens to the task.
- **A task that [the lead](lead.md) added by itself** has the heading `history  added by the lead` until it stops for the first time. Its first entry says from which issue it is and why.
- **The heading is missing** if any other task has never stopped, and also if the daemon is of an older version that does not count the stops.
