//! Exchanging changes with another device, through a file.
//!
//! There is no server: each device writes what the other has not seen into one
//! sealed file, and how that file travels — a synced folder, a stick, a cable
//! — is deliberately nobody's business here. The core hands back bytes and
//! takes bytes (`service::sync`), because on Android and iOS the destination
//! comes from a system document picker and the app is handed a stream, so
//! file handling has to be the frontend's job or it is nobody's. This module
//! is that frontend's half of the boundary: it moves bytes across the bridge
//! and does no merging, no crypto and no policy of its own.
//!
//! # The relay, and why there is no HTTP here
//!
//! A relay (`docs/relay.md`) is one more way for those same bytes to travel.
//! This module gives the Dart side what it needs to use one — the mailbox and
//! token a phrase names, a bundle only when there is something in it, and
//! somewhere to keep the settings — and does none of the talking. Dart's own
//! HTTP and WebSocket clients work in a browser and on every native target;
//! a Rust client would need one answer per platform, and no answer at all in
//! the browser build, which has no sockets to give it.

#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
use std::time::{SystemTime, UNIX_EPOCH};

use raven_core::repo::settings;
use raven_core::service::sync as sync_service;
use raven_core::sync::relay;

use crate::api::db;
use crate::error::to_message;

/// Who a first bundle is addressed to, when there is nobody to address it to.
///
/// Exporting before either device has heard of the other is the ordinary way a
/// pairing starts, and a bundle still has to name the peer it was built for —
/// that name is what a watermark is kept against. Parenthesised so it cannot
/// collide with a real device name, which is always a uuid. The same constant,
/// for the same reason, as the one in `raven-cli`; nothing is ever
/// *recorded* under it, see [`mark_delivered`].
const UNPAIRED: &str = "(unpaired)";

/// Where this database has got to with the devices it syncs with.
pub struct SyncStatusDto {
    /// This database's own name within the sync group.
    ///
    /// It names the *replica*, not the hardware and not the person: peers
    /// track how far along it is by this name, so a database restored onto a
    /// new laptop carries on as the same device rather than becoming a third
    /// one.
    pub this_device: String,
    /// Every device this one has exchanged anything with. Empty until the
    /// first bundle has been imported from somewhere.
    pub peers: Vec<String>,
    /// Disagreements nobody has looked at yet.
    ///
    /// `u32` rather than `usize`: the bridge renders a `usize` as a Dart
    /// `BigInt`, which is a heavyweight number for a count and a nuisance at
    /// every call site.
    pub open_conflicts: u32,
}

/// What importing a bundle did.
///
/// The three counts are the headline; the two lists are the part that must not
/// be reduced to a count. `deferred` and `unknown_kinds` both mean *data did
/// not arrive*, and a bare number is indistinguishable from a clean import a
/// minute later — so they cross the bridge as sentences a person can act on
/// rather than as ids a screen would have to learn to phrase.
pub struct AppliedDto {
    /// Changes taken, because they were newer than anything here.
    pub applied: u32,
    /// Changes ignored, because this device already had the same or newer.
    pub ignored: u32,
    /// Changes where both devices had edited the same thing. The later edit
    /// won and the earlier one was kept rather than dropped — losing a
    /// conflict is not a judgement that the value was wrong.
    pub conflicts: u32,
    /// Changes that could not be applied because something they point at has
    /// not reached this device. One line each, naming what is missing.
    pub deferred: Vec<String>,
    /// Kinds written by a newer release than this one, named as they arrived.
    pub unknown_kinds: Vec<String>,
}

/// This device's name within the sync group, minting one if it has never had
/// one.
pub async fn this_device() -> Result<String, String> {
    let db = db::locked()?;
    sync_service::this_device(&db).map_err(to_message)
}

/// This device's name, its peers, and anything waiting for a human.
pub async fn sync_status() -> Result<SyncStatusDto, String> {
    let db = db::locked()?;
    let this_device = sync_service::this_device(&db).map_err(to_message)?;
    let peers = sync_service::known_peers(&db).map_err(to_message)?;
    let open_conflicts = sync_service::open_conflicts(&db).map_err(to_message)?;
    Ok(SyncStatusDto {
        this_device,
        peers,
        open_conflicts: u32::try_from(open_conflicts).unwrap_or(u32::MAX),
    })
}

/// Build the sealed file holding everything `peer` has not been sent.
///
/// The watermark is deliberately *not* advanced here: a file that was written
/// but never reached the other device must not count as delivered, or
/// everything in it would never be sent again. [`mark_delivered`] is the
/// separate step the caller takes once the bytes are somewhere the peer can
/// read them — which, from this side, is once the file is on disk.
///
/// A `None` peer means "the only one you sync with". With several the core
/// refuses and names them, because guessing would send one device's history to
/// another. With none this is the first bundle of a pairing, addressed to
/// [`UNPAIRED`] since a bundle has to name somebody.
pub async fn export_bundle(peer: Option<String>, phrase: String) -> Result<Vec<u8>, String> {
    let phrase = checked_phrase(phrase)?;
    let db = db::locked()?;
    let addressed_to = match resolve_peer(&db, peer)? {
        Some(peer) => peer,
        None => UNPAIRED.to_string(),
    };
    sync_service::export_file(&db, &addressed_to, &phrase, now_millis()).map_err(to_message)
}

/// [`export_bundle`], or `None` when it is not worth sending.
///
/// For a push that runs on a timer — the relay's, every few minutes and a
/// couple of seconds after each local change. Posting an empty bundle each
/// time would fill the peer's inbox with envelopes it has to fetch, decrypt
/// and delete to learn nothing. Nothing is marked as sent when this returns
/// `None`, so nothing is skipped.
///
/// A bundle with nothing in it is still written in the two cases where it is
/// the point, and is posted and marked like any other:
///
/// * to a peer this device has never delivered anything to — the first
///   bundle after joining is what introduces this device, and one that was
///   lost is written again ([`peers_never_sent_to`]);
/// * to a peer that has sent changes since this device last sent it
///   anything, a day or more ago — an acknowledgement, so that a device that
///   never edits still says what it has received, and a bundle lost on the
///   way to it is sent again (`docs/relay.md`, "Resending").
///
/// `None` too when this device has no peers: a timed push has nobody to send
/// to until a device has joined and introduced itself.
pub async fn export_bundle_if_changed(
    peer: Option<String>,
    phrase: String,
) -> Result<Option<Vec<u8>>, String> {
    let phrase = checked_phrase(phrase)?;
    let db = db::locked()?;
    let Some(peer) = resolve_peer(&db, peer)? else {
        return Ok(None);
    };
    sync_service::export_file_if_changed(&db, &peer, &phrase, now_millis()).map_err(to_message)
}

/// The peers this device has never delivered a bundle to.
///
/// A peer listed here is owed a bundle even when there is nothing in it: the
/// first bundle a device sends is what introduces it (`docs/relay.md`,
/// "Joining"), and one that was lost has to be sent again rather than waiting
/// for the next change made here. [`export_bundle_if_changed`] already
/// writes one for these; [`export_bundle`] always does. A peer leaves the
/// list once [`mark_delivered`] has recorded a bundle to it, an empty one
/// included.
pub async fn peers_never_sent_to() -> Result<Vec<String>, String> {
    let db = db::locked()?;
    sync_service::peers_never_sent_to(&db).map_err(to_message)
}

/// One device this one syncs with, as a list of devices shows it.
pub struct PeerSummaryDto {
    /// Its name within the sync group: the uuid it minted for itself.
    pub device: String,
    /// When a bundle from it was last applied here, in milliseconds since the
    /// epoch. `None` if never — or not since this release began recording it.
    pub last_received_millis: Option<i64>,
    /// When this device last handed it a bundle, in milliseconds since the
    /// epoch, on the clock that bundle was stamped with. `None` likewise.
    pub last_sent_millis: Option<i64>,
}

/// Every device this one syncs with, and when it last heard from and wrote to
/// each. For a "devices" list, where one that has gone quiet can be seen and
/// forgotten.
pub async fn peer_summaries() -> Result<Vec<PeerSummaryDto>, String> {
    let db = db::locked()?;
    let millis = |m: Option<u64>| m.map(|m| i64::try_from(m).unwrap_or(i64::MAX));
    Ok(sync_service::peer_summaries(&db)
        .map_err(to_message)?
        .into_iter()
        .map(|peer| PeerSummaryDto {
            device: peer.device,
            last_received_millis: millis(peer.last_received_millis),
            last_sent_millis: millis(peer.last_sent_millis),
        })
        .collect())
}

/// Stop syncing with a device — one that was lost, sold or reset — and forget
/// what was recorded about it. Nothing more is sent to it; what it already
/// contributed stays. A device that still holds the phrase can come back by
/// joining again, or simply by sending, which records it afresh.
///
/// `false` when no such device was known, which is not an error: forgetting
/// twice is forgetting once.
pub async fn forget_peer(device: String) -> Result<bool, String> {
    let db = db::locked()?;
    sync_service::forget_peer(&db, &device).map_err(to_message)
}

/// Where a sync group's bundles wait on a relay, and the right to read them.
///
/// Both come from the pairing phrase (`docs/relay.md`), worked out here so
/// that every device derives them identically; the Dart side only puts them
/// in URLs and headers. The token is a secret — anybody holding it with the
/// mailbox can read and delete everything waiting for the group — so it goes
/// in an `Authorization` header and nowhere else, never a log line.
pub struct RelayCredentialsDto {
    /// 32 lowercase hex characters: the path segment after `/v1/`.
    pub mailbox: String,
    /// 64 lowercase hex characters: `Authorization: Bearer {token}`, and the
    /// `bearer.{token}` subprotocol of a watch socket.
    pub token: String,
}

/// The relay mailbox and token a pairing phrase names.
///
/// Slow on purpose — it is the same Argon2id the bundle key uses — so the
/// app works it out once per phrase and keeps the answer, rather than once
/// per request. It touches no database, and needs none open.
///
/// Takes only a generated phrase in its canonical spelling — what
/// [`new_relay_phrase`] and [`normalise_relay_phrase`] return — and refuses
/// anything else, the user's own spelling of a valid phrase included. That
/// same string has to seal and open every bundle, and sealing takes a phrase
/// byte for byte; quietly accepting another spelling here would find the
/// mailbox and then fail to open what is in it.
pub async fn relay_credentials(phrase: String) -> Result<RelayCredentialsDto, String> {
    let credentials = relay::credentials(&phrase).map_err(to_message)?;
    Ok(RelayCredentialsDto {
        mailbox: credentials.mailbox,
        token: credentials.token,
    })
}

/// A fresh phrase for a relay: six words drawn at random from the EFF's
/// large wordlist, joined with hyphens, about 77 bits.
///
/// The only way a relay phrase should come into being. On a relay the phrase
/// alone opens the mailbox — there is no file to hand over as well — so one
/// a person made up is a mailbox somebody else can find. Shown once on the
/// device that invites, and typed (or scanned) on the one that joins.
pub async fn new_relay_phrase() -> String {
    relay::new_phrase()
}

/// Whether this could be a generated relay phrase, in any spelling a person
/// might retype it in: any case, spaces or hyphens between the words.
///
/// For live feedback in a text field. Before using what was typed for
/// anything, put it through [`normalise_relay_phrase`].
pub async fn is_relay_phrase(phrase: String) -> bool {
    relay::is_relay_phrase(&phrase)
}

/// The one spelling of a relay phrase someone retyped, or why it is not one.
///
/// Call it once, where the phrase is entered, and use the result for
/// everything after — the credentials, every bundle sealed or opened, and the
/// stored setting. A phrase in capitals must open what its lowercase original
/// sealed, and only the same string does.
pub async fn normalise_relay_phrase(phrase: String) -> Result<String, String> {
    relay::normalise_phrase(&phrase).map_err(to_message)
}

/// Build the sealed file a device with nothing of its own joins from: every
/// record here, addressed to nobody.
///
/// Not the same file as [`export_bundle`]'s once this device is paired. That
/// one carries only what its peer has not been sent, and a join keeps nothing
/// but what the file holds, so joining from it would leave the new device
/// with the last few changes and none of the ledger — the core refuses such a
/// file, and this is the one to make instead.
///
/// Never marked as delivered, and there is no one to mark it against: the
/// device that reads it has not been met. It introduces itself on its first
/// file back, which also acknowledges what this one carried.
pub async fn export_for_new_device(phrase: String) -> Result<Vec<u8>, String> {
    let phrase = checked_phrase(phrase)?;
    let db = db::locked()?;
    sync_service::export_for_new_device(&db, &phrase, now_millis()).map_err(to_message)
}

/// Record that a bundle reached its peer, so the next one carries only what
/// has changed since.
///
/// Called only once the bytes are safely written: writing the file *is* the
/// delivery from this side, because the transport is a folder or a stick whose
/// far end this app cannot see.
///
/// Does nothing when there is no peer to record it against. A watermark names
/// a device, and inventing a row for `(unpaired)` would make it the "only
/// peer" that every later export and status screen talked about, while the
/// real device's watermark stayed empty. The first bundle of a pairing is
/// simply sent again after the reply comes back, which costs one re-send and
/// no correctness.
pub async fn mark_delivered(
    peer: Option<String>,
    phrase: String,
    bytes: Vec<u8>,
) -> Result<(), String> {
    let phrase = checked_phrase(phrase)?;
    let db = db::locked()?;
    let Some(peer) = resolve_peer(&db, peer)? else {
        return Ok(());
    };
    sync_service::mark_delivered(&db, &peer, &phrase, &bytes).map_err(to_message)
}

/// Apply a sealed file written by another device.
pub async fn import_bundle(bytes: Vec<u8>, phrase: String) -> Result<AppliedDto, String> {
    let phrase = checked_phrase(phrase)?;
    let db = db::locked()?;
    let applied =
        sync_service::import_file(&db, &bytes, &phrase, now_millis()).map_err(to_message)?;
    Ok(rendered(applied))
}

/// Adopt another device's data wholesale, from a sealed file it wrote.
///
/// The first handshake of a pairing, and the only destructive one. Two devices
/// that have each been opened have each seeded the same chart of accounts
/// under uuids of their own; sync matches on uuid, so merging them yields two
/// of everything. Joining throws this device's copy away and takes the other's
/// instead, which is why [`can_join`] is asked first and why nothing in the
/// app reaches this without somebody pressing a button that says so.
pub async fn join_bundle(bytes: Vec<u8>, phrase: String) -> Result<AppliedDto, String> {
    let phrase = checked_phrase(phrase)?;
    let db = db::locked()?;
    let applied =
        sync_service::join_file(&db, &bytes, &phrase, now_millis()).map_err(to_message)?;
    Ok(rendered(applied))
}

/// Why this device cannot join somebody else's sync group — `None` when it can.
///
/// A refusal rather than a boolean: a device holding work of its own has to be
/// told what joining would cost it, and "false" is not something a screen can
/// phrase for a user. `None` reads as "nothing stands in the way", which is
/// the only case with nothing to say.
pub async fn can_join() -> Result<Option<String>, String> {
    let db = db::locked()?;
    Ok(sync_service::can_join(&db)
        .map_err(to_message)?
        .err()
        .map(|refused| refused.to_string()))
}

/// Whether this device syncs over the local network, and the phrase it uses.
pub struct LanSyncDto {
    /// Off until somebody turns it on. Discovery broadcasts this device's
    /// existence to every machine on the Wi-Fi, which is not something to
    /// start on a user's behalf.
    pub enabled: bool,
    /// Empty until a pairing phrase has been set. Kept so the exchange can
    /// happen without a human present — see [`set_lan_sync`].
    pub phrase: String,
}

/// What this device has been told about syncing over the local network.
pub async fn lan_sync() -> Result<LanSyncDto, String> {
    let db = db::locked()?;
    let enabled = settings::get(&db, LAN_ENABLED_KEY).map_err(to_message)?;
    let phrase = settings::get(&db, PHRASE_KEY).map_err(to_message)?;
    Ok(LanSyncDto {
        // Anything that is not exactly the stored "1" is off, including a row
        // some future version wrote in another shape. Off is the safe reading
        // of a value this release does not understand: it broadcasts nothing.
        enabled: enabled.as_deref() == Some("1"),
        phrase: phrase.unwrap_or_default(),
    })
}

/// Remember whether to sync over the local network, and with what phrase.
///
/// # Why the phrase is stored at all
///
/// Everywhere else in this app the phrase is typed and forgotten, because
/// everywhere else a human is present at the moment a file is written. An
/// automatic exchange has nobody to ask: a receipt entered on the phone has to
/// reach the laptop while the laptop's owner is asleep, and a phrase held only
/// in memory would mean re-typing it on both devices after every restart —
/// which is the same as the feature not existing.
///
/// It goes in `app_setting`, in the same database file as the ledger it
/// protects. That sounds worse than it is: the phrase seals bundles *in
/// transit*, and anybody who can read this table can already read every
/// receipt in the file next to it, so storing it here gives an attacker
/// nothing they did not already have. What it must never do is travel —
/// `app_setting` is not a synced entity, so it cannot.
///
/// Enabling with an empty phrase is refused rather than saved: the switch
/// would read as on while nothing could ever be sealed, and the failure would
/// only show up as silence.
pub async fn set_lan_sync(enabled: bool, phrase: String) -> Result<(), String> {
    if enabled {
        checked_phrase(phrase.clone())?;
    }
    let db = db::locked()?;
    settings::set(&db, LAN_ENABLED_KEY, if enabled { "1" } else { "0" }).map_err(to_message)?;
    settings::set(&db, PHRASE_KEY, &phrase).map_err(to_message)
}

/// Whether this device syncs through a relay, where, and with what phrase.
pub struct RelaySyncDto {
    /// Off until somebody turns it on: it sends this device's (sealed)
    /// changes to a server somebody chose, which is theirs to decide.
    pub enabled: bool,
    /// The relay's base URL, without a trailing slash. Empty until set.
    pub url: String,
    /// The pairing phrase — the *same* one [`lan_sync`] reports. See
    /// [`set_relay_sync`] for why there is only one.
    ///
    /// Whatever is stored, so it may be a phrase typed for the local network
    /// that the relay will refuse; [`is_relay_phrase`] says which. Empty
    /// until a phrase has been set.
    pub phrase: String,
}

/// What this device has been told about syncing through a relay.
pub async fn relay_sync() -> Result<RelaySyncDto, String> {
    let db = db::locked()?;
    let enabled = settings::get(&db, RELAY_ENABLED_KEY).map_err(to_message)?;
    let url = settings::get(&db, RELAY_URL_KEY).map_err(to_message)?;
    let phrase = settings::get(&db, PHRASE_KEY).map_err(to_message)?;
    Ok(RelaySyncDto {
        // Off unless exactly "1", as for the local network: off is the safe
        // reading of a value this release does not understand.
        enabled: enabled.as_deref() == Some("1"),
        url: url.unwrap_or_default(),
        phrase: phrase.unwrap_or_default(),
    })
}

/// Remember whether to sync through a relay, which one, and — when given —
/// the pairing phrase.
///
/// # One phrase per device, shared with the local network
///
/// A device belongs to one sync group, and every bundle it writes is sealed
/// with that group's phrase whichever way it travels: a bundle the laptop
/// receives over the Wi-Fi and one it pulls from the relay are opened with
/// the same key, and a peer reached both ways is one peer with one
/// watermark. Two stored phrases could only ever be equal or wrong. So the
/// phrase lives under one key, and setting it here changes it for
/// [`lan_sync`] too. It is stored for the reason [`set_lan_sync`] gives: an
/// automatic exchange has nobody present to type it.
///
/// A phrase given here must be a generated one ([`new_relay_phrase`]), in
/// any spelling [`normalise_relay_phrase`] accepts; it is stored in canonical
/// form. That makes the local network's phrase a generated one too, which
/// costs it nothing. `None` leaves the stored phrase alone, so a settings
/// screen that only flips the switch or edits the URL cannot wipe the phrase
/// the local network is using.
///
/// Enabling needs both a URL that is plainly a web address and a generated
/// phrase, given or already stored — a phrase typed for the local network
/// does not count. Either missing would leave the switch reading as on while
/// nothing could ever be sent, a failure that only shows as silence.
pub async fn set_relay_sync(
    enabled: bool,
    url: String,
    phrase: Option<String>,
) -> Result<(), String> {
    // Stored in its one spelling, so what is read back is exactly what the
    // credentials and every bundle key must be derived from.
    let phrase = phrase
        .map(|p| relay::normalise_phrase(&p).map_err(to_message))
        .transpose()?;
    let url = checked_relay_url(&url, enabled)?;
    let db = db::locked()?;
    if enabled && phrase.is_none() {
        // The stored phrase may be one typed for the local network, which is
        // fine there and refused here: on a relay the phrase alone opens the
        // mailbox. Saying so beats switching on something that cannot work.
        let stored = settings::get(&db, PHRASE_KEY).map_err(to_message)?;
        if !stored.is_some_and(|p| relay::normalise_phrase(&p).is_ok_and(|c| c == p)) {
            return Err(
                "turning on the relay needs a phrase this app generated (new_relay_phrase), \
                 and the one stored is not one: on a relay the phrase alone opens the \
                 mailbox, so it has to be one nobody could guess"
                    .to_string(),
            );
        }
    }
    // One transaction would be tidier, but each write is a single row and a
    // half-applied pair is still a valid setting: at worst the switch is off
    // with the new URL in place.
    if let Some(phrase) = &phrase {
        settings::set(&db, PHRASE_KEY, phrase).map_err(to_message)?;
    }
    settings::set(&db, RELAY_URL_KEY, &url).map_err(to_message)?;
    settings::set(&db, RELAY_ENABLED_KEY, if enabled { "1" } else { "0" }).map_err(to_message)
}

/// A relay URL as it is stored: trimmed, without a trailing slash, and
/// reachable under the transport rule (`docs/relay.md`, *Transport*).
///
/// The rule is the core's (`relay::checked_relay_url`), so the app and the
/// CLI cannot drift apart on it: `https://`, or plain `http://` only to this
/// machine — the bearer token travels in a header, and anybody who reads it
/// off the network can empty the mailbox. Empty is allowed while off, so a
/// person can clear the field.
fn checked_relay_url(url: &str, enabled: bool) -> Result<String, String> {
    let url = url.trim();
    if url.is_empty() && !enabled {
        return Ok(String::new());
    }
    relay::checked_relay_url(url).map_err(to_message)
}

/// The relay key this device opens new mailboxes with, if it has been given
/// one.
///
/// Only the device that starts online sync needs it: the first invite into a
/// mailbox claims it, and that request carries this as `X-Raven-Claim`
/// (`docs/relay.md`, *Claiming a mailbox takes the relay key*). Nothing else
/// sends it — not a push, a pull, a join or a watch socket.
///
/// A secret. The Dart side puts it in that one header and nowhere else: not a
/// log line, not an error message, not a screen after it has been entered.
pub async fn relay_claim_key() -> Result<Option<String>, String> {
    let db = db::locked()?;
    settings::get(&db, CLAIM_KEY_KEY).map_err(to_message)
}

/// Remember the relay key, or forget it with `None`.
///
/// Checked before it is stored — trimmed, and refused if it cannot be a
/// `CLAIM_KEY` — so a pasted key with a trailing newline works and a word
/// typed by mistake is caught here rather than as a `403` later. The refusal
/// never repeats the key.
///
/// Kept in `app_setting` under its own key, apart from the phrase: they are
/// different secrets with different lives — every device in a group has the
/// phrase, and only the one that starts it needs the key. It is stored for
/// the reason [`set_lan_sync`] gives for storing a phrase at all, and like
/// everything in `app_setting` it never syncs.
pub async fn set_relay_claim_key(key: Option<String>) -> Result<(), String> {
    let db = db::locked()?;
    match key {
        Some(key) => {
            let key = relay::checked_claim_key(&key).map_err(to_message)?;
            settings::set(&db, CLAIM_KEY_KEY, &key).map_err(to_message)
        }
        None => settings::remove(&db, CLAIM_KEY_KEY).map_err(to_message),
    }
}

/// The `app_setting` key holding whether local-network sync is on.
const LAN_ENABLED_KEY: &str = "sync.lan.enabled";

/// The `app_setting` key holding the pairing phrase for automatic exchanges,
/// over the local network and through a relay alike.
///
/// Named for the local network because that came first, and kept under that
/// name so a device that already stored its phrase keeps it.
const PHRASE_KEY: &str = "sync.lan.phrase";

/// The `app_setting` key holding whether relay sync is on.
const RELAY_ENABLED_KEY: &str = "sync.relay.enabled";

/// The `app_setting` key holding the relay's base URL.
const RELAY_URL_KEY: &str = "sync.relay.url";

/// The `app_setting` key holding the relay key, when this device has one.
const CLAIM_KEY_KEY: &str = "sync.relay.claim_key";

/// One merge outcome, in the shape a screen can read.
///
/// Shared by importing and joining because they differ in what they do to the
/// database, not in what there is to say about it afterwards.
fn rendered(applied: sync_service::Applied) -> AppliedDto {
    AppliedDto {
        applied: u32::try_from(applied.applied).unwrap_or(u32::MAX),
        ignored: u32::try_from(applied.ignored).unwrap_or(u32::MAX),
        conflicts: u32::try_from(applied.conflicts).unwrap_or(u32::MAX),
        deferred: applied
            .deferred
            .iter()
            .map(|missing| {
                format!(
                    "{} {} needs {} {}, which is not on this device",
                    missing.entity, missing.uuid, missing.wanted.0, missing.wanted.1
                )
            })
            .collect(),
        unknown_kinds: applied.unknown_kinds,
    }
}

/// The peer to address a bundle to: the one named, else the only one known.
///
/// `None` out means this database has no peers yet, which is not an error —
/// it is what the first export of a pairing looks like.
fn resolve_peer(db: &raven_core::db::Db, peer: Option<String>) -> Result<Option<String>, String> {
    match peer.filter(|p| !p.trim().is_empty()) {
        Some(peer) => Ok(Some(peer)),
        None => sync_service::default_peer(db).map_err(to_message),
    }
}

/// Refuse an empty phrase rather than sealing a file with one.
///
/// The phrase is the *only* thing protecting a bundle, which is a household's
/// whole ledger left in a folder something else can read. An empty one seals
/// the file with a key anybody can derive, and it would fail silently: the
/// bytes would look encrypted and would open for everyone.
///
/// The phrase itself is never in the message. An error is the last place a
/// secret should turn up, because errors get pasted into bug reports.
fn checked_phrase(phrase: String) -> Result<String, String> {
    if phrase.is_empty() {
        return Err(
            "a sync file needs a pairing phrase — it is the same phrase on both \
                    devices, and it is the only thing protecting the file on the way over"
                .to_string(),
        );
    }
    Ok(phrase)
}

/// Milliseconds since the epoch, for the sync clock.
///
/// The core takes the clock as a parameter on purpose: it is not allowed to
/// ask what time it is, and a frontend is. Reading `SystemTime` is the same
/// allowance `db::new_uuid` already relies on — what rule 3 forbids is *date
/// logic* derived from the clock (`Local::now().date()`), which is untestable
/// and pulls chrono's timezone lookup, i.e. JNI on Android. `SystemTime` has
/// neither problem.
///
/// A clock before the epoch reads as 0 rather than failing. The HLC only ever
/// moves forward — it takes the greater of its own reading and the wall clock
/// — so a nonsense wall clock costs nothing but the physical component
/// standing still, which is precisely what the logical counter is for.
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// The same, in a browser, where `SystemTime` has no clock behind it and
/// panics — so the web build asks JavaScript's.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
fn now_millis() -> u64 {
    crate::browser::now_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relay_url_is_stored_without_its_trailing_slash() {
        assert_eq!(
            checked_relay_url(" https://relay.example.dev/ ", true).as_deref(),
            Ok("https://relay.example.dev")
        );
    }

    #[test]
    fn a_relay_cannot_be_switched_on_without_a_web_address() {
        assert!(checked_relay_url("", true).is_err());
        assert!(checked_relay_url("relay.example.dev", true).is_err());
        assert!(checked_relay_url("ftp://relay.example.dev", false).is_err());
    }

    #[test]
    fn plain_http_is_only_for_a_relay_on_this_machine() {
        assert_eq!(
            checked_relay_url("http://localhost:8787/", true).as_deref(),
            Ok("http://localhost:8787")
        );
        assert!(checked_relay_url("http://[::1]:8787", true).is_ok());
        assert!(checked_relay_url("http://127.0.0.1:8787", false).is_ok());
        for remote in [
            "http://relay.example.dev",
            "http://localhost.evil.com",
            "http://localhost@evil.com",
            "http://192.168.1.20:8787",
        ] {
            assert!(checked_relay_url(remote, true).is_err(), "{remote}");
            assert!(checked_relay_url(remote, false).is_err(), "{remote}");
        }
    }

    #[test]
    fn the_address_can_be_cleared_while_the_relay_is_off() {
        assert_eq!(checked_relay_url("  ", false).as_deref(), Ok(""));
    }
}
