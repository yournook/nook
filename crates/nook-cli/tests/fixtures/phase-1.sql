-- The database of a nook from before #101, as `sqlite3 nook.db .dump` printed it. The
-- home directory is {home}, and the boot ID was replaced.
PRAGMA foreign_keys=OFF;
BEGIN TRANSACTION;
CREATE TABLE events (
    seq INTEGER PRIMARY KEY,
    task_id INTEGER NOT NULL,
    kind TEXT NOT NULL,
    data TEXT NOT NULL,
    recorded_at INTEGER NOT NULL
) STRICT;
INSERT INTO events VALUES(1,1,'task_created','{"branch":"nook/1","prompt":"fix \"it\"\non two lines","reason":"a slot was free","state":"preparing","worktree":"{home}/.nook/worktrees/app/nook-1"}',1797655967002);
INSERT INTO events VALUES(2,1,'state_changed','{"from":"preparing","reason":"the worktree is ready","to":"running"}',1797655967093);
INSERT INTO events VALUES(3,1,'process_group_started','{"boot_id":"another-boot","pgid":71953}',1797655967095);
INSERT INTO events VALUES(4,1,'state_changed','{"from":"running","reason":"the agent exited with code 0","to":"verifying"}',1797655967429);
INSERT INTO events VALUES(5,1,'commit_recorded','{"commit":"824f72ce0b6948c9ab535089962581207f753408","created":true}',1797655967484);
INSERT INTO events VALUES(6,1,'diff_summary_recorded','{"base_commit":"dfefffaef4a81ddf5acfef710f8781af09ca356c","files":[{"added":1,"deleted":0,"path":"added"}]}',1797655967485);
INSERT INTO events VALUES(7,1,'process_group_started','{"boot_id":"another-boot","pgid":72017}',1797655967499);
INSERT INTO events VALUES(8,1,'check_result','{"base_commit":"dfefffaef4a81ddf5acfef710f8781af09ca356c","commit":"824f72ce0b6948c9ab535089962581207f753408","duration_ms":4,"env_hash":"b6be435f102b0ed35cb5e43a4fa73bd9453542255ce7daf6a57bfeb3e56a5b8c","exit_code":0,"name":"test","outcome":"passed"}',1797655967502);
INSERT INTO events VALUES(9,1,'state_changed','{"from":"verifying","reason":"every check passed","to":"passed"}',1797655967502);
INSERT INTO events VALUES(10,2,'task_created','{"branch":"nook/2","prompt":"wait here","reason":"a slot was free","state":"preparing","worktree":"{home}/.nook/worktrees/app/nook-2"}',1797655967542);
INSERT INTO events VALUES(11,3,'task_created','{"branch":"nook/3","prompt":"was queued","reason":"waiting for one of 1 slots","state":"queued","worktree":"{home}/.nook/worktrees/app/nook-3"}',1797655967582);
INSERT INTO events VALUES(12,2,'state_changed','{"from":"preparing","reason":"the worktree is ready","to":"running"}',1797655967631);
INSERT INTO events VALUES(13,2,'process_group_started','{"boot_id":"another-boot","pgid":72173}',1797655967633);
INSERT INTO events VALUES(14,2,'state_changed','{"from":"running","reason":"the agent was killed by signal 15","to":"error"}',1797655967727);
CREATE TABLE tasks (
    id INTEGER PRIMARY KEY,
    branch TEXT NOT NULL,
    worktree TEXT NOT NULL,
    state TEXT NOT NULL,
    reason TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
INSERT INTO tasks VALUES(1,'nook/1','{home}/.nook/worktrees/app/nook-1','passed','every check passed',1797655967002);
INSERT INTO tasks VALUES(2,'nook/2','{home}/.nook/worktrees/app/nook-2','error','the agent was killed by signal 15',1797655967542);
INSERT INTO tasks VALUES(3,'nook/3','{home}/.nook/worktrees/app/nook-3','queued','waiting for one of 1 slots',1797655967582);
CREATE TRIGGER events_are_not_updated BEFORE UPDATE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;
CREATE TRIGGER events_are_not_deleted BEFORE DELETE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;
CREATE INDEX events_by_task ON events (task_id, seq);
CREATE UNIQUE INDEX tasks_by_active_branch ON tasks (branch) WHERE state <> 'cleaned';
CREATE UNIQUE INDEX tasks_by_active_worktree ON tasks (worktree) WHERE state <> 'cleaned';
COMMIT;
PRAGMA user_version = 4;
