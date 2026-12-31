-- 0001: application settings.
-- Each setting is one row; values are JSON so the shape can evolve without schema changes.
CREATE TABLE settings (
    key        TEXT PRIMARY KEY NOT NULL,
    value      TEXT NOT NULL CHECK (json_valid(value)),
    updated_at INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;
