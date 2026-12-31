-- Which version was played: what is continued goes on in it, and the next
-- episode in its language. Language and quality are kept beside the version's
-- own id, which changes when the source is refreshed.
ALTER TABLE playback_history ADD COLUMN variant_id INTEGER;
ALTER TABLE playback_history ADD COLUMN language TEXT;
ALTER TABLE playback_history ADD COLUMN quality TEXT;
