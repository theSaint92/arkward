-- Codex puts the first step's reward line ("(520 XP)") in the description section; the importer
-- drops it now. Clear it from the descriptions already stored.
UPDATE achievement
   SET description = NULLIF(btrim(regexp_replace(description, '\s*\(\d+ XP\)', '', 'g')), '')
 WHERE description ~ '\(\d+ XP\)';
