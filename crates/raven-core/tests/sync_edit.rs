//! An expense edited on one device is edited on the others: its amount, its
//! date, and the categories it is split between.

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
fn an_edit_on_one_device_reaches_the_other() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (desk, phone) = a_pair(dir.path());

    let mut groceries = txn(
        day("2026-12-02"),
        amounts(2_400, 0),
        vec![split(cat(&desk, "Groceries"), 2_400, 0)],
    );
    let id = save(&desk, &groceries);
    sync(&desk, &phone, at(1_000));

    // On the desk: it was $30.00, on the 3rd, and $10.00 of it was gas.
    groceries.id = Some(id);
    groceries.txn_date = day("2026-12-03");
    groceries.amounts = amounts(3_000, 0);
    groceries.splits = vec![
        split(cat(&desk, "Groceries"), 2_000, 0),
        split(cat(&desk, "Gas"), 1_000, 0),
    ];
    transactions::save(&desk, &groceries).expect("edit on the desk");
    let applied = sync(&desk, &phone, at(2_000));
    assert_eq!(applied.conflicts, 0);

    let on_phone = transactions::list(&phone, &TxnFilter::default()).expect("list");
    assert_eq!(on_phone.len(), 1, "edited, not added");
    let edited = &on_phone[0];
    assert_eq!(edited.txn_date, day("2026-12-03"));
    assert_eq!(edited.total.cents(), 3_000);
    let mut split_names: Vec<(&str, i64)> = edited
        .splits
        .iter()
        .map(|s| (s.category_name.as_str(), s.amount.cents()))
        .collect();
    split_names.sort();
    assert_eq!(split_names, vec![("Gas", 1_000), ("Groceries", 2_000)]);
}
