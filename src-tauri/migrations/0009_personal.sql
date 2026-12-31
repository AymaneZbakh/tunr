-- Stage 09: the personal library.
--
--   * Favorite folders: named, ordered groups of favourites. A favourite may
--     sit in several folders; removing the favourite removes it from all.
--   * Recent searches, newest first, capped by the application.
--   * Search over episodes and guide programmes. Both have their own FTS5
--     tables (same tokenizer as `search_index`: Unicode-aware, accents
--     folded), kept in sync by triggers. Programmes use external content,
--     so their text is stored once, in `epg_programs`.

CREATE TABLE favorite_folders (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 60),
    position        INTEGER NOT NULL,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;
CREATE UNIQUE INDEX favorite_folders_name ON favorite_folders (lower(trim(name)));

CREATE TABLE favorite_folder_items (
    folder_id       INTEGER NOT NULL REFERENCES favorite_folders (id) ON DELETE CASCADE,
    favorite_id     INTEGER NOT NULL REFERENCES favorites (id) ON DELETE CASCADE,
    position        INTEGER NOT NULL,
    added_at        INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY (folder_id, favorite_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX favorite_folder_items_favorite ON favorite_folder_items (favorite_id);

CREATE TABLE recent_searches (
    text            TEXT PRIMARY KEY COLLATE NOCASE,
    used_at         INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX recent_searches_used ON recent_searches (used_at DESC);

-- ------------------------------------------------------------ episode search
CREATE VIRTUAL TABLE episode_search USING fts5(
    title,
    tokenize = 'unicode61 remove_diacritics 2'
);
INSERT INTO episode_search (rowid, title) SELECT id, title FROM episodes;

CREATE TRIGGER episodes_search_ai AFTER INSERT ON episodes BEGIN
    INSERT INTO episode_search (rowid, title) VALUES (new.id, new.title);
END;
CREATE TRIGGER episodes_search_au AFTER UPDATE OF title ON episodes WHEN old.title IS NOT new.title BEGIN
    UPDATE episode_search SET title = new.title WHERE rowid = new.id;
END;
CREATE TRIGGER episodes_search_ad AFTER DELETE ON episodes BEGIN
    DELETE FROM episode_search WHERE rowid = old.id;
END;

-- ---------------------------------------------------------- programme search
CREATE VIRTUAL TABLE program_search USING fts5(
    title,
    content = 'epg_programs',
    content_rowid = 'id',
    tokenize = 'unicode61 remove_diacritics 2'
);
INSERT INTO program_search (program_search) VALUES ('rebuild');

CREATE TRIGGER epg_programs_search_ai AFTER INSERT ON epg_programs BEGIN
    INSERT INTO program_search (rowid, title) VALUES (new.id, new.title);
END;
CREATE TRIGGER epg_programs_search_ad AFTER DELETE ON epg_programs BEGIN
    INSERT INTO program_search (program_search, rowid, title) VALUES ('delete', old.id, old.title);
END;
CREATE TRIGGER epg_programs_search_au AFTER UPDATE OF title ON epg_programs WHEN old.title IS NOT new.title BEGIN
    INSERT INTO program_search (program_search, rowid, title) VALUES ('delete', old.id, old.title);
    INSERT INTO program_search (rowid, title) VALUES (new.id, new.title);
END;
