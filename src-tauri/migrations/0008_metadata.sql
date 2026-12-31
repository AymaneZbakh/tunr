-- 0008: metadata identification with provenance, user corrections and a
-- record of lookups (so the same title is not queried again and again).

-- How a match was made and whether it may be shown:
--   matched   — accepted by the conservative matcher (shown, labelled with its source)
--   candidate — plausible but not certain; shown only as a suggestion to confirm
--   confirmed — chosen or confirmed by the user (shown)
ALTER TABLE metadata_matches ADD COLUMN status TEXT NOT NULL DEFAULT 'matched'
    CHECK (status IN ('matched', 'candidate', 'confirmed'));
ALTER TABLE metadata_matches ADD COLUMN provenance TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(provenance));

-- "Not this title": never proposed again for the item.
CREATE TABLE metadata_rejections (
    id              INTEGER PRIMARY KEY,
    movie_id        INTEGER REFERENCES movies (id) ON DELETE CASCADE,
    series_id       INTEGER REFERENCES series (id) ON DELETE CASCADE,
    service         TEXT NOT NULL,
    external_id     TEXT NOT NULL,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    CHECK ((movie_id IS NOT NULL) + (series_id IS NOT NULL) = 1)
) STRICT;
CREATE UNIQUE INDEX metadata_rejections_movie ON metadata_rejections (movie_id, service, external_id) WHERE movie_id IS NOT NULL;
CREATE UNIQUE INDEX metadata_rejections_series ON metadata_rejections (series_id, service, external_id) WHERE series_id IS NOT NULL;

-- Last lookup per item and service, with its outcome.
CREATE TABLE metadata_attempts (
    id              INTEGER PRIMARY KEY,
    movie_id        INTEGER REFERENCES movies (id) ON DELETE CASCADE,
    series_id       INTEGER REFERENCES series (id) ON DELETE CASCADE,
    service         TEXT NOT NULL,
    outcome         TEXT NOT NULL,
    attempted_at    INTEGER NOT NULL DEFAULT (unixepoch()),
    CHECK ((movie_id IS NOT NULL) + (series_id IS NOT NULL) = 1)
) STRICT;
CREATE UNIQUE INDEX metadata_attempts_movie ON metadata_attempts (movie_id, service) WHERE movie_id IS NOT NULL;
CREATE UNIQUE INDEX metadata_attempts_series ON metadata_attempts (series_id, service) WHERE series_id IS NOT NULL;
