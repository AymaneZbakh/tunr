-- Parental lock.
--
--   * category_locks: the categories the user locked, by the provider's own
--     category id, so a lock survives refreshes (category rows are rewritten
--     with every import generation).
--   * parental_state: whether the lock is engaged. The PIN itself is kept in
--     the system credential vault, never here.
--   * hidden_items: what the engaged lock hides right now — locked category
--     rows of the active generations, and every channel, movie or series that
--     any of their variants files under one. Empty while the lock is not
--     engaged, so every listing can always exclude it at almost no cost.
CREATE TABLE category_locks (
    playlist_id     TEXT NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    kind            TEXT NOT NULL CHECK (kind IN ('live', 'movie', 'series')),
    source_id       TEXT NOT NULL,
    PRIMARY KEY (playlist_id, kind, source_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE parental_state (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    engaged         INTEGER NOT NULL DEFAULT 0 CHECK (engaged IN (0, 1))
) STRICT;
INSERT INTO parental_state (id, engaged) VALUES (1, 0);

CREATE TABLE hidden_items (
    kind            TEXT NOT NULL CHECK (kind IN ('category', 'live', 'movie', 'series')),
    item_id         INTEGER NOT NULL,
    PRIMARY KEY (kind, item_id)
) STRICT, WITHOUT ROWID;
