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
//! once — and so, for the same reason, are the rules every frontend must
//! apply before it talks to a relay at all: which addresses it may reach one
//! at ([`checked_relay_url`]) and what a relay key looks like
//! ([`checked_claim_key`]). Both are string checks; neither opens anything.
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
//!
//! # Why a relay phrase is drawn, never typed
//!
//! That makes the phrase the whole secret. A sync file needed the phrase *and*
//! the file, and the file was handed across a table; a relay hands the file to
//! anyone who asks for the right mailbox, and the mailbox comes from the
//! phrase. So a phrase a person made up — a pet's name, a line of a song — is
//! a mailbox somebody else can find, and Argon2 only slows the search down.
//!
//! [`new_phrase`] draws six words from the EFF's large wordlist with the
//! operating system's random number generator: 7776⁶ phrases, about 77.5
//! bits, which is not something to guess at any cost per guess. Words rather
//! than characters because the phrase still has to be read from one screen
//! and typed into another. [`credentials`] refuses anything that is not such
//! a phrase, so the strength is enforced where it matters rather than hoped
//! for in every frontend.
//!
//! File and local-network sync keep accepting a typed phrase: they still need
//! the file or the room as well, and nothing here changes them.

use std::collections::HashSet;
use std::sync::OnceLock;

use chacha20poly1305::aead::OsRng;
use chacha20poly1305::aead::rand_core::RngCore;

use crate::error::{CoreError, Result};

use super::crypto;

/// The EFF's large wordlist for passphrases: 7,776 words, one per line, in
/// the list's own order (the dice numbers it is published with are dropped).
///
/// © Electronic Frontier Foundation, <https://www.eff.org/dice>, from
/// <https://www.eff.org/files/2016/07/18/eff_large_wordlist.txt>, used under
/// the Creative Commons Attribution 3.0 licence
/// (<https://creativecommons.org/licenses/by/3.0/us/>).
///
/// Chosen because its words are common, distinct and easy to spell, which is
/// what a phrase read aloud or retyped needs. Four of them contain a hyphen
/// (`drop-down`, `felt-tip`, `t-shirt`, `yo-yo`), the same character the words
/// are joined with; [`normalise_phrase`] parses around them, and none of their
/// halves before the hyphen is a word on its own, so a phrase still reads
/// back exactly one way.
const WORDLIST: &str = include_str!("eff_large_wordlist.txt");

/// How many words a relay phrase has.
pub const PHRASE_WORDS: usize = 6;

/// The words, in list order.
fn words() -> &'static [&'static str] {
    static WORDS: OnceLock<Vec<&'static str>> = OnceLock::new();
    WORDS.get_or_init(|| WORDLIST.lines().collect())
}

fn is_word(candidate: &str) -> bool {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| words().iter().copied().collect())
        .contains(candidate)
}

/// A fresh relay phrase: six words from the EFF list, joined with `-`.
///
/// Every word is drawn independently and uniformly from the operating
/// system's generator — `crypto.getRandomValues` in a browser — through the
/// same `OsRng` that salts every bundle, so there is one source of randomness
/// to get right rather than two.
#[must_use]
pub fn new_phrase() -> String {
    let words = words();
    let n = u32::try_from(words.len()).unwrap_or(u32::MAX);
    (0..PHRASE_WORDS)
        .map(|_| words[uniform_below(&mut OsRng, n) as usize])
        .collect::<Vec<_>>()
        .join("-")
}

/// A number in `0..n`, every value equally likely.
///
/// `next_u32() % n` would not be: 2³² is not a multiple of 7776, so the
/// first few hundred words would come up slightly more often. Draws from the
/// incomplete last stretch of the range are thrown away and drawn again
/// instead, which happens about once in 1.7 million draws.
fn uniform_below(rng: &mut impl RngCore, n: u32) -> u32 {
    assert!(n > 0, "nothing to choose from");
    // The largest multiple of `n` no greater than 2³²; a draw at or above it
    // is in the biased tail. In u64 because 2³² itself does not fit a u32.
    let span = 1u64 << 32;
    let limit = span - span % u64::from(n);
    loop {
        let x = rng.next_u32();
        if u64::from(x) < limit {
            return x % n;
        }
    }
}

/// The one spelling of a relay phrase, or why this is not one.
///
/// Forgiving of how a person retypes it — any case, surrounding whitespace,
/// and spaces or hyphens between the words — because the phrase has been read
/// off another screen. What comes back is lowercase words joined by single
/// hyphens, exactly as [`new_phrase`] wrote it.
///
/// That canonical form is what every use of the phrase must be given: the
/// relay credentials *and* the bundle key. Sealing does not normalise — a
/// file or Wi-Fi phrase is whatever was typed, byte for byte — so a frontend
/// that derived the mailbox from the canonical form but sealed with what the
/// user typed would find the right mailbox and be unable to open anything in
/// it. Normalise once, where the phrase comes in, and use the result for
/// everything.
pub fn normalise_phrase(phrase: &str) -> Result<String> {
    let lower = phrase.trim().to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| c == '-' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .collect();

    // Words, read left to right. A hyphenated list word is two tokens, and
    // its first half is never a word by itself, so where both readings would
    // be possible the longer one is the only one that can be right.
    let mut read = Vec::with_capacity(PHRASE_WORDS);
    let mut i = 0;
    while i < tokens.len() {
        if i + 1 < tokens.len() {
            let joined = format!("{}-{}", tokens[i], tokens[i + 1]);
            if is_word(&joined) {
                read.push(joined);
                i += 2;
                continue;
            }
        }
        if !is_word(tokens[i]) {
            return Err(not_a_relay_phrase());
        }
        read.push(tokens[i].to_string());
        i += 1;
    }
    if read.len() != PHRASE_WORDS {
        return Err(not_a_relay_phrase());
    }
    Ok(read.join("-"))
}

/// Whether this is a phrase the app drew for a relay, in any spelling
/// [`normalise_phrase`] accepts.
#[must_use]
pub fn is_relay_phrase(phrase: &str) -> bool {
    normalise_phrase(phrase).is_ok()
}

/// The refusal, worded once. It names neither the phrase nor the word that
/// failed: an error is the last place a secret, or most of one, should be.
fn not_a_relay_phrase() -> CoreError {
    CoreError::Invalid(
        "a relay needs a phrase this app generated — six words joined by hyphens. A \
         phrase somebody chose can be guessed, and on a relay the phrase alone opens the \
         mailbox, so a made-up one is refused; generate one on the device that invites, \
         and copy it exactly"
            .to_string(),
    )
}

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
///
/// Takes the phrase only in its canonical form — what [`new_phrase`] and
/// [`normalise_phrase`] return — and refuses every other spelling, including
/// ones that would normalise to an accepted phrase. Normalising quietly here
/// would be friendlier and wrong: the same string also keys every bundle,
/// sealing takes it byte for byte, and a frontend that passed the user's
/// spelling to both would derive the right mailbox and then fail to open what
/// is in it. Refusing makes that mistake show up at the first call instead.
pub fn credentials(phrase: &str) -> Result<RelayCredentials> {
    // A made-up phrase is refused, and an empty one with it: on a relay the
    // phrase alone opens the mailbox, so it has to be one nobody can guess.
    let canonical = normalise_phrase(phrase)?;
    if canonical != phrase {
        return Err(CoreError::Invalid(
            "this relay phrase is not in its canonical form (lowercase words joined by \
             single hyphens); normalise it where it is entered, and use that form for \
             sealing bundles too"
                .to_string(),
        ));
    }
    let mut out = [0u8; MAILBOX + TOKEN];
    crypto::stretch(phrase, SALT, &mut out)?;
    Ok(RelayCredentials {
        mailbox: hex(&out[..MAILBOX]),
        token: hex(&out[MAILBOX..]),
    })
}

/// A relay's base URL as every frontend must use it, or why it cannot be one.
///
/// # The transport rule
///
/// `https://` only, except plain `http://` to this machine — `localhost`,
/// `127.0.0.0/8` or `[::1]` — which is where a relay under development runs.
/// The bundles are sealed either way, but the bearer token travels in a
/// header, and anybody who reads it off the wire can list, fetch and delete
/// everything in the mailbox. A frontend that let `http://` through for one
/// convenient case would let it through for every one.
///
/// # Why the host is parsed, not prefix-matched
///
/// `http://localhost.evil.com`, `http://127.0.0.1.evil.com` and
/// `http://localhost@evil.com` all *start* like a local address and all go
/// somewhere else. So the authority is taken apart properly: a URL with
/// user-info is refused outright (it has no business in a relay address, and
/// it is the classic way to make one host look like another), the port is
/// split off, and what is left must be exactly `localhost`, a dotted-quad
/// IPv4 address starting `127.`, or the bracketed IPv6 loopback.
///
/// A query or a fragment is refused too: every request appends
/// `/v1/{mailbox}/…` to this, and a `?` or `#` already in it would swallow
/// that path. Host names are plain ASCII letters, digits, hyphens and dots —
/// an internationalised name is given in its `xn--` form.
///
/// Comes back trimmed and without a trailing slash, the scheme lowercased.
/// This is string checking and nothing more: no lookup, no connection (rule
/// 1). Following redirects is the HTTP client's to refuse, and each frontend
/// does.
pub fn checked_relay_url(url: &str) -> Result<String> {
    let url = url.trim();
    let refuse = |why: &str| {
        CoreError::Invalid(format!(
            "{why}. A relay's address has to start with https:// — plain http:// is \
             allowed only for a relay on this machine (localhost, 127.0.0.1 or [::1])"
        ))
    };
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(refuse(
            "the relay address has spaces or control characters in it",
        ));
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| refuse("the relay address has no https:// in front"))?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err(refuse(&format!("{scheme}:// is not a relay address")));
    }
    if rest.contains(['?', '#']) {
        return Err(refuse(
            "the relay address has a query or a fragment in it, which every request would \
             have to go after",
        ));
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    if authority.contains('@') {
        return Err(refuse(
            "the relay address names a user before the host, which a relay never needs",
        ));
    }
    let host =
        relay_host(authority).ok_or_else(|| refuse("the relay address has no valid host"))?;
    if scheme == "http" && !host.is_loopback() {
        return Err(refuse(
            "plain http:// would send the relay token across the network unencrypted",
        ));
    }
    let path = path.trim_end_matches('/');
    Ok(format!("{scheme}://{authority}{path}"))
}

/// The shortest relay key accepted.
///
/// The key is what stops anybody who knows the relay's public address from
/// opening mailboxes on the owner's storage, so it has to be something nobody
/// can guess; `openssl rand -hex 32` makes 64 characters. Sixteen is a floor
/// that catches a word typed by mistake, not a recommendation.
pub const CLAIM_KEY_MIN: usize = 16;

/// The longest: a header value, not a document.
pub const CLAIM_KEY_MAX: usize = 512;

/// A relay key as it is sent in `X-Raven-Claim`, or why this is not one.
///
/// Trimmed, because it is pasted from a terminal and a trailing newline would
/// make a right key wrong. Otherwise taken as it is — the relay compares a
/// hash of it with the one set on Cloudflare, byte for byte — and limited to
/// printable ASCII with no spaces, which is what a header can carry and what
/// a generated key looks like. The key itself is never in the message: an
/// error is the last place a secret should turn up.
pub fn checked_claim_key(key: &str) -> Result<String> {
    let key = key.trim();
    if key.is_empty() {
        return Err(CoreError::Invalid(
            "the relay key is empty; it is the CLAIM_KEY secret set on the relay with \
             `npx wrangler secret put CLAIM_KEY`"
                .to_string(),
        ));
    }
    if !(CLAIM_KEY_MIN..=CLAIM_KEY_MAX).contains(&key.len()) {
        return Err(CoreError::Invalid(format!(
            "a relay key is between {CLAIM_KEY_MIN} and {CLAIM_KEY_MAX} characters, and this \
             one is {}; it is the CLAIM_KEY secret set on the relay, copied exactly",
            key.len()
        )));
    }
    if !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(CoreError::Invalid(
            "a relay key is letters, digits and punctuation with no spaces; this one has \
             something else in it"
                .to_string(),
        ));
    }
    Ok(key.to_string())
}

/// The host of a URL's authority, without its port.
enum RelayHost {
    Name(String),
    V4(std::net::Ipv4Addr),
    V6(std::net::Ipv6Addr),
}

impl RelayHost {
    fn is_loopback(&self) -> bool {
        match self {
            RelayHost::Name(name) => name.eq_ignore_ascii_case("localhost"),
            RelayHost::V4(ip) => ip.octets()[0] == 127,
            RelayHost::V6(ip) => *ip == std::net::Ipv6Addr::LOCALHOST,
        }
    }
}

/// `None` when the authority is not a host and an optional port.
fn relay_host(authority: &str) -> Option<RelayHost> {
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (inside, after) = bracketed.split_once(']')?;
        let port = match after {
            "" => None,
            _ => Some(after.strip_prefix(':')?),
        };
        (RelayHost::V6(inside.parse().ok()?), port)
    } else {
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        if host.is_empty() {
            return None;
        }
        let parsed = if host.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            // All digits and dots: an IPv4 address or nothing. `Ipv4Addr`
            // takes exactly four decimal parts, so `127.1` and `0x7f.0.0.1`,
            // which some resolvers would read as loopback, are not taken as
            // anything at all.
            RelayHost::V4(host.parse().ok()?)
        } else {
            let plain = host.split('.').all(|label| {
                !label.is_empty()
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            });
            if !plain {
                return None;
            }
            RelayHost::Name(host.to_string())
        };
        (parsed, port)
    };
    if let Some(port) = port
        && (port.is_empty()
            || !port.bytes().all(|b| b.is_ascii_digit())
            || port.parse::<u16>().is_err())
    {
        return None;
    }
    Some(host)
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

    /// Six list words, one of them hyphenated, so the pinned vector below also
    /// pins how such a word is spelled in the phrase.
    const PHRASE: &str = "glider-armchair-drop-down-unwound-saffron-tabasco";

    fn is_lower_hex(s: &str) -> bool {
        s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }

    #[test]
    fn the_wordlist_is_the_eff_list_intact() {
        let words = words();
        assert_eq!(words.len(), 7776);
        assert_eq!(words.first(), Some(&"abacus"));
        assert_eq!(words.last(), Some(&"zoom"));
        let distinct: HashSet<_> = words.iter().collect();
        assert_eq!(distinct.len(), 7776, "no word twice");
        assert!(
            words
                .iter()
                .all(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'))
        );
    }

    #[test]
    fn a_new_phrase_is_six_list_words_and_reads_back_as_itself() {
        // Accepted exactly as drawn, so what the inviting device shows is what
        // the joining one derives from.
        for _ in 0..2_000 {
            let phrase = new_phrase();
            assert_eq!(
                normalise_phrase(&phrase).as_deref().ok(),
                Some(phrase.as_str()),
                "a drawn phrase must be accepted exactly as drawn"
            );
        }
    }

    #[test]
    fn drawn_words_are_spread_across_the_whole_list() {
        // A sanity check, not a statistics test: 30,000 draws from 7,776
        // words should reach nearly all of them (about 98% on average), and
        // no word should turn up wildly more often than the ~4 expected. A
        // generator stuck on a few values, or a range cut short, fails this.
        let mut counts = vec![0u32; 7776];
        for _ in 0..30_000 {
            counts[uniform_below(&mut OsRng, 7776) as usize] += 1;
        }
        let reached = counts.iter().filter(|&&c| c > 0).count();
        assert!(reached > 7_300, "only {reached} distinct words");
        assert!(counts.iter().all(|&c| c < 25));
        assert!(counts[0] < 25 && counts[7775] < 25);
    }

    /// A generator that plays back fixed values, for checking what is done
    /// with each one.
    struct Fixed(Vec<u32>);

    impl RngCore for Fixed {
        fn next_u32(&mut self) -> u32 {
            self.0.remove(0)
        }
        fn next_u64(&mut self) -> u64 {
            u64::from(self.next_u32())
        }
        fn fill_bytes(&mut self, _: &mut [u8]) {
            unreachable!()
        }
        fn try_fill_bytes(
            &mut self,
            _: &mut [u8],
        ) -> std::result::Result<(), chacha20poly1305::aead::rand_core::Error> {
            unreachable!()
        }
    }

    #[test]
    fn the_biased_tail_of_the_range_is_drawn_again_not_folded_in() {
        // 2³² = 552,336 × 7776 + 2,560. The last 2,560 values are the ones a
        // plain `% 7776` would fold onto words 0..2560, making those words
        // more likely than the rest; they must be thrown away instead.
        let limit = u32::try_from((1u64 << 32) - (1u64 << 32) % 7776).expect("fits");
        assert_eq!(u32::MAX - limit + 1, 2_560);

        let mut rng = Fixed(vec![u32::MAX, limit, limit - 1]);
        assert_eq!(uniform_below(&mut rng, 7776), (limit - 1) % 7776);
        assert!(rng.0.is_empty(), "both tail values were rejected");

        let mut rng = Fixed(vec![7777]);
        assert_eq!(uniform_below(&mut rng, 7776), 1);
    }

    #[test]
    fn a_retyped_phrase_normalises_to_what_was_shown() {
        for typed in [
            "  Glider-Armchair-Drop-Down-Unwound-Saffron-Tabasco\n",
            "glider armchair drop down unwound saffron tabasco",
            "GLIDER  armchair drop-down unwound - saffron tabasco",
        ] {
            assert_eq!(
                normalise_phrase(typed).expect("accepted"),
                PHRASE,
                "{typed}"
            );
            assert!(is_relay_phrase(typed));
        }
    }

    #[test]
    fn every_hyphenated_word_reads_back_as_one_word() {
        let phrase = "drop-down-felt-tip-t-shirt-yo-yo-abacus-zoom";
        assert_eq!(normalise_phrase(phrase).expect("six words"), phrase);
        assert!(!is_relay_phrase("drop-felt-tip-t-shirt-yo-yo-abacus-zoom"));
    }

    #[test]
    fn a_phrase_somebody_made_up_is_refused() {
        for typed in [
            "",
            "   ",
            "correct horse battery staple",
            "hunter2",
            // Five words, and seven.
            "glider-armchair-drop-down-unwound-saffron",
            "glider-armchair-drop-down-unwound-saffron-tabasco-abacus",
            // Six words, one not on the list.
            "glider-armchair-drop-down-unwound-saffron-tabascoo",
        ] {
            assert!(!is_relay_phrase(typed), "{typed:?}");
            assert!(credentials(typed).is_err(), "{typed:?}");
        }
    }

    #[test]
    fn the_refusal_does_not_repeat_the_phrase() {
        let error = normalise_phrase("my secret family motto").expect_err("refused");
        assert!(!error.to_string().contains("motto"));
    }

    #[test]
    fn credentials_insist_on_the_canonical_spelling() {
        // Because the same string keys every bundle, and sealing does not
        // normalise: a spelling accepted here would find the mailbox and then
        // fail to open what is in it.
        assert!(credentials(&PHRASE.to_uppercase()).is_err());
        assert!(credentials(&PHRASE.replace('-', " ")).is_err());
        assert!(credentials(PHRASE).is_ok());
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
        let b = credentials("glider-armchair-drop-down-unwound-saffron-zoom").expect("derive");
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
        assert_eq!(c.mailbox, "73c5675da8f446afac2f5c6dc7645b27");
        assert_eq!(
            c.token,
            "004882cb28e583e62b2d00d7b290e27a89aec9c17866000ef2fd71fee59e58e6"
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

    #[test]
    fn a_relay_key_is_trimmed_and_otherwise_taken_as_it_is() {
        let key = "  0123456789abcdef0123456789ABCDEF+/=\n";
        assert_eq!(
            checked_claim_key(key).expect("a key"),
            "0123456789abcdef0123456789ABCDEF+/="
        );
    }

    #[test]
    fn what_cannot_be_a_relay_key_is_refused_without_repeating_it() {
        for bad in [
            String::new(),
            "   ".to_string(),
            "hunter2".to_string(),
            "a".repeat(CLAIM_KEY_MAX + 1),
            "0123456789 abcdef0123".to_string(),
            "0123456789abcdef\u{e9}".to_string(),
            "0123456789abcdef\r\nX-Evil: 1".to_string(),
        ] {
            let error = checked_claim_key(&bad).expect_err("refused").to_string();
            if bad.trim().len() > 3 {
                assert!(!error.contains(bad.trim()), "{error}");
            }
        }
    }

    #[test]
    fn a_relay_is_reached_over_https() {
        for (given, stored) in [
            (
                "https://raven-relay.example.workers.dev",
                "https://raven-relay.example.workers.dev",
            ),
            (
                "  https://relay.example.dev/  ",
                "https://relay.example.dev",
            ),
            (
                "HTTPS://relay.example.dev:8443/",
                "https://relay.example.dev:8443",
            ),
            (
                "https://relay.example.dev/raven/",
                "https://relay.example.dev/raven",
            ),
            ("https://203.0.113.9", "https://203.0.113.9"),
            ("https://[2001:db8::1]:443", "https://[2001:db8::1]:443"),
        ] {
            assert_eq!(checked_relay_url(given).expect(given), stored, "{given}");
        }
    }

    #[test]
    fn plain_http_is_only_for_this_machine() {
        for local in [
            "http://localhost:8787",
            "http://LOCALHOST",
            "http://127.0.0.1:8787/",
            "http://127.45.6.7",
            "http://[::1]:8787",
            "http://[::1]",
        ] {
            assert!(checked_relay_url(local).is_ok(), "{local}");
        }
        for remote in [
            "http://relay.example.dev",
            "http://192.168.1.20:8787",
            "http://10.0.0.1",
            "http://[2001:db8::1]",
            "http://[::2]",
            "http://128.0.0.1",
        ] {
            let error = checked_relay_url(remote).expect_err(remote).to_string();
            assert!(error.contains("https://"), "{remote}: {error}");
        }
    }

    #[test]
    fn something_that_only_starts_like_this_machine_is_not_it() {
        // Prefix checks pass every one of these; each goes somewhere else.
        for disguised in [
            "http://localhost.evil.com",
            "http://localhost.evil.com:8787/",
            "http://127.0.0.1.evil.com",
            "http://localhost@evil.com",
            "http://evil.com@localhost",
            "http://localhost:80@evil.com",
            "http://localhostevil.com",
            "http://127.1",
            "http://0x7f.0.0.1",
            "http://[::1].evil.com",
            "http://[::ffff:127.0.0.1]",
        ] {
            assert!(checked_relay_url(disguised).is_err(), "{disguised}");
        }
    }

    #[test]
    fn what_is_not_a_relay_address_at_all_is_refused() {
        for bad in [
            "",
            "   ",
            "relay.example.dev",
            "ftp://relay.example.dev",
            "wss://relay.example.dev",
            "https://",
            "https:///v1",
            "https://:8787",
            "https://relay.example.dev:",
            "https://relay.example.dev:99999",
            "https://relay.example.dev:80a",
            "https://relay.example.dev?x=1",
            "https://relay.example.dev/#top",
            "https://relay .example.dev",
            "https://relay.exam\nple.dev",
            "https://relay..example.dev",
            "https://rélay.example.dev",
            "https://[::1",
            "https://[nonsense]",
            "https://user:pass@relay.example.dev",
        ] {
            assert!(checked_relay_url(bad).is_err(), "{bad:?}");
        }
    }
}
