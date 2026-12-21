
DROP INDEX tasks_by_active_branch;
DROP INDEX tasks_by_active_worktree;
CREATE UNIQUE INDEX tasks_by_active_branch ON tasks (branch)
    WHERE state NOT IN ('cleaned', 'dropped');
CREATE UNIQUE INDEX tasks_by_active_worktree ON tasks (worktree)
    WHERE state NOT IN ('cleaned', 'dropped');
