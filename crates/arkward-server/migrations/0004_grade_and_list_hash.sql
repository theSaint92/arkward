-- Achievement grade from codex (since 2026-12-21): 0 normal (grey), 1 uncommon (green), 2 rare (blue).
ALTER TABLE achievement ADD COLUMN grade smallint;
-- A fingerprint of codex's whole list: fixes to names or grades change it without changing the
-- news or the count.
ALTER TABLE codex_import ADD COLUMN list_hash text NOT NULL DEFAULT '';
