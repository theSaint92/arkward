-- The goals of each step, from codex: [["Register 10 Interests …"], ["Register 100 …"], …].
-- Codex separates steps by their reward line ("(520 XP)"); goals within one step (a checklist)
-- have none between them. NULL until the detail page is read again.
ALTER TABLE achievement ADD COLUMN steps jsonb;
