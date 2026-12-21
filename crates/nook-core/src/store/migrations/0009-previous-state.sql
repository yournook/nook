
ALTER TABLE tasks ADD COLUMN previous_state TEXT;

UPDATE tasks SET previous_state = (
    SELECT json_extract(data, '$.from') FROM events
    WHERE task_id = tasks.id AND kind = 'state_changed'
    ORDER BY seq DESC LIMIT 1
);
