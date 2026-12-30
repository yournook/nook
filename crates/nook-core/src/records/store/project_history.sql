CREATE TABLE IF NOT EXISTS project_history (
    seq INTEGER PRIMARY KEY,
    -- What project_stop had for a stop that is over, or NULL for a start.
    stop TEXT,
    -- When the stop was over, or when the project was started.
    recorded_at INTEGER NOT NULL
) STRICT;
