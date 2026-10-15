//! The sealed-file workflow a frontend drives, and the part of it a relay
//! needs: knowing when there is nothing worth sending.

mod common;

use common::{at, seeded_db};
use raven_core::repo::categories;
use raven_core::service::sync as sync_service;

const PHRASE: &str = "correct horse battery staple";

/// A laptop with the books and a phone that has joined from it, introduced to
/// each other the way the relay's join does it: the phone's first bundle back
/// is sent whether or not it carries anything.
fn paired() -> (raven_core::Db, raven_core::Db, String, String) {
    let laptop = seeded_db();
    let phone = seeded_db();
    let invite = sync_service::export_for_new_device(&laptop, PHRASE, at(1_000)).expect("invite");
    sync_service::join_file(&phone, &invite, PHRASE, at(1_100)).expect("join");

    let laptop_id = sync_service::this_device(&laptop).expect("id");
    let phone_id = sync_service::this_device(&phone).expect("id");
    let hello = sync_service::export_file(&phone, &laptop_id, PHRASE, at(1_200)).expect("export");
    sync_service::import_file(&laptop, &hello, PHRASE, at(1_200)).expect("import");
    sync_service::mark_delivered(&phone, &laptop_id, PHRASE, &hello).expect("mark");
    (laptop, phone, laptop_id, phone_id)
}

#[test]
fn a_device_with_nothing_new_has_nothing_to_send() {
    let (_laptop, phone, laptop_id, _) = paired();
    let bytes = sync_service::export_file_if_changed(&phone, &laptop_id, PHRASE, at(2_000))
        .expect("export");
    assert!(
        bytes.is_none(),
        "a timer-driven push must not post an empty bundle every few minutes"
    );
}

#[test]
fn the_joiners_first_bundle_is_empty_and_is_sent_all_the_same() {
    // Everything the joiner holds came from the inviter, so its first bundle
    // carries nothing — and it is still the only way the inviter learns the
    // joiner exists. So a timer-driven export writes it anyway, until it has
    // been delivered.
    let laptop = seeded_db();
    let phone = seeded_db();
    let invite = sync_service::export_for_new_device(&laptop, PHRASE, at(1_000)).expect("invite");
    sync_service::join_file(&phone, &invite, PHRASE, at(1_100)).expect("join");
    let laptop_id = sync_service::this_device(&laptop).expect("id");
    assert!(
        sync_service::known_peers(&laptop)
            .expect("peers")
            .is_empty()
    );

    let hello = sync_service::export_file_if_changed(&phone, &laptop_id, PHRASE, at(1_200))
        .expect("export")
        .expect("the introduction is owed");
    assert!(opened(&hello).changes.is_empty());
    sync_service::import_file(&laptop, &hello, PHRASE, at(1_300)).expect("import");
    assert_eq!(
        sync_service::known_peers(&laptop).expect("peers"),
        vec![sync_service::this_device(&phone).expect("id")]
    );

    sync_service::mark_delivered(&phone, &laptop_id, PHRASE, &hello).expect("mark");
    assert!(
        sync_service::export_file_if_changed(&phone, &laptop_id, PHRASE, at(1_400))
            .expect("export")
            .is_none(),
        "introduced once, and that is enough"
    );
}

#[test]
fn a_change_is_sent_once_and_then_there_is_nothing_again() {
    let (laptop, phone, laptop_id, _) = paired();
    categories::create_group(&phone, "Pantry").expect("create");

    let bytes = sync_service::export_file_if_changed(&phone, &laptop_id, PHRASE, at(2_000))
        .expect("export")
        .expect("a new group is something to send");
    let applied = sync_service::import_file(&laptop, &bytes, PHRASE, at(2_100)).expect("import");
    assert!(applied.applied > 0);

    // Not yet marked, so it is still owed: an export that was never delivered
    // must not count as sent.
    assert!(
        sync_service::export_file_if_changed(&phone, &laptop_id, PHRASE, at(2_200))
            .expect("export")
            .is_some()
    );

    sync_service::mark_delivered(&phone, &laptop_id, PHRASE, &bytes).expect("mark");
    assert!(
        sync_service::export_file_if_changed(&phone, &laptop_id, PHRASE, at(2_300))
            .expect("export")
            .is_none()
    );
}

#[test]
fn what_arrived_from_a_peer_is_not_news_to_send_back_to_it() {
    // The laptop applies the phone's change. Sending it back would be an echo,
    // and on a five-minute timer an endless one.
    let (laptop, phone, _, phone_id) = paired();
    let laptop_id = sync_service::this_device(&laptop).expect("id");
    categories::create_group(&phone, "Pantry").expect("create");
    let bytes = sync_service::export_file_if_changed(&phone, &laptop_id, PHRASE, at(2_000))
        .expect("export")
        .expect("something to send");
    sync_service::import_file(&laptop, &bytes, PHRASE, at(2_100)).expect("import");

    // What goes back is an acknowledgement and nothing else: the laptop has
    // never sent the phone anything, so it owes one now.
    let ack = sync_service::export_file_if_changed(&laptop, &phone_id, PHRASE, at(2_200))
        .expect("export")
        .expect("an acknowledgement is owed");
    assert!(opened(&ack).changes.is_empty(), "no echo");
    sync_service::mark_delivered(&laptop, &phone_id, PHRASE, &ack).expect("mark");
    assert!(
        sync_service::export_file_if_changed(&laptop, &phone_id, PHRASE, at(2_300))
            .expect("export")
            .is_none()
    );
}

fn opened(bytes: &[u8]) -> raven_core::sync::Bundle {
    let plain = raven_core::sync::crypto::open(bytes, PHRASE).expect("open");
    raven_core::sync::bundle::parse(&plain).expect("parse")
}

#[test]
fn an_empty_phrase_is_refused_even_when_there_is_something_to_seal() {
    let (_laptop, phone, laptop_id, _) = paired();
    categories::create_group(&phone, "Pantry").expect("create");
    assert!(sync_service::export_file_if_changed(&phone, &laptop_id, "", at(2_000)).is_err());
}

#[test]
fn a_joiner_owes_its_introduction_until_one_has_been_delivered() {
    // A relay push skips peers with nothing new, except one this device has
    // never delivered anything to: that bundle is the introduction. It is
    // usually empty, so delivering it has to be recordable anyway, or the
    // joiner would re-send it on every push until it first changed something.
    let laptop = seeded_db();
    let phone = seeded_db();
    let invite = sync_service::export_for_new_device(&laptop, PHRASE, at(1_000)).expect("invite");
    sync_service::join_file(&phone, &invite, PHRASE, at(1_100)).expect("join");
    let laptop_id = sync_service::this_device(&laptop).expect("id");

    assert_eq!(
        sync_service::peers_never_sent_to(&phone).expect("owed"),
        vec![laptop_id.clone()]
    );

    // Built and not yet delivered: still owed.
    let hello = sync_service::export_file(&phone, &laptop_id, PHRASE, at(1_200)).expect("export");
    assert_eq!(
        sync_service::peers_never_sent_to(&phone).expect("owed"),
        vec![laptop_id.clone()]
    );

    sync_service::import_file(&laptop, &hello, PHRASE, at(1_300)).expect("import");
    sync_service::mark_delivered(&phone, &laptop_id, PHRASE, &hello).expect("mark");
    assert!(
        sync_service::peers_never_sent_to(&phone)
            .expect("owed")
            .is_empty()
    );
    // And the empty introduction moved nothing it should not have: a change
    // made afterwards is still news.
    categories::create_group(&phone, "Pantry").expect("create");
    assert!(
        sync_service::export_file_if_changed(&phone, &laptop_id, PHRASE, at(2_000))
            .expect("export")
            .is_some()
    );
    // The inviter learned of the joiner from the introduction, and records
    // what the joiner acknowledged having, so it owes nothing either.
    assert!(
        sync_service::peers_never_sent_to(&laptop)
            .expect("owed")
            .is_empty()
    );
}
