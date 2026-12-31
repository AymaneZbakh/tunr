-- 0005: combined library, variant languages, guide import bookkeeping.
--
-- The library lists normalized items (channels, movies, series), not provider rows:
-- one row per item across every enabled source, each keeping all its variants.
-- `sort_key` (normalized title) and `added_at` (newest variant) live on the item so
-- alphabetical and "recently added" pages walk one index across all sources.

ALTER TABLE channels ADD COLUMN sort_key TEXT NOT NULL DEFAULT '';
ALTER TABLE movies ADD COLUMN sort_key TEXT NOT NULL DEFAULT '';
ALTER TABLE movies ADD COLUMN added_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE series ADD COLUMN sort_key TEXT NOT NULL DEFAULT '';
ALTER TABLE series ADD COLUMN added_at INTEGER NOT NULL DEFAULT 0;

-- Approximate backfill; imports write the normalized key from now on.
UPDATE channels SET sort_key = lower(name);
UPDATE movies SET sort_key = lower(title),
    added_at = coalesce((SELECT max(v.added_at) FROM movie_variants v WHERE v.movie_id = movies.id), 0);
UPDATE series SET sort_key = lower(title),
    added_at = coalesce((SELECT max(s.added_at) FROM series_sources s WHERE s.series_id = series.id), 0);

CREATE INDEX channels_sort ON channels (sort_key, id);
CREATE INDEX movies_sort ON movies (sort_key, id);
CREATE INDEX movies_recent ON movies (added_at DESC, id DESC);
CREATE INDEX series_sort ON series (sort_key, id);
CREATE INDEX series_recent ON series (added_at DESC, id DESC);

-- Audio / subtitle language advertised by the provider ("fr", "en", "multi", "vostfr" …).
ALTER TABLE channel_variants ADD COLUMN language TEXT;
ALTER TABLE movie_variants ADD COLUMN language TEXT;
ALTER TABLE series_sources ADD COLUMN language TEXT;
ALTER TABLE episode_variants ADD COLUMN language TEXT;

-- Guide import: rows written by the latest run carry its stamp, so programmes the
-- provider dropped can be removed once a run completes.
ALTER TABLE epg_programs ADD COLUMN stamp INTEGER NOT NULL DEFAULT 0;
ALTER TABLE playlists ADD COLUMN epg_synced_at INTEGER;
ALTER TABLE playlists ADD COLUMN epg_status TEXT NOT NULL DEFAULT 'never'
    CHECK (epg_status IN ('never', 'syncing', 'ok', 'error'));
ALTER TABLE playlists ADD COLUMN epg_error TEXT;
ALTER TABLE playlists ADD COLUMN epg_stats TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(epg_stats));
CREATE INDEX epg_programs_playlist ON epg_programs (playlist_id, stamp);

-- Per-item variant lookups (grouping, "already listed from an earlier source"
-- checks, version lists) probe by item, then source and provider order. The
-- composite index replaces the single-column one and keeps those checks O(1)
-- per row instead of scanning earlier rows of the source.
DROP INDEX channel_variants_channel;
CREATE INDEX channel_variants_item ON channel_variants (channel_id, playlist_id, generation, position, id);
DROP INDEX movie_variants_movie;
CREATE INDEX movie_variants_item ON movie_variants (movie_id, playlist_id, generation, position, id);
DROP INDEX series_sources_series;
CREATE INDEX series_sources_item ON series_sources (series_id, playlist_id, generation, position, id);
DROP INDEX episode_variants_episode;
CREATE INDEX episode_variants_item ON episode_variants (episode_id, playlist_id, generation, id);

-- Guide lookups are per channel (a few hundred rows each): the unique
-- (epg_channel, playlist_id, start_ms) index serves them, so the second
-- per-channel index only cost space and import time on multi-day feeds.
DROP INDEX epg_programs_window;
