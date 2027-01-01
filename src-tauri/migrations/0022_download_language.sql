-- The version a download was asked for. Version ids change when a source
-- refreshes, so what tells versions apart is kept instead (none: the best one).
ALTER TABLE downloads ADD COLUMN language TEXT;
ALTER TABLE downloads ADD COLUMN quality TEXT;
