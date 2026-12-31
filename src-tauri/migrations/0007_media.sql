-- 0007: Movies and Series details, and safer merging of untitled-year items.
--
-- Details a source publishes on demand (Xtream get_vod_info / get_series_info):
-- genres, cast and director, stored as the source wrote them. Nothing here is
-- looked up elsewhere or inferred.
ALTER TABLE movies ADD COLUMN genres TEXT;
ALTER TABLE movies ADD COLUMN cast_names TEXT;
ALTER TABLE movies ADD COLUMN director TEXT;
ALTER TABLE series ADD COLUMN genres TEXT;
ALTER TABLE series ADD COLUMN cast_names TEXT;
ALTER TABLE series ADD COLUMN director TEXT;

-- A title alone does not identify a film or show ("Dune", "The Office"). Items
-- without a year are merged only within one source from now on: their identity
-- carries that source's playlist. Existing ones are re-keyed to the playlist of
-- their first listing, so favourites and progress stay attached; listings from
-- other sources split off into their own item at their next refresh.
UPDATE movies SET identity_key = identity_key || ':' || (
    SELECT v.playlist_id FROM movie_variants v WHERE v.movie_id = movies.id ORDER BY v.id LIMIT 1)
WHERE identity_key LIKE '%:-' AND EXISTS (SELECT 1 FROM movie_variants v WHERE v.movie_id = movies.id);
UPDATE series SET identity_key = identity_key || ':' || (
    SELECT s.playlist_id FROM series_sources s WHERE s.series_id = series.id ORDER BY s.id LIMIT 1)
WHERE identity_key LIKE '%:-' AND EXISTS (SELECT 1 FROM series_sources s WHERE s.series_id = series.id);

