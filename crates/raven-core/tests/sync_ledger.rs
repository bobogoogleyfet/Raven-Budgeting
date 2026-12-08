//! Two devices that say "Synced" hold the same expenses — or one of them says
//! which it holds that the other does not.
//!
//! An older release deleted an expense outright. Nothing was left to send, so
//! the other devices kept it, and their totals differed with nothing to say
//! why. These are the cases that comparison has to get right: catching that,
//! and never mistaking an expense still on its way for a missing one.

mod common;

use std::path::Path;

use common::{amounts, at, cat, day, raw, save, split, txn};
use raven_core::db::seed_defaults;
use raven_core::repo::transactions::{self, TxnFilter};
use raven_core::sync::{Bundle, bundle, device, ledger, merge};
use raven_core::{Db, TxnId};

fn over_the_wire(out: &Bundle) -> Bundle {
    bundle::parse(&bundle::render(out).expect("render")).expect("parse")
}

fn sync(from: &Db, into: &Db, now: u64) -> merge::Applied {
    let peer = device::id(into).expect("peer names itself");
    let out = merge::export(from, &peer, now).expect("export");
    let applied = merge::import(into, &over_the_wire(&out), now).expect("import");
    merge::mark_sent(from, &peer, &out).expect("mark sent");
    applied
}

fn listed(db: &Db) -> usize {
    transactions::list(db, &TxnFilter::default())
        .expect("list")
        .len()
}

fn missing_elsewhere(db: &Db) -> Vec<TxnId> {
    ledger::mismatches(db)
        .expect("mismatches")
        .into_iter()
        .map(|m| m.txn_id)
        .collect()
}

/// A desk and a phone already syncing, from one shared file.
fn a_pair(dir: &Path) -> (Db, Db) {
    let desk_path = dir.join("desk.db");
    let phone_path = dir.join("phone.db");
    {
        let db = Db::open(&desk_path).expect("open");
        seed_defaults(&db).expect("seed");
        db.backup(&phone_path).expect("copy onto the phone");
    }
    let desk = Db::open(&desk_path).expect("desk");
    let phone = Db::open(&phone_path).expect("phone");
    raw(&phone)
        .execute("UPDATE sync_clock SET device = 'phone-ca3c818f'", [])
        .expect("rename the restored copy");
    (desk, phone)
}

fn groceries(db: &Db, date: &str, cents: i64) -> TxnId {
    save(
        db,
        &txn(
            day(date),
            amounts(cents, 0),
            vec![split(cat(db, "Groceries"), cents, 0)],
        ),
    )
}

/// What an older release did to delete an expense: take the row away.
fn erase(db: &Db, id: TxnId) {
    raw(db)
        .execute_batch(&format!(
            "DELETE FROM txn_split WHERE txn_id = {0}; DELETE FROM txn WHERE id = {0};",
            id.get()
        ))
        .expect("erase");
}

#[test]
fn an_expense_erased_on_one_device_is_caught_on_the_other() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (desk, phone) = a_pair(dir.path());

    let kept = groceries(&desk, "2026-09-03", 1_000);
    let erased = groceries(&desk, "2026-09-04", 4_000);
    sync(&desk, &phone, at(1_000));
    assert_eq!(listed(&phone), 2);
    let erased_on_phone = transactions::list(&phone, &TxnFilter::default())
        .expect("list")
        .into_iter()
        .find(|t| t.total.cents() == 4_000)
        .expect("on the phone")
        .id;

    erase(&desk, erased);
    sync(&desk, &phone, at(2_000));

    assert_eq!(missing_elsewhere(&phone), vec![erased_on_phone]);
    // The one the desk still has is not in question.
    let _ = kept;
    assert!(missing_elsewhere(&desk).is_empty());
}

#[test]
fn an_expense_still_on_its_way_is_not_missing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (desk, phone) = a_pair(dir.path());
    sync(&desk, &phone, at(1_000));

    // Entered on the phone and not sent yet: the desk's list cannot have it.
    groceries(&phone, "2026-12-05", 2_500);
    sync(&desk, &phone, at(2_000));
    assert!(
        missing_elsewhere(&phone).is_empty(),
        "on its way, not missing"
    );

    // Sent, and acknowledged by the desk's next bundle: now both hold it.
    sync(&phone, &desk, at(3_000));
    sync(&desk, &phone, at(4_000));
    assert!(missing_elsewhere(&phone).is_empty());
    assert!(missing_elsewhere(&desk).is_empty());
    assert_eq!(listed(&desk), 1);
}

#[test]
fn keeping_one_sends_it_back() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (desk, phone) = a_pair(dir.path());
    let erased = groceries(&desk, "2026-09-04", 4_000);
    sync(&desk, &phone, at(1_000));
    erase(&desk, erased);
    sync(&desk, &phone, at(2_000));
    let on_phone = missing_elsewhere(&phone);
    assert_eq!(on_phone.len(), 1);

    ledger::keep(&phone, on_phone[0]).expect("keep");
    assert!(missing_elsewhere(&phone).is_empty(), "decided");
    sync(&phone, &desk, at(3_000));

    assert_eq!(listed(&desk), 1, "back on the desk");
    sync(&desk, &phone, at(4_000));
    assert!(missing_elsewhere(&phone).is_empty());
}

#[test]
fn deleting_one_deletes_it_everywhere() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (desk, phone) = a_pair(dir.path());
    let erased = groceries(&desk, "2026-09-04", 4_000);
    sync(&desk, &phone, at(1_000));
    erase(&desk, erased);
    sync(&desk, &phone, at(2_000));
    let on_phone = missing_elsewhere(&phone);

    ledger::discard(&phone, on_phone[0]).expect("discard");
    assert!(missing_elsewhere(&phone).is_empty());
    assert_eq!(listed(&phone), 0);
    sync(&phone, &desk, at(3_000));
    assert_eq!(listed(&desk), 0, "nothing comes back on the desk");
}

#[test]
fn a_bundle_from_an_older_release_is_not_compared() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (desk, phone) = a_pair(dir.path());
    let erased = groceries(&desk, "2026-09-04", 4_000);
    sync(&desk, &phone, at(1_000));
    erase(&desk, erased);

    let peer = device::id(&phone).expect("id");
    let mut out = merge::export(&desk, &peer, at(2_000)).expect("export");
    out.ledger = None;
    merge::import(&phone, &over_the_wire(&out), at(2_000)).expect("import");

    assert!(missing_elsewhere(&phone).is_empty());
}

#[test]
fn a_changed_list_is_worth_a_bundle_and_an_unchanged_one_is_not() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (desk, phone) = a_pair(dir.path());
    let peer = device::id(&phone).expect("id");
    sync(&desk, &phone, at(1_000));
    // An acknowledgement owed the other way aside, the desk has nothing new.
    assert!(
        merge::export_if_due(&desk, &peer, at(2_000))
            .expect("due")
            .is_none()
    );

    // Erased: no change to send, but the list is different.
    let id = groceries(&desk, "2026-09-04", 4_000);
    sync(&desk, &phone, at(3_000));
    erase(&desk, id);
    let due = merge::export_if_due(&desk, &peer, at(4_000)).expect("due");
    let bundle = due.expect("the new list is worth sending");
    assert!(bundle.changes.is_empty());
    merge::mark_sent(&desk, &peer, &bundle).expect("mark");
    assert!(
        merge::export_if_due(&desk, &peer, at(5_000))
            .expect("due")
            .is_none()
    );
}
