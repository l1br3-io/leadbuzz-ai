CREATE TABLE sellers (
    id          UUID PRIMARY KEY,
    email       TEXT NOT NULL CHECK (email = lower(email)),
    name        TEXT NOT NULL,
    google_sub  TEXT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT sellers_email_unique UNIQUE (email),
    CONSTRAINT sellers_google_sub_unique UNIQUE (google_sub)
);

CREATE TABLE sessions (
    id           UUID PRIMARY KEY,
    seller_id    UUID NOT NULL REFERENCES sellers(id) ON DELETE CASCADE,
    token_hash   BYTEA NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at   TIMESTAMPTZ NOT NULL,
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX sessions_token_hash_unique ON sessions (token_hash);

CREATE TABLE sign_in_tokens (
    id          UUID PRIMARY KEY,
    email       TEXT NOT NULL,
    next        TEXT,
    token_hash  BYTEA NOT NULL UNIQUE,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at  TIMESTAMPTZ NOT NULL,
    used_at     TIMESTAMPTZ
);

CREATE TABLE used_google_tokens (
    token_hash BYTEA PRIMARY KEY,
    expires_at TIMESTAMPTZ NOT NULL
);
