//! Resending what a relay lost.
//!
//! "Sent" means handed over, and a relay or a folder can still lose what it
//! was handed. These tests lose bundles on purpose — exported and marked as
//! sent, then never imported — and check that the peer's own bundles, which
//! say how far it has got, bring the lost changes back after a week of it
//! going on sending, and not before.

mod common;

use common::{at, empty_db, location, raw, seeded_db};
use raven_core::Db;
use raven_core::repo::locations;
use raven_core::sync::merge::{self, RESEND_AFTER_MILLIS};
use raven_core::sync::{Bundle, bundle, device};

const DAY: u64 = 24 * 60 * 60 * 1000;

fn over_the_wire(out: &Bundle) -> Bundle {
    bundle::parse(&bundle::render(out).expect("render")).expect("parse")
}

fn id(db: &Db) -> String {
    device::id(db).expect("id")
}

/// Export for `to` and mark it as sent — what a push does once the relay has
/// answered `201`. Whether it is ever imported is up to the test.
fn hand_over(from: &Db, to: &Db, now: u64) -> Bundle {
    let out = merge::export(from, &id(to), now).expect("export");
    merge::mark_sent(from, &id(to), &out).expect("mark sent");
    over_the_wire(&out)
}

fn receive(into: &Db, bundle: &Bundle, now: u64) -> merge::Applied {
    merge::import(into, bundle, now).expect("import")
}

/// One bundle, handed over and received.
fn exchange(from: &Db, into: &Db, now: u64) -> merge::Applied {
    let out = hand_over(from, into, now);
    receive(into, &out, now)
}

/// A laptop with the books and a phone that has everything it has, each
/// knowing how far the other has got.
fn paired() -> (Db, Db) {
    let laptop = seeded_db();
    let phone = empty_db();
    exchange(&laptop, &phone, at(0));
    exchange(&phone, &laptop, at(1));
    (laptop, phone)
}

fn carries(bundle: &Bundle, place: &str) -> bool {
    bundle.changes.iter().any(|c| {
        c.entity == "location"
            && c.body.get("name").and_then(serde_json::Value::as_str) == Some(place)
    })
}

fn has_place(db: &Db, place: &str) -> bool {
    locations::find_by_name(db, place).expect("find").is_some()
}

/// What the laptop would send the phone now, without sending it.
fn pending(laptop: &Db, phone: &Db, now: u64) -> Bundle {
    merge::export(laptop, &id(phone), now).expect("export")
}

fn lag_record(db: &Db, peer: &Db) -> (Option<i64>, Option<String>) {
    raw(db)
        .query_row(
            "SELECT lagging_since, lagging_through FROM sync_peer WHERE device = ?1",
            [id(peer)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("the peer is known")
}

#[test]
fn a_bundle_the_relay_lost_is_sent_again_after_a_week_of_the_peer_sending() {
    let (laptop, phone) = paired();
    let t = at(10);

    location(&laptop, "Gas Stop", 61_000);
    let lost = hand_over(&laptop, &phone, t);
    assert!(carries(&lost, "Gas Stop"));
    // ...and the relay loses it.

    // The phone goes on syncing, unaware. Each of its bundles says how far it
    // has got with the laptop, which is not as far as the laptop sent.
    exchange(&phone, &laptop, t + 1);
    assert!(
        pending(&laptop, &phone, t + 2).is_empty(),
        "a lag noticed today is a bundle on its way, not a lost one"
    );
    exchange(&phone, &laptop, t + 3 * DAY);
    assert!(
        pending(&laptop, &phone, t + 3 * DAY).is_empty(),
        "three days is not a week"
    );

    exchange(&phone, &laptop, t + 1 + RESEND_AFTER_MILLIS);
    let resent = hand_over(&laptop, &phone, t + 2 + RESEND_AFTER_MILLIS);
    assert!(
        carries(&resent, "Gas Stop"),
        "after a week the gap goes again"
    );

    let applied = receive(&phone, &resent, t + 3 + RESEND_AFTER_MILLIS);
    assert!(applied.applied > 0);
    assert_eq!(applied.conflicts, 0);
    assert!(has_place(&phone, "Gas Stop"), "and this time it arrives");

    // Caught up: the laptop forgets the lag and sends nothing more.
    exchange(&phone, &laptop, t + 4 + RESEND_AFTER_MILLIS);
    assert_eq!(lag_record(&laptop, &phone), (None, None));
    assert!(pending(&laptop, &phone, t + 5 + RESEND_AFTER_MILLIS).is_empty());
}

#[test]
fn a_bundle_lost_before_one_that_arrived_is_not_hidden_by_it() {
    // A high-water mark alone would miss this: the second bundle's changes
    // carry the phone's mark past the first, which never arrived.
    let (laptop, phone) = paired();
    let t = at(10);

    location(&laptop, "Gas Stop", 61_000);
    let lost = hand_over(&laptop, &phone, t);
    assert!(carries(&lost, "Gas Stop"));

    location(&laptop, "Corner Shop", 77_500);
    let arrived = hand_over(&laptop, &phone, t + 1);
    assert!(!carries(&arrived, "Gas Stop"), "already marked as sent");
    receive(&phone, &arrived, t + 2);
    assert!(has_place(&phone, "Corner Shop"));
    assert!(!has_place(&phone, "Gas Stop"));

    exchange(&phone, &laptop, t + 3);
    exchange(&phone, &laptop, t + 3 + RESEND_AFTER_MILLIS);
    let resent = hand_over(&laptop, &phone, t + 4 + RESEND_AFTER_MILLIS);
    assert!(carries(&resent, "Gas Stop"));
    assert!(
        carries(&resent, "Corner Shop"),
        "the whole gap, from the hole"
    );

    // What the phone already had is ignored, not applied twice and not
    // mistaken for a disagreement.
    let applied = receive(&phone, &resent, t + 5 + RESEND_AFTER_MILLIS);
    assert!(has_place(&phone, "Gas Stop"));
    assert!(applied.ignored > 0, "{applied:?}");
    assert_eq!(applied.conflicts, 0, "{applied:?}");
    assert_eq!(
        raven_core::service::sync::open_conflicts(&phone).expect("count"),
        0
    );

    exchange(&phone, &laptop, t + 6 + RESEND_AFTER_MILLIS);
    assert_eq!(lag_record(&laptop, &phone), (None, None));
}

#[test]
fn a_bundle_merely_in_flight_is_never_resent() {
    // The phone pushes before it pulls, every time — so the laptop always
    // sees it a bundle behind. That is a lag that keeps ending, and each new
    // one is timed from when it began, not from the first.
    let (laptop, phone) = paired();
    let t = at(10);

    location(&laptop, "Gas Stop", 61_000);
    let first = hand_over(&laptop, &phone, t);
    exchange(&phone, &laptop, t + 1);
    assert_ne!(lag_record(&laptop, &phone).0, None, "the lag is noticed");

    // The phone gets the first; meanwhile a second is on its way.
    receive(&phone, &first, t + DAY);
    location(&laptop, "Corner Shop", 77_500);
    let second = hand_over(&laptop, &phone, t + 6 * DAY);
    exchange(&phone, &laptop, t + 6 * DAY + 1);

    // Eight days after the first lag was noticed, two after the second.
    exchange(&phone, &laptop, t + 8 * DAY);
    assert!(
        pending(&laptop, &phone, t + 8 * DAY).is_empty(),
        "nothing was lost, so nothing goes again"
    );

    receive(&phone, &second, t + 8 * DAY + 1);
    exchange(&phone, &laptop, t + 8 * DAY + 2);
    assert_eq!(lag_record(&laptop, &phone), (None, None));
    assert!(has_place(&phone, "Corner Shop"));
}

#[test]
fn a_peer_that_says_nothing_about_what_it_has_seen_is_not_judged_by_it() {
    // An older release writes neither `seen` nor `complete`. Silence is not
    // an acknowledgement of nothing, and a week of it must not resend the
    // whole history.
    let (laptop, phone) = paired();
    let t = at(10);
    location(&laptop, "Gas Stop", 61_000);
    hand_over(&laptop, &phone, t);

    for day in [0, RESEND_AFTER_MILLIS, 2 * RESEND_AFTER_MILLIS] {
        let mut old = merge::export(&phone, &id(&laptop), t + day + 1).expect("export");
        old.seen.clear();
        old.complete = None;
        old.since = None;
        receive(&laptop, &over_the_wire(&old), t + day + 1);
    }
    assert!(pending(&laptop, &phone, t + 3 * RESEND_AFTER_MILLIS).is_empty());
    assert_eq!(lag_record(&laptop, &phone), (None, None));
}
