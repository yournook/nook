
ALTER TABLE tasks ADD COLUMN prompt TEXT;
ALTER TABLE tasks ADD COLUMN state_since INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD COLUMN running_check TEXT;

UPDATE tasks SET
    prompt = (
        SELECT json_extract(data, '$.prompt') FROM events
        WHERE task_id = tasks.id AND kind = 'task_created'
        ORDER BY seq DESC LIMIT 1
    ),
    state_since = COALESCE((
        SELECT recorded_at FROM events
        WHERE task_id = tasks.id AND kind IN ('task_created', 'state_changed')
        ORDER BY seq DESC LIMIT 1
    ), 0);
