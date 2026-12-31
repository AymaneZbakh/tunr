-- Repairs `search_deferred` in databases that took an early draft of 0011,
-- which lacked `episodes_after` (every import then failed on it). The table
-- is rebuilt to the final shape either way; it holds at most one row, and
-- only while an import runs.
--
-- The episode mark is recomputed as the highest episode already indexed: while
-- indexing is deferred nothing new is indexed, so every episode above it is
-- one the bulk pass still has to index. `CREATE TABLE … AS` and plain INSERT
-- (not a rename) keep the triggers that read this table valid.
CREATE TEMP TABLE search_deferred_old AS SELECT channels_after, movies_after, series_after FROM search_deferred;
DROP TABLE search_deferred;
CREATE TABLE search_deferred (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    channels_after  INTEGER NOT NULL,
    movies_after    INTEGER NOT NULL,
    series_after    INTEGER NOT NULL,
    episodes_after  INTEGER NOT NULL
) STRICT;
INSERT INTO search_deferred (id, channels_after, movies_after, series_after, episodes_after)
    SELECT 1, channels_after, movies_after, series_after, (SELECT coalesce(max(rowid), 0) FROM episode_search)
    FROM search_deferred_old LIMIT 1;
DROP TABLE temp.search_deferred_old;
