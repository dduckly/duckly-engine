-- Schema step 1 exactly as release 0.1 shipped it, plus its user_version.
CREATE TABLE providers (
    id            TEXT PRIMARY KEY,
    descriptor    TEXT NOT NULL,
    transport_url TEXT NOT NULL,
    enabled       INTEGER NOT NULL,
    position      INTEGER NOT NULL
);
CREATE TABLE progress (
    content_type TEXT NOT NULL,
    video_id     TEXT NOT NULL,
    position_ms  INTEGER NOT NULL,
    duration_ms  INTEGER,
    watched      INTEGER NOT NULL,
    PRIMARY KEY (content_type, video_id)
);
CREATE TABLE memory (
    seq          INTEGER PRIMARY KEY AUTOINCREMENT,
    content_type TEXT NOT NULL,
    video_id     TEXT NOT NULL,
    stream_id    TEXT NOT NULL,
    provider     TEXT NOT NULL,
    binge_group  TEXT
);
PRAGMA user_version = 1;
