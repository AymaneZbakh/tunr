-- Wrong parental PINs are counted here, not only in memory, so restarting
-- TUNR does not give a fresh set of free tries.
ALTER TABLE parental_state ADD COLUMN pin_fails INTEGER NOT NULL DEFAULT 0 CHECK (pin_fails >= 0);
-- Unix time in ms before which no PIN is checked (0: none).
ALTER TABLE parental_state ADD COLUMN pin_wait_until INTEGER NOT NULL DEFAULT 0;
