-- Achievements the game lists (and counts) but nobody can earn right now: disabled content, or
-- not enough of something in the game yet. The site tags them and lists them last; unlike
-- not_in_game they stay in every count. One table for both kinds of note.
ALTER TABLE achievement_not_in_game RENAME TO achievement_note;
ALTER TABLE achievement_note
    ADD COLUMN kind text NOT NULL DEFAULT 'not_in_game' CHECK (kind IN ('not_in_game', 'unobtainable'));
ALTER TABLE achievement_note ALTER COLUMN kind DROP DEFAULT;

INSERT INTO achievement_note (id, kind, reason) VALUES
    (10013001, 'unobtainable', 'Legion Raid: Inferno is disabled for now'),
    (10013002, 'unobtainable', 'Legion Raid: Inferno is disabled for now'),
    (10013003, 'unobtainable', 'Legion Raid: Inferno is disabled for now'),
    (10013004, 'unobtainable', 'Legion Raid: Inferno is disabled for now'),
    (10013005, 'unobtainable', 'Legion Raid: Inferno is disabled for now'),
    (10013007, 'unobtainable', 'Legion Raid: Inferno is disabled for now'),
    (10013008, 'unobtainable', 'Legion Raid: Inferno is disabled for now'),
    (10013009, 'unobtainable', 'Legion Raid: Inferno is disabled for now'),
    (10013010, 'unobtainable', 'Legion Raid: Inferno is disabled for now'),
    (10013011, 'unobtainable', 'Legion Raid: Inferno is disabled for now'),
    (10013013, 'unobtainable', 'Legion Raid: Inferno is disabled for now'),
    (10013014, 'unobtainable', 'Legion Raid: Inferno is disabled for now'),
    (10013015, 'unobtainable', 'Legion Raid: Inferno is disabled for now'),
    (10013016, 'unobtainable', 'Legion Raid: Inferno is disabled for now'),
    (10014007, 'unobtainable', 'there are not enough Bloodclaw''s Charts in the game yet');
