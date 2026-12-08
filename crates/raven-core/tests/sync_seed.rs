//! A default added by a release, created on every device that updates.
//!
//! Each device seeds it on its own, at its own moment, before it has heard
//! from the others. With a fresh uuid apiece those were two rows with the same
//! name, which the schema refuses — so the first bundle carrying one failed
//! whole, and so did every bundle after it, and sync stopped for good. A
//! default's uuid is now derived from what the seed calls it, so every device
//! makes the same row.

mod common;

use std::path::Path;

use common::{at, raw};
use raven_core::Db;
use raven_core::db::seed_defaults;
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

fn count(db: &Db, sql: &str) -> i64 {
    raw(db).query_row(sql, [], |r| r.get(0)).expect("count")
}

fn uuid_of(db: &Db, name: &str) -> String {
    raw(db)
        .query_row("SELECT uuid FROM category WHERE name = ?1", [name], |r| {
            r.get(0)
        })
        .expect("uuid")
}

/// A desk and a phone already syncing, both on a release from before Personal
/// Care: no such category, and seed version 5.
fn a_pair_from_before_personal_care(dir: &Path) -> (Db, Db) {
    let desk_path = dir.join("desk.db");
    let phone_path = dir.join("phone.db");
    {
        let db = Db::open(&desk_path).expect("open");
        seed_defaults(&db).expect("seed");
        raw(&db)
            .execute("DELETE FROM category WHERE name = 'Personal Care'", [])
            .expect("as before it existed");
        raw(&db)
            .execute(
                "UPDATE app_setting SET value = '5' WHERE key = 'seed_version'",
                [],
            )
            .expect("seed version 5");
        raw(&db)
            .execute("DELETE FROM sync_change", [])
            .expect("a shared history");
        db.backup(&phone_path).expect("copy onto the phone");
    }
    let desk = Db::open(&desk_path).expect("desk");
    let phone = Db::open(&phone_path).expect("phone");
    raw(&phone)
        .execute("UPDATE sync_clock SET device = 'phone-ca3c818f'", [])
        .expect("rename the restored copy");
    sync(&phone, &desk, at(1_000));
    sync(&desk, &phone, at(2_000));
    (desk, phone)
}

#[test]
fn two_devices_that_each_add_a_new_default_sync_it_as_one() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (desk, phone) = a_pair_from_before_personal_care(dir.path());

    // Both update before either hears from the other.
    seed_defaults(&desk).expect("desk updates");
    seed_defaults(&phone).expect("phone updates");
    assert_eq!(
        uuid_of(&desk, "Personal Care"),
        uuid_of(&phone, "Personal Care")
    );

    let there = sync(&desk, &phone, at(3_000));
    let back = sync(&phone, &desk, at(4_000));

    for db in [&desk, &phone] {
        assert_eq!(
            count(
                db,
                "SELECT count(*) FROM category WHERE name = 'Personal Care'"
            ),
            1
        );
        assert_eq!(count(db, "SELECT count(*) FROM sync_conflict"), 0);
    }
    assert_eq!((there.conflicts, back.conflicts), (0, 0));
}

#[test]
fn a_new_default_renamed_on_one_device_is_not_made_again_by_the_other() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (desk, phone) = a_pair_from_before_personal_care(dir.path());

    // The desk updates, and the user renames the new category straight away.
    seed_defaults(&desk).expect("desk updates");
    raw(&desk)
        .execute(
            "UPDATE category SET name = 'Haircuts' WHERE name = 'Personal Care'",
            [],
        )
        .expect("rename");
    sync(&desk, &phone, at(3_000));

    // The phone updates afterwards. It has the row under its new name, and
    // must neither collide with it nor put a second Personal Care beside it.
    seed_defaults(&phone).expect("phone updates");
    assert_eq!(
        count(
            &phone,
            "SELECT count(*) FROM category WHERE name = 'Personal Care'"
        ),
        0
    );
    assert_eq!(
        count(
            &phone,
            "SELECT count(*) FROM category WHERE name = 'Haircuts'"
        ),
        1
    );
}

#[test]
fn a_default_renamed_on_its_own_device_is_not_made_again_either() {
    let db = Db::open_in_memory().expect("open");
    seed_defaults(&db).expect("seed");
    raw(&db)
        .execute(
            "UPDATE category SET name = 'Haircuts' WHERE name = 'Personal Care'",
            [],
        )
        .expect("rename");
    seed_defaults(&db).expect("next launch");
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM category WHERE name = 'Personal Care'"
        ),
        0
    );
}

#[test]
fn a_real_disagreement_is_still_kept_for_review() {
    // Not every pair of versions that share a uuid is the same change made
    // twice: two different names for it is a disagreement, and the loser is
    // kept.
    let dir = tempfile::tempdir().expect("tempdir");
    let (desk, phone) = a_pair_from_before_personal_care(dir.path());
    seed_defaults(&desk).expect("desk updates");
    seed_defaults(&phone).expect("phone updates");
    raw(&desk)
        .execute(
            "UPDATE category SET name = 'Haircuts' WHERE name = 'Personal Care'",
            [],
        )
        .expect("desk renames");
    raw(&phone)
        .execute(
            "UPDATE category SET name = 'Grooming' WHERE name = 'Personal Care'",
            [],
        )
        .expect("phone renames");

    let there = sync(&desk, &phone, at(3_000));
    assert_eq!(there.conflicts, 1);
}
