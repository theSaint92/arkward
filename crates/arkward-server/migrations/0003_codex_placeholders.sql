-- Codex shows "name_80000004", "desc_…", "obj_80000004_1" for achievements it has no text for.
-- The importer drops them now; clear the ones already stored.
UPDATE achievement SET name = '' WHERE name ~ '^(name|desc|obj)_[0-9_]+$';
UPDATE achievement SET description = NULL WHERE description ~ '^(name|desc|obj)_[0-9_]+$';
UPDATE achievement
   SET objectives = ARRAY(SELECT o FROM unnest(objectives) o WHERE o !~ '^(name|desc|obj)_[0-9_]+$')
 WHERE EXISTS (SELECT 1 FROM unnest(objectives) o WHERE o ~ '^(name|desc|obj)_[0-9_]+$');
