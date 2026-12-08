//! What an import refuses: a bundle it cannot apply whole, and a bundle
//! dated in the future.
//!
//! Both are about leaving a device exactly as it was. A half-applied bundle
//! is indistinguishable afterwards from a whole one; a clock dragged into the
//! future never comes back, because a hybrid logical clock only moves forward.

mod common;

use common::{at, count, empty_db, raw, seeded_db};
use raven_core::Db;
use raven_core::sync::{Bundle, Hlc, bundle, device, entity, merge};

const HOUR: u64 = 60 * 60 * 1000;

fn over_the_wire(out: &Bundle) -> Bundle {
    bundle::parse(&bundle::render(out).expect("render")).expect("parse")
}

/// Everything about a device an import could touch, for "nothing changed".
fn footprint(db: &Db) -> (Hlc, i64, i64, i64, i64) {
    let c = raw(db);
    (
        device::clock(db).expect("clock"),
        count(c, "SELECT count(*) FROM category_group"),
        count(c, "SELECT count(*) FROM category"),
        count(c, "SELECT count(*) FROM sync_change"),
        count(c, "SELECT count(*) FROM sync_peer"),
    )
}

#[test]
fn a_bundle_with_one_bad_change_applies_none_of_them() {
    let laptop = seeded_db();
    let phone = empty_db();
    let phone_id = device::id(&phone).expect("id");
    let mut out = over_the_wire(&merge::export(&laptop, &phone_id, at(0)).expect("export"));

    // Spoil the change that is applied *last*: import goes kind by kind in
    // dependency order, so every other change in the bundle has been written
    // by the time this one is refused.
    let position = |c: &raven_core::sync::Change| {
        entity::ENTITIES
            .iter()
            .position(|s| s.name == c.entity)
            .expect("a known kind")
    };
    let last = (0..out.changes.len())
        .max_by_key(|&i| (position(&out.changes[i]), out.changes[i].hlc.clone()))
        .expect("the seed is in the bundle");
    assert!(
        out.changes
            .iter()
            .any(|c| position(c) < position(&out.changes[last])),
        "the bundle must have changes that would be applied first"
    );
    out.changes[last].body = serde_json::json!("not an object");

    let before = footprint(&phone);
    merge::import(&phone, &out, at(0)).expect_err("the bad change is refused");
    assert_eq!(
        footprint(&phone),
        before,
        "no change applied, no clock moved, no watermark written"
    );

    // And the same bundle, mended, applies cleanly afterwards: nothing was
    // left half-done to trip over.
    let good = over_the_wire(&merge::export(&laptop, &phone_id, at(1)).expect("export"));
    let applied = merge::import(&phone, &good, at(1)).expect("import");
    assert!(applied.applied > 0);
    assert!(applied.deferred.is_empty(), "{:?}", applied.deferred);
}

#[test]
fn a_bundle_from_the_end_of_time_is_refused_and_the_clock_keeps_counting() {
    // The reviewer's bundle: `at` is u64::MAX. Accepted, it clamped this
    // device's clock to (i64::MAX, u32::MAX), from which it could neither
    // move forward nor count.
    let laptop = seeded_db();
    let phone = empty_db();
    let phone_id = device::id(&phone).expect("id");
    let mut out = over_the_wire(&merge::export(&laptop, &phone_id, at(0)).expect("export"));
    out.at.millis = u64::MAX;
    out.at.counter = u32::MAX;

    let before = footprint(&phone);
    let error = merge::import(&phone, &out, at(0)).expect_err("refused");
    let message = error.to_string();
    assert!(
        message.contains("ahead of this device's clock"),
        "{message}"
    );
    assert!(message.contains("nothing in it was applied"), "{message}");
    assert_eq!(footprint(&phone), before, "the clock did not move");

    // It still moves on its own.
    let next = merge::export(&phone, "anyone", at(5)).expect("export").at;
    assert!(next > before.0);
    assert!(next.millis <= at(5), "{next:?}");
}

#[test]
fn a_change_dated_in_the_future_refuses_the_whole_bundle() {
    // A change's own time goes into the change log, where it would outrank
    // every honest edit made anywhere until that date.
    let laptop = seeded_db();
    let phone = empty_db();
    let phone_id = device::id(&phone).expect("id");
    let mut out = over_the_wire(&merge::export(&laptop, &phone_id, at(0)).expect("export"));
    let last = out.changes.len() - 1;
    out.changes[last].hlc.millis = at(0) + 25 * HOUR;

    let before = footprint(&phone);
    merge::import(&phone, &out, at(0)).expect_err("refused");
    assert_eq!(footprint(&phone), before);
}

#[test]
fn nothing_past_what_the_clock_can_store_is_taken_even_by_a_clock_near_the_end() {
    // A reading past i64::MAX cannot be stored, only clamped, however far
    // ahead the caller's own clock claims to be.
    let laptop = seeded_db();
    let phone = empty_db();
    let phone_id = device::id(&phone).expect("id");
    let mut out = over_the_wire(&merge::export(&laptop, &phone_id, at(0)).expect("export"));
    out.at.millis = i64::MAX.unsigned_abs() + 1;

    let before = footprint(&phone);
    merge::import(&phone, &out, u64::MAX - 1).expect_err("refused");
    assert_eq!(footprint(&phone), before);
}

#[test]
fn a_bundle_less_than_a_day_ahead_is_taken() {
    // Honest clocks disagree, by seconds usually and by hours when one was
    // set by hand. Those still sync; their clock is folded in as before.
    let laptop = seeded_db();
    let phone = empty_db();
    let phone_id = device::id(&phone).expect("id");
    let mut out = over_the_wire(&merge::export(&laptop, &phone_id, at(0)).expect("export"));
    out.at.millis = at(0) + 23 * HOUR;

    let applied = merge::import(&phone, &out, at(0)).expect("taken");
    assert!(applied.applied > 0);
    assert!(device::clock(&phone).expect("clock").millis >= at(0) + 23 * HOUR);

    // And a day and an hour is not.
    let mut ahead = over_the_wire(&merge::export(&laptop, &phone_id, at(1)).expect("export"));
    ahead.at.millis = at(1) + 25 * HOUR;
    let error = merge::import(&phone, &ahead, at(1)).expect_err("refused");
    assert!(error.to_string().contains("25 hours"), "{error}");
}

#[test]
fn joining_from_a_bundle_in_the_future_keeps_the_device_as_it_was() {
    // Joining throws this device's seed away; a refusal must come before
    // that, not after it.
    let laptop = seeded_db();
    let browser = seeded_db();
    let mut file = over_the_wire(&merge::export_everything(&laptop, at(0)).expect("export"));
    file.at.millis = u64::MAX;

    let before = footprint(&browser);
    let error = merge::join(&browser, &file, at(0)).expect_err("refused");
    assert!(error.to_string().contains("ahead"), "{error}");
    assert_eq!(footprint(&browser), before);
}
