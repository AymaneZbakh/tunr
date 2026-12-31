-- Which of a source's listings of a series an episode came from (the
-- listing's own id at the source). A source may list one series several
-- times, once per language: their episodes with the same number are copies
-- of one episode, not a clash within one listing.
ALTER TABLE episode_variants ADD COLUMN listing TEXT;
