//! Building a bundle, and applying one.
//!
//! # Last writer wins, but the loser is kept
//!
//! When both devices have changed the same thing, one value has to be chosen,
//! and the later timestamp is as good a rule as any — better than most, since
//! [`Hlc`] makes "later" mean something both sides agree on. What it is not is
//! a judgement that the other value was wrong. Two people entering receipts
//! will occasionally edit the same one, and a ledger that silently drops one
//! person's correction, showing no sign it ever existed, is a ledger neither
//! person trusts. So the losing version is written to `sync_conflict` and the
//! thing it belongs to is flagged for review.
//!
//! # An applied change is not a local edit
//!
//! Writing a row fires the change-log triggers, which stamp it with *this*
//! device's clock — so a freshly applied remote change would look like
//! something this device had just done. It would be sent straight back, and
//! worse, it would outrank the original it came from. Every apply therefore
//! rewrites the log entry with the timestamp the change arrived carrying. The
//! entity's recorded version stays the version the peer wrote.
//!
//! # A bundle is applied whole or not at all
//!
//! [`import`] runs in one SQLite transaction. Applied change by change, a
//! bundle whose fortieth change the schema refused left the first thirty-nine
//! in place, the clock and the watermarks moved, and nothing recording that
//! the rest were missing — and the bundle, which a relay keeps until it is
//! applied, would then be retried against a database it had half changed.
//!
//! # What an import refuses
//!
//! A bundle, or any timestamp in it, dated more than [`MAX_AHEAD_MILLIS`] past
//! the caller's wall clock is refused whole, before anything is touched. The
//! clock is the reason. Receiving folds the bundle's time into this device's
//! [`Hlc`], which never goes backwards, so one bundle stamped in the year 3000
//! — a phone whose clock was set wrong, a bug, somebody holding the phrase —
//! would put every device that saw it in the year 3000 for good, and its own
//! change log would outrank every honest edit made anywhere until then. A
//! bundle dated `u64::MAX` pinned the clock at `(i64::MAX, u32::MAX)`, where
//! it could not even count. A day is far more than honest clocks disagree by,
//! and far less than lets a wrong one do lasting harm.
//!
//! # Resending
//!
//! "Sent" means handed over — written to a file, or accepted by a relay — and
//! both are promises somebody else keeps. A relay can lose a bundle; a file
//! can sit unread. Each change is sent once, so what was in it would never
//! arrive and nothing would ever say so.
//!
//! The peer says so, without meaning to. Every bundle it writes carries what
//! it has seen of us ([`Bundle::seen`]), and that is directly comparable with
//! our `sent_through` for it: both are the highest timestamp among the changes
//! in the bundles between us, whoever authored them. When the acknowledgement
//! trails, something marked as sent has not arrived.
//!
//! Usually it is only on its way: the peer wrote its bundle before it pulled
//! ours. So a lag is remembered, not acted on — when it was first seen, and
//! what the peer was waiting for at that moment. The lag ends when the
//! acknowledgement reaches that mark; bundles sent since are a new lag with a
//! clock of their own, so a device that is sent something every few minutes
//! is never judged by the newest one. Only when the peer has gone on sending
//! for [`RESEND_AFTER_MILLIS`] and still not acknowledged what it was waiting
//! for does this device rewind `sent_through` for it to the acknowledgement,
//! so that the next export sends the whole gap again. Measured on the
//! caller's clock, and only ever when a bundle arrives from that peer: a phone
//! in a drawer is not lagging, it is asleep, and there is no point resending
//! to it until it is heard from.
//!
//! A high-water mark alone cannot see a hole in the *middle*: if the first of
//! two bundles is lost, the second's changes carry the mark straight past it.
//! So each bundle also says where it starts ([`Bundle::since`]), and a
//! receiver that has not seen as far as that applies what it was given but
//! leaves its acknowledgement where it was. The sender sees it trailing and,
//! a week later, sends from there.
//!
//! Resending is safe because import already ignores what it has: a change at
//! a timestamp this device holds is not newer, and it is not a disagreement
//! either, since it is the very version already here. The cost of a false
//! alarm — a peer that pushed for a week without ever pulling — is one bundle
//! of duplicates.
//!
//! Each peer is judged on its own row: one device losing a bundle moves
//! nobody else's watermark. What a rewind cannot do is anything the watermark
//! itself cannot. Changes are chosen by timestamp, and a change passed on from
//! a third device keeps the timestamp its author gave it; if that was older
//! than what had already been sent to a peer, a resend does not pick it up any
//! more than an ordinary export does.

use crate::db::Db;
use crate::error::{CoreError, Result};

use super::bundle::{Bundle, Change};
use super::entity::{self, MissingRef};
use super::hlc::Hlc;
use super::{device, hlc::DeviceId};

/// How far past the caller's wall clock a bundle, or anything in it, may be
/// dated before it is refused: a day.
///
/// Comfortably more than honest clocks disagree by — time zones do not come
/// into it, since these are milliseconds since the epoch — and small enough
/// that a clock set wrong cannot drag its peers anywhere they will not have
/// caught up with by tomorrow. See *What an import refuses*.
pub const MAX_AHEAD_MILLIS: u64 = 24 * 60 * 60 * 1000;

/// How long a peer's acknowledgement may trail what was sent to it, while it
/// goes on sending, before the gap is sent again: a week.
///
/// Long enough that a bundle merely in flight — a peer that pushed before it
/// pulled, a file waiting in a folder over a weekend — is not mistaken for a
/// lost one; short enough that a lost change is back within the week. See
/// *Resending*.
pub const RESEND_AFTER_MILLIS: u64 = 7 * 24 * 60 * 60 * 1000;

/// What applying a bundle did.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Applied {
    /// Changes taken, because they were newer than anything here.
    pub applied: usize,
    /// Changes ignored, because this device already had something newer.
    pub ignored: usize,
    /// Changes where both devices had edited the same thing. Counted
    /// separately because it is the number worth telling a person about.
    pub conflicts: usize,
    /// Changes that could not be applied because something they point at has
    /// not arrived. Reported rather than forced.
    pub deferred: Vec<MissingRef>,
    /// Kinds this release does not know, from a newer peer.
    pub unknown_kinds: Vec<String>,
}

/// Who a bundle for a device with nothing yet is addressed to.
///
/// Parenthesised so it can never be a real device's name, which is always a
/// uuid. Nothing is ever recorded under it: there is no watermark to find, so
/// the bundle carries everything, and no device's own changes to leave out.
pub const NEW_DEVICE: &str = "(new device)";

/// Everything this device holds, for a device about to join it.
///
/// An ordinary export is addressed to a peer and carries only what that peer
/// has not been sent — which, handed to a device joining by file, is the last
/// few changes and none of the ledger they belong to. The device that writes a
/// file for joining cannot know who will read it, so it addresses nobody.
pub fn export_everything(db: &Db, now_millis: u64) -> Result<Bundle> {
    export(db, NEW_DEVICE, now_millis)
}

/// Everything this device has that `peer` has not been sent.
pub fn export(db: &Db, peer: &str, now_millis: u64) -> Result<Bundle> {
    let from = device::id(db)?;
    let at = device::observe(db, &Hlc::zero(from.clone()), now_millis)?;
    let since = watermark(db, peer, "sent_through")?;
    // Whether this is everything here, which it is only when nothing was left
    // out for being already sent or for being the peer's own.
    let mut complete = since.is_none();

    let mut changes = Vec::new();
    for spec in entity::ENTITIES {
        for (uuid, hlc_text) in entity::dirty_since(db, spec.name, since.as_deref())? {
            // Absent means the row was hard-deleted, which nothing
            // user-facing does. Skipping is right either way: there is no body
            // to send.
            let Some(body) = entity::read(db, spec, &uuid)? else {
                continue;
            };
            let Ok(hlc) = hlc_text.parse::<Hlc>() else {
                continue;
            };
            // Never hand a device its own edit back. It would be ignored on
            // arrival — their timestamp is not older than itself — but it
            // would make every bundle carry the whole shared history forever,
            // growing with each exchange rather than with each change.
            if hlc.device == peer {
                complete = false;
                continue;
            }
            changes.push(Change {
                entity: spec.name.to_string(),
                uuid,
                hlc,
                body,
            });
        }
    }
    // Oldest first: applying them in order is applying them in the order they
    // happened, which matters for anything the receiver logs or reports.
    changes.sort_by(|a, b| a.hlc.cmp(&b.hlc));

    let mut covers = std::collections::BTreeMap::new();
    if let Some(high) = changes.iter().map(|c| &c.hlc).max() {
        covers.insert(from.clone(), high.clone());
    }

    Ok(Bundle {
        format: super::bundle::FORMAT,
        from,
        at,
        covers,
        seen: seen_from_each(db)?,
        complete: Some(complete),
        // A mark that does not parse goes as nothing, which the receiver
        // reads as "everything" — the safe direction to be wrong in.
        since: since.as_deref().and_then(|text| text.parse().ok()),
        changes,
    })
}

/// The latest timestamp applied from each device, for [`Bundle::seen`].
fn seen_from_each(db: &Db) -> Result<std::collections::BTreeMap<DeviceId, Hlc>> {
    let mut stmt = db
        .conn()
        .prepare("SELECT device, seen_through FROM sync_peer WHERE seen_through IS NOT NULL")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // A mark that does not parse is left out rather than guessed at: leaving
    // it out only means the receiver judges by its own records, as it did
    // before bundles carried this at all.
    Ok(rows
        .into_iter()
        .filter_map(|(device, text)| text.parse::<Hlc>().ok().map(|hlc| (device, hlc)))
        .collect())
}

/// Record that a bundle was handed over, so the next one carries only what has
/// changed since.
///
/// Separate from [`export`] on purpose: a bundle that was written but never
/// reached the other device must not advance the mark, or the things in it
/// would never be sent again. The caller marks it once the file is somewhere
/// the peer can actually read.
///
/// A bundle with no changes in it moves nothing forward, with one exception:
/// the first one a peer is ever sent. Its delivery is recorded as having sent
/// everything through the moment it was written — true, since it was empty
/// only because there was nothing that peer had not been sent — so that
/// "this device has delivered something to that one" can be read back. A
/// device that joined through a relay keeps re-sending its introduction until
/// that is so (see [`peers_never_sent_to`]), and without this an introduction
/// with nothing in it would be re-sent on every push until the joiner first
/// changed something.
pub fn mark_sent(db: &Db, peer: &str, bundle: &Bundle) -> Result<()> {
    let Some(high) = bundle.changes.iter().map(|c| c.hlc.to_string()).max() else {
        db.conn().execute(
            "INSERT INTO sync_peer (device, sent_through, synced_at)
             VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
             ON CONFLICT (device) DO UPDATE
                 SET sent_through = COALESCE(sent_through, excluded.sent_through),
                     synced_at    = excluded.synced_at",
            rusqlite::params![peer, bundle.at.to_string()],
        )?;
        return Ok(());
    };
    db.conn().execute(
        "INSERT INTO sync_peer (device, sent_through, synced_at)
         VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         ON CONFLICT (device) DO UPDATE
             SET sent_through = MAX(COALESCE(sent_through, ''), excluded.sent_through),
                 synced_at    = excluded.synced_at",
        rusqlite::params![peer, high],
    )?;
    Ok(())
}

/// Apply a bundle.
pub fn import(db: &Db, bundle: &Bundle, now_millis: u64) -> Result<Applied> {
    let ours = device::id(db)?;
    // Our own file, read back: checking it opened, or picking the wrong file
    // in a folder both devices write to. Everything in it came from here, so
    // there is nothing to take — and nothing to disagree with, which is the
    // part that has to be decided before anything is looked at. Every entry
    // in it carries our own name and is newer than anything we have sent, so
    // judged like a peer's it reads as one long list of edits made here that
    // "they" had not seen, and every one of them was recorded as a conflict.
    //
    // It must not record us as a peer either. The damage there is silent and
    // total: `default_peer` would start returning our own name, and export
    // skips changes authored by the peer it is addressing, so every later
    // bundle would be empty. Sync would appear to work and carry nothing.
    if bundle.from == ours {
        return Ok(Applied {
            ignored: bundle.changes.len(),
            ..Applied::default()
        });
    }
    refuse_from_the_future(bundle, &ours, now_millis)?;
    // One transaction, so a change the schema refuses part-way through takes
    // every change before it with it, along with the clock and the watermarks.
    db.with_tx(|_| apply(db, bundle, &ours, now_millis))
}

/// Refuse a bundle dated more than [`MAX_AHEAD_MILLIS`] past `now_millis`, or
/// past what the clock can store at all.
///
/// Every timestamp the import would act on is checked, not only the bundle's.
/// A change's own time goes into the change log and outranks every later edit
/// made anywhere; our entry in `seen` moves what we count as sent to them, so
/// a far-future one there would stop this device sending that peer anything
/// ever again.
fn refuse_from_the_future(bundle: &Bundle, ours: &str, now_millis: u64) -> Result<()> {
    // The clock is kept in SQLite's INTEGER, a signed 64-bit number; a reading
    // past that cannot be stored, only clamped — which is how a clock got
    // stuck at the top.
    let ceiling = i64::MAX.unsigned_abs();
    let limit = now_millis.saturating_add(MAX_AHEAD_MILLIS).min(ceiling);
    let latest = std::iter::once(&bundle.at)
        .chain(bundle.changes.iter().map(|c| &c.hlc))
        .chain(bundle.seen.get(ours))
        .map(|hlc| hlc.millis)
        .max()
        .unwrap_or(0);
    if latest <= limit {
        return Ok(());
    }
    let hours = latest.saturating_sub(now_millis) / (60 * 60 * 1000);
    let ahead = if hours < 48 {
        format!("{hours} hours")
    } else if hours < 24 * 365 * 100 {
        format!("{} days", hours / 24)
    } else {
        "more than a century".to_string()
    };
    Err(CoreError::Invalid(format!(
        "this sync file is dated {ahead} ahead of this device's clock, so nothing in it was \
         applied. A bundle more than a day ahead is refused whole: taking it would drag this \
         device's clock forward with it, and every device it syncs with after that. Check the \
         date and time on the device that wrote it ({}) and on this one, then sync again.",
        bundle.from
    )))
}

/// The body of [`import`] and [`join`], inside the caller's transaction.
fn apply(db: &Db, bundle: &Bundle, ours: &str, now_millis: u64) -> Result<Applied> {
    // Before anything is applied, so every edit this device makes afterwards
    // sorts after everything in the bundle.
    device::observe(db, &bundle.at, now_millis)?;
    // What the peer had already seen from us. Anything we changed after this
    // they had not seen when they wrote theirs, which is what makes two edits
    // concurrent rather than sequential.
    //
    // Two sources, and the later wins. Our own record of what we sent them is
    // the usual one. Theirs of what they applied from us covers what ours
    // cannot: a file made for a new device reaches it by hand, so this device
    // never learned who read it, and without the acknowledgement every
    // correction the joiner made would look like a disagreement with a
    // version it had in fact been given.
    let acknowledged = bundle.seen.get(ours).map(ToString::to_string);
    let they_had_seen = std::cmp::max(
        watermark(db, &bundle.from, "sent_through")?,
        acknowledged.clone(),
    );
    // What we had already applied from them. A change at or below this is one
    // we have been sent before — a file imported twice, or a peer re-sending
    // what it never heard we had — so it is old news rather than a rival to
    // whatever we have done since.
    let already_had = watermark(db, &bundle.from, "seen_through")?;

    let mut out = Applied::default();

    // By kind, in dependency order — not in the order the bundle lists them.
    for spec in entity::ENTITIES {
        let mut mine: Vec<&Change> = bundle
            .changes
            .iter()
            .filter(|c| c.entity == spec.name)
            .collect();
        mine.sort_by(|a, b| a.hlc.cmp(&b.hlc));

        for change in mine {
            let incoming = change.hlc.to_string();
            let local = entity::local_hlc(db, spec.name, &change.uuid)?;

            let we_changed_it_since = local
                .as_deref()
                .is_some_and(|l| l.ends_with(ours) && Some(l) > they_had_seen.as_deref());

            match local.as_deref() {
                // Newer here already. Their version loses — and is kept, if
                // this was a genuine disagreement rather than them simply
                // being behind.
                Some(existing) if existing >= incoming.as_str() => {
                    out.ignored += 1;
                    let news = already_had
                        .as_deref()
                        .is_none_or(|had| incoming.as_str() > had);
                    if we_changed_it_since && news {
                        record_conflict(db, spec.name, &change.uuid, &change.hlc, &change.body)?;
                        out.conflicts += 1;
                    }
                }
                _ => {
                    // Theirs wins. Keep ours first if we would otherwise lose
                    // an edit they had never seen.
                    if we_changed_it_since
                        && let Some(existing) = entity::read(db, spec, &change.uuid)?
                        && let Some(hlc) = local.as_deref().and_then(|l| l.parse::<Hlc>().ok())
                    {
                        record_conflict(db, spec.name, &change.uuid, &hlc, &existing)?;
                        out.conflicts += 1;
                    }
                    match entity::write(db, spec, &change.uuid, &change.body)? {
                        Ok(()) => {
                            stamp(db, spec.name, &change.uuid, &incoming)?;
                            out.applied += 1;
                        }
                        Err(missing) => out.deferred.push(missing),
                    }
                }
            }
        }
    }

    for change in &bundle.changes {
        if entity::spec(&change.entity).is_none() && !out.unknown_kinds.contains(&change.entity) {
            out.unknown_kinds.push(change.entity.clone());
        }
    }

    record_exchange(
        db,
        bundle,
        acknowledged.as_deref(),
        already_had.as_deref(),
        now_millis,
    )?;

    Ok(out)
}

/// Bring this device's record of a peer up to date with a bundle from it: how
/// far we have seen of it, how far it has seen of us, and whether what it has
/// seen has trailed what we sent for long enough to send it again.
fn record_exchange(
    db: &Db,
    bundle: &Bundle,
    acknowledged: Option<&str>,
    already_had: Option<&str>,
    now_millis: u64,
) -> Result<()> {
    // Whether this bundle follows on from the last one we received from them.
    // One that starts beyond anything we have seen means one in between went
    // missing. Its changes are applied all the same, but our acknowledgement
    // stays where it is, so that the sender sees it trailing and sends the
    // hole again: a high-water mark moved past a hole hides it for good.
    let follows_on = match &bundle.since {
        None => true,
        Some(since) => already_had.is_some_and(|had| since.to_string().as_str() <= had),
    };
    let high = if follows_on {
        bundle.changes.iter().map(|c| c.hlc.to_string()).max()
    } else {
        None
    };

    // Their acknowledgement also advances what we have sent them, so the
    // next bundle does not hand a joiner its whole starting copy a second
    // time. Here only ever forward: an acknowledgement that trails is either a
    // bundle still in flight or one that was lost, and which of the two is
    // decided below, over days, not on the strength of one bundle.
    db.conn().execute(
        "INSERT INTO sync_peer (device, seen_through, sent_through, synced_at)
         VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         ON CONFLICT (device) DO UPDATE
             SET seen_through = MAX(COALESCE(seen_through, ''), COALESCE(excluded.seen_through, '')),
                 sent_through = CASE
                                    WHEN excluded.sent_through IS NULL THEN sent_through
                                    WHEN sent_through IS NULL
                                      OR excluded.sent_through > sent_through
                                    THEN excluded.sent_through
                                    ELSE sent_through
                                END,
                 synced_at    = excluded.synced_at",
        rusqlite::params![bundle.from, high, acknowledged],
    )?;

    // A release from before acknowledgements says nothing about what it has
    // seen, which is not the same as having seen nothing, so it is not judged
    // by it. Every release since writes `complete`, so a bundle with neither
    // field is one of those.
    if bundle.complete.is_none() && bundle.seen.is_empty() {
        return Ok(());
    }
    let sent = watermark(db, &bundle.from, "sent_through")?;
    // After the update above `sent` is never behind the acknowledgement, so
    // anything but equal means it trails.
    let trailing = match (sent.as_deref(), acknowledged) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(sent), Some(ack)) => ack < sent,
    };
    let now = i64::try_from(now_millis).unwrap_or(i64::MAX);

    if !trailing {
        db.conn().execute(
            "UPDATE sync_peer SET lagging_since = NULL, lagging_through = NULL
              WHERE device = ?1",
            [&bundle.from],
        )?;
        return Ok(());
    }

    let lag: (Option<i64>, Option<String>) = db.conn().query_row(
        "SELECT lagging_since, lagging_through FROM sync_peer WHERE device = ?1",
        [&bundle.from],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    match lag {
        // What it was waiting for has arrived, and something newer is in
        // flight behind it. The clock starts again, against what has been
        // sent as of now.
        (Some(_), Some(through)) if acknowledged.is_some_and(|ack| ack >= through.as_str()) => {
            start_lag(db, &bundle.from, now, sent.as_deref())?;
        }
        (Some(since), _) => {
            let waited = u64::try_from(now.saturating_sub(since)).unwrap_or(0);
            if waited >= RESEND_AFTER_MILLIS {
                // Lost, not late. Back to what they have acknowledged, so the
                // next export carries everything after it again; `mark_sent`
                // moves the mark forward once that bundle is handed over.
                db.conn().execute(
                    "UPDATE sync_peer
                        SET sent_through = ?2, lagging_since = NULL, lagging_through = NULL
                      WHERE device = ?1",
                    rusqlite::params![bundle.from, acknowledged],
                )?;
            }
        }
        (None, _) => start_lag(db, &bundle.from, now, sent.as_deref())?,
    }
    Ok(())
}

/// Note that a peer's acknowledgement was first seen trailing `through` at
/// `now`.
fn start_lag(db: &Db, peer: &str, now: i64, through: Option<&str>) -> Result<()> {
    db.conn().execute(
        "UPDATE sync_peer SET lagging_since = ?2, lagging_through = ?3 WHERE device = ?1",
        rusqlite::params![peer, now, through],
    )?;
    Ok(())
}

/// Overwrite the log entry the triggers just wrote with the timestamp the
/// change arrived carrying.
///
/// Without this an applied change looks like a local edit: it would be sent
/// straight back, and it would outrank the original it came from.
fn stamp(db: &Db, entity: &str, uuid: &str, hlc: &str) -> Result<()> {
    db.conn().execute(
        "INSERT INTO sync_change (entity, entity_uuid, hlc) VALUES (?1, ?2, ?3)
         ON CONFLICT (entity, entity_uuid) DO UPDATE SET hlc = excluded.hlc",
        rusqlite::params![entity, uuid, hlc],
    )?;
    Ok(())
}

fn record_conflict(
    db: &Db,
    entity: &str,
    uuid: &str,
    hlc: &Hlc,
    body: &serde_json::Value,
) -> Result<()> {
    db.conn().execute(
        "INSERT INTO sync_conflict (entity, entity_uuid, payload, hlc)
         VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![entity, uuid, body.to_string(), hlc.to_string()],
    )?;
    // A receipt that two people disagreed about goes back through the inbox
    // that already exists for "this needs a human". Reusing it rather than
    // inventing a second queue means there is one place to look.
    if entity == "txn" {
        db.conn()
            .execute("UPDATE txn SET needs_review = 1 WHERE uuid = ?1", [uuid])?;
    }
    Ok(())
}

fn watermark(db: &Db, peer: &str, column: &str) -> Result<Option<String>> {
    let sql = format!("SELECT {column} FROM sync_peer WHERE device = ?1");
    let mut stmt = db.conn().prepare(&sql)?;
    let mut rows = stmt.query([peer])?;
    Ok(match rows.next()? {
        Some(row) => row.get(0)?,
        None => None,
    })
}

/// Every device this database has exchanged anything with.
pub fn peers(db: &Db) -> Result<Vec<DeviceId>> {
    let mut stmt = db
        .conn()
        .prepare("SELECT device FROM sync_peer ORDER BY device")?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// The devices this one knows of but has never recorded a delivery to.
///
/// Usually empty. A device that has just joined has its inviter here until
/// its first bundle back — the introduction — has reached it; until then the
/// inviter does not know it exists, so that bundle is worth sending even
/// with nothing in it, and worth sending again if it was lost.
pub fn peers_never_sent_to(db: &Db) -> Result<Vec<DeviceId>> {
    let mut stmt = db
        .conn()
        .prepare("SELECT device FROM sync_peer WHERE sent_through IS NULL ORDER BY device")?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Why a device cannot join a sync group.
#[derive(Clone, PartialEq, Eq, Debug, thiserror::Error)]
pub enum JoinRefused {
    /// It holds work of its own that joining would destroy.
    #[error(
        "this device already has {transactions} expense(s) and {budgets} budget line(s) of its \
         own; joining replaces everything here with the other device's copy, so export or merge \
         this work first"
    )]
    HasWork { transactions: usize, budgets: usize },

    /// It has already joined, or has been synced with before.
    #[error("this device is already syncing with {peer}; import its updates rather than joining")]
    AlreadyPaired { peer: String },
}

/// Whether this database can safely be joined to somebody else's.
///
/// Joining is destructive by design, so the check is about *work*, not about
/// emptiness: a device that has only ever seeded itself has nothing worth
/// keeping — the chart of accounts it made is the same default list, differing
/// only in uuids nobody has typed. A device with a single receipt on it is a
/// different matter entirely.
pub fn can_join(db: &Db) -> Result<std::result::Result<(), JoinRefused>> {
    if let Some(peer) = peers(db)?.into_iter().next() {
        return Ok(Err(JoinRefused::AlreadyPaired { peer }));
    }
    let transactions = crate::repo::transactions::count(
        db,
        &crate::repo::transactions::TxnFilter {
            include_archived: true,
            ..Default::default()
        },
    )?;
    let budgets: i64 = db
        .conn()
        .query_row("SELECT count(*) FROM budget_line", [], |r| r.get(0))?;
    let budgets = usize::try_from(budgets).unwrap_or(0);
    if transactions > 0 || budgets > 0 {
        return Ok(Err(JoinRefused::HasWork {
            transactions,
            budgets,
        }));
    }
    Ok(Ok(()))
}

/// Adopt another device's data wholesale.
///
/// # Why joining is not merging
///
/// Two devices that have each been opened have each seeded the same default
/// chart of accounts — the same names, and entirely different uuids, because
/// each minted its own. Sync matches on uuid, so merging them produces two of
/// every category, two of every group, and two locations both claiming to be
/// home, which the schema refuses outright. The names being identical is
/// exactly what makes it look as though it should work.
///
/// So the joining device throws its own seed away and takes the other's. It is
/// the same decision a new phone makes when it restores a backup: there was
/// nothing on it worth keeping, and pretending otherwise creates a mess that
/// has to be untangled by hand forever.
///
/// Everything is one SQLite transaction. A join that failed halfway would
/// leave a device with neither its own chart of accounts nor the other's.
pub fn join(db: &Db, bundle: &Bundle, now_millis: u64) -> Result<Applied> {
    if let Err(refused) = can_join(db)? {
        return Err(CoreError::Invalid(refused.to_string()));
    }
    // A device's own file carries nothing it does not already have, and
    // [`import`] takes nothing from one — so joining from it would throw this
    // device's records away and put nothing in their place.
    let ours = device::id(db)?;
    if bundle.from == ours {
        return Err(CoreError::Invalid(
            "this file was written by this device, so it holds nothing to join; \
             use a file made on the device whose records you want"
                .to_string(),
        ));
    }
    // Before anything is thrown away. A join keeps only what the bundle
    // carries, and an ordinary exchange file carries only what changed since
    // the last exchange — so joining from one would trade this device's seed
    // for a handful of recent changes whose categories and places are not
    // even in it.
    if bundle.complete == Some(false) {
        return Err(CoreError::Invalid(format!(
            "this file only holds what {} changed since it last synced with another device, \
             not a whole copy, and joining keeps nothing but what the file holds; on that \
             device, make a file for a new device and join from that one instead",
            bundle.from
        )));
    }
    // Also before anything is thrown away: a joiner takes on the inviter's
    // clock along with its books.
    refuse_from_the_future(bundle, &ours, now_millis)?;

    // The three rows the schema will not let go of, and the group they live
    // in. `trg_category_system_no_delete` protects Uncategorized, Transfer and
    // Reimbursable because quick-add and every report depend on them
    // resolving; deleting them is refused outright, and importing the peer's
    // copies alongside ours would collide on `UNIQUE(system_key)` anyway.
    //
    // So those few rows adopt the peer's identity instead of being replaced:
    // same row, same protection, the uuid the rest of the bundle refers to.
    // This is not name-matching by the back door — `system_key` is a real
    // natural key, declared UNIQUE by the schema for exactly this reason.
    let mut adopt: Vec<(String, String)> = Vec::new();
    let mut adopt_group: Option<String> = None;
    for change in &bundle.changes {
        if change.entity != "category" {
            continue;
        }
        let Some(key) = change.body.get("system_key").and_then(|v| v.as_str()) else {
            continue;
        };
        adopt.push((key.to_string(), change.uuid.clone()));
        if adopt_group.is_none() {
            adopt_group = change
                .body
                .get("group_uuid")
                .and_then(|v| v.as_str())
                .map(str::to_string);
        }
    }

    db.with_tx(|tx| {
        for (key, uuid) in &adopt {
            tx.execute(
                "UPDATE category SET uuid = ?2 WHERE system_key = ?1",
                rusqlite::params![key, uuid],
            )?;
        }
        if let Some(group) = &adopt_group {
            tx.execute(
                "UPDATE category_group SET uuid = ?1
                  WHERE id = (SELECT group_id FROM category
                               WHERE system_key IS NOT NULL LIMIT 1)",
                [group],
            )?;
        }

        // Everything else goes, in reverse dependency order: a category cannot
        // be removed while a budget line still points at it.
        for spec in entity::ENTITIES.iter().rev() {
            let sql = match spec.table {
                "category" => "DELETE FROM category WHERE system_key IS NULL".to_string(),
                "category_group" => "DELETE FROM category_group
                                      WHERE id NOT IN (SELECT group_id FROM category)"
                    .to_string(),
                other => format!("DELETE FROM {other}"),
            };
            tx.execute(&sql, [])?;
        }

        // The change log goes too. Every entry in it describes a row that no
        // longer exists, and keeping them would have this device offering the
        // peer its own deleted seed back.
        tx.execute("DELETE FROM sync_change", [])?;

        // Inside the same transaction as the wipe, which is what makes the
        // promise above true. Applied after it commits, a file that failed
        // halfway through — a row the schema refuses, a disk that filled —
        // left the device with its own records gone and only part of the
        // other device's in their place, and nothing to undo it with.
        apply(db, bundle, &ours, now_millis)
    })
}
