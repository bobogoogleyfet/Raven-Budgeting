//! `raven sync push|pull|invite|join --relay URL`: the same sealed bundles as
//! `sync export|import`, left in a mailbox on a relay instead of a folder.
//!
//! The protocol is `docs/relay.md`. Everything worth getting right about a
//! bundle — what to send, whether it carries anything, what it does when it
//! arrives — is decided in `raven-core`, exactly as it is for a file; so is
//! which mailbox a phrase names. What is here is the HTTP, which the core is
//! not allowed to do, and the order of the steps, which the spec sets out
//! under "What a device does".

use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use raven_core::service::sync as sync_service;
use raven_core::sync::relay::{RelayCredentials, credentials};
use serde::Deserialize;

use crate::clock::now_millis;
use crate::database::open_existing;
use crate::render::plural;

use super::sync::{InviteArgs, RelayArgs, explain_import, format_bytes, report_applied};

/// `raven sync push`: for each known peer, send what it has not been sent.
///
/// A peer with nothing new is skipped rather than sent an empty bundle — this
/// runs on a timer in the app, and an empty envelope every five minutes is
/// an inbox full of nothing for the peer to fetch, decrypt and delete. Two
/// empty bundles do go, exactly as from the app, because the core says they
/// are owed (`export_file_if_changed`): the introduction to a peer this device
/// has never delivered anything to — so a join whose introduction failed is
/// finished by the next push — and, at most once a day, an acknowledgement to
/// a peer that has sent changes since, so that a device which never edits
/// still says what it has received and a bundle lost on the way to it is
/// sent again.
pub(super) fn run_push(path: &Path, args: &RelayArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let phrase = args.phrase()?;
    let relay = Relay::new(&args.url()?, &phrase)?;
    let me = sync_service::this_device(&db)?;
    let peers = sync_service::known_peers(&db)?;

    if peers.is_empty() {
        outln!("no peers yet, so nothing to send.");
        outln!("Pair a device first: `raven sync invite --relay URL` here, then");
        outln!("`raven sync join --relay URL` on the new device, with the same phrase.");
        return Ok(());
    }

    let introductions = sync_service::peers_never_sent_to(&db)?;
    let mut sent = 0;
    for peer in &peers {
        let Some(bytes) = sync_service::export_file_if_changed(&db, peer, &phrase, now_millis())
            .context("could not build the bundle")?
        else {
            outln!("  {peer}  nothing new");
            continue;
        };
        if introductions.contains(peer) {
            outln!("  {peer}  introducing this device");
        }
        relay.post_bundle(peer, &me, &bytes)?;
        // Only now: a bundle the relay has accepted is somewhere the peer can
        // read it, which is exactly what delivered means. Marked before the
        // next peer's is built, so a failure part-way through costs no more
        // than the peers not yet reached.
        sync_service::mark_delivered(&db, peer, &phrase, &bytes)
            .context("the relay has the bundle, but it could not be recorded as sent")?;
        outln!("  {peer}  sent {}", format_bytes(bytes.len()));
        sent += 1;
    }
    outln!("sent {}", plural(sent, "bundle", "bundles"));
    Ok(())
}

/// `raven sync pull`: apply everything waiting for this device, oldest first.
pub(super) fn run_pull(path: &Path, args: &RelayArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let phrase = args.phrase()?;
    let relay = Relay::new(&args.url()?, &phrase)?;
    let me = sync_service::this_device(&db)?;

    let waiting = relay.inbox(&me)?;
    if waiting.is_empty() {
        outln!("nothing waiting");
        return Ok(());
    }

    let mut total = sync_service::Applied::default();
    let mut applied_bundles = 0;
    let mut left = 0;
    for entry in &waiting {
        let Some(bytes) = relay.fetch(&entry.id)? else {
            // Listed a moment ago and gone now: another pull of this same
            // device got there first, or it expired in between. Either way
            // there is nothing to apply and nothing to keep.
            outln!("  {}  already gone from the relay", entry.id);
            continue;
        };
        match sync_service::import_file(&db, &bytes, &phrase, now_millis()) {
            Ok(applied) => {
                // Deleted only once applied. If this fails the bundle comes
                // round again next time, and applying it twice is a no-op.
                relay.delete(&entry.id)?;
                applied_bundles += 1;
                total.applied += applied.applied;
                total.ignored += applied.ignored;
                total.conflicts += applied.conflicts;
                total.deferred.extend(applied.deferred);
                for kind in applied.unknown_kinds {
                    if !total.unknown_kinds.contains(&kind) {
                        total.unknown_kinds.push(kind);
                    }
                }
            }
            Err(error) => {
                // Left where it is. Its changes are only ever sent once, so
                // deleting a bundle this device could not read would lose
                // them; a later release, or the right phrase, may read it.
                left += 1;
                outln!(
                    "  {} from {}: NOT applied, left on the relay — {:#}",
                    entry.id,
                    entry.from,
                    explain_import(error)
                );
            }
        }
    }

    outln!("pulled {}", plural(applied_bundles, "bundle", "bundles"));
    report_applied(&total);

    anyhow::ensure!(
        left == 0,
        "{} could not be applied and {} left on the relay, so nothing in {} is lost. \
         A bundle sealed with a different phrase cannot be opened with this one; one \
         from a newer release needs this device updated.",
        plural(left, "bundle", "bundles"),
        if left == 1 { "was" } else { "were" },
        if left == 1 { "it" } else { "them" },
    );
    Ok(())
}

/// `raven sync invite`: offer everything here to a device about to join.
pub(super) fn run_invite(path: &Path, invite: &InviteArgs) -> anyhow::Result<()> {
    let args = &invite.relay;
    let db = open_existing(path)?;
    // Checked before anything is built or sent, like the phrase. Only this
    // command reads it: the device that starts a group is the one that opens
    // its mailbox, and every other request finds it already open.
    let claim = invite.claim_key()?;
    // Reused when given, so a group that already has a phrase can invite a
    // third device into the same mailbox; drawn fresh otherwise. The CLI
    // stores no phrase, so "the stored one" is whatever the environment says.
    let (phrase, generated) = args.phrase_or_new()?;
    let url = args.url()?;
    let relay = Relay::new(&url, &phrase)?;
    let me = sync_service::this_device(&db)?;

    let bytes = sync_service::export_for_new_device(&db, &phrase, now_millis())
        .context("could not build the invite")?;
    relay.put_invite(&me, &bytes, claim.as_deref())?;

    outln!(
        "offered this device's books on the relay ({}), replacing any earlier offer",
        format_bytes(bytes.len())
    );
    if generated {
        // Printed, deliberately and only here: it is the one thing the other
        // device needs, and nothing stores it. Losing it costs a new invite,
        // not the books.
        outln!();
        outln!("The phrase for this sync group, generated just now:");
        outln!();
        outln!("  {phrase}");
        outln!();
        outln!("Keep it: this device needs it for every push and pull too. Set it as");
        outln!("RAVEN_SYNC_PHRASE on both devices rather than passing --phrase, which ends up");
        outln!("in your shell history.");
    }
    outln!();
    outln!("On the new device, with the same phrase:");
    outln!("  raven sync join --relay {url}");
    outln!();
    outln!("The offer lasts 7 days. Its first push after joining is what introduces it");
    outln!("here; pull after that and the two are paired.");
    Ok(())
}

/// `raven sync join`: take the invite, adopt it, withdraw it, introduce
/// ourselves.
pub(super) fn run_join(path: &Path, args: &RelayArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let phrase = args.phrase()?;
    let url = args.url()?;
    let relay = Relay::new(&url, &phrase)?;
    let me = sync_service::this_device(&db)?;

    // Asked before anything is fetched: a device that cannot join should be
    // told why without waiting for a whole ledger to download first.
    if let Err(refused) = sync_service::can_join(&db)? {
        anyhow::bail!("{refused}");
    }

    let Some(bytes) = relay.get_invite()? else {
        anyhow::bail!(
            "no invite is waiting on {url} for this phrase. Run `raven sync invite --relay \
             URL` on the device with the books first. The phrase has to match it exactly: \
             the phrase is what names the mailbox, so a different one finds an empty \
             mailbox rather than a refusal."
        );
    };
    let applied = sync_service::join_file(&db, &bytes, &phrase, now_millis())
        .map_err(explain_import)
        .context("could not join from the invite")?;

    // Withdrawn once joined, as the spec says. A failure here is not worth
    // failing the join over — the offer expires on its own in a week — but
    // it is worth saying, because until then anybody with the phrase could
    // join from it.
    if let Err(error) = relay.delete_invite() {
        outln!("warning: joined, but could not withdraw the invite: {error:#}");
    }

    let peer = sync_service::default_peer(&db)?
        .context("joined, but the invite named no device to sync with")?;

    // Sent whether or not it carries anything — it usually carries nothing,
    // since everything here came from there. It is still the only way the
    // inviting device learns this one exists.
    let hello = sync_service::export_file(&db, &peer, &phrase, now_millis())
        .context("joined, but could not build this device's first bundle")?;
    relay.post_bundle(&peer, &me, &hello).context(
        "joined, but could not introduce this device to the one that invited it. \
         `raven sync push` sends the introduction again until one gets there",
    )?;
    sync_service::mark_delivered(&db, &peer, &phrase, &hello)
        .context("the relay has the bundle, but it could not be recorded as sent")?;

    outln!("joined {peer}");
    report_applied(&applied);
    outln!();
    outln!("This device has introduced itself; the other one sees it on its next pull.");
    Ok(())
}

/// One entry in an inbox listing.
///
/// `size` and `at` are in the listing too, and are not needed: the order is
/// the relay's, and the size is only ever the bytes about to be fetched.
#[derive(Deserialize)]
struct Waiting {
    id: String,
    from: String,
}

/// The largest body the relay accepts, plus room for nothing else.
///
/// A response is read into memory, so it is capped; the relay refuses to
/// store anything bigger, so a response over this is not a bundle.
const MAX_BUNDLE: u64 = 16 * 1024 * 1024;

/// An inbox listing is at most 500 short entries.
const MAX_LISTING: u64 = 1024 * 1024;

/// A relay, addressed by the mailbox the phrase names.
struct Relay {
    agent: ureq::Agent,
    base: String,
    credentials: RelayCredentials,
}

impl Relay {
    fn new(base: &str, phrase: &str) -> anyhow::Result<Relay> {
        let agent = ureq::Agent::config_builder()
            // Every status is looked at here, so that a 401 can say what a
            // 401 means for this relay rather than "http status: 401".
            .http_status_as_error(false)
            // Generous: a whole ledger goes up in an invite, perhaps over a
            // phone's hotspot. What it guards against is waiting forever on a
            // relay that accepted the connection and then went quiet.
            .timeout_global(Some(Duration::from_secs(120)))
            // Never followed (docs/relay.md, *Transport*). A redirect would
            // carry the token to wherever the relay — or whoever answered in
            // its place — pointed, including from https down to http; a
            // relay that has moved is one to point `--relay` at instead.
            .max_redirects(0)
            .build()
            .into();
        Ok(Relay {
            agent,
            base: base.to_string(),
            credentials: credentials(phrase)?,
        })
    }

    fn url(&self, rest: &str) -> String {
        format!("{}/v1/{}/{rest}", self.base, self.credentials.mailbox)
    }

    fn bearer(&self) -> String {
        format!("Bearer {}", self.credentials.token)
    }

    fn post_bundle(&self, to: &str, from: &str, bytes: &[u8]) -> anyhow::Result<()> {
        let response = self
            .agent
            .post(self.url(&format!("inbox/{}", segment(to))))
            .header("Authorization", self.bearer())
            .header("X-Raven-From", from)
            .content_type("application/octet-stream")
            .send(bytes);
        let response = self.answered(response, "a bundle")?;
        expect(&response, &[201], "a bundle")
    }

    fn inbox(&self, device: &str) -> anyhow::Result<Vec<Waiting>> {
        let response = self
            .agent
            .get(self.url(&format!("inbox/{}", segment(device))))
            .header("Authorization", self.bearer())
            .call();
        let mut response = self.answered(response, "the inbox")?;
        expect(&response, &[200], "the inbox")?;
        let text = response
            .body_mut()
            .with_config()
            .limit(MAX_LISTING)
            .read_to_string()
            .context("could not read the relay's inbox listing")?;
        serde_json::from_str(&text).context("the relay's inbox listing is not what it should be")
    }

    /// `None` when the bundle has gone.
    fn fetch(&self, id: &str) -> anyhow::Result<Option<Vec<u8>>> {
        let response = self
            .agent
            .get(self.url(&format!("bundle/{}", segment(id))))
            .header("Authorization", self.bearer())
            .call();
        let mut response = self.answered(response, "a bundle")?;
        if response.status().as_u16() == 404 {
            return Ok(None);
        }
        expect(&response, &[200], "a bundle")?;
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_BUNDLE)
            .read_to_vec()
            .context("could not read a bundle from the relay")?;
        Ok(Some(bytes))
    }

    fn delete(&self, id: &str) -> anyhow::Result<()> {
        let response = self
            .agent
            .delete(self.url(&format!("bundle/{}", segment(id))))
            .header("Authorization", self.bearer())
            .call();
        let response = self.answered(response, "a bundle")?;
        expect(&response, &[204, 200, 404], "a bundle")
    }

    /// `claim` is the relay key, sent only here: an invite is the request
    /// that opens a group's mailbox, and the spec has nothing else claim one.
    fn put_invite(&self, from: &str, bytes: &[u8], claim: Option<&str>) -> anyhow::Result<()> {
        let mut request = self
            .agent
            .put(self.url("invite"))
            .header("Authorization", self.bearer())
            .header("X-Raven-From", from);
        if let Some(key) = claim {
            request = request.header("X-Raven-Claim", key);
        }
        let response = request.content_type("application/octet-stream").send(bytes);
        let response = self.answered(response, "the invite")?;
        match response.status().as_u16() {
            // Unclaimed, and no key was sent to claim it with. With a key, a
            // 401 is the ordinary token refusal below.
            401 if claim.is_none() => Err(anyhow::anyhow!(
                "this mailbox has not been claimed on the relay yet (401): the first invite \
                 of a sync group opens it, and that takes the relay key — the CLAIM_KEY secret \
                 set when the relay was deployed. Pass --claim-key, or better, set \
                 RAVEN_CLAIM_KEY in the environment, and invite again. Nothing was stored."
            )),
            403 => Err(anyhow::anyhow!(
                "the relay key is wrong (403): the relay refused to open a mailbox with it. \
                 It has to match the CLAIM_KEY secret set on the relay exactly. Nothing was \
                 stored."
            )),
            _ => expect(&response, &[204, 200, 201], "the invite"),
        }
    }

    /// `None` when nothing is on offer.
    fn get_invite(&self) -> anyhow::Result<Option<Vec<u8>>> {
        let response = self
            .agent
            .get(self.url("invite"))
            .header("Authorization", self.bearer())
            .call();
        let mut response = self.answered(response, "the invite")?;
        // 401 as well as 404: a mailbox nobody has claimed is answered 401,
        // and that is exactly what a mistyped phrase names — a mailbox nobody
        // ever opened. It means "no invite here", and the caller says so in
        // words that point at the phrase.
        if matches!(response.status().as_u16(), 401 | 404) {
            return Ok(None);
        }
        expect(&response, &[200], "the invite")?;
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_BUNDLE)
            .read_to_vec()
            .context("could not read the invite from the relay")?;
        Ok(Some(bytes))
    }

    fn delete_invite(&self) -> anyhow::Result<()> {
        let response = self
            .agent
            .delete(self.url("invite"))
            .header("Authorization", self.bearer())
            .call();
        let response = self.answered(response, "the invite")?;
        expect(&response, &[204, 200, 404], "the invite")
    }

    /// A response of any status, or why there was none.
    fn answered(
        &self,
        response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
        what: &str,
    ) -> anyhow::Result<ureq::http::Response<ureq::Body>> {
        response.with_context(|| {
            format!(
                "could not reach the relay at {} for {what}; nothing was changed there",
                self.base
            )
        })
    }
}

/// Refuse any status but the ones a request expects, saying what each means.
///
/// The relay's own text is not repeated: the statuses are the protocol, and
/// a body is only ever the relay restating one of them.
fn expect(
    response: &ureq::http::Response<ureq::Body>,
    ok: &[u16],
    what: &str,
) -> anyhow::Result<()> {
    let status = response.status().as_u16();
    if ok.contains(&status) {
        return Ok(());
    }
    Err(match status {
        401 => anyhow::anyhow!(
            "the relay does not accept this phrase (401): the mailbox it names has not been \
             opened on this relay, or was opened with a different token. The first `raven \
             sync invite` of a group opens it, with the relay key; after that, both the \
             mailbox and the token come from the pairing phrase, so check it matches the \
             other device's exactly — and that both run a release that derives them the \
             same way."
        ),
        413 => anyhow::anyhow!(
            "{what} is larger than the relay accepts (16 MiB), so it was not sent (413)"
        ),
        429 => anyhow::anyhow!(
            "the relay is holding as many bundles for that device as it will (429); it has \
             to pull before it can be sent more. Nothing was marked as sent, so nothing is \
             lost."
        ),
        400 => anyhow::anyhow!("the relay refused {what} as malformed (400)"),
        403 => anyhow::anyhow!("the relay refused {what} (403)"),
        300..=399 => anyhow::anyhow!(
            "the relay answered {what} with a redirect ({status}), and redirects are not \
             followed: one would hand the relay token to wherever it pointed. If the relay \
             has moved, point --relay (or RAVEN_RELAY) at its new address."
        ),
        404 => anyhow::anyhow!(
            "the relay does not know that address (404) — check --relay points at the \
             relay itself"
        ),
        500..=599 => anyhow::anyhow!("the relay failed while handling {what} ({status})"),
        _ => anyhow::anyhow!("the relay answered {what} with an unexpected {status}"),
    })
}

/// One path segment, percent-encoded.
///
/// Device names are uuids and bundle ids are the relay's own, so in practice
/// nothing needs encoding — but an id is the relay's to choose, and a `/` or
/// `?` in one must not be able to address a different request.
fn segment(text: &str) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            // Writing to a `String` cannot fail.
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}
