-- A refresh writes every title it lists again. Its search entry is replaced
-- only when the title really changed, as episodes' already is (0009).
DROP TRIGGER channels_au;
CREATE TRIGGER channels_au AFTER UPDATE OF name ON channels WHEN old.name IS NOT new.name BEGIN
    UPDATE search_index SET title = new.name WHERE rowid = new.id * 4 + 1;
END;
DROP TRIGGER movies_au;
CREATE TRIGGER movies_au AFTER UPDATE OF title ON movies WHEN old.title IS NOT new.title BEGIN
    UPDATE search_index SET title = new.title WHERE rowid = new.id * 4 + 2;
END;
DROP TRIGGER series_au;
CREATE TRIGGER series_au AFTER UPDATE OF title ON series WHEN old.title IS NOT new.title BEGIN
    UPDATE search_index SET title = new.title WHERE rowid = new.id * 4 + 3;
END;
