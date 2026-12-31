-- Stage 10: recordings, downloads, saving permission and connection limits.
--
-- The placeholder `downloads` and `recordings` tables (stage 02) referenced
-- source variants, whose ids change when a source refreshes, and were never
-- written by the app. They are replaced by tables keyed to the canonical
-- channel, movie and episode, so a job survives refreshes and restarts.

DROP INDEX IF EXISTS downloads_state;
DROP INDEX IF EXISTS recordings_window;
DROP TABLE IF EXISTS downloads;
DROP TABLE IF EXISTS recordings;

-- The user states, per source, that they may save its content (off by
-- default), and how many streams the account may open at once (NULL:
-- unknown; Xtream accounts report it, the user can set or lower it).
ALTER TABLE providers ADD COLUMN allow_saving INTEGER NOT NULL DEFAULT 0 CHECK (allow_saving IN (0, 1));
ALTER TABLE providers ADD COLUMN max_connections INTEGER CHECK (max_connections IS NULL OR max_connections BETWEEN 1 AND 50);
ALTER TABLE providers ADD COLUMN reported_connections INTEGER CHECK (reported_connections IS NULL OR reported_connections >= 0);

CREATE TABLE recordings (
    id              INTEGER PRIMARY KEY,
    channel_id      INTEGER REFERENCES channels (id) ON DELETE SET NULL,
    -- Kept so the listing still reads well after the channel leaves a source.
    channel_name    TEXT NOT NULL,
    program_id      INTEGER REFERENCES epg_programs (id) ON DELETE SET NULL,
    title           TEXT NOT NULL CHECK (length(trim(title)) BETWEEN 1 AND 300),
    -- The programme (or requested) window, UTC milliseconds …
    start_ms        INTEGER NOT NULL,
    end_ms          INTEGER NOT NULL CHECK (end_ms > start_ms),
    -- … and the padding recorded around it, seconds.
    pad_before_s    INTEGER NOT NULL DEFAULT 0 CHECK (pad_before_s BETWEEN 0 AND 3600),
    pad_after_s     INTEGER NOT NULL DEFAULT 0 CHECK (pad_after_s BETWEEN 0 AND 7200),
    state           TEXT NOT NULL DEFAULT 'scheduled'
                    CHECK (state IN ('scheduled', 'recording', 'completed', 'partial', 'failed', 'cancelled')),
    path            TEXT,
    bytes           INTEGER NOT NULL DEFAULT 0 CHECK (bytes >= 0),
    -- Times the stream dropped and was reopened during the recording.
    reconnects      INTEGER NOT NULL DEFAULT 0,
    error           TEXT,
    started_at      INTEGER,
    finished_at     INTEGER,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    updated_at      INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;
CREATE INDEX recordings_window ON recordings (state, start_ms);
CREATE INDEX recordings_channel ON recordings (channel_id, start_ms);

CREATE TABLE downloads (
    id              INTEGER PRIMARY KEY,
    movie_id        INTEGER REFERENCES movies (id) ON DELETE SET NULL,
    episode_id      INTEGER REFERENCES episodes (id) ON DELETE SET NULL,
    title           TEXT NOT NULL CHECK (length(trim(title)) BETWEEN 1 AND 300),
    subtitle        TEXT,
    poster          TEXT,
    state           TEXT NOT NULL DEFAULT 'queued'
                    CHECK (state IN ('queued', 'downloading', 'paused', 'completed', 'failed', 'cancelled')),
    -- Final file (set once complete) and the partial file it grows in.
    path            TEXT,
    part_path       TEXT,
    bytes_total     INTEGER CHECK (bytes_total IS NULL OR bytes_total >= 0),
    bytes_done      INTEGER NOT NULL DEFAULT 0 CHECK (bytes_done >= 0),
    attempts        INTEGER NOT NULL DEFAULT 0,
    -- Why a queued download is waiting (a busy connection, playback).
    waiting         TEXT,
    error           TEXT,
    position        INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    updated_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    completed_at    INTEGER,
    CHECK ((movie_id IS NOT NULL) + (episode_id IS NOT NULL) <= 1)
) STRICT;
CREATE INDEX downloads_state ON downloads (state, position, id);
-- One live download per title.
CREATE UNIQUE INDEX downloads_movie_active ON downloads (movie_id) WHERE movie_id IS NOT NULL AND state NOT IN ('cancelled', 'failed');
CREATE UNIQUE INDEX downloads_episode_active ON downloads (episode_id) WHERE episode_id IS NOT NULL AND state NOT IN ('cancelled', 'failed');

-- Catch-up is offered only where a replay method is known (see
-- media::catchup). Days imported from M3U entries naming none are dropped;
-- the next refresh applies the same rule.
UPDATE channel_variants SET catchup_days = 0
WHERE catchup_days > 0
  AND json_extract(locator, '$.type') = 'url'
  AND NOT EXISTS (
      SELECT 1 FROM json_each(channel_variants.raw, '$.attrs') a
      WHERE lower(json_extract(a.value, '$[0]')) IN ('catchup', 'catchup-type')
        AND (lower(json_extract(a.value, '$[1]')) IN ('shift', 'timeshift', 'flussonic', 'flussonic-hls', 'flussonic-ts', 'fs', 'xc')
             OR (lower(json_extract(a.value, '$[1]')) IN ('default', 'append')
                 AND EXISTS (SELECT 1 FROM json_each(channel_variants.raw, '$.attrs') b
                             WHERE lower(json_extract(b.value, '$[0]')) = 'catchup-source'
                               AND length(trim(json_extract(b.value, '$[1]'))) > 0))));
