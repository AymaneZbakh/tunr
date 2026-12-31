-- 0006: Live TV — extra guide sources, guide time correction, channel mapping,
-- reminders and a user order for favourite channels.

-- Guides added by the user (any XMLTV address), next to the ones sources publish.
CREATE TABLE guide_sources (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL CHECK (length(trim(name)) > 0),
    url             TEXT NOT NULL UNIQUE,
    enabled         INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    -- Minutes added to every programme time (feeds with wrong or missing zones).
    offset_min      INTEGER NOT NULL DEFAULT 0 CHECK (offset_min BETWEEN -1440 AND 1440),
    status          TEXT NOT NULL DEFAULT 'never' CHECK (status IN ('never', 'syncing', 'ok', 'error')),
    error           TEXT,
    stats           TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(stats)),
    synced_at       INTEGER,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;

-- Time correction for a source's own guide.
ALTER TABLE playlists ADD COLUMN epg_offset_min INTEGER NOT NULL DEFAULT 0 CHECK (epg_offset_min BETWEEN -1440 AND 1440);

-- Programmes from a user guide carry its id (playlist_id stays NULL).
ALTER TABLE epg_programs ADD COLUMN guide_id INTEGER REFERENCES guide_sources (id) ON DELETE CASCADE;
CREATE UNIQUE INDEX epg_programs_guide ON epg_programs (epg_channel, guide_id, start_ms) WHERE guide_id IS NOT NULL;
CREATE INDEX epg_programs_guide_stamp ON epg_programs (guide_id, stamp) WHERE guide_id IS NOT NULL;

-- Channels each guide lists (for mapping a channel to a guide entry by hand).
CREATE TABLE epg_channels (
    id              INTEGER PRIMARY KEY,
    playlist_id     TEXT REFERENCES playlists (id) ON DELETE CASCADE,
    guide_id        INTEGER REFERENCES guide_sources (id) ON DELETE CASCADE,
    epg_channel     TEXT NOT NULL,
    display_name    TEXT,
    icon            TEXT,
    stamp           INTEGER NOT NULL DEFAULT 0,
    CHECK ((playlist_id IS NULL) <> (guide_id IS NULL))
) STRICT;
CREATE UNIQUE INDEX epg_channels_playlist ON epg_channels (playlist_id, epg_channel) WHERE playlist_id IS NOT NULL;
CREATE UNIQUE INDEX epg_channels_guide ON epg_channels (guide_id, epg_channel) WHERE guide_id IS NOT NULL;

-- A channel's guide entry chosen by the user (replaces the provider's tvg-id).
CREATE TABLE epg_mappings (
    channel_id      INTEGER PRIMARY KEY REFERENCES channels (id) ON DELETE CASCADE,
    epg_channel     TEXT NOT NULL CHECK (length(trim(epg_channel)) > 0),
    created_at      INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;

-- "Remind me" for a programme. A snapshot, so it survives guide refreshes.
CREATE TABLE reminders (
    id              INTEGER PRIMARY KEY,
    channel_id      INTEGER NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    title           TEXT NOT NULL,
    start_ms        INTEGER NOT NULL,
    end_ms          INTEGER NOT NULL CHECK (end_ms > start_ms),
    created_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    UNIQUE (channel_id, start_ms)
) STRICT;
CREATE INDEX reminders_start ON reminders (start_ms);

-- User order of favourite channels (NULL = after ordered ones, by when added).
ALTER TABLE favorites ADD COLUMN position INTEGER;

-- Recently watched channels (replaces the channel-only index).
DROP INDEX playback_history_channel;
CREATE INDEX playback_history_channel ON playback_history (channel_id, started_at) WHERE channel_id IS NOT NULL;
