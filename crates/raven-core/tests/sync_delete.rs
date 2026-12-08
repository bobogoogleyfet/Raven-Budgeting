//! A transaction deleted on one device is deleted on the others.
//!
//! Deleting used to remove the row, and sync sends rows: with nothing left to
//! send, the other devices never heard of it, and a transfer deleted on the
//! phone stayed in the browser's totals for good.

mod common;

use std::path::Path;

use common::{amounts, at, cat, day, raw, save, split, txn};
use raven_core::Db;
use raven_core::db::seed_defaults;
use raven_core::repo::transactions::{self, TxnFilter};
use raven_core::sync::{Bundle, bundle, device, merge};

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

#[test]
fn a_transfer_deleted_on_one_device_is_gone_from_the_other() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (desk, phone) = a_pair(dir.path());

    let transfer = save(
        &phone,
        &txn(
            day("2026-11-20"),
            amounts(50_000, 0),
            vec![split(cat(&phone, "Transfer"), 50_000, 0)],
        ),
    );
    sync(&phone, &desk, at(1_000));
    assert_eq!(listed(&desk), 1, "the desk has the transfer");

    transactions::delete(&phone, transfer).expect("delete on the phone");
    let applied = sync(&phone, &desk, at(2_000));

    assert_eq!(applied.applied, 1);
    assert_eq!(listed(&phone), 0);
    assert_eq!(listed(&desk), 0, "and gone from the desk too");
    assert_eq!(applied.conflicts, 0);
}

#[test]
fn a_delete_travels_the_other_way_as_well() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (desk, phone) = a_pair(dir.path());

    let receipt = save(
        &desk,
        &txn(
            day("2026-11-21"),
            amounts(1_200, 0),
            vec![split(cat(&desk, "Transfer"), 1_200, 0)],
        ),
    );
    sync(&desk, &phone, at(1_000));
    assert_eq!(listed(&phone), 1);

    transactions::delete(&desk, receipt).expect("delete on the desk");
    sync(&desk, &phone, at(2_000));

    assert_eq!(listed(&phone), 0);
}
