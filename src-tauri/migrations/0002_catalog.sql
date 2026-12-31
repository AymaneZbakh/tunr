-- 0002: catalog, user data and background services.
--
-- Identity model
--   * Normalized content (channels, movies, series, seasons, episodes) is
--     TUNR's own identity: one row per real-world item, keyed by a normalized
--     `identity_key`, shared across providers.
--   * *_variants / series_sources rows are what each playlist actually
--     offers: they keep the provider-original id (`source_id`), the raw
--     provider record and a playback locator, and point at the normalized row.
--   * Favorites, progress, history, metadata and downloads reference the
--     normalized identity, so they survive playlist refreshes.

-- ---------------------------------------------------------------- providers
CREATE TABLE providers (
    id              TEXT PRIMARY KEY NOT NULL,
    kind            TEXT NOT NULL CHECK (kind IN ('m3u', 'xtream', 'stalker')),
    name            TEXT NOT NULL CHECK (length(trim(name)) > 0),
    -- Non-secret connection settings (server, username, portal, file path…).
    config          TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(config)),
    -- Key of the OS-vault entry holding passwords/MACs/credential URLs.
    secret_ref      TEXT,
    enabled         INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    is_default      INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0, 1)),
    position        INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    updated_at      INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;
-- At most one default provider.
CREATE UNIQUE INDEX providers_single_default ON providers (is_default) WHERE is_default = 1;

CREATE TABLE playlists (
    id              TEXT PRIMARY KEY NOT NULL,
    provider_id     TEXT NOT NULL REFERENCES providers (id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    epg_url         TEXT,
    last_sync_at    INTEGER,
    sync_status     TEXT NOT NULL DEFAULT 'never'
                    CHECK (sync_status IN ('never', 'syncing', 'ok', 'error')),
    sync_error      TEXT,
    stats           TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(stats)),
    created_at      INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;
CREATE INDEX playlists_provider ON playlists (provider_id);

CREATE TABLE categories (
    id              INTEGER PRIMARY KEY,
    playlist_id     TEXT NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    kind            TEXT NOT NULL CHECK (kind IN ('live', 'movie', 'series')),
    source_id       TEXT NOT NULL,
    name            TEXT NOT NULL,
    position        INTEGER NOT NULL DEFAULT 0,
    UNIQUE (playlist_id, kind, source_id)
) STRICT;

-- ----------------------------------------------------------------- channels
CREATE TABLE channels (
    id              INTEGER PRIMARY KEY,
    identity_key    TEXT NOT NULL UNIQUE,
    name            TEXT NOT NULL,
    logo            TEXT,
    epg_id          TEXT,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;
CREATE INDEX channels_epg ON channels (epg_id) WHERE epg_id IS NOT NULL;

CREATE TABLE channel_variants (
    id              INTEGER PRIMARY KEY,
    channel_id      INTEGER NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    playlist_id     TEXT NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    category_id     INTEGER REFERENCES categories (id) ON DELETE SET NULL,
    source_id       TEXT NOT NULL,
    name            TEXT NOT NULL,
    number          INTEGER,
    quality         TEXT,
    logo            TEXT,
    epg_id          TEXT,
    catchup_days    INTEGER NOT NULL DEFAULT 0,
    locator         TEXT NOT NULL CHECK (json_valid(locator)),
    raw             TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(raw)),
    position        INTEGER NOT NULL DEFAULT 0,
    UNIQUE (playlist_id, source_id)
) STRICT;
CREATE INDEX channel_variants_channel ON channel_variants (channel_id);
CREATE INDEX channel_variants_page ON channel_variants (playlist_id, position, id);
CREATE INDEX channel_variants_category ON channel_variants (category_id, position, id);

CREATE TABLE epg_programs (
    id              INTEGER PRIMARY KEY,
    epg_channel     TEXT NOT NULL,
    playlist_id     TEXT REFERENCES playlists (id) ON DELETE CASCADE,
    start_ms        INTEGER NOT NULL,
    end_ms          INTEGER NOT NULL CHECK (end_ms > start_ms),
    title           TEXT NOT NULL,
    description     TEXT,
    category        TEXT,
    episode_num     TEXT,
    icon            TEXT,
    UNIQUE (epg_channel, playlist_id, start_ms)
) STRICT;
CREATE INDEX epg_programs_window ON epg_programs (epg_channel, start_ms, end_ms);
CREATE INDEX epg_programs_end ON epg_programs (end_ms);

-- ------------------------------------------------------------------- movies
CREATE TABLE movies (
    id              INTEGER PRIMARY KEY,
    identity_key    TEXT NOT NULL UNIQUE,
    title           TEXT NOT NULL,
    year            INTEGER,
    overview        TEXT,
    poster          TEXT,
    backdrop        TEXT,
    rating          REAL,
    runtime_min     INTEGER,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;

CREATE TABLE movie_variants (
    id              INTEGER PRIMARY KEY,
    movie_id        INTEGER NOT NULL REFERENCES movies (id) ON DELETE CASCADE,
    playlist_id     TEXT NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    category_id     INTEGER REFERENCES categories (id) ON DELETE SET NULL,
    source_id       TEXT NOT NULL,
    title           TEXT NOT NULL,
    quality         TEXT,
    container       TEXT,
    added_at        INTEGER,
    locator         TEXT NOT NULL CHECK (json_valid(locator)),
    raw             TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(raw)),
    position        INTEGER NOT NULL DEFAULT 0,
    UNIQUE (playlist_id, source_id)
) STRICT;
CREATE INDEX movie_variants_movie ON movie_variants (movie_id);
CREATE INDEX movie_variants_page ON movie_variants (playlist_id, position, id);
CREATE INDEX movie_variants_category ON movie_variants (category_id, position, id);

-- ------------------------------------------------------------------- series
CREATE TABLE series (
    id              INTEGER PRIMARY KEY,
    identity_key    TEXT NOT NULL UNIQUE,
    title           TEXT NOT NULL,
    year            INTEGER,
    overview        TEXT,
    poster          TEXT,
    backdrop        TEXT,
    rating          REAL,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;

-- A playlist's listing of a series (provider-original id, raw record).
CREATE TABLE series_sources (
    id              INTEGER PRIMARY KEY,
    series_id       INTEGER NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    playlist_id     TEXT NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    category_id     INTEGER REFERENCES categories (id) ON DELETE SET NULL,
    source_id       TEXT NOT NULL,
    title           TEXT NOT NULL,
    added_at        INTEGER,
    raw             TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(raw)),
    position        INTEGER NOT NULL DEFAULT 0,
    UNIQUE (playlist_id, source_id)
) STRICT;
CREATE INDEX series_sources_series ON series_sources (series_id);
CREATE INDEX series_sources_page ON series_sources (playlist_id, position, id);
CREATE INDEX series_sources_category ON series_sources (category_id, position, id);

CREATE TABLE seasons (
    id              INTEGER PRIMARY KEY,
    series_id       INTEGER NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    number          INTEGER NOT NULL CHECK (number >= 0),
    name            TEXT,
    overview        TEXT,
    poster          TEXT,
    UNIQUE (series_id, number)
) STRICT;

CREATE TABLE episodes (
    id              INTEGER PRIMARY KEY,
    season_id       INTEGER NOT NULL REFERENCES seasons (id) ON DELETE CASCADE,
    number          INTEGER NOT NULL CHECK (number >= 0),
    title           TEXT NOT NULL,
    overview        TEXT,
    air_date        TEXT,
    runtime_min     INTEGER,
    still           TEXT,
    UNIQUE (season_id, number)
) STRICT;

CREATE TABLE episode_variants (
    id              INTEGER PRIMARY KEY,
    episode_id      INTEGER NOT NULL REFERENCES episodes (id) ON DELETE CASCADE,
    playlist_id     TEXT NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    source_id       TEXT NOT NULL,
    title           TEXT NOT NULL,
    quality         TEXT,
    container       TEXT,
    locator         TEXT NOT NULL CHECK (json_valid(locator)),
    raw             TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(raw)),
    UNIQUE (playlist_id, source_id)
) STRICT;
CREATE INDEX episode_variants_episode ON episode_variants (episode_id);

-- ---------------------------------------------------------------- user data
-- Exactly one target per row; real foreign keys instead of a polymorphic id.
CREATE TABLE favorites (
    id              INTEGER PRIMARY KEY,
    channel_id      INTEGER REFERENCES channels (id) ON DELETE CASCADE,
    movie_id        INTEGER REFERENCES movies (id) ON DELETE CASCADE,
    series_id       INTEGER REFERENCES series (id) ON DELETE CASCADE,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    CHECK ((channel_id IS NOT NULL) + (movie_id IS NOT NULL) + (series_id IS NOT NULL) = 1)
) STRICT;
CREATE UNIQUE INDEX favorites_channel ON favorites (channel_id) WHERE channel_id IS NOT NULL;
CREATE UNIQUE INDEX favorites_movie ON favorites (movie_id) WHERE movie_id IS NOT NULL;
CREATE UNIQUE INDEX favorites_series ON favorites (series_id) WHERE series_id IS NOT NULL;

CREATE TABLE watch_progress (
    id              INTEGER PRIMARY KEY,
    movie_id        INTEGER REFERENCES movies (id) ON DELETE CASCADE,
    episode_id      INTEGER REFERENCES episodes (id) ON DELETE CASCADE,
    position_ms     INTEGER NOT NULL CHECK (position_ms >= 0),
    duration_ms     INTEGER CHECK (duration_ms IS NULL OR duration_ms > 0),
    completed       INTEGER NOT NULL DEFAULT 0 CHECK (completed IN (0, 1)),
    updated_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    CHECK ((movie_id IS NOT NULL) + (episode_id IS NOT NULL) = 1)
) STRICT;
CREATE UNIQUE INDEX watch_progress_movie ON watch_progress (movie_id) WHERE movie_id IS NOT NULL;
CREATE UNIQUE INDEX watch_progress_episode ON watch_progress (episode_id) WHERE episode_id IS NOT NULL;
CREATE INDEX watch_progress_recent ON watch_progress (updated_at DESC);

CREATE TABLE playback_history (
    id              INTEGER PRIMARY KEY,
    channel_id      INTEGER REFERENCES channels (id) ON DELETE CASCADE,
    movie_id        INTEGER REFERENCES movies (id) ON DELETE CASCADE,
    episode_id      INTEGER REFERENCES episodes (id) ON DELETE CASCADE,
    started_at      INTEGER NOT NULL,
    ended_at        INTEGER,
    position_ms     INTEGER,
    CHECK ((channel_id IS NOT NULL) + (movie_id IS NOT NULL) + (episode_id IS NOT NULL) = 1),
    CHECK (ended_at IS NULL OR ended_at >= started_at)
) STRICT;
CREATE INDEX playback_history_recent ON playback_history (started_at DESC, id DESC);

-- ----------------------------------------------------------------- metadata
CREATE TABLE metadata_matches (
    id              INTEGER PRIMARY KEY,
    movie_id        INTEGER REFERENCES movies (id) ON DELETE CASCADE,
    series_id       INTEGER REFERENCES series (id) ON DELETE CASCADE,
    service         TEXT NOT NULL,
    external_id     TEXT NOT NULL,
    confidence      REAL NOT NULL CHECK (confidence BETWEEN 0 AND 1),
    data            TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(data)),
    matched_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    CHECK ((movie_id IS NOT NULL) + (series_id IS NOT NULL) = 1)
) STRICT;
CREATE UNIQUE INDEX metadata_matches_movie ON metadata_matches (movie_id, service) WHERE movie_id IS NOT NULL;
CREATE UNIQUE INDEX metadata_matches_series ON metadata_matches (series_id, service) WHERE series_id IS NOT NULL;

CREATE TABLE metadata_overrides (
    id              INTEGER PRIMARY KEY,
    movie_id        INTEGER REFERENCES movies (id) ON DELETE CASCADE,
    series_id       INTEGER REFERENCES series (id) ON DELETE CASCADE,
    field           TEXT NOT NULL CHECK (field IN ('title', 'year', 'overview', 'poster', 'backdrop', 'rating')),
    value           TEXT NOT NULL CHECK (json_valid(value)),
    updated_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    CHECK ((movie_id IS NOT NULL) + (series_id IS NOT NULL) = 1)
) STRICT;
CREATE UNIQUE INDEX metadata_overrides_movie ON metadata_overrides (movie_id, field) WHERE movie_id IS NOT NULL;
CREATE UNIQUE INDEX metadata_overrides_series ON metadata_overrides (series_id, field) WHERE series_id IS NOT NULL;

-- ------------------------------------------------------ downloads/recordings
CREATE TABLE downloads (
    id              INTEGER PRIMARY KEY,
    movie_variant_id   INTEGER REFERENCES movie_variants (id) ON DELETE SET NULL,
    episode_variant_id INTEGER REFERENCES episode_variants (id) ON DELETE SET NULL,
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
CREATE INDEX downloads_state ON downloads (state, created_at);

CREATE TABLE recordings (
    id              INTEGER PRIMARY KEY,
    channel_variant_id INTEGER REFERENCES channel_variants (id) ON DELETE SET NULL,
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
CREATE INDEX recordings_window ON recordings (state, start_ms);

-- --------------------------------------------------------------------- jobs
CREATE TABLE jobs (
    id              TEXT PRIMARY KEY NOT NULL,
    kind            TEXT NOT NULL,
    state           TEXT NOT NULL DEFAULT 'queued'
                    CHECK (state IN ('queued', 'running', 'succeeded', 'failed', 'cancelled')),
    payload         TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(payload)),
    progress        REAL CHECK (progress IS NULL OR progress BETWEEN 0 AND 1),
    message         TEXT,
    error           TEXT,
    attempts        INTEGER NOT NULL DEFAULT 0,
    scheduled_at    INTEGER NOT NULL DEFAULT (unixepoch()),
    started_at      INTEGER,
    finished_at     INTEGER,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;
CREATE INDEX jobs_due ON jobs (state, scheduled_at);
CREATE INDEX jobs_recent ON jobs (created_at DESC);

-- -------------------------------------------------------------------- cache
CREATE TABLE cache (
    namespace       TEXT NOT NULL,
    key             TEXT NOT NULL,
    value           BLOB NOT NULL,
    expires_at      INTEGER,
    updated_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY (namespace, key)
) STRICT, WITHOUT ROWID;
CREATE INDEX cache_expiry ON cache (expires_at) WHERE expires_at IS NOT NULL;

-- ------------------------------------------------------------------- search
-- One FTS index over normalized titles, kept in sync by triggers.
CREATE VIRTUAL TABLE search_index USING fts5(
    title,
    kind UNINDEXED,
    item_id UNINDEXED,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER channels_ai AFTER INSERT ON channels BEGIN
    INSERT INTO search_index (title, kind, item_id) VALUES (new.name, 'channel', new.id);
END;
CREATE TRIGGER channels_au AFTER UPDATE OF name ON channels BEGIN
    UPDATE search_index SET title = new.name WHERE kind = 'channel' AND item_id = new.id;
END;
CREATE TRIGGER channels_ad AFTER DELETE ON channels BEGIN
    DELETE FROM search_index WHERE kind = 'channel' AND item_id = old.id;
END;

CREATE TRIGGER movies_ai AFTER INSERT ON movies BEGIN
    INSERT INTO search_index (title, kind, item_id) VALUES (new.title, 'movie', new.id);
END;
CREATE TRIGGER movies_au AFTER UPDATE OF title ON movies BEGIN
    UPDATE search_index SET title = new.title WHERE kind = 'movie' AND item_id = new.id;
END;
CREATE TRIGGER movies_ad AFTER DELETE ON movies BEGIN
    DELETE FROM search_index WHERE kind = 'movie' AND item_id = old.id;
END;

CREATE TRIGGER series_ai AFTER INSERT ON series BEGIN
    INSERT INTO search_index (title, kind, item_id) VALUES (new.title, 'series', new.id);
END;
CREATE TRIGGER series_au AFTER UPDATE OF title ON series BEGIN
    UPDATE search_index SET title = new.title WHERE kind = 'series' AND item_id = new.id;
END;
CREATE TRIGGER series_ad AFTER DELETE ON series BEGIN
    DELETE FROM search_index WHERE kind = 'series' AND item_id = old.id;
END;
