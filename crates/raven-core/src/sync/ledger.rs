//! Whether two devices hold the same expenses.
//!
//! # Why sync alone cannot tell
//!
//! Sync sends changes. A row erased without leaving a change behind — what an
//! older release did when an expense was deleted — is a change nobody can
//! send, so the device that still holds it keeps it, both say "Synced", and
//! their totals differ for good.
//!
//! So every bundle lists the expenses its sender holds ([`Bundle::ledger`]),
//! and the receiver compares that list with its own — but only when the
//! comparison is fair (see [`fair_to_compare`]): when nothing is still on its
//! way in either direction, so that a difference cannot be an expense one of
//! them simply has not heard of yet.
//!
//! # Each device reports its own side
//!
//! The receiver records only the expenses it holds that the sender's list
//! lacks. It has those, so it can show them, and the person can say what is
//! right: delete it here ([`discard`]), or keep it and send it again
//! ([`keep`]). What the sender holds and this device lacks is the sender's to
//! report, from the list this device sends it.

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, params};

use crate::db::Db;
use crate::error::Result;
use crate::ids::TxnId;
use crate::repo::transactions;

use super::bundle::Bundle;

/// The uuids of every expense held here and not deleted, in order.
pub fn live(db: &Db) -> Result<Vec<String>> {
    let mut stmt = db
        .conn()
        .prepare("SELECT uuid FROM txn WHERE archived_at IS NULL ORDER BY uuid")?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// A short stand-in for a list, to tell whether it changed since it was last
/// sent: its length and a 64-bit FNV-1a hash of it. Not a secret and not a
/// signature — a changed list that collided would only wait for the next
/// change to be sent.
#[must_use]
pub fn fingerprint(uuids: &[String]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for uuid in uuids {
        for byte in uuid.bytes().chain(std::iter::once(b'\n')) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{}:{hash:016x}", uuids.len())
}

/// Whether the list this device holds differs from the last one it handed
/// `peer`, so a bundle is worth sending to say so.
pub fn due(db: &Db, peer: &str) -> Result<bool> {
    let told: Option<Option<String>> = db
        .conn()
        .query_row(
            "SELECT ledger_told FROM sync_peer WHERE device = ?1",
            [peer],
            |r| r.get(0),
        )
        .optional()?;
    // No row: nothing was ever sent, which is due on its own account.
    let Some(told) = told else {
        return Ok(false);
    };
    Ok(told.as_deref() != Some(fingerprint(&live(db)?).as_str()))
}

/// Record the list a bundle carried as handed to `peer`.
pub fn mark_told(db: &Db, peer: &str, bundle: &Bundle) -> Result<()> {
    if let Some(list) = &bundle.ledger {
        db.conn().execute(
            "UPDATE sync_peer SET ledger_told = ?2 WHERE device = ?1",
            params![peer, fingerprint(list)],
        )?;
    }
    Ok(())
}

/// Whether, once `bundle` is applied, this device and its sender should hold
/// exactly the same expenses. Asked before it is applied.
///
/// Three things have to be true:
///
/// - The bundle carries a list. An older release sends none.
/// - It follows on from the last one received from the sender, so nothing
///   the sender wrote is still missing here once it is applied.
/// - The sender had applied everything this device wrote to an expense when
///   it wrote the bundle: its acknowledgement ([`Bundle::seen`]) reaches every
///   expense written here, apart from versions that came from the sender
///   itself, which it has by definition.
pub fn fair_to_compare(db: &Db, bundle: &Bundle, ours: &str) -> Result<bool> {
    if bundle.ledger.is_none() {
        return Ok(false);
    }
    let had: Option<String> = db
        .conn()
        .query_row(
            "SELECT seen_through FROM sync_peer WHERE device = ?1",
            [&bundle.from],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let follows_on = match &bundle.since {
        None => true,
        Some(since) => had.is_some_and(|had| since.to_string() <= had),
    };
    if !follows_on {
        return Ok(false);
    }
    // When each expense's current version was written here, on this device's
    // clock: its own timestamp for an edit made here, or when it was applied
    // for one received. The device a timestamp names follows the 26
    // characters of `{millis:016x}-{counter:08x}-`.
    let latest: Option<String> = db.conn().query_row(
        "SELECT MAX(MAX(hlc, COALESCE(written, '')))
           FROM sync_change
          WHERE entity = 'txn'
            AND NOT (via IS ?1 AND received IS hlc)
            AND substr(hlc, 27) <> ?1",
        [&bundle.from],
        |r| r.get(0),
    )?;
    // Nothing written here: nothing the sender could be missing.
    let Some(latest) = latest else {
        return Ok(true);
    };
    Ok(bundle
        .seen
        .get(ours)
        .is_some_and(|acknowledged| latest <= acknowledged.to_string()))
}

/// Compare what is held here with the list `bundle` carried, and record what
/// is here and not there. Call only when [`fair_to_compare`] said so, after
/// applying the bundle.
pub fn compare(db: &Db, bundle: &Bundle) -> Result<()> {
    let Some(theirs) = &bundle.ledger else {
        return Ok(());
    };
    let theirs: BTreeSet<&str> = theirs.iter().map(String::as_str).collect();
    let conn = db.conn();
    conn.execute("DELETE FROM sync_mismatch WHERE peer = ?1", [&bundle.from])?;
    for uuid in live(db)? {
        if !theirs.contains(uuid.as_str()) {
            conn.execute(
                "INSERT INTO sync_mismatch (peer, txn_uuid) VALUES (?1, ?2)",
                params![bundle.from, uuid],
            )?;
        }
    }
    Ok(())
}

/// An expense held here that another device does not have.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Mismatch {
    /// The device that lacks it.
    pub peer: String,
    pub txn_id: TxnId,
}

/// Every expense held here that a device this one syncs with lacks, oldest
/// first. One already deleted here, or on a device since forgotten, is not
/// listed: there is nothing left to decide.
pub fn mismatches(db: &Db) -> Result<Vec<Mismatch>> {
    let mut stmt = db.conn().prepare(
        "SELECT m.peer, t.id
           FROM sync_mismatch m
           JOIN txn t ON t.uuid = m.txn_uuid
          WHERE t.archived_at IS NULL
            AND m.peer IN (SELECT device FROM sync_peer)
          ORDER BY t.txn_date, t.id",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Mismatch {
                peer: r.get(0)?,
                txn_id: TxnId::new(r.get(1)?),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Keep an expense the other device lacks, and send it again.
///
/// Touching it makes it an edit made here, newer than anything the other
/// device holds for it, so the next bundle carries it and the other device
/// takes it — even one that erased it and still has the old version logged.
pub fn keep(db: &Db, id: TxnId) -> Result<()> {
    db.with_tx(|_| {
        let conn = db.conn();
        conn.execute(
            "UPDATE txn SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
              WHERE id = ?1",
            [id.get()],
        )?;
        forget(db, id)
    })
}

/// Delete an expense the other device lacks. The deletion syncs like any
/// other, so the other device hears of it, and holds nothing to show for it.
pub fn discard(db: &Db, id: TxnId) -> Result<()> {
    db.with_tx(|_| {
        transactions::delete(db, id)?;
        forget(db, id)
    })
}

fn forget(db: &Db, id: TxnId) -> Result<()> {
    db.conn().execute(
        "DELETE FROM sync_mismatch
          WHERE txn_uuid = (SELECT uuid FROM txn WHERE id = ?1)",
        [id.get()],
    )?;
    Ok(())
}
