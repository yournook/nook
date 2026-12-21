
CREATE TABLE events (
    seq INTEGER PRIMARY KEY,
    task_id INTEGER NOT NULL,
    kind TEXT NOT NULL,
    data TEXT NOT NULL,
    recorded_at INTEGER NOT NULL
) STRICT;

CREATE INDEX events_by_task ON events (task_id, seq);

CREATE TRIGGER events_are_not_updated BEFORE UPDATE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;

CREATE TRIGGER events_are_not_deleted BEFORE DELETE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;

CREATE TABLE tasks (
    id INTEGER PRIMARY KEY,
    branch TEXT NOT NULL,
    worktree TEXT NOT NULL,
    state TEXT NOT NULL,
    reason TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

CREATE UNIQUE INDEX tasks_by_active_branch ON tasks (branch) WHERE state <> 'cleaned';
CREATE UNIQUE INDEX tasks_by_active_worktree ON tasks (worktree) WHERE state <> 'cleaned';
