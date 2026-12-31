-- What the user said an M3U group holds (live, movies or series), by group
-- name so it survives refreshes. It wins over the import's own guess.
CREATE TABLE group_kinds (
    playlist_id     TEXT NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    name            TEXT NOT NULL CHECK (length(trim(name)) > 0),
    kind            TEXT NOT NULL CHECK (kind IN ('live', 'movie', 'series')),
    PRIMARY KEY (playlist_id, name)
) STRICT, WITHOUT ROWID;
