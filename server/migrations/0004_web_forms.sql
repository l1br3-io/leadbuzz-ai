-- A seller's public lead form: the slug its link carries, and whether the
-- form is on. One row per seller, made the first time the seller asks for it.
CREATE TABLE lead_forms (
    seller_id  UUID PRIMARY KEY REFERENCES sellers(id) ON DELETE CASCADE,
    slug       TEXT NOT NULL,
    enabled    BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT lead_forms_slug_unique UNIQUE (slug)
);
