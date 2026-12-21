
ALTER TABLE tasks ADD COLUMN interactive INTEGER NOT NULL DEFAULT 0;

UPDATE tasks SET interactive = COALESCE((
    SELECT json_extract(data, '$.interactive') FROM events
    WHERE task_id = tasks.id AND kind = 'task_created'
    ORDER BY seq DESC LIMIT 1
), 0);
