-- The owner number in the game's messages belongs to the game account, which has a roster on
-- every server it plays. So one owner can have several rosters; they are told apart by their
-- characters and their achievements.
ALTER TABLE roster DROP CONSTRAINT IF EXISTS roster_owner_key_key;
CREATE INDEX roster_owner ON roster (owner_key);

-- The login's context messages (world entry, character list) as a file under raw/<roster>/,
-- kept to work out where the game names a roster's server.
CREATE TABLE upload_context (
    upload_id   bigint PRIMARY KEY REFERENCES upload ON DELETE CASCADE,
    path        text NOT NULL
);
