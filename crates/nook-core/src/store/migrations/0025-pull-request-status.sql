
ALTER TABLE tasks ADD COLUMN pull_request_status TEXT;
ALTER TABLE tasks ADD COLUMN pull_request_unreachable TEXT;

DROP INDEX tasks_by_active_branch;
DROP INDEX tasks_by_active_worktree;
CREATE UNIQUE INDEX tasks_by_active_branch ON tasks (branch)
    WHERE state NOT IN ('cleaned', 'dropped', 'merged');
CREATE UNIQUE INDEX tasks_by_active_worktree ON tasks (worktree)
    WHERE state NOT IN ('cleaned', 'dropped', 'merged');
