CREATE TABLE issues (
    number INTEGER PRIMARY KEY,
    data TEXT NOT NULL
) STRICT;

CREATE TABLE agreed_issues (
    number INTEGER PRIMARY KEY,
    data TEXT NOT NULL
) STRICT;

CREATE TABLE issue_sync (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    data TEXT NOT NULL
) STRICT;
