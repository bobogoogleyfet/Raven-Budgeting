-- 013_sync_ledger.sql — devices compare which expenses they hold.
--
-- SHIPPED MIGRATIONS ARE IMMUTABLE. See 001_init.sql.
--
-- # Why this exists
--
-- Sync sends changes, so it cannot notice a row that one device erased
-- without a trace: an older release deleted expenses outright, and the other
-- devices kept them, said "Synced", and showed different totals for good.
-- Now every bundle lists the expenses its sender holds, and the receiver,
-- when nothing is still on its way in either direction, compares.
--
-- Each device reports only what it holds and the other does not: it has the
-- expense, so it can show it, and the person can say whether it should be
-- deleted here or sent back. The other direction is the other device's to
-- report, from the list this one sends it.

-- Expenses held here that a peer's list, compared fairly, did not have.
-- Replaced for that peer at every fair comparison. Local: never synced.
CREATE TABLE sync_mismatch (
    peer       TEXT NOT NULL,
    txn_uuid   TEXT NOT NULL,
    noticed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (peer, txn_uuid)
) STRICT;

-- A fingerprint of the list last handed this peer, so a changed list is a
-- reason to send a bundle even with no change in it, and an unchanged one is
-- not. NULL until a list has been sent, which makes the first one due.
ALTER TABLE sync_peer ADD COLUMN ledger_told TEXT;
