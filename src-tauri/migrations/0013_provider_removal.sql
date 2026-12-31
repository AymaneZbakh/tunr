-- A removed source disappears at once; its catalog (often hundreds of
-- thousands of rows) is deleted afterwards in small steps, also after a
-- restart (see `connections::purge_removed_step`). Rows marked here are
-- hidden everywhere and never imported or refreshed again.
ALTER TABLE providers ADD COLUMN removing INTEGER NOT NULL DEFAULT 0;
