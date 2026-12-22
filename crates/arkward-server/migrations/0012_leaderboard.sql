-- The owner picked the main character on the website: uploads no longer change it.
ALTER TABLE roster ADD COLUMN main_locked boolean NOT NULL DEFAULT false;
-- Shown on the public leaderboard (the roster's page stays reachable by its link either way).
ALTER TABLE roster ADD COLUMN listed boolean NOT NULL DEFAULT true;
