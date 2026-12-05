CREATE SCHEMA IF NOT EXISTS ledger;
CREATE TABLE ledger.entries (id bigserial PRIMARY KEY, memo text NOT NULL);
