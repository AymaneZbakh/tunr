-- Search rows get a rowid derived from (kind, id): id * 4 + 1 channel, + 2 movie, + 3 series.
-- `kind` and `item_id` are UNINDEXED FTS columns, so the old triggers' `WHERE kind = … AND
-- item_id = …` scanned the whole index for every deleted row: removing a source with 100k
-- channels took minutes. Deleting and updating by rowid is a b-tree lookup.

DROP TRIGGER channels_ai;
DROP TRIGGER channels_au;
DROP TRIGGER channels_ad;
DROP TRIGGER movies_ai;
DROP TRIGGER movies_au;
DROP TRIGGER movies_ad;
DROP TRIGGER series_ai;
DROP TRIGGER series_au;
DROP TRIGGER series_ad;

DELETE FROM search_index;
INSERT INTO search_index (rowid, title, kind, item_id) SELECT id * 4 + 1, name, 'channel', id FROM channels;
INSERT INTO search_index (rowid, title, kind, item_id) SELECT id * 4 + 2, title, 'movie', id FROM movies;
INSERT INTO search_index (rowid, title, kind, item_id) SELECT id * 4 + 3, title, 'series', id FROM series;

CREATE TRIGGER channels_ai AFTER INSERT ON channels BEGIN
    INSERT INTO search_index (rowid, title, kind, item_id) VALUES (new.id * 4 + 1, new.name, 'channel', new.id);
END;
CREATE TRIGGER channels_au AFTER UPDATE OF name ON channels BEGIN
    UPDATE search_index SET title = new.name WHERE rowid = new.id * 4 + 1;
END;
CREATE TRIGGER channels_ad AFTER DELETE ON channels BEGIN
    DELETE FROM search_index WHERE rowid = old.id * 4 + 1;
END;

CREATE TRIGGER movies_ai AFTER INSERT ON movies BEGIN
    INSERT INTO search_index (rowid, title, kind, item_id) VALUES (new.id * 4 + 2, new.title, 'movie', new.id);
END;
CREATE TRIGGER movies_au AFTER UPDATE OF title ON movies BEGIN
    UPDATE search_index SET title = new.title WHERE rowid = new.id * 4 + 2;
END;
CREATE TRIGGER movies_ad AFTER DELETE ON movies BEGIN
    DELETE FROM search_index WHERE rowid = old.id * 4 + 2;
END;

CREATE TRIGGER series_ai AFTER INSERT ON series BEGIN
    INSERT INTO search_index (rowid, title, kind, item_id) VALUES (new.id * 4 + 3, new.title, 'series', new.id);
END;
CREATE TRIGGER series_au AFTER UPDATE OF title ON series BEGIN
    UPDATE search_index SET title = new.title WHERE rowid = new.id * 4 + 3;
END;
CREATE TRIGGER series_ad AFTER DELETE ON series BEGIN
    DELETE FROM search_index WHERE rowid = old.id * 4 + 3;
END;
