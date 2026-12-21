-- The achievement catalog, imported from lostarkcodex (same ids as the game). Rows are never
-- deleted: an achievement that leaves codex's list gets removed_at.
CREATE TABLE achievement (
    id            integer PRIMARY KEY,
    name          text NOT NULL,
    category      text NOT NULL,              -- Adventure, Character, Raid, Hidden, ...
    subcategory   text,                       -- e.g. "Character > Class: Assassin" (detail page)
    icon          text,                       -- file name under data/icons/achievements/
    description   text,
    objectives    text[] NOT NULL DEFAULT '{}', -- one line per counter, e.g. "Use Black Mist 100 times"
    virtue        text,                       -- Courage / Wisdom / Charisma / Kindness
    virtue_value  smallint,
    roster_xp     integer,
    list_order    integer NOT NULL,           -- codex's order, for stable listings
    details_at    timestamptz,                -- when the detail page was last read
    removed_at    timestamptz,
    updated_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX achievement_category ON achievement (category, list_order);

-- One row per import run that got past the change check.
CREATE TABLE codex_import (
    id            serial PRIMARY KEY,
    started_at    timestamptz NOT NULL DEFAULT now(),
    finished_at   timestamptz,
    forced        boolean NOT NULL,
    news          text NOT NULL,              -- codex's latest news entry: the change signal
    list_count    integer NOT NULL,
    outcome       text NOT NULL CHECK (outcome IN ('running', 'applied', 'aborted')),
    added         integer NOT NULL DEFAULT 0,
    updated       integer NOT NULL DEFAULT 0,
    removed       integer NOT NULL DEFAULT 0,
    kept          integer NOT NULL DEFAULT 0  -- damaged texts from codex not taken over
);
