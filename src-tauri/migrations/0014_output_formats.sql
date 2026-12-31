-- The live output formats an Xtream account allows ("ts", "m3u8", "rtmp"),
-- as a JSON array reported by `player_api.php`. Playback tries an allowed
-- form first instead of discovering the refusal through a failed load.
-- NULL until the next import of the source reads it.
ALTER TABLE providers ADD COLUMN reported_formats TEXT;
