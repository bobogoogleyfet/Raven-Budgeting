//! The names a sync relay knows a group by, derived from the pairing phrase.
//!
//! # What lives here, and what does not
//!
//! A relay (`docs/relay.md`) is a mailbox for sealed bundles, reached over
//! HTTP. Talking to it is a frontend's job — this crate does no networking
//! (rule 1), and the HTTP client is exactly the part that differs between a
//! desktop binary, a phone and a browser tab. What every frontend has to agree
//! on, byte for byte, is which mailbox a phrase names and what token opens it;
//! a frontend that worked that out for itself would be one Argon2 parameter
//! away from a device that silently syncs with nobody. So that part is here,
//! once.
//!
//! # Why the phrase, and nothing else
//!
//! There is no account to make: the phrase is already the one secret two
//! devices share, and the relay needs nothing more than a place to put
//! bundles and a way to keep strangers out of it. Both come out of one
//! Argon2id run — the same deliberately slow derivation the bundle key uses,
//! because somebody holding the mailbox address could otherwise test guesses
//! at the phrase as fast as they could hash them.
//!
//! Neither output is the bundle key and neither yields it. The bundle key is
//! derived under a fresh random salt per file, so a relay holding the token
//! still cannot open a single bundle it stores.

use crate::error::{CoreError, Result};

use super::crypto;

/// The salt every device uses for relay credentials.
///
/// Fixed, unlike a bundle's, because the whole point is that two devices
/// derive the same answer independently. Versioned in its text, so a future
/// scheme can choose a new mailbox for the same phrase rather than collide
/// with this one's.
const SALT: &[u8; 16] = b"raven-relay-v1\0\0";

/// How many bytes become the mailbox address; the rest become the token.
const MAILBOX: usize = 16;
const TOKEN: usize = 32;

/// Where a sync group's bundles wait on a relay, and the right to read them.
///
/// `Debug` is written by hand so the token never turns up in a log line or a
/// panic message: anybody holding it, and the mailbox beside it, can read and
/// delete everything waiting for every device in the group.
#[derive(Clone, PartialEq, Eq)]
pub struct RelayCredentials {
    /// 32 lowercase hex characters. The path segment after `/v1/`.
    pub mailbox: String,
    /// 64 lowercase hex characters. Sent as `Authorization: Bearer {token}`.
    pub token: String,
}

impl std::fmt::Debug for RelayCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayCredentials")
            .field("mailbox", &self.mailbox)
            .field("token", &"(hidden)")
            .finish()
    }
}

/// The relay mailbox and token a pairing phrase names.
///
/// Deterministic, and it must stay so: every device in a group, and the relay
/// itself through the token hash it stored on first use, depends on these
/// exact values. A change to the derivation is a change of mailbox for every
/// group at once — see the pinned vector in the tests.
///
/// Slow on purpose (it is Argon2id), so a frontend works it out once per
/// phrase and keeps the answer rather than calling this per request.
pub fn credentials(phrase: &str) -> Result<RelayCredentials> {
    // Refused for the same reason `crypto::seal` refuses it: an empty phrase
    // names a mailbox anybody can derive.
    if phrase.is_empty() {
        return Err(CoreError::Invalid(
            "a relay needs a pairing phrase; an empty one protects nothing".to_string(),
        ));
    }
    let mut out = [0u8; MAILBOX + TOKEN];
    crypto::stretch(phrase, SALT, &mut out)?;
    Ok(RelayCredentials {
        mailbox: hex(&out[..MAILBOX]),
        token: hex(&out[MAILBOX..]),
    })
}

/// Lowercase hex, written out rather than taken from a crate for one loop.
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a `String` cannot fail.
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHRASE: &str = "correct horse battery staple";

    fn is_lower_hex(s: &str) -> bool {
        s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }

    #[test]
    fn the_same_phrase_names_the_same_mailbox_every_time() {
        // Two devices derive this independently; the relay never tells either
        // of them what it is.
        assert_eq!(
            credentials(PHRASE).expect("derive"),
            credentials(PHRASE).expect("derive")
        );
    }

    #[test]
    fn a_different_phrase_names_a_different_mailbox_and_token() {
        let a = credentials(PHRASE).expect("derive");
        let b = credentials("correct horse battery stapler").expect("derive");
        assert_ne!(a.mailbox, b.mailbox);
        assert_ne!(a.token, b.token);
    }

    #[test]
    fn the_mailbox_and_token_have_the_shapes_the_relay_checks() {
        let c = credentials(PHRASE).expect("derive");
        assert_eq!(c.mailbox.len(), 32);
        assert_eq!(c.token.len(), 64);
        assert!(is_lower_hex(&c.mailbox), "{}", c.mailbox);
        assert!(is_lower_hex(&c.token), "token is not lowercase hex");
        // Separate halves of the output, so knowing one says nothing about
        // the other — which is what lets the mailbox sit in a URL.
        assert!(!c.token.contains(&c.mailbox));
    }

    #[test]
    fn the_derivation_has_not_drifted() {
        // Pinned, deliberately. The relay stores a hash of the token on first
        // use and every device in a group derives the mailbox on its own, so
        // a change to the Argon2 parameters, the salt or the split moves every
        // group to a new, empty mailbox — devices would carry on "syncing"
        // with nobody, and the relay would answer the old mailbox's token with
        // 401. If this fails, that is what the change does; it needs a new
        // salt version and a migration, not a new expected value.
        //
        // The value was checked against a second implementation (the
        // reference C library, through Python's argon2-cffi) with the
        // parameters spelled out — Argon2id, version 0x13, 19456 KiB, two
        // passes, one lane, 48 bytes — so it pins what the spec says rather
        // than whatever this crate happened to do the day it was written.
        let c = credentials(PHRASE).expect("derive");
        assert_eq!(c.mailbox, "6b8840c96dfb11f0f3130b1cb8224683");
        assert_eq!(
            c.token,
            "2ad0570382322c2d18d5fc49be9937d8255c87279997830a40d5816088f77873"
        );
    }

    #[test]
    fn the_token_is_not_printed_by_debug() {
        let c = credentials(PHRASE).expect("derive");
        let shown = format!("{c:?}");
        assert!(shown.contains(&c.mailbox));
        assert!(!shown.contains(&c.token));
    }

    #[test]
    fn an_empty_phrase_is_refused_rather_than_naming_a_public_mailbox() {
        assert!(credentials("").is_err());
    }
}
