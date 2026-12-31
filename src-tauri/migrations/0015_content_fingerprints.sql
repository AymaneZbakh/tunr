-- Fingerprints of the bodies a playlist's last successful import read, as a
-- JSON object by part ({"m3u": "…"} or {"xtream:live": "…", …}). A refresh
-- that reads the same body keeps the rows it already has instead of writing
-- them again. NULL until the next import.
ALTER TABLE playlists ADD COLUMN content_fingerprints TEXT;
