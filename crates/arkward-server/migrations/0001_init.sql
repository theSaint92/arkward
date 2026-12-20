-- Arkward schema, version 1.

-- Accounts --------------------------------------------------------------------------------------

CREATE TABLE account (
    id            bigserial PRIMARY KEY,
    discord_id    text NOT NULL UNIQUE,
    discord_name  text NOT NULL,
    avatar        text,
    created_at    timestamptz NOT NULL DEFAULT now()
);

-- Website login sessions; the cookie holds a random token, the table only its hash.
CREATE TABLE session (
    token_hash    bytea PRIMARY KEY,
    account_id    bigint NOT NULL REFERENCES account ON DELETE CASCADE,
    created_at    timestamptz NOT NULL DEFAULT now(),
    expires_at    timestamptz NOT NULL
);

-- A paired PC running the app. The app holds the token, the table only its hash.
CREATE TABLE device (
    id            bigserial PRIMARY KEY,
    account_id    bigint NOT NULL REFERENCES account ON DELETE CASCADE,
    name          text NOT NULL,
    token_hash    bytea NOT NULL UNIQUE,
    paired_at     timestamptz NOT NULL DEFAULT now(),
    last_seen_at  timestamptz
);

-- A pairing in progress: the player compares user_code, the app polls with its secret.
CREATE TABLE pairing (
    id            bigserial PRIMARY KEY,
    user_code     text NOT NULL UNIQUE,
    secret_hash   bytea NOT NULL UNIQUE,
    device_name   text NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now(),
    expires_at    timestamptz NOT NULL,
    approved_by   bigint REFERENCES account ON DELETE CASCADE
);

-- A roster, identified by the game's owner number. Uploads only arrive for rosters the player
-- connected in the app.
CREATE TABLE roster (
    id              bigserial PRIMARY KEY,
    owner_key       bigint NOT NULL UNIQUE,
    account_id      bigint NOT NULL REFERENCES account ON DELETE CASCADE,
    verified        boolean NOT NULL DEFAULT false,   -- matched to a lostark.bible roster
    bible_roster    text,
    head_seq        integer,                           -- newest diff; NULL before the first
    head_hash       bytea,
    first_seen_at   timestamptz NOT NULL DEFAULT now()
);

-- Characters seen logging in on a roster: what lostark.bible verification matches on.
CREATE TABLE roster_character (
    roster_id     bigint NOT NULL REFERENCES roster ON DELETE CASCADE,
    region        text NOT NULL,
    name          text NOT NULL,
    last_seen_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (roster_id, region, name)
);

-- Decoding --------------------------------------------------------------------------------------

CREATE TABLE layout (
    id               serial PRIMARY KEY,
    completed_order  text[] NOT NULL,
    progress_order   text[] NOT NULL,
    record_len       smallint NOT NULL,
    origin           text NOT NULL CHECK (origin IN ('known', 'learned')),
    created_at       timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE build_layout (
    build          text PRIMARY KEY,
    layout_id      integer NOT NULL REFERENCES layout,
    learned_at     timestamptz NOT NULL DEFAULT now()
);

-- Uploads ---------------------------------------------------------------------------------------

CREATE TABLE upload (
    id            bigserial PRIMARY KEY,
    roster_id     bigint NOT NULL REFERENCES roster ON DELETE CASCADE,
    device_id     bigint REFERENCES device ON DELETE SET NULL,
    received_at   timestamptz NOT NULL DEFAULT now(),
    login_at      timestamptz NOT NULL,
    build         text,
    app_version   text NOT NULL,
    content_hash  bytea NOT NULL,
    outcome       text NOT NULL CHECK (outcome IN ('new_diff', 'undecodable', 'late')),
    diff_seq      integer
);
CREATE INDEX upload_roster ON upload (roster_id, login_at);

-- Raw bytes of an upload, as a file under raw/<roster>/. keep_until NULL = until it decodes.
CREATE TABLE raw_file (
    upload_id     bigint PRIMARY KEY REFERENCES upload ON DELETE CASCADE,
    path          text NOT NULL,
    keep_until    timestamptz
);

-- Unchanged uploads, folded into one row per roster per day.
CREATE TABLE roster_seen (
    roster_id     bigint NOT NULL REFERENCES roster ON DELETE CASCADE,
    day           date NOT NULL,
    first_at      timestamptz NOT NULL,
    last_at       timestamptz NOT NULL,
    count         integer NOT NULL,
    PRIMARY KEY (roster_id, day)
);

-- History ---------------------------------------------------------------------------------------

CREATE TABLE diff (
    roster_id        bigint NOT NULL REFERENCES roster ON DELETE CASCADE,
    seq              integer NOT NULL,
    upload_id        bigint REFERENCES upload ON DELETE SET NULL,
    base_hash        bytea NOT NULL,
    result_hash      bytea NOT NULL,
    layout_id        integer REFERENCES layout,
    decoder_version  text NOT NULL,
    created_at       timestamptz NOT NULL DEFAULT now(),
    base_ops         bytea,              -- diff #0 only: all its ops, gzip-compressed JSON
    PRIMARY KEY (roster_id, seq)
);

-- Ops of diffs #1 onward, one row each. Game dates are stored as the game sends them (time zone
-- unknown), to the millisecond.
CREATE TABLE diff_op (
    roster_id       bigint NOT NULL,
    seq             integer NOT NULL,
    n               integer NOT NULL,
    kind            text NOT NULL CHECK (kind IN ('step_completed', 'step_gone', 'progress_added', 'progress_changed', 'progress_gone')),
    achievement_id  integer NOT NULL,
    step            smallint NOT NULL,
    old_values      integer[],
    new_values      integer[],
    completed_at    timestamp(3),
    PRIMARY KEY (roster_id, seq, n),
    FOREIGN KEY (roster_id, seq) REFERENCES diff ON DELETE CASCADE
);
CREATE INDEX diff_op_achievement ON diff_op (achievement_id, step);

-- Current state (what the website reads) ---------------------------------------------------------

CREATE TABLE roster_step (
    roster_id       bigint NOT NULL REFERENCES roster ON DELETE CASCADE,
    achievement_id  integer NOT NULL,
    step            smallint NOT NULL,
    completed_at    timestamp(3) NOT NULL,
    since_seq       integer NOT NULL,
    PRIMARY KEY (roster_id, achievement_id, step)
);
CREATE INDEX roster_step_achievement ON roster_step (achievement_id, step);

CREATE TABLE roster_progress (
    roster_id       bigint NOT NULL REFERENCES roster ON DELETE CASCADE,
    achievement_id  integer NOT NULL,
    step            smallint NOT NULL,
    "values"        integer[] NOT NULL,
    since_seq       integer NOT NULL,
    PRIMARY KEY (roster_id, achievement_id, step)
);
