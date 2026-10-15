-- 011_sync_forwarding.sql — passing on what came from a third device, and
-- knowing when to say "I have it".
--
-- SHIPPED MIGRATIONS ARE IMMUTABLE. See 001_init.sql.
--
-- # The hole this fills
--
-- A bundle carried the changes whose timestamp was past what had already been
-- sent to that peer. A change passed on from a third device keeps the
-- timestamp its author gave it, which can be older than that mark: a phone
-- edits on a plane, the laptop meanwhile sends the tablet something newer,
-- and when the phone's edit reaches the laptop it is already "behind" what
-- the tablet was sent. It was never passed on, and the tablet never had it.
--
-- So a change is now chosen by when it was *written here*, on this device's
-- own clock, and the marks exchanged with a peer are readings of that clock:
-- what this device has sent a peer is "everything written here up to the
-- moment bundle so-and-so was made" (`Bundle::at`), and that is what the peer
-- acknowledges. See `sync::merge`, *Passing changes on*.

-- When the current version was written here, if it arrived from another
-- device: this device's clock as the bundle carrying it was applied. NULL for
-- an edit made here, whose own `hlc` already says when — and for every row
-- logged before this migration, which is judged by its `hlc` as before.
ALTER TABLE sync_change ADD COLUMN written TEXT;

-- The device the current version was taken from, so it is not offered
-- straight back to the device that just sent it. Meaningful only while
-- `hlc = received`: an edit here afterwards makes the row this device's own.
ALTER TABLE sync_change ADD COLUMN via TEXT;

-- The newest version of this row received from any device, applied or not.
-- An incoming version at or below it is one this device has already had, so
-- it is not a disagreement with anything done here since — whichever device
-- passed it on, and however late. '' for a row never received at all.
--
-- NULL means "not known": every row logged before this migration. Those keep
-- the old judgement, against how far this device had got with the sender.
-- A row whose version was written somewhere else was, plainly, received.
ALTER TABLE sync_change ADD COLUMN received TEXT DEFAULT '';
UPDATE sync_change SET received = NULL;
UPDATE sync_change
   SET received = hlc
 WHERE substr(hlc, 27) <> (SELECT device FROM sync_clock WHERE id = 1);

-- When this device last handed the peer a bundle, in milliseconds since the
-- epoch on the bundle's own clock, and when it last applied one from it, on
-- the caller's. For a screen listing the devices, and for deciding when an
-- acknowledgement is owed.
ALTER TABLE sync_peer ADD COLUMN sent_at INTEGER;
ALTER TABLE sync_peer ADD COLUMN received_at INTEGER;

-- 1 when changes have arrived from the peer since the last bundle this device
-- handed it, so the peer has not heard what this device has seen of it. A
-- device that never edits anything has nothing else to send, and without an
-- acknowledgement its peer could never tell that a bundle to it was lost.
ALTER TABLE sync_peer ADD COLUMN owes_ack INTEGER NOT NULL DEFAULT 0;
