//! Devices syncing through a relay over weeks: the push and pull loop of
//! `app/lib/src/sync/relay_sync.dart`, and the join that precedes it, run
//! against an in-memory mailbox that can lose a bundle on demand.
//!
//! The scenarios came from a review that found them failing: a change passed
//! on through a third device never reaching it, an empty introduction never
//! acknowledged (so a week later the joiner re-sent its whole history and
//! the resend was recorded as a disagreement), and a device that never edits
//! never acknowledging anything, so a bundle lost on the way to it was never
//! sent again. Each now asserts what should happen.

mod common;

use std::collections::BTreeSet;

use common::{at, cat, location, raw, seeded_db, spend_on};
use raven_core::Db;
use raven_core::repo::locations;
use raven_core::sync::merge;
use raven_core::sync::{Bundle, bundle, device};

const DAY: u64 = 24 * 60 * 60 * 1000;

fn wire(b: &Bundle) -> Bundle {
    bundle::parse(&bundle::render(b).expect("render")).expect("parse")
}

fn id(db: &Db) -> String {
    device::id(db).expect("id")
}

/// A mailbox per device, and a record of everything posted.
#[derive(Default)]
struct Relay {
    queue: Vec<(String, Bundle)>,
    /// Every bundle posted, as `(from, to, bundle)`, lost or not.
    posted: Vec<(String, String, Bundle)>,
    /// The next bundle posted for this device is accepted and then lost.
    lose_next_for: Option<String>,
}

impl Relay {
    fn posts_from(&self, from: &Db) -> usize {
        let from = id(from);
        self.posted.iter().filter(|(f, _, _)| *f == from).count()
    }

    /// How many bundles from `from` to `to` carried the location `place`.
    fn times_carried(&self, from: &Db, to: &Db, place: &str) -> usize {
        let (from, to) = (id(from), id(to));
        self.posted
            .iter()
            .filter(|(f, t, b)| *f == from && *t == to && carries(b, place))
            .count()
    }
}

/// `_push`: for each peer, whatever is worth sending — changes, an owed
/// introduction or an owed acknowledgement — posted, then marked delivered.
fn push(dev: &Db, relay: &mut Relay, now: u64) {
    for peer in merge::peers(dev).expect("peers") {
        let Some(out) = merge::export_if_due(dev, &peer, now).expect("export") else {
            continue;
        };
        relay.posted.push((id(dev), peer.clone(), wire(&out)));
        if relay.lose_next_for.as_deref() == Some(peer.as_str()) {
            relay.lose_next_for = None;
        } else {
            relay.queue.push((peer.clone(), wire(&out)));
        }
        merge::mark_sent(dev, &peer, &out).expect("mark sent");
    }
}

/// `_pull`: everything waiting, oldest first, applied.
fn pull(dev: &Db, relay: &mut Relay, now: u64) -> merge::Applied {
    let me = id(dev);
    let (mine, rest): (Vec<_>, Vec<_>) = relay.queue.drain(..).partition(|(to, _)| *to == me);
    relay.queue = rest;
    let mut total = merge::Applied::default();
    for (_, b) in mine {
        let a = merge::import(dev, &b, now).expect("import");
        total.applied += a.applied;
        total.ignored += a.ignored;
        total.conflicts += a.conflicts;
        assert!(a.deferred.is_empty(), "{:?}", a.deferred);
    }
    total
}

fn sync(dev: &Db, relay: &mut Relay, now: u64) -> merge::Applied {
    push(dev, relay, now);
    pull(dev, relay, now)
}

/// The inviter with the books, and a joiner that joined from its invite and
/// pushed its introduction, as `RelaySync.join` does.
fn joined(relay: &mut Relay, t: u64) -> (Db, Db) {
    let inviter = seeded_db();
    let joiner = seeded_db();
    let invite = wire(&merge::export_everything(&inviter, t).expect("invite"));
    merge::join(&joiner, &invite, t + 1).expect("join");
    push(&joiner, relay, t + 2);
    (inviter, joiner)
}

/// Another device joining `inviter`'s group.
fn join_another(inviter: &Db, relay: &mut Relay, t: u64) -> Db {
    let joiner = seeded_db();
    let invite = wire(&merge::export_everything(inviter, t).expect("invite"));
    merge::join(&joiner, &invite, t + 1).expect("join");
    push(&joiner, relay, t + 2);
    joiner
}

fn carries(b: &Bundle, place: &str) -> bool {
    b.changes.iter().any(|c| {
        c.entity == "location"
            && c.body.get("name").and_then(serde_json::Value::as_str) == Some(place)
    })
}

fn has(db: &Db, place: &str) -> bool {
    locations::find_by_name(db, place).expect("find").is_some()
}

fn count(db: &Db, sql: &str) -> i64 {
    raw(db).query_row(sql, [], |r| r.get(0)).expect("count")
}

fn conflicts(db: &Db) -> i64 {
    count(db, "SELECT count(*) FROM sync_conflict")
}

fn flagged(db: &Db) -> i64 {
    count(db, "SELECT count(*) FROM txn WHERE needs_review = 1")
}

fn seen_through(db: &Db, peer: &Db) -> Option<String> {
    raw(db)
        .query_row(
            "SELECT seen_through FROM sync_peer WHERE device = ?1",
            [id(peer)],
            |r| r.get(0),
        )
        .expect("the peer is known")
}

/// Everything a device holds, as the sync layer sees it: what it would hand
/// a device joining it.
fn contents(db: &Db) -> BTreeSet<(String, String, String, String)> {
    merge::export_everything(db, at(0))
        .expect("export")
        .changes
        .into_iter()
        .map(|c| (c.entity, c.uuid, c.hlc.to_string(), c.body.to_string()))
        .collect()
}

/// Two devices hold exactly the same things, at the same versions.
#[track_caller]
fn assert_same(one: &Db, other: &Db) {
    let (a, b) = (contents(one), contents(other));
    let only_one: Vec<_> = a.difference(&b).collect();
    let only_other: Vec<_> = b.difference(&a).collect();
    assert!(
        only_one.is_empty() && only_other.is_empty(),
        "only on the first: {only_one:#?}\nonly on the second: {only_other:#?}"
    );
}

#[test]
fn an_empty_introduction_is_acknowledged_and_nothing_is_sent_twice() {
    let mut relay = Relay::default();
    let t = at(0);
    let (i, j) = joined(&mut relay, t);
    assert!(merge::peers_never_sent_to(&j).expect("owed").is_empty());
    pull(&i, &mut relay, t + 3);
    assert!(
        seen_through(&i, &j).is_some(),
        "the introduction is acknowledged, though it carried nothing"
    );

    location(&j, "J-day1", 1);
    sync(&j, &mut relay, t + DAY);
    sync(&i, &mut relay, t + DAY + 1);
    assert!(has(&i, "J-day1"));

    // Four weeks of edits on both sides. Each of J's bundles carries the one
    // change made that day — never its history again.
    for d in 2..30u64 {
        let now = t + d * DAY;
        location(&j, &format!("J-day{d}"), 1);
        let before = relay.posted.len();
        push(&j, &mut relay, now);
        let sent: Vec<usize> = relay.posted[before..]
            .iter()
            .map(|(_, _, b)| b.changes.len())
            .collect();
        assert_eq!(sent, vec![1], "day {d}");
        pull(&j, &mut relay, now);
        location(&i, &format!("I-day{d}"), 1);
        sync(&i, &mut relay, now + 1);
        pull(&j, &mut relay, now + 2);
    }
    for d in 2..30u64 {
        assert!(has(&i, &format!("J-day{d}")));
        assert!(has(&j, &format!("I-day{d}")));
    }
    assert_eq!((conflicts(&i), conflicts(&j)), (0, 0));
    assert_same(&i, &j);
}

#[test]
fn a_joiner_that_never_edits_only_ever_acknowledges() {
    let mut relay = Relay::default();
    let t = at(0);
    let (i, j) = joined(&mut relay, t);
    pull(&i, &mut relay, t + 3);
    for d in 1..60u64 {
        let now = t + d * DAY;
        location(&i, &format!("I-day{d}"), 1);
        sync(&i, &mut relay, now);
        sync(&j, &mut relay, now + 1);
    }
    // The introduction, then at most one acknowledgement a day — each empty.
    let from_j: Vec<&Bundle> = relay
        .posted
        .iter()
        .filter(|(f, _, _)| *f == id(&j))
        .map(|(_, _, b)| b)
        .collect();
    assert!(from_j.len() <= 60, "{} bundles", from_j.len());
    assert!(from_j.iter().all(|b| b.changes.is_empty()));
    // And I never resent anything: one change a day, each sent once.
    let from_i: usize = relay
        .posted
        .iter()
        .filter(|(f, _, _)| *f == id(&i))
        .map(|(_, _, b)| b.changes.len())
        .sum();
    assert_eq!(from_i, 59);
    assert_same(&i, &j);
}

#[test]
fn a_bundle_the_relay_lost_arrives_within_the_resend_window_either_way() {
    for lose_from_inviter in [true, false] {
        let mut relay = Relay::default();
        let t = at(0);
        let (i, j) = joined(&mut relay, t);
        pull(&i, &mut relay, t + 3);

        let (from, to) = if lose_from_inviter {
            (&i, &j)
        } else {
            (&j, &i)
        };
        location(from, "Lost", 1);
        relay.lose_next_for = Some(id(to));
        push(from, &mut relay, t + DAY);

        let mut arrived = None;
        for d in 2..40u64 {
            let now = t + d * DAY;
            location(&j, &format!("J-day{d}"), 1);
            sync(&j, &mut relay, now);
            location(&i, &format!("I-day{d}"), 1);
            sync(&i, &mut relay, now + 1);
            pull(&j, &mut relay, now + 2);
            if arrived.is_none() && has(to, "Lost") {
                arrived = Some(d);
            }
        }
        let arrived = arrived.expect("the lost change arrives");
        assert!((8..=11).contains(&arrived), "day {arrived}");
        assert_eq!((conflicts(&i), conflicts(&j)), (0, 0));
        assert_same(&i, &j);
    }
}

#[test]
fn after_idle_weeks_the_next_bundle_carries_only_what_is_new() {
    let mut relay = Relay::default();
    let t = at(0);
    let (i, j) = joined(&mut relay, t);
    pull(&i, &mut relay, t + 3);
    location(&j, "J1", 1);
    sync(&j, &mut relay, t + DAY);
    sync(&i, &mut relay, t + DAY);
    for d in 2..23u64 {
        sync(&i, &mut relay, t + d * DAY);
        sync(&j, &mut relay, t + d * DAY);
    }
    location(&i, "I-back", 1);
    sync(&i, &mut relay, t + 23 * DAY);
    sync(&j, &mut relay, t + 23 * DAY + 1);
    location(&j, "J-back", 1);
    let before = relay.posted.len();
    sync(&j, &mut relay, t + 24 * DAY);
    let carried: usize = relay.posted[before..]
        .iter()
        .map(|(_, _, b)| b.changes.len())
        .sum();
    assert_eq!(carried, 1);
    sync(&i, &mut relay, t + 24 * DAY + 1);
    assert!(has(&i, "J-back") && has(&j, "I-back") && has(&i, "J1"));
    assert_same(&i, &j);
}

/// B is the hub: A and C each joined from B, so neither knows the other. A's
/// edit made offline arrives at B after B has sent C something newer, and B
/// must still pass it on.
#[test]
fn three_devices_a_change_older_than_the_hubs_watermark_is_passed_on_once() {
    let mut relay = Relay::default();
    let t = at(0);
    let (b, a) = joined(&mut relay, t);
    pull(&b, &mut relay, t + 3);
    let c = join_another(&b, &mut relay, t + 4);
    pull(&b, &mut relay, t + 7);
    assert_eq!(merge::peers(&a).expect("peers"), vec![id(&b)]);
    assert_eq!(merge::peers(&c).expect("peers"), vec![id(&b)]);

    // A edits on a plane.
    location(&a, "A-offline", 1);
    let groceries = cat(&a, "Groceries");
    spend_on(&a, "2026-10-01", groceries, 1_234);
    std::thread::sleep(std::time::Duration::from_millis(5));
    // B edits later and syncs to C.
    location(&b, "B-later", 1);
    sync(&b, &mut relay, t + 10);
    sync(&c, &mut relay, t + 11);
    assert!(has(&c, "B-later"));
    // A lands.
    sync(&a, &mut relay, t + 20);
    sync(&b, &mut relay, t + 21);
    assert!(has(&b, "A-offline"));

    for d in 1..30u64 {
        let now = t + d * DAY;
        for (n, dev) in [("A", &a), ("B", &b), ("C", &c)] {
            location(dev, &format!("{n}-{d}"), 1);
            sync(dev, &mut relay, now);
        }
        for dev in [&a, &b, &c] {
            sync(dev, &mut relay, now + 1);
        }
    }
    for dev in [&a, &b, &c, &a, &b, &c] {
        sync(dev, &mut relay, t + 30 * DAY);
    }

    assert!(has(&c, "A-offline"));
    assert_eq!(
        relay.times_carried(&b, &c, "A-offline"),
        1,
        "passed on once"
    );
    assert_eq!(relay.times_carried(&b, &a, "A-offline"), 0, "never back");
    assert_eq!(relay.times_carried(&c, &b, "A-offline"), 0, "never echoed");
    for dev in [&a, &b, &c] {
        assert_eq!(conflicts(dev), 0);
        assert_eq!(flagged(dev), 0);
    }
    assert_same(&a, &b);
    assert_same(&b, &c);
}

/// The bundle that carried a change passed on is lost; C goes on sending, and
/// a week later B sends the gap again — the change passed on with it, though
/// its author's timestamp is older than anything C has acknowledged.
#[test]
fn a_change_passed_on_in_a_bundle_that_was_lost_is_resent() {
    let mut relay = Relay::default();
    let t = at(0);
    let (b, a) = joined(&mut relay, t);
    pull(&b, &mut relay, t + 3);
    let c = join_another(&b, &mut relay, t + 4);
    pull(&b, &mut relay, t + 7);

    location(&a, "A-offline", 1);
    std::thread::sleep(std::time::Duration::from_millis(5));
    location(&b, "B-later", 1);
    sync(&b, &mut relay, t + 10);
    sync(&c, &mut relay, t + 11);
    sync(&a, &mut relay, t + 20);
    pull(&b, &mut relay, t + 21);
    relay.lose_next_for = Some(id(&c));
    push(&b, &mut relay, t + 22);
    assert_eq!(relay.times_carried(&b, &c, "A-offline"), 1);

    let mut arrived = None;
    for d in 1..20u64 {
        let now = t + d * DAY;
        location(&c, &format!("C-{d}"), 1);
        for dev in [&a, &b, &c, &b] {
            sync(dev, &mut relay, now);
        }
        if arrived.is_none() && has(&c, "A-offline") {
            arrived = Some(d);
        }
    }
    for dev in [&a, &b, &c, &a, &b, &c] {
        sync(dev, &mut relay, t + 20 * DAY);
    }
    let arrived = arrived.expect("resent");
    assert!((7..=9).contains(&arrived), "day {arrived}");
    assert_eq!(conflicts(&c), 0);
    assert_same(&a, &c);
}

/// Something applied while a bundle is on its way to the relay is after that
/// bundle, and goes in the next one.
#[test]
fn a_change_applied_between_export_and_delivery_waits_for_the_next_bundle() {
    let mut relay = Relay::default();
    let t = at(0);
    let (b, a) = joined(&mut relay, t);
    pull(&b, &mut relay, t + 3);
    let c = join_another(&b, &mut relay, t + 4);
    pull(&b, &mut relay, t + 7);

    location(&a, "A-offline", 1);
    std::thread::sleep(std::time::Duration::from_millis(5));
    location(&b, "B-later", 1);
    let out = merge::export(&b, &id(&c), t + 10).expect("export");
    // A's edit lands at B while that bundle is in flight.
    sync(&a, &mut relay, t + 11);
    pull(&b, &mut relay, t + 12);
    assert!(!carries(&out, "A-offline"));
    merge::mark_sent(&b, &id(&c), &out).expect("mark");
    merge::import(&c, &wire(&out), t + 13).expect("import");

    let next = merge::export(&b, &id(&c), t + 14).expect("export");
    assert!(carries(&next, "A-offline"));
    assert!(!carries(&next, "B-later"));
}

/// A in direct contact with C as well as through B. A's version reaches C
/// directly, C edits it, and then B passes A's version on: C already had it,
/// so that is not a disagreement.
#[test]
fn a_version_passed_on_after_it_arrived_directly_is_not_a_disagreement() {
    let mut relay = Relay::default();
    let t = at(0);
    let (b, a) = joined(&mut relay, t);
    pull(&b, &mut relay, t + 3);
    let c = join_another(&b, &mut relay, t + 4);
    pull(&b, &mut relay, t + 7);
    // A and C exchange files directly as well.
    let a_to_c = merge::export(&a, &id(&c), t + 8).expect("export");
    merge::mark_sent(&a, &id(&c), &a_to_c).expect("mark");
    merge::import(&c, &wire(&a_to_c), t + 9).expect("import");

    location(&a, "Shared", 1);
    let direct = merge::export(&a, &id(&c), t + 10).expect("export");
    merge::mark_sent(&a, &id(&c), &direct).expect("mark");
    merge::import(&c, &wire(&direct), t + 11).expect("import");
    raw(&c)
        .execute(
            "UPDATE location SET tax_rate_ppm = 7 WHERE name = 'Shared'",
            [],
        )
        .expect("edit");

    sync(&a, &mut relay, t + 12);
    pull(&b, &mut relay, t + 13);
    push(&b, &mut relay, t + 14);
    let got = pull(&c, &mut relay, t + 15);
    assert!(got.ignored > 0, "B passed A's version on");
    assert_eq!(got.conflicts, 0);
    assert_eq!(conflicts(&c), 0);
}

/// The review's case: while the inviter's acknowledgement of an empty
/// introduction was stuck, the joiner re-sent its history a week later and
/// it met an unsent edit as a disagreement. Neither happens now.
#[test]
fn an_edit_to_something_received_is_not_met_by_a_resend_of_it() {
    let mut relay = Relay::default();
    let t = at(0);
    let (i, j) = joined(&mut relay, t);
    pull(&i, &mut relay, t + 3);
    location(&j, "Shared", 1);
    sync(&j, &mut relay, t + DAY);
    sync(&i, &mut relay, t + DAY + 1);
    assert!(has(&i, "Shared"));
    for d in 2..20u64 {
        let now = t + d * DAY;
        location(&j, &format!("J{d}"), 1);
        let before = relay.posted.len();
        push(&j, &mut relay, now);
        let sent: usize = relay.posted[before..]
            .iter()
            .map(|(_, _, b)| b.changes.len())
            .sum();
        assert_eq!(sent, 1, "day {d}: nothing resent");
        if d == 9 {
            // I edits what J wrote, and pulls before pushing it.
            raw(&i)
                .execute(
                    "UPDATE location SET tax_rate_ppm = 2 WHERE name = 'Shared'",
                    [],
                )
                .expect("edit");
        }
        let got = pull(&i, &mut relay, now + 1);
        assert_eq!(got.conflicts, 0, "day {d}");
        pull(&j, &mut relay, now);
        location(&i, &format!("I{d}"), 1);
        sync(&i, &mut relay, now + 1);
        pull(&j, &mut relay, now + 2);
    }
    assert_eq!((conflicts(&i), conflicts(&j)), (0, 0));
    assert_same(&i, &j);
}

/// A device that never edits is sent a bundle the relay loses. Its daily
/// acknowledgements show the sender the hole, and the change arrives once
/// the week is up.
#[test]
fn a_bundle_lost_on_the_way_to_a_device_that_never_edits_is_resent() {
    let mut relay = Relay::default();
    let t = at(0);
    let (i, j) = joined(&mut relay, t);
    pull(&i, &mut relay, t + 3);
    location(&i, "Lost", 1);
    relay.lose_next_for = Some(id(&j));
    push(&i, &mut relay, t + DAY);
    let mut arrived = None;
    for d in 2..30u64 {
        let now = t + d * DAY;
        location(&i, &format!("I{d}"), 1);
        sync(&i, &mut relay, now);
        sync(&j, &mut relay, now + 1);
        if arrived.is_none() && has(&j, "Lost") {
            arrived = Some(d);
        }
    }
    // Day 2 J is sent the next bundle, which shows the hole; day 3 it
    // acknowledges (it pushes before it pulls); day 4 I sees the
    // acknowledgement trailing; a week of that, and I's next push resends.
    // Opened once a day, that is day 12; the app, which syncs every few
    // minutes while open, is there the same day the week is up.
    let arrived = arrived.expect("the lost change arrives");
    assert!((8..=12).contains(&arrived), "day {arrived}");
    // Never more than one acknowledgement a day.
    assert!(relay.posts_from(&j) <= 30);
    assert_same(&i, &j);
}

#[test]
fn an_acknowledgement_is_owed_only_for_changes_and_at_most_daily() {
    let mut relay = Relay::default();
    let t = at(0);
    let (i, j) = joined(&mut relay, t);
    pull(&i, &mut relay, t + 3);
    let iid = id(&i);
    // J's introduction was just delivered, and nothing has arrived since.
    assert!(!merge::acknowledgement_due(&j, &iid, t + 3 * DAY).expect("due"));

    location(&i, "Something", 1);
    push(&i, &mut relay, t + DAY);
    pull(&j, &mut relay, t + DAY);
    // Owed, but J sent its introduction under a day ago.
    assert!(!merge::acknowledgement_due(&j, &iid, t + DAY).expect("due"));
    assert!(merge::acknowledgement_due(&j, &iid, t + 2 * DAY).expect("due"));
    push(&j, &mut relay, t + 2 * DAY);
    assert!(!merge::acknowledgement_due(&j, &iid, t + 9 * DAY).expect("due"));

    // An acknowledgement owes nothing back, so two quiet devices do not
    // answer each other's answers.
    pull(&i, &mut relay, t + 2 * DAY);
    assert!(!merge::acknowledgement_due(&i, &id(&j), t + 9 * DAY).expect("due"));
    assert!(
        merge::export_if_due(&i, &id(&j), t + 9 * DAY)
            .expect("export")
            .is_none()
    );
}

#[test]
fn a_forgotten_device_is_sent_nothing_and_can_come_back() {
    let mut relay = Relay::default();
    let t = at(0);
    let (i, j) = joined(&mut relay, t);
    pull(&i, &mut relay, t + 3);
    location(&j, "From J", 1);
    sync(&j, &mut relay, t + DAY);
    sync(&i, &mut relay, t + DAY + 1);

    let summaries = merge::peer_summaries(&i).expect("summaries");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].device, id(&j));
    assert_eq!(summaries[0].last_received_millis, Some(t + DAY + 1));
    // I has sent J one bundle: no changes, only the list of the expenses it
    // holds, which J had not been told (see `sync::ledger`).
    assert!(summaries[0].last_sent_millis.is_some());
    let from_j = merge::peer_summaries(&j).expect("summaries");
    assert_eq!(from_j[0].device, id(&i));
    let sent = from_j[0]
        .last_sent_millis
        .expect("J has sent I two bundles");
    assert!(sent >= t + DAY, "{sent}");

    assert!(merge::forget(&i, &id(&j)).expect("forget"));
    assert!(!merge::forget(&i, &id(&j)).expect("forget again"));
    assert!(merge::peers(&i).expect("peers").is_empty());
    location(&i, "After", 1);
    let before = relay.posted.len();
    push(&i, &mut relay, t + 2 * DAY);
    assert_eq!(relay.posted.len(), before, "nothing for a forgotten device");
    // What it sent stays.
    assert!(has(&i, "From J"));

    // J still has the phrase and sends again: it is a peer once more, and is
    // sent what it has not acknowledged.
    location(&j, "J again", 1);
    sync(&j, &mut relay, t + 3 * DAY);
    sync(&i, &mut relay, t + 3 * DAY + 1);
    sync(&i, &mut relay, t + 3 * DAY + 2);
    sync(&j, &mut relay, t + 3 * DAY + 3);
    assert_eq!(merge::peers(&i).expect("peers"), vec![id(&j)]);
    assert!(has(&i, "J again"));
    assert!(has(&j, "After"));
    assert_eq!((conflicts(&i), conflicts(&j)), (0, 0));
    assert_same(&i, &j);
}
