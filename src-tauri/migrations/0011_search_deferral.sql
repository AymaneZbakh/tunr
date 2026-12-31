-- Imports index titles for search in one bulk pass when they finish, instead
-- of through a trigger per inserted row (about a third of an import's time).
--
-- While a row exists here, the insert triggers below skip indexing; the ids
-- are the highest already indexed when the first running import began, so
-- the bulk pass indexes everything above them (see `catalog::write`).
CREATE TABLE search_deferred (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    channels_after  INTEGER NOT NULL,
    movies_after    INTEGER NOT NULL,
    series_after    INTEGER NOT NULL,
    episodes_after  INTEGER NOT NULL
) STRICT;

DROP TRIGGER channels_ai;
CREATE TRIGGER channels_ai AFTER INSERT ON channels WHEN NOT EXISTS (SELECT 1 FROM search_deferred) BEGIN
    INSERT INTO search_index (rowid, title, kind, item_id) VALUES (new.id * 4 + 1, new.name, 'channel', new.id);
END;
DROP TRIGGER movies_ai;
CREATE TRIGGER movies_ai AFTER INSERT ON movies WHEN NOT EXISTS (SELECT 1 FROM search_deferred) BEGIN
    INSERT INTO search_index (rowid, title, kind, item_id) VALUES (new.id * 4 + 2, new.title, 'movie', new.id);
END;
DROP TRIGGER series_ai;
CREATE TRIGGER series_ai AFTER INSERT ON series WHEN NOT EXISTS (SELECT 1 FROM search_deferred) BEGIN
    INSERT INTO search_index (rowid, title, kind, item_id) VALUES (new.id * 4 + 3, new.title, 'series', new.id);
END;
DROP TRIGGER episodes_search_ai;
CREATE TRIGGER episodes_search_ai AFTER INSERT ON episodes WHEN NOT EXISTS (SELECT 1 FROM search_deferred) BEGIN
    INSERT INTO episode_search (rowid, title) VALUES (new.id, new.title);
END;
