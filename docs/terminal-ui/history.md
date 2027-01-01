# Every stop and start of a task

If a task has stopped at least once, [its details](details.md) have a heading under `More`, such as `History  stopped 3 times`. Its item `Every stop and start` shows when and why the task stopped, why it continued, and what its agent was told then:

```text
09:31  ✗ stopped     test: exit code 101
09:32  ↻ retried     by itself, 1 of 2
       told: the log of the gate
09:50  ‖ stopped     limit of the plan
12:00  ↻ went on     the limit is over
12:41  ✓ gates passed
12:55  ✓ approved    by you
```

These are the entries that `nook task history` prints. [When and why a task stopped](../task-history.md#what-the-entries-say) explains each one.

- **The oldest is first, and the end is in view.** Give the text the keys with `l` to scroll, and find something in it with `/`. You see the last 200 entries, and the first line says how many older ones are not shown.
- **In a narrow terminal, such as one of 60 columns, the reason is on the next line.** No entry is cut.
- **It follows the task.** When something happens to the task, nook reads the text again. If its end is in view, you see the new entry. Otherwise the text stays where you are.
- **nook reads it only while you look at it.** You see `Reading…` until the daemon has answered. `Could not read it` says why there is no text. If only the last entries couldn't be read, the text stays, and a line above it says so. nook tries again after some seconds, and when something happens to the task.
- **The heading is missing** if the task has never stopped, and also if the daemon is an older version that doesn't count the stops.
