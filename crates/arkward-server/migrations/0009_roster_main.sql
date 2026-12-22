-- The roster's main character: the first name of the longest character-select list seen (the
-- game lists the highest item level first). Other lists can be partial, so lists only ever add
-- characters; none is removed unless the owner removes it on the website.
ALTER TABLE roster
    ADD COLUMN main_character text,
    ADD COLUMN list_len smallint NOT NULL DEFAULT 0;
