-- Achievements codex lists that the game doesn't (removed content, never released), checked
-- against the game's own group totals. The site shows them apart, outside every total; the
-- import never touches
-- this table, so they stay out when codex refreshes them.
CREATE TABLE achievement_not_in_game (
    id      integer PRIMARY KEY,
    reason  text NOT NULL
);

INSERT INTO achievement_not_in_game (id, reason) VALUES
    (6043005,  'Trial Guardian Raid Achates: removed'),
    (6043008,  'Trial Guardian Raid Caliligos: removed'),
    (10012006, 'Trial Guardian Raid Achates server-first: removed'),
    (10012009, 'Trial Guardian Raid Caliligos server-first: removed'),
    (10013006, 'Legion Raid Inferno Akkan, no deaths: never released'),
    (10013012, 'Legion Raid Inferno Thaemine, no deaths: never released'),
    (1050030,  'Maharaka Summer Camp event: not in the game');
