# When and why a project was stopped

You can [stop a project](terminal-ui/projects.md#stopping), and Nook stops one by itself if a protected Git setting changed. Nook can also stop [only its automatic retries](terminal-ui/stopped-retries.md). `nook project history` lists all of that in order of time:

```console
$ nook project history
09:12  ‖ stopped     by you: the disk is full
10:05  ↻ started     by you
11:40  ✗ retries     stopped by Nook: 5 failed in a row, the last one in task 24
13:02  ↻ retries     allowed again by you
```

`nook project history <project>` shows another project than the one of the current directory. [The history of a task](task-history.md) has when and why one task stopped.

## What the command shows

- **The last entry says how it is now,** each for the project and for its automatic retries. If the project was stopped and started very often since, the entry of the retries can be among those that are not shown. `nook status` always says how it is now.
- **`✗` is a stop by Nook, and `‖` one by you.** A stop has the reason that you or Nook gave. Only a person can start a project and allow its retries again.
- **The times are those of the machine where you run the command.** If the first entry is not of today, a line with its day comes before it. Another one follows each time that the day changes.
- **Nothing is cut in a narrow terminal.** With up to 60 columns, the reason is on the next line.
- **The last 200 entries are shown.** If there are more, the first line says how many older ones are not shown.
- A project without an entry prints `no stop of the project "app" is known`.

With `--json`, the command prints [the same entries as JSON](status-json/project-history.md).

## What is kept

- **Each stop is there once,** also if the daemon is killed at any moment. If you stop a project that you stopped already with the same reason, nothing changes, and the time of the first stop counts. With another reason, that is a new stop. A stop by Nook stays as it is until you start the project.
- **The last 200 stops and starts are kept** in the database of the project. Nook deletes older ones when a new one is recorded.
- **The time before this history.** Earlier versions of Nook recorded only the present stop, and forgot it at the start. So the stops from then are not known, except for one that still held when you updated Nook. When the retries were stopped and allowed again is known also from before.
- **`? unreadable`** is a stop that was recorded and cannot be read. Its time is when the stop was over. The other entries are not affected. While the project is still stopped by it, every command about the project fails and says why, also this one. `nook project start` ends that, and then the entries are all there.
