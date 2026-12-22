-- Progress values are the game's unsigned 32-bit counters; some use the top bit (e.g. 0xA1000201),
-- which doesn't fit a signed integer. Store them as bigint.
ALTER TABLE roster_progress ALTER COLUMN "values" TYPE bigint[];
ALTER TABLE diff_op ALTER COLUMN old_values TYPE bigint[], ALTER COLUMN new_values TYPE bigint[];
