
ALTER TABLE tasks ADD COLUMN commit_hash TEXT;
ALTER TABLE tasks ADD COLUMN pull_request TEXT;

UPDATE tasks SET commit_hash = (
    SELECT CASE
        WHEN last.kind = 'commit_recorded' OR json_array_length(last.data, '$.files') > 0 THEN (
            SELECT json_extract(data, '$.commit') FROM events
            WHERE task_id = tasks.id AND kind = 'commit_recorded'
            ORDER BY seq DESC LIMIT 1
        )
    END
    FROM events AS last
    WHERE last.task_id = tasks.id AND last.kind IN ('commit_recorded', 'diff_summary_recorded')
    ORDER BY last.seq DESC LIMIT 1
);
