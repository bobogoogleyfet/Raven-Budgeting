-- 010_sync_resend.sql — noticing that a peer never got what was sent to it.
--
-- SHIPPED MIGRATIONS ARE IMMUTABLE. See 001_init.sql.
--
-- # The hole this fills
--
-- `sent_through` moves when a bundle is handed over: written to a file, or
-- accepted by a relay. Both are a promise somebody else keeps. A relay can
-- lose a bundle — a bug, an outage, a mailbox that expired, a `DELETE` from
-- anybody holding the token — and a file can sit unread in a folder forever.
-- Each change is sent once, so whatever was in it never reached the peer, and
-- nothing on either device would ever say so.
--
-- Every bundle a peer sends back says how far it has got with us (`seen` in
-- the bundle). When that trails `sent_through`, something we marked as sent
-- has not arrived. Usually that is only a bundle still in flight, which is
-- why nothing is resent the moment it is noticed: these two columns remember
-- *when* the lag was first seen and *what* the peer was waiting for then, so
-- the merge can tell a bundle on its way from one that is never coming. See
-- `sync::merge`, *Resending*.
--
-- Both NULL whenever the peer is caught up, which is every row on a database
-- upgraded to this: nothing has been seen to lag yet.

-- The caller's clock, in milliseconds since the epoch, when this peer's
-- acknowledgement was first seen trailing what we had sent it.
ALTER TABLE sync_peer ADD COLUMN lagging_since INTEGER;

-- What we had marked as sent to it at that moment. The lag is over once the
-- acknowledgement reaches this — later bundles still in flight are a new lag,
-- with a clock of their own, not a reason to resend early.
ALTER TABLE sync_peer ADD COLUMN lagging_through TEXT;
