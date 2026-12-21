-- A lead: one card in a seller's inbox. Only `leads::ingest` makes a row.
CREATE TABLE leads (
    id          UUID PRIMARY KEY,
    seller_id   UUID NOT NULL REFERENCES sellers(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    phone       TEXT NOT NULL,
    message     TEXT NOT NULL DEFAULT '',
    source      TEXT NOT NULL,
    campaign    TEXT,
    external_id TEXT,
    status      TEXT NOT NULL DEFAULT 'new',
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT leads_status_check
        CHECK (status IN ('new', 'contacted', 'qualified', 'won', 'lost')),
    CONSTRAINT leads_source_check CHECK (source IN ('web_form', 'meta_lead_ad'))
);

-- One open card per person and seller.
CREATE UNIQUE INDEX leads_open_phone_unique
    ON leads (seller_id, phone) WHERE status IN ('new', 'contacted', 'qualified');
-- A submission delivered twice is one lead.
CREATE UNIQUE INDEX leads_external_unique
    ON leads (seller_id, source, external_id) WHERE external_id IS NOT NULL;
CREATE INDEX leads_seller_newest ON leads (seller_id, created_at DESC, id DESC);
CREATE INDEX leads_seller_status ON leads (seller_id, status);

-- Every status change, with the status it changed from.
CREATE TABLE lead_status_events (
    id          UUID PRIMARY KEY,
    lead_id     UUID NOT NULL REFERENCES leads(id) ON DELETE CASCADE,
    from_status TEXT,
    to_status   TEXT NOT NULL,
    changed_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX lead_status_events_lead_order ON lead_status_events (lead_id, changed_at);

-- What the seller writes on a card, and what the app records on one: a
-- repeat submission, as a system note.
CREATE TABLE lead_notes (
    id         UUID PRIMARY KEY,
    lead_id    UUID NOT NULL REFERENCES leads(id) ON DELETE CASCADE,
    author     TEXT NOT NULL,
    body       TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX lead_notes_lead_order ON lead_notes (lead_id, created_at);
