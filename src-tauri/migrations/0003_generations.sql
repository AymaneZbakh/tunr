-- 0003: import generations, classification provenance, import state.
--
-- Every import writes its rows under a new `generation`. Readers only see a
-- playlist's `active_generation`, so:
--   * a first import is published progressively (active = importing gen),
--   * a refresh stays invisible until it completes, then is published by a
--     single UPDATE (atomic), and a failed refresh never touches the old
--     catalog,
--   * leftovers from a crashed import are recognizable and removed.

ALTER TABLE playlists ADD COLUMN active_generation INTEGER NOT NULL DEFAULT 0;
-- Generation currently being written (NULL when idle).
ALTER TABLE playlists ADD COLUMN import_generation INTEGER;
-- 'idle' | 'importing' | 'interrupted'
ALTER TABLE playlists ADD COLUMN import_state TEXT NOT NULL DEFAULT 'idle'
    CHECK (import_state IN ('idle', 'importing', 'interrupted'));
-- How the catalog was obtained ('m3u' or 'xtream_api'); NULL until first import.
ALTER TABLE playlists ADD COLUMN strategy TEXT;

-- ------------------------------------------------------------ categories
CREATE TABLE categories_new (
    id              INTEGER PRIMARY KEY,
    playlist_id     TEXT NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    generation      INTEGER NOT NULL DEFAULT 0,
    kind            TEXT NOT NULL CHECK (kind IN ('live', 'movie', 'series')),
    source_id       TEXT NOT NULL,
    name            TEXT NOT NULL,
    position        INTEGER NOT NULL DEFAULT 0,
    UNIQUE (playlist_id, generation, kind, source_id)
) STRICT;
INSERT INTO categories_new (id, playlist_id, generation, kind, source_id, name, position)
    SELECT id, playlist_id, 0, kind, source_id, name, position FROM categories;

-- ------------------------------------------------------ channel variants
CREATE TABLE channel_variants_new (
    id              INTEGER PRIMARY KEY,
    channel_id      INTEGER NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    playlist_id     TEXT NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    generation      INTEGER NOT NULL DEFAULT 0,
    category_id     INTEGER REFERENCES categories_new (id) ON DELETE SET NULL,
    source_id       TEXT NOT NULL,
    name            TEXT NOT NULL,
    number          INTEGER,
    quality         TEXT,
    logo            TEXT,
    epg_id          TEXT,
    catchup_days    INTEGER NOT NULL DEFAULT 0,
    -- 'provider' (API said so), 'url' (stream URL scheme), 'metadata' (attributes/naming), 'default'
    class_source    TEXT NOT NULL DEFAULT 'default',
    locator         TEXT NOT NULL CHECK (json_valid(locator)),
    raw             TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(raw)),
    position        INTEGER NOT NULL DEFAULT 0,
    UNIQUE (playlist_id, generation, source_id)
) STRICT;
INSERT INTO channel_variants_new
    (id, channel_id, playlist_id, generation, category_id, source_id, name, number, quality, logo, epg_id, catchup_days, locator, raw, position)
    SELECT id, channel_id, playlist_id, 0, category_id, source_id, name, number, quality, logo, epg_id, catchup_days, locator, raw, position
    FROM channel_variants;

-- -------------------------------------------------------- movie variants
CREATE TABLE movie_variants_new (
    id              INTEGER PRIMARY KEY,
    movie_id        INTEGER NOT NULL REFERENCES movies (id) ON DELETE CASCADE,
    playlist_id     TEXT NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    generation      INTEGER NOT NULL DEFAULT 0,
    category_id     INTEGER REFERENCES categories_new (id) ON DELETE SET NULL,
    source_id       TEXT NOT NULL,
    title           TEXT NOT NULL,
    sort_title      TEXT NOT NULL DEFAULT '',
    quality         TEXT,
    container       TEXT,
    added_at        INTEGER,
    class_source    TEXT NOT NULL DEFAULT 'default',
    locator         TEXT NOT NULL CHECK (json_valid(locator)),
    raw             TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(raw)),
    position        INTEGER NOT NULL DEFAULT 0,
    UNIQUE (playlist_id, generation, source_id)
) STRICT;
INSERT INTO movie_variants_new
    (id, movie_id, playlist_id, generation, category_id, source_id, title, sort_title, quality, container, added_at, locator, raw, position)
    SELECT id, movie_id, playlist_id, 0, category_id, source_id, title, lower(title), quality, container, added_at, locator, raw, position
    FROM movie_variants;

-- -------------------------------------------------------- series sources
CREATE TABLE series_sources_new (
    id              INTEGER PRIMARY KEY,
    series_id       INTEGER NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    playlist_id     TEXT NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    generation      INTEGER NOT NULL DEFAULT 0,
    category_id     INTEGER REFERENCES categories_new (id) ON DELETE SET NULL,
    source_id       TEXT NOT NULL,
    title           TEXT NOT NULL,
    sort_title      TEXT NOT NULL DEFAULT '',
    added_at        INTEGER,
    class_source    TEXT NOT NULL DEFAULT 'default',
    raw             TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(raw)),
    position        INTEGER NOT NULL DEFAULT 0,
    -- Episodes of API sources are fetched on demand; set once they are stored.
    episodes_loaded INTEGER NOT NULL DEFAULT 0,
    UNIQUE (playlist_id, generation, source_id)
) STRICT;
INSERT INTO series_sources_new
    (id, series_id, playlist_id, generation, category_id, source_id, title, sort_title, added_at, raw, position)
    SELECT id, series_id, playlist_id, 0, category_id, source_id, title, lower(title), added_at, raw, position FROM series_sources;

-- ------------------------------------------------------ episode variants
CREATE TABLE episode_variants_new (
    id              INTEGER PRIMARY KEY,
    episode_id      INTEGER NOT NULL REFERENCES episodes (id) ON DELETE CASCADE,
    playlist_id     TEXT NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    generation      INTEGER NOT NULL DEFAULT 0,
    source_id       TEXT NOT NULL,
    title           TEXT NOT NULL,
    quality         TEXT,
    container       TEXT,
    class_source    TEXT NOT NULL DEFAULT 'default',
    locator         TEXT NOT NULL CHECK (json_valid(locator)),
    raw             TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(raw)),
    UNIQUE (playlist_id, generation, source_id)
) STRICT;
INSERT INTO episode_variants_new
    (id, episode_id, playlist_id, generation, source_id, title, quality, container, locator, raw)
    SELECT id, episode_id, playlist_id, 0, source_id, title, quality, container, locator, raw FROM episode_variants;

-- Downloads/recordings reference variants: rebuild them against the new tables.
CREATE TABLE downloads_new (
    id              INTEGER PRIMARY KEY,
    movie_variant_id   INTEGER REFERENCES movie_variants_new (id) ON DELETE SET NULL,
    episode_variant_id INTEGER REFERENCES episode_variants_new (id) ON DELETE SET NULL,
    title           TEXT NOT NULL,
    state           TEXT NOT NULL DEFAULT 'queued'
                    CHECK (state IN ('queued', 'downloading', 'paused', 'completed', 'failed', 'cancelled')),
    path            TEXT,
    bytes_total     INTEGER,
    bytes_done      INTEGER NOT NULL DEFAULT 0 CHECK (bytes_done >= 0),
    error           TEXT,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    updated_at      INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;
INSERT INTO downloads_new SELECT * FROM downloads;

CREATE TABLE recordings_new (
    id              INTEGER PRIMARY KEY,
    channel_variant_id INTEGER REFERENCES channel_variants_new (id) ON DELETE SET NULL,
    program_id      INTEGER REFERENCES epg_programs (id) ON DELETE SET NULL,
    title           TEXT NOT NULL,
    start_ms        INTEGER NOT NULL,
    end_ms          INTEGER NOT NULL CHECK (end_ms > start_ms),
    state           TEXT NOT NULL DEFAULT 'scheduled'
                    CHECK (state IN ('scheduled', 'recording', 'completed', 'failed', 'cancelled')),
    path            TEXT,
    error           TEXT,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;
INSERT INTO recordings_new SELECT * FROM recordings;

DROP TABLE downloads;
DROP TABLE recordings;
DROP TABLE episode_variants;
DROP TABLE series_sources;
DROP TABLE movie_variants;
DROP TABLE channel_variants;
DROP TABLE categories;

ALTER TABLE categories_new RENAME TO categories;
ALTER TABLE channel_variants_new RENAME TO channel_variants;
ALTER TABLE movie_variants_new RENAME TO movie_variants;
ALTER TABLE series_sources_new RENAME TO series_sources;
ALTER TABLE episode_variants_new RENAME TO episode_variants;
ALTER TABLE downloads_new RENAME TO downloads;
ALTER TABLE recordings_new RENAME TO recordings;

-- Indexes: every listing filters on (playlist, generation) first.
CREATE INDEX categories_list ON categories (playlist_id, generation, kind, position);
CREATE INDEX channel_variants_channel ON channel_variants (channel_id);
CREATE INDEX channel_variants_page ON channel_variants (playlist_id, generation, position, id);
CREATE INDEX channel_variants_category ON channel_variants (category_id, position, id);
CREATE INDEX channel_variants_name ON channel_variants (playlist_id, generation, name COLLATE NOCASE, id);
CREATE INDEX movie_variants_movie ON movie_variants (movie_id);
CREATE INDEX movie_variants_page ON movie_variants (playlist_id, generation, position, id);
CREATE INDEX movie_variants_category ON movie_variants (category_id, position, id);
CREATE INDEX movie_variants_recent ON movie_variants (playlist_id, generation, added_at DESC, id DESC);
CREATE INDEX movie_variants_title ON movie_variants (playlist_id, generation, sort_title, id);
CREATE INDEX series_sources_series ON series_sources (series_id);
CREATE INDEX series_sources_page ON series_sources (playlist_id, generation, position, id);
CREATE INDEX series_sources_category ON series_sources (category_id, position, id);
CREATE INDEX series_sources_recent ON series_sources (playlist_id, generation, added_at DESC, id DESC);
CREATE INDEX series_sources_title ON series_sources (playlist_id, generation, sort_title, id);
CREATE INDEX episode_variants_episode ON episode_variants (episode_id);
CREATE INDEX episode_variants_generation ON episode_variants (playlist_id, generation);
CREATE INDEX downloads_state ON downloads (state, created_at);
CREATE INDEX recordings_window ON recordings (state, start_ms);
-- User data lookups used by listings.
CREATE INDEX playback_history_channel ON playback_history (channel_id) WHERE channel_id IS NOT NULL;
CREATE INDEX playback_history_movie ON playback_history (movie_id) WHERE movie_id IS NOT NULL;
CREATE INDEX playback_history_episode ON playback_history (episode_id) WHERE episode_id IS NOT NULL;
