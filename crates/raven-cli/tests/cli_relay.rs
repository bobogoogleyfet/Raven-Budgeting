//! Black-box tests for `raven sync push|pull|invite|join --relay`.
//!
//! Two database files, two `raven` processes, and a relay between them. The
//! relay is a fake one in this process, speaking just the HTTP subset of
//! `docs/relay.md` that a device uses, so every request the binary makes is
//! one these tests can count — which is how "a push with nothing new posts
//! nothing" is checked rather than assumed. It holds bytes and nothing else,
//! as the real one does; whether anything *arrived* is checked with a second
//! `raven` command on the other device.
//!
//! It enforces claiming as the spec does: a mailbox it does not hold yet is
//! opened only by a request carrying the right relay key, refused with `403`
//! for a wrong one and `401` for none. The WebSocket doorbell is not here —
//! the CLI never opens one.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use assert_cmd::Command;
use raven_core::sync::relay::credentials;
use tempfile::TempDir;

/// A phrase of the kind `raven sync invite` generates. The relay accepts no
/// other kind.
const PHRASE: &str = "glider-armchair-drop-down-unwound-saffron-tabasco";

/// Also a relay phrase, and a different one.
const OTHER_PHRASE: &str = "abacus-zoom-reunion-shirt-glider-tabasco";

/// The fake relay's `CLAIM_KEY`, which every test device has in its
/// environment unless a test says otherwise.
const CLAIM_KEY: &str = "test-relay-key-5f0c1e27a9d84b36";

/// A key of the right shape that is not the relay's.
const WRONG_CLAIM_KEY: &str = "not-the-relay-key-0000000000000000";

// ---------------------------------------------------------------------------
// The fake relay
// ---------------------------------------------------------------------------

/// One bundle waiting in an inbox.
struct Stored {
    mailbox: String,
    to: String,
    bytes: Vec<u8>,
}

#[derive(Default)]
struct State {
    /// The token each mailbox was claimed with. The real relay keeps a hash;
    /// a fake has nothing to protect.
    tokens: HashMap<String, String>,
    /// Answer every request with a redirect, as a relay that has moved — or
    /// something pretending to be the relay — would.
    redirect: bool,
    /// Answer every bundle posted with `503`, as a relay having a bad minute.
    refuse_posts: bool,
    /// By id, which sorts in arrival order as the spec promises.
    bundles: BTreeMap<String, Stored>,
    invites: HashMap<String, Vec<u8>>,
    next: u64,
    /// `"METHOD /path"` for every request, in order, with ` +claim` on the
    /// end of any that carried a relay key.
    log: Vec<String>,
}

struct FakeRelay {
    url: String,
    state: Arc<Mutex<State>>,
}

impl FakeRelay {
    fn start() -> FakeRelay {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("addr"));
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        // Never joined: it blocks in `accept` until the test process exits.
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                serve(stream, &shared);
            }
        });
        FakeRelay { url, state }
    }

    /// How many requests matching `method` and a path containing `part` have
    /// been made so far.
    fn count(&self, method: &str, part: &str) -> usize {
        let state = self.state.lock().expect("lock");
        state
            .log
            .iter()
            .filter(|l| l.starts_with(&format!("{method} ")) && l.contains(part))
            .count()
    }

    /// How many requests of any kind have been made so far.
    fn requests(&self) -> usize {
        self.state.lock().expect("lock").log.len()
    }

    fn waiting_for(&self, device: &str) -> usize {
        let state = self.state.lock().expect("lock");
        state.bundles.values().filter(|b| b.to == device).count()
    }

    fn has_invite(&self) -> bool {
        !self.state.lock().expect("lock").invites.is_empty()
    }

    /// Drop a bundle into an inbox directly, as some other device would.
    fn deliver(&self, mailbox: &str, to: &str, bytes: Vec<u8>) {
        let mut state = self.state.lock().expect("lock");
        state.next += 1;
        let id = format!("{:012}", state.next);
        state.bundles.insert(
            id,
            Stored {
                mailbox: mailbox.to_string(),
                to: to.to_string(),
                bytes,
            },
        );
    }

    /// Claim a mailbox with some other token, as if it had been opened first.
    fn claim(&self, mailbox: &str, token: &str) {
        let mut state = self.state.lock().expect("lock");
        state.tokens.insert(mailbox.to_string(), token.to_string());
    }

    /// Whether any mailbox has been claimed.
    fn claimed(&self) -> bool {
        !self.state.lock().expect("lock").tokens.is_empty()
    }

    /// Every request that carried a relay key.
    fn claims(&self) -> Vec<String> {
        let state = self.state.lock().expect("lock");
        state
            .log
            .iter()
            .filter(|l| l.ends_with(" +claim"))
            .cloned()
            .collect()
    }

    fn refuse_posts(&self, refuse: bool) {
        self.state.lock().expect("lock").refuse_posts = refuse;
    }

    fn redirect_everything(&self) {
        self.state.lock().expect("lock").redirect = true;
    }
}

/// One HTTP/1.1 exchange, then close.
///
/// `Connection: close` on every response keeps the server to a loop of
/// accept, read, answer — no keep-alive bookkeeping, which a test double has
/// no use for.
fn serve(stream: TcpStream, state: &Mutex<State>) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();

    let mut headers = HashMap::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = header.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    if reader.read_exact(&mut body).is_err() {
        return;
    }

    let (status, reply) = route(state, &method, &path, &headers, body);
    let reason = match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        307 => "Temporary Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        _ => "Not Found",
    };
    let mut out = stream;
    // Somewhere this same relay would log, so a redirect that was followed
    // would show up as a second request.
    let location = if status == 307 {
        "Location: /moved\r\n"
    } else {
        ""
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n",
        reply.len()
    );
    let _ = out.write_all(head.as_bytes());
    let _ = out.write_all(&reply);
    let _ = out.flush();
}

fn route(
    state: &Mutex<State>,
    method: &str,
    path: &str,
    headers: &HashMap<String, String>,
    body: Vec<u8>,
) -> (u16, Vec<u8>) {
    let mut state = state.lock().expect("lock");
    let claim = headers.get("x-raven-claim");
    let mark = if claim.is_some() { " +claim" } else { "" };
    state.log.push(format!("{method} {path}{mark}"));
    if state.redirect {
        return (307, Vec::new());
    }

    if path == "/v1/health" {
        return (200, b"ok".to_vec());
    }
    let Some(rest) = path.strip_prefix("/v1/") else {
        return (404, Vec::new());
    };
    let (mailbox, rest) = rest.split_once('/').unwrap_or((rest, ""));

    let Some(token) = headers
        .get("authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
    else {
        return (401, Vec::new());
    };
    match state.tokens.get(mailbox) {
        Some(known) if known != token => return (401, Vec::new()),
        // Already claimed: a key sent anyway changes nothing.
        Some(_) => {}
        // Unclaimed. Only the relay key opens it, and nothing is stored for a
        // request without one.
        None => match claim.map(String::as_str) {
            None => return (401, Vec::new()),
            Some(key) if key != CLAIM_KEY => return (403, Vec::new()),
            Some(_) => {
                state.tokens.insert(mailbox.to_string(), token.to_string());
            }
        },
    }

    let segments: Vec<&str> = rest.split('/').collect();
    match (method, segments.as_slice()) {
        ("POST", ["inbox", _]) if state.refuse_posts => (503, Vec::new()),
        ("POST", ["inbox", to]) => {
            if !headers.contains_key("x-raven-from") {
                return (400, Vec::new());
            }
            state.next += 1;
            let id = format!("{:012}", state.next);
            state.bundles.insert(
                id.clone(),
                Stored {
                    mailbox: mailbox.to_string(),
                    to: (*to).to_string(),
                    bytes: body,
                },
            );
            (201, format!("{{\"id\":\"{id}\"}}").into_bytes())
        }
        ("GET", ["inbox", device]) => {
            let entries: Vec<String> = state
                .bundles
                .iter()
                .filter(|(_, b)| b.mailbox == mailbox && b.to == *device)
                .map(|(id, b)| {
                    format!(
                        "{{\"id\":\"{id}\",\"from\":\"someone\",\"size\":{},\"at\":0}}",
                        b.bytes.len()
                    )
                })
                .collect();
            (200, format!("[{}]", entries.join(",")).into_bytes())
        }
        ("GET", ["bundle", id]) => match state.bundles.get(*id) {
            Some(b) if b.mailbox == mailbox => (200, b.bytes.clone()),
            _ => (404, Vec::new()),
        },
        ("DELETE", ["bundle", id]) => {
            if state.bundles.get(*id).is_some_and(|b| b.mailbox == mailbox) {
                state.bundles.remove(*id);
            }
            (204, Vec::new())
        }
        ("PUT", ["invite"]) => {
            state.invites.insert(mailbox.to_string(), body);
            (204, Vec::new())
        }
        ("GET", ["invite"]) => match state.invites.get(mailbox) {
            Some(bytes) => (200, bytes.clone()),
            None => (404, Vec::new()),
        },
        ("DELETE", ["invite"]) => {
            state.invites.remove(mailbox);
            (204, Vec::new())
        }
        _ => (404, Vec::new()),
    }
}

// ---------------------------------------------------------------------------
// Devices
// ---------------------------------------------------------------------------

struct Run {
    ok: bool,
    text: String,
}

impl Run {
    #[track_caller]
    fn expect_ok(self, what: &str) -> String {
        assert!(
            self.ok,
            "`raven {what}` must succeed; output was:\n{}",
            self.text
        );
        self.text
    }

    #[track_caller]
    fn expect_failure(self, what: &str) -> String {
        assert!(
            !self.ok,
            "`raven {what}` must exit non-zero; output was:\n{}",
            self.text
        );
        assert!(
            !self.text.contains("unrecognized subcommand"),
            "`raven {what}` must fail for its own reason:\n{}",
            self.text
        );
        self.text
    }
}

struct Device {
    db: PathBuf,
    relay: String,
}

impl Device {
    /// `raven` with the phrase in the environment and `--relay` appended to
    /// the sync commands that take it.
    fn run(&self, args: &[&str]) -> Run {
        self.run_with(args, Some(PHRASE))
    }

    /// `None` runs with no phrase in the environment at all.
    fn run_with(&self, args: &[&str], phrase: Option<&str>) -> Run {
        self.run_keyed(args, phrase, Some(CLAIM_KEY))
    }

    /// [`Self::run_with`], choosing the relay key in the environment too.
    fn run_keyed(&self, args: &[&str], phrase: Option<&str>, claim_key: Option<&str>) -> Run {
        let mut cmd = Command::cargo_bin("raven").expect("the raven binary must build");
        cmd.arg("--db").arg(&self.db).args(args);
        if args.first() == Some(&"sync")
            && matches!(args.get(1), Some(&("push" | "pull" | "invite" | "join")))
        {
            cmd.args(["--relay", &self.relay]);
        }
        // Neither may leak in from the shell running `cargo test`.
        match phrase {
            Some(phrase) => cmd.env("RAVEN_SYNC_PHRASE", phrase),
            None => cmd.env_remove("RAVEN_SYNC_PHRASE"),
        };
        cmd.env_remove("RAVEN_RELAY");
        match claim_key {
            Some(key) => cmd.env("RAVEN_CLAIM_KEY", key),
            None => cmd.env_remove("RAVEN_CLAIM_KEY"),
        };
        let out = cmd.output().expect("run raven");
        Run {
            ok: out.status.success(),
            text: format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        }
    }

    fn device_id(&self) -> String {
        let text = self.run(&["sync", "id"]).expect_ok("sync id");
        text.lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .expect("`raven sync id` names the device first")
            .to_string()
    }

    /// The local id of the one transaction at `merchant`, from `raven list`.
    fn txn_id(&self, merchant: &str) -> String {
        let list = self.run(&["list"]).expect_ok("list");
        let line = list
            .lines()
            .find(|l| l.contains(merchant))
            .unwrap_or_else(|| panic!("no {merchant} in:\n{list}"));
        line.split_whitespace()
            .next()
            .expect("an id first")
            .to_string()
    }
}

/// A laptop with the books, a phone set up with `raven init` and nothing
/// else, and a relay.
struct Household {
    _dir: TempDir,
    relay: FakeRelay,
    laptop: Device,
    phone: Device,
}

impl Household {
    fn new() -> Household {
        let dir = tempfile::tempdir().expect("tempdir");
        let relay = FakeRelay::start();
        let laptop = Device {
            db: dir.path().join("laptop.db"),
            relay: relay.url.clone(),
        };
        let phone = Device {
            db: dir.path().join("phone.db"),
            relay: relay.url.clone(),
        };
        laptop.run(&["init"]).expect_ok("init");
        phone.run(&["init"]).expect_ok("init");
        laptop
            .run(&["location", "--name", "Corner Shop", "--rate", "7.75"])
            .expect_ok("location");
        Household {
            _dir: dir,
            relay,
            laptop,
            phone,
        }
    }

    /// Invite, join, and let the laptop hear the phone's introduction.
    fn paired() -> Household {
        let h = Household::new();
        h.laptop.run(&["sync", "invite"]).expect_ok("sync invite");
        h.phone.run(&["sync", "join"]).expect_ok("sync join");
        h.laptop.run(&["sync", "pull"]).expect_ok("sync pull");
        h
    }
}

#[track_caller]
fn reported(text: &str, label: &str) -> usize {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with(label))
        .unwrap_or_else(|| panic!("no `{label}` line in:\n{text}"));
    line.split_whitespace()
        .nth(1)
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("`{line}` does not report a count"))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn a_new_device_joins_through_the_relay_and_introduces_itself() {
    let h = Household::new();
    let invited = h.laptop.run(&["sync", "invite"]).expect_ok("sync invite");
    assert!(invited.contains("raven sync join"), "{invited}");
    assert!(h.relay.has_invite());

    let joined = h.phone.run(&["sync", "join"]).expect_ok("sync join");
    assert!(joined.contains(&h.laptop.device_id()), "{joined}");
    assert!(
        !h.relay.has_invite(),
        "the joiner withdraws the invite once it has joined"
    );
    let shops = h.phone.run(&["location"]).expect_ok("location");
    assert!(shops.contains("Corner Shop"), "{shops}");

    // Its first bundle goes out even though it carries nothing, because it is
    // the only way the laptop learns the phone exists.
    assert_eq!(h.relay.waiting_for(&h.laptop.device_id()), 1);
    let pulled = h.laptop.run(&["sync", "pull"]).expect_ok("sync pull");
    assert!(pulled.contains("pulled 1 bundle"), "{pulled}");
    let id = h.laptop.run(&["sync", "id"]).expect_ok("sync id");
    assert!(id.contains(&h.phone.device_id()), "{id}");
    assert_eq!(
        h.relay.waiting_for(&h.laptop.device_id()),
        0,
        "an applied bundle is deleted from the relay"
    );
}

#[test]
fn changes_travel_both_ways_through_the_relay() {
    let h = Household::paired();

    h.phone
        .run(&[
            "add",
            "--date",
            "2026-08-01",
            "--merchant",
            "Leatherby's",
            "--total",
            "13.59",
            "--category",
            "Groceries",
        ])
        .expect_ok("add");
    let pushed = h.phone.run(&["sync", "push"]).expect_ok("sync push");
    assert!(pushed.contains("sent 1 bundle"), "{pushed}");

    let pulled = h.laptop.run(&["sync", "pull"]).expect_ok("sync pull");
    assert!(reported(&pulled, "applied") > 0, "{pulled}");
    assert_eq!(reported(&pulled, "conflicts"), 0, "{pulled}");
    let list = h.laptop.run(&["list"]).expect_ok("list");
    assert!(
        list.contains("Leatherby's"),
        "the receipt entered on the phone must show up on the laptop:\n{list}"
    );

    // The laptop corrects it; the correction goes back.
    let id = h.laptop.txn_id("Leatherby's");
    h.laptop
        .run(&["categorize", &id, "--split", "Gas=remainder"])
        .expect_ok("categorize");
    h.laptop.run(&["sync", "push"]).expect_ok("sync push");

    let pulled = h.phone.run(&["sync", "pull"]).expect_ok("sync pull");
    assert!(reported(&pulled, "applied") > 0, "{pulled}");
    assert_eq!(reported(&pulled, "conflicts"), 0, "{pulled}");
    let list = h.phone.run(&["list"]).expect_ok("list");
    let line = list
        .lines()
        .find(|l| l.contains("Leatherby's"))
        .unwrap_or_else(|| panic!("no receipt in:\n{list}"));
    assert!(
        line.contains("Gas") && !line.contains("Groceries"),
        "the laptop's correction must reach the phone:\n{list}"
    );
}

#[test]
fn a_push_with_nothing_new_posts_nothing() {
    let h = Household::paired();
    h.phone
        .run(&["location", "--name", "Gas Stop", "--rate", "6.1"])
        .expect_ok("location");
    h.phone.run(&["sync", "push"]).expect_ok("sync push");
    let posts = h.relay.count("POST", "/inbox/");

    let again = h.phone.run(&["sync", "push"]).expect_ok("sync push");
    assert!(again.contains("nothing new"), "{again}");
    assert!(again.contains("sent 0 bundles"), "{again}");
    assert_eq!(
        h.relay.count("POST", "/inbox/"),
        posts,
        "a push on a timer must not post an empty bundle"
    );

    // And what the laptop applied is not news to send back to the phone. It
    // owes the phone an acknowledgement — it has never sent it anything — and
    // that is all it sends, once.
    h.laptop.run(&["sync", "pull"]).expect_ok("sync pull");
    let ack = h.laptop.run(&["sync", "push"]).expect_ok("sync push");
    assert!(ack.contains("sent 1 bundle"), "{ack}");
    let echo = h.laptop.run(&["sync", "push"]).expect_ok("sync push");
    assert!(echo.contains("sent 0 bundles"), "{echo}");
    assert_eq!(h.relay.count("POST", "/inbox/"), posts + 1);
    let pulled = h.phone.run(&["sync", "pull"]).expect_ok("sync pull");
    assert_eq!(reported(&pulled, "applied"), 0, "{pulled}");
}

#[test]
fn an_introduction_that_failed_is_sent_by_the_next_push() {
    let h = Household::new();
    h.laptop.run(&["sync", "invite"]).expect_ok("sync invite");
    h.relay.refuse_posts(true);
    let joined = h.phone.run(&["sync", "join"]).expect_failure("sync join");
    assert!(joined.contains("sync push"), "{joined}");
    h.relay.refuse_posts(false);

    // Nothing has changed on the phone, and the introduction goes anyway.
    let pushed = h.phone.run(&["sync", "push"]).expect_ok("sync push");
    assert!(pushed.contains("introducing this device"), "{pushed}");
    assert!(pushed.contains("sent 1 bundle"), "{pushed}");
    h.laptop.run(&["sync", "pull"]).expect_ok("sync pull");
    let id = h.laptop.run(&["sync", "id"]).expect_ok("sync id");
    assert!(id.contains(&h.phone.device_id()), "{id}");

    // Once.
    let again = h.phone.run(&["sync", "push"]).expect_ok("sync push");
    assert!(again.contains("sent 0 bundles"), "{again}");
}

#[test]
fn a_refused_token_is_explained_and_the_phrase_is_not_printed() {
    let h = Household::paired();
    let mailbox = credentials(PHRASE).expect("derive").mailbox;
    // As if the mailbox had been opened first by something holding another
    // token — which, with both derived from one phrase, is what a 401 means.
    h.relay.claim(&mailbox, "0".repeat(64).as_str());

    let text = h
        .phone
        .run(&["sync", "pull"])
        .expect_failure("sync pull (refused)");
    assert!(text.contains("401"), "{text}");
    assert!(text.contains("does not accept this phrase"), "{text}");
    assert!(!text.contains(PHRASE), "no phrase may be echoed:\n{text}");
}

#[test]
fn a_different_phrase_finds_no_invite_and_says_why() {
    // A different phrase names a different mailbox, so it is not refused —
    // it finds nothing. The message has to say that, or somebody waits for
    // an invite that is sitting in the mailbox next door.
    let h = Household::new();
    h.laptop.run(&["sync", "invite"]).expect_ok("sync invite");
    let text = h
        .phone
        .run_with(&["sync", "join"], Some(OTHER_PHRASE))
        .expect_failure("sync join (wrong phrase)");
    assert!(text.contains("no invite"), "{text}");
    assert!(text.contains("phrase"), "{text}");
    assert!(!text.contains(OTHER_PHRASE), "{text}");
    assert!(h.relay.has_invite(), "the real invite is untouched");
}

#[test]
fn an_invite_with_no_phrase_generates_one_and_the_new_device_joins_with_it() {
    let h = Household::new();
    let text = h
        .laptop
        .run_with(&["sync", "invite"], None)
        .expect_ok("sync invite (no phrase)");
    // The phrase is the line that is nothing but a relay phrase.
    let phrase = text
        .lines()
        .map(str::trim)
        .find(|l| raven_core::sync::relay::is_relay_phrase(l) && l.contains('-'))
        .unwrap_or_else(|| panic!("no generated phrase printed:\n{text}"))
        .to_string();
    assert_eq!(
        raven_core::sync::relay::normalise_phrase(&phrase).expect("valid"),
        phrase,
        "printed exactly as it must be used"
    );

    // Retyped by a person: capitals and spaces. It has to open what the
    // laptop sealed, so the CLI normalises it before using it for anything.
    let retyped = phrase.to_uppercase().replace('-', " ");
    h.phone
        .run_with(&["sync", "join"], Some(&retyped))
        .expect_ok("sync join (retyped phrase)");
    let pulled = h
        .laptop
        .run_with(&["sync", "pull"], Some(&phrase))
        .expect_ok("sync pull");
    assert!(pulled.contains("pulled 1 bundle"), "{pulled}");
}

#[test]
fn a_phrase_somebody_made_up_is_refused_before_anything_is_sent() {
    let h = Household::paired();
    let typed = "correct horse battery staple";
    let before = h.relay.requests();
    for command in ["push", "pull", "join", "invite"] {
        let text = h
            .phone
            .run_with(&["sync", command], Some(typed))
            .expect_failure("sync (typed phrase)");
        assert!(text.contains("generated"), "{command}: {text}");
        assert!(text.contains("guessed"), "{command}: {text}");
        assert!(!text.contains(typed), "{command}: {text}");
    }
    assert_eq!(
        h.relay.requests(),
        before,
        "nothing reaches the relay under a made-up phrase"
    );
}

#[test]
fn a_bundle_that_cannot_be_opened_stays_on_the_relay() {
    let h = Household::paired();
    let phone = h.phone.device_id();
    let mailbox = credentials(PHRASE).expect("derive").mailbox;
    h.relay
        .deliver(&mailbox, &phone, b"this is not a sync file".to_vec());

    // And one that can, behind it: a bad bundle must not hold up the rest.
    h.laptop
        .run(&["location", "--name", "Gas Stop", "--rate", "6.1"])
        .expect_ok("location");
    h.laptop.run(&["sync", "push"]).expect_ok("sync push");
    assert_eq!(h.relay.waiting_for(&phone), 2);

    let text = h
        .phone
        .run(&["sync", "pull"])
        .expect_failure("sync pull (damaged)");
    assert!(text.contains("left on the relay"), "{text}");
    assert!(text.contains("not a sync file"), "{text}");
    assert_eq!(
        h.relay.waiting_for(&phone),
        1,
        "the good bundle is applied and deleted; the bad one stays"
    );
    let shops = h.phone.run(&["location"]).expect_ok("location");
    assert!(shops.contains("Gas Stop"), "{shops}");
}

#[test]
fn a_device_with_work_of_its_own_is_refused_before_anything_is_fetched() {
    let h = Household::new();
    h.laptop.run(&["sync", "invite"]).expect_ok("sync invite");
    h.phone
        .run(&[
            "add",
            "--merchant",
            "Costco",
            "--total",
            "20.00",
            "--category",
            "Groceries",
        ])
        .expect_ok("add");

    let text = h
        .phone
        .run(&["sync", "join"])
        .expect_failure("sync join (has work)");
    assert!(text.contains("expense"), "{text}");
    assert_eq!(h.relay.count("GET", "/invite"), 0);
    assert!(h.relay.has_invite());
}

#[test]
fn the_relay_can_come_from_the_environment() {
    let h = Household::new();
    let mut cmd = Command::cargo_bin("raven").expect("build");
    let out = cmd
        .arg("--db")
        .arg(&h.laptop.db)
        .args(["sync", "invite"])
        .env("RAVEN_SYNC_PHRASE", PHRASE)
        .env("RAVEN_CLAIM_KEY", CLAIM_KEY)
        .env("RAVEN_RELAY", &h.relay.url)
        .output()
        .expect("run");
    assert!(out.status.success(), "{out:?}");
    assert!(h.relay.has_invite());

    let mut cmd = Command::cargo_bin("raven").expect("build");
    let out = cmd
        .arg("--db")
        .arg(&h.laptop.db)
        .args(["sync", "push"])
        .env("RAVEN_SYNC_PHRASE", PHRASE)
        .env_remove("RAVEN_RELAY")
        .output()
        .expect("run");
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        text.contains("--relay") && text.contains("RAVEN_RELAY"),
        "{text}"
    );
}

// ---------------------------------------------------------------------------
// Claiming, and the transport rules
// ---------------------------------------------------------------------------

#[test]
fn only_an_invite_sends_the_relay_key() {
    // Every device here has the key in its environment; only the request
    // that opens the mailbox may carry it.
    let h = Household::paired();
    h.phone
        .run(&["location", "--name", "Gas Stop", "--rate", "6.1"])
        .expect_ok("location");
    h.phone.run(&["sync", "push"]).expect_ok("sync push");
    h.laptop.run(&["sync", "pull"]).expect_ok("sync pull");
    h.laptop.run(&["sync", "push"]).expect_ok("sync push");

    let claims = h.relay.claims();
    assert!(!claims.is_empty(), "the first invite claims the mailbox");
    assert!(
        claims
            .iter()
            .all(|c| c.starts_with("PUT ") && c.contains("/invite")),
        "{claims:?}"
    );
}

#[test]
fn a_first_invite_without_the_relay_key_says_to_pass_it() {
    let h = Household::new();
    let text = h
        .laptop
        .run_keyed(&["sync", "invite"], Some(PHRASE), None)
        .expect_failure("sync invite (no key)");
    assert!(text.contains("not been claimed"), "{text}");
    assert!(
        text.contains("--claim-key") && text.contains("RAVEN_CLAIM_KEY"),
        "{text}"
    );
    assert!(!h.relay.has_invite(), "nothing stored");
    assert!(!h.relay.claimed(), "and no mailbox opened");
}

#[test]
fn a_wrong_relay_key_is_refused_and_never_printed() {
    let h = Household::new();
    let text = h
        .laptop
        .run_keyed(&["sync", "invite"], Some(PHRASE), Some(WRONG_CLAIM_KEY))
        .expect_failure("sync invite (wrong key)");
    assert!(text.contains("relay key is wrong"), "{text}");
    assert!(text.contains("403"), "{text}");
    assert!(
        !text.contains(WRONG_CLAIM_KEY),
        "no key may be echoed:\n{text}"
    );
    assert!(!h.relay.has_invite());
    assert!(!h.relay.claimed());

    // The flag is checked the same way, and is not echoed either.
    let text = h
        .laptop
        .run_keyed(
            &["sync", "invite", "--claim-key", WRONG_CLAIM_KEY],
            Some(PHRASE),
            None,
        )
        .expect_failure("sync invite (wrong key as a flag)");
    assert!(text.contains("relay key is wrong"), "{text}");
    assert!(!text.contains(WRONG_CLAIM_KEY), "{text}");
}

#[test]
fn the_right_relay_key_is_never_printed_either() {
    let h = Household::new();
    let invited = h.laptop.run(&["sync", "invite"]).expect_ok("sync invite");
    assert!(!invited.contains(CLAIM_KEY), "{invited}");
    let joined = h.phone.run(&["sync", "join"]).expect_ok("sync join");
    assert!(!joined.contains(CLAIM_KEY), "{joined}");
}

#[test]
fn a_key_that_cannot_be_one_is_refused_before_anything_is_sent() {
    let h = Household::new();
    let text = h
        .laptop
        .run_keyed(&["sync", "invite"], Some(PHRASE), Some("hunter2"))
        .expect_failure("sync invite (short key)");
    assert!(text.contains("relay key"), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
    assert_eq!(h.relay.requests(), 0);
}

#[test]
fn a_device_inviting_into_a_claimed_mailbox_needs_no_key() {
    // Another device joining a group whose mailbox is long open: nobody but
    // the owner should have to hold the relay key for that.
    let h = Household::paired();
    h.laptop
        .run_keyed(&["sync", "invite"], Some(PHRASE), None)
        .expect_ok("sync invite (claimed, no key)");
    assert!(h.relay.has_invite());
}

#[test]
fn a_redirect_is_not_followed() {
    let h = Household::paired();
    h.relay.redirect_everything();
    let before = h.relay.requests();
    let text = h
        .phone
        .run(&["sync", "pull"])
        .expect_failure("sync pull (redirected)");
    assert!(text.contains("redirect"), "{text}");
    assert!(text.contains("307"), "{text}");
    assert_eq!(
        h.relay.requests(),
        before + 1,
        "one request, and the redirect not followed"
    );
    assert_eq!(h.relay.count("GET", "/moved"), 0);
}

#[test]
fn plain_http_to_anywhere_but_this_machine_is_refused_before_anything_is_sent() {
    let h = Household::paired();
    let before = h.relay.requests();
    for url in [
        "http://localhost.evil.com:8787",
        "http://localhost@evil.com",
        "http://192.0.2.10:8787",
        "ftp://relay.example.dev",
    ] {
        let device = Device {
            db: h.phone.db.clone(),
            relay: url.to_string(),
        };
        let text = device
            .run(&["sync", "pull"])
            .expect_failure("sync pull (bad relay URL)");
        assert!(text.contains("https://"), "{url}: {text}");
        assert!(!text.contains("evil.com"), "{url}: not echoed: {text}");
    }
    assert_eq!(h.relay.requests(), before, "nothing reached any relay");
}
