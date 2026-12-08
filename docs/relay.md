# The sync relay

Devices that cannot reach each other directly — a phone on cellular, a browser
tab, which has no sockets at all — sync through a relay: a Cloudflare Worker
with one Durable Object per sync group, run on Cloudflare's free plan by
whoever owns the books.

The relay is a mailbox and nothing more. Everything it holds is a bundle
already sealed under the pairing phrase by `raven_core::sync::crypto`, the same
bytes a sync file contains. It cannot read them, cannot tell one ledger from
another, and is not trusted to: a relay that lost everything would cost the
devices nothing but the changes in flight, which they would send again.

## Credentials

Both the mailbox's address and the right to use it come from the pairing
phrase, so there is no account and nothing to register.

`raven_core::sync::relay::credentials(phrase)` runs Argon2id — the same
parameters the bundle key uses — over the phrase with the fixed salt
`raven-relay-v1\0\0` (16 bytes), for 48 bytes of output:

| Bytes | Becomes | Encoded |
|---|---|---|
| 0..16 | `mailbox` | 32 lowercase hex characters |
| 16..48 | `token` | 64 lowercase hex characters |

Neither is the bundle key, and neither yields it: the bundle key is derived
under a random per-file salt.

That makes the phrase the whole secret, and on a relay anyone can reach, a
guessable one is no secret at all: whoever guesses it can derive both values
and fetch and open everything in the mailbox. A file handed across a table
needed the phrase *and* the file; the relay hands out the file. So a phrase
used with the relay is one the app made — random words drawn by the device,
strong enough that guessing is not a plan — never one somebody typed in. File
sync (the CLI's) keeps accepting a typed phrase, because it keeps needing the
file as well.

The relay stores `sha256(token)` when a mailbox is claimed and requires the
token on every request after. Knowing the mailbox address without the token
gets nothing.

The app has to keep the phrase, so it can sync without asking again, and it
keeps it out of the database: a copy of the database — `raven backup`, a
backup of the app's data or of the whole computer, the file copied anywhere —
would otherwise carry it, and whoever had the copy could read every bundle in
the mailbox. On phones and computers the phrase goes in the operating
system's own store for secrets (`app/lib/src/sync/secret_store.dart`): the
Keychain on iOS and macOS, Keystore-sealed storage on Android, the credential
store on Windows, and the keyring (GNOME Keyring, KWallet, through libsecret)
on Linux. On iOS it is kept for this device only, and on Android it is left
out of backups, so a restored phone joins again rather than bringing the
phrase with it.

Two places have nowhere better, and there the phrase stays in the database
(`app_setting`, under `sync.lan.phrase`, the name it had when there was Wi-Fi
sync): the web build, whose database lives in the browser's own storage
(docs/web.md), and a computer whose secure storage cannot be used — Linux
with no keyring running, say. Sync works the same there, and a database backup
from one of them carries the phrase as it always did. Keep those backups as
private as the phrase.

A phrase an older release left in the database is moved on the first start
after an update: copied into the secure storage, read back, and only then
deleted from the database. If any step fails, it stays where it was and is
used from there, and the move is tried again at the next start; it is never
in neither place.

The relay key is never kept at all; see below. Older releases kept it in the
database too, and the app deletes that copy when it starts.

### Claiming a mailbox takes the relay key

The relay's address is public — it is compiled into the web app — so if any
token could claim any unused address, anybody could invent mailboxes and fill
the owner's free storage until the household's own sync stopped. So opening a
new mailbox takes a second secret, the **relay key**: random bytes the owner
sets once on Cloudflare (`npx wrangler secret put CLAIM_KEY`) and types into
the device that starts online sync, each time a mailbox has to be claimed. A
request that would claim a mailbox
carries `X-Raven-Claim: {key}`; the relay compares hashes in constant time and
refuses the claim with `403` otherwise. A relay with no `CLAIM_KEY` set refuses
every claim — it fails closed rather than open.

Only the device that starts sync needs the key, and only for that one
request. A device joining by phrase finds the mailbox already claimed and
never sends one, and nor does a later invite into the same mailbox. The app
asks for the key when a claim is due, puts it in that request's header, and
drops it: it is not in the database, the secure storage, or anything a screen
holds once the request is done. So the key lives in Cloudflare and with
whoever owns the books; it is never on a device, in this repository or in a
build.

A request to an unclaimed mailbox that is not a valid claim is answered `401`
and leaves nothing stored: the relay writes no table, no row and no alarm for
a mailbox until it is claimed.

## HTTP

Every path is under `/v1/{mailbox}/`, and every request carries
`Authorization: Bearer {token}`. Device ids are the uuids
`raven_core::sync::device::id` mints. Bodies of bundles are
`application/octet-stream`; everything else is JSON.

| Request | Does | Answers |
|---|---|---|
| `POST inbox/{to}` with header `X-Raven-From: {from}`, body a bundle | queues a bundle for device `to` | `201 {"id": "…"}` |
| `GET inbox/{device}` | lists what is waiting for `device`, oldest first | `200 [{"id", "from", "size", "at"}]` |
| `GET bundle/{id}` | one bundle's bytes | `200` bytes, or `404` |
| `DELETE bundle/{id}` | drops a bundle once it has been applied | `204`, also when already gone |
| `PUT invite` with `X-Raven-From`, body a bundle from `export_for_new_device` | offers everything to a device about to join, replacing any earlier offer | `204` |
| `GET invite` | the offer | `200` bytes, or `404` |
| `DELETE invite` | withdraws it; the joiner does this once joined | `204` |
| `GET watch/{device}` | WebSocket; see below | `101` |

`GET /v1/health` answers `200 ok` without a token.

Errors: `400` malformed input, `401` missing or wrong token or an unclaimed
mailbox, `403` a claim without the right relay key, `404` unknown bundle,
`413` a body over 16 MiB, `429` more than 500 bundles waiting for one device,
`507` a mailbox holding more than 256 MiB in all, or bundles for more than 16
devices.

`at` is milliseconds since the epoch, the relay's clock. `id`s sort in the
order bundles arrived.

CORS allows any origin unless the Worker's `ALLOWED_ORIGINS` variable lists
them (comma-separated). There are no cookies, so a permissive origin exposes
nothing the token does not already guard.

### Watching

A browser cannot put an `Authorization` header on a WebSocket, but it can name
subprotocols, so the token travels there: the client opens the socket with the
subprotocols `raven.v1` and `bearer.{token}`. A native client asks for
`raven.v1` alone and sends the token as `Authorization: Bearer {token}`
instead: `dart:io` follows redirects on a socket and copies the subprotocols
to wherever it lands, but drops `Authorization` once a redirect leaves the
origin. The relay checks the token
*before* accepting the upgrade, answers `401` without a socket if it is wrong
or the mailbox is unclaimed, and echoes back only `raven.v1`. An unauthenticated
socket is never held open, and a socket never claims a mailbox.

A mailbox keeps at most 4 sockets per device and 32 in all; past that the
oldest is closed. After the upgrade the relay sends `{"type": "inbox"}`
whenever a bundle is posted for that device, and the client pulls. A socket
that drops is reopened with backoff; nothing is lost while it is down, because
the inbox is the record and the socket is only a doorbell.

The client pulls once as soon as the socket opens, which covers anything
posted while it was down.

### Keeping

A bundle stays until the device it is for deletes it, however long that
takes: a phone left in a drawer for two months must still find what was sent
while it was there, because each change is sent once. The mailbox's caps, not
an expiry, are what bound the storage. An invite is deleted after 7 days, and
a mailbox untouched for 180 days entirely — its token hash with it, so the
next device to use that address must claim it afresh, with the relay key. The
app finds that out when an invite is refused with `401`, and asks for the key
then.

The relay is not a backup, and devices do not trust it to be reliable either:
see *Resending* below.

## What a device does

**Push**, for each known peer: export what that peer has not been sent; if it
carries no changes and is not owed (below), stop; `POST` it; on `201`, mark
it delivered. A bundle the relay has accepted is somewhere the peer can read,
which is exactly what delivered means. Two empty bundles are owed, and the
core's timed export (`export_file_if_changed`) writes them itself: the
introduction to a peer never yet delivered to (see **Joining**), and an
acknowledgement.

A refusal that is about one peer — its inbox full (`429`), its bundle too
large (`413`), the bundle refused (`400`), or the relay failing on it (`5xx`,
a full mailbox among them) — leaves that bundle unmarked and moves on to the
next peer, so a device that stopped syncing, whose inbox has filled, does not
stop the others hearing anything. The app says which device it is and that it
can be forgotten. Anything else — the relay unreachable, the token refused, a
redirect — stops the push, since every peer would meet it.

**Acknowledgement-only bundles.** Every bundle says what its sender has seen
of the receiver, and that is how a lost bundle is noticed (see *Resending*).
A device that never edits has nothing to send, so it would never say so. A
device that has been sent changes therefore owes the sender an
acknowledgement: an empty bundle, written when nothing else has gone to that
peer for a day, so at most one a day. Receiving one owes nothing back, and an
empty bundle moves no watermark on either side, so two quiet devices do not
answer each other's answers forever.

**Passing changes on.** A device knows only the devices that send to it, so
in a household of three one is often the hub between the other two, and it
passes each one's changes on to the other. A change keeps the timestamp its
author gave it, which can be older than what the hub has already sent onward
— an edit made on a plane, arriving after the hub sent the third device
something newer. So what a bundle carries is chosen by when each change was
*written on the sending device* — for one that arrived from elsewhere, when
it was applied there — not by its author's timestamp, and the watermarks a
peer acknowledges are readings of the sender's own clock (each bundle's
`at`). Each change is passed on once, in the next bundle to each other peer,
however old it is; a bundle carrying it that is lost is sent again like any
other; and nothing is sent back to the device it just came from. A version
that arrives again by another route, or is resent, is recognised as one this
device has already had and is not recorded as a disagreement.

**Forgetting a device.** A phone that was lost, sold or reset is removed from
the list of devices (`service::sync::forget_peer`): its row goes, with
everything recorded about the exchange, and nothing more is posted to its
inbox. What it contributed stays. Forgetting is not a ban — the phrase is the only key — so a device
that still holds it can come back, by joining again or simply by sending,
which records it afresh. To shut a device out for good, start again with a
new phrase.

**Pull**: list the inbox; for each entry in order, fetch it, import it, and
delete it. A bundle that fails to open (wrong phrase, damaged) is left where it
is and reported — deleting it would lose its changes, and they are only sent
once.

**When**: on opening, on coming back to the foreground, whenever the watch
socket rings, a couple of seconds after a local change, and every five
minutes while open as a backstop.

**Resending.** "Delivered" means the relay accepted it, and a relay can still
lose it — a bug, an outage, a mailbox expired, a `DELETE` by anyone holding
the token. Every bundle a peer sends back carries what it has seen of this
device, so the sender can tell: when a peer's acknowledgement still trails
what was marked delivered to it, and has trailed for 7 days while that peer has
gone on sending, the sender rewinds its watermark for that peer to the
acknowledgement and sends the gap again. Resending is safe because import
ignores what it already has. A bundle also says where it starts (`since`:
what its sender had already marked delivered), so a peer that never received
an earlier one does not acknowledge past the hole when a later one arrives.

**What an import refuses.** A bundle is applied in one transaction or not at
all. A bundle, or a change in it, timestamped more than 24 hours ahead of this
device's clock is refused whole: accepting it would drag this device's clock
forward with it, and every device it syncs with after that.

**Transport.** `https://` and `wss://` only, except to `localhost`,
`127.0.0.0/8` or `::1`. Redirects are not followed.

**Joining**: the device with the books `PUT`s an invite. The new device,
given only the phrase, `GET`s it, joins from it, `DELETE`s it, and pushes —
its first bundle is what introduces it to the device that invited it.

That first bundle is usually empty, since everything the joiner holds came
from the inviter, and it is sent anyway: skipping empty bundles would leave the
inviter never learning the joiner exists. For the same reason a device keeps
sending to a peer it has never delivered anything to until one bundle has
gone, so an introduction that failed is retried rather than lost.

**The phrase as typed** is normalised once, where it is entered — trimmed,
lowercased, words separated by single hyphens — and that canonical string is
used for everything after. It seals bundles as well as naming the mailbox, and
sealing takes the phrase byte for byte, so a phrase normalised only on the way
to the relay would find the mailbox and then open nothing in it.

**A wrong phrase is not refused.** It names a different mailbox, which is
empty: no invite, nothing waiting. Since nobody has claimed that mailbox, the
relay answers its `GET invite` with `401` rather than `404`, and a joining
device takes either as "no invite". Anywhere else a `401` means the mailbox
was never opened or the relay and the device disagree about what the phrase
derives, which is a bug or a missing invite, not a typo. So
a screen that finds no invite says that the phrase may be mistyped, rather
than that the other device has not invited anyone.

## In the app

The relay is the app's only sync; file sync remains in the CLI.
Settings → *Sync* is the whole of it, written for somebody who has never heard
of a relay: the UI says *sync code* for the phrase, *server password* for the
relay key, and *Other device 1, 2, …* for the peers, and never shows an id, a
status code or the service's own error sentences. Those stay in
`RelaySyncState.problem` and the exceptions; the screen picks its words from
the kind of trouble (`SyncTrouble`, and `troubleOf` for a thrown error), all of
them in `app/lib/src/screens/settings/sync_wording.dart`.

- **Off**, two buttons. On the device with the books, *Set up sync* asks for
  the server password whenever the server will need it — always for a new
  sync code, since that is a new mailbox; a device that has been in the group
  before tries without, and asks only if the relay answers `401` because it
  has forgotten the mailbox (*Sync needs to be set up again. Enter the server
  password.*) — offers an invite, and shows
  the six words once, large, numbered and copyable, with a line saying anyone
  who has them can see the budget. On a new device, *Join with a sync code*
  asks the core whether this device may join before it shows a box to type
  in; a device with a budget of its own is told joining would erase it, and
  to set up sync there instead. The words may be typed with spaces or dashes
  and any capitals. Then it takes the invite, withdraws it and introduces
  itself.
- **On**, one status line — *Up to date · synced 2 minutes ago*, *Syncing…*,
  *Can't reach sync right now — will keep trying*, or a sentence saying what
  is wrong and what to do — then *Your devices* (hidden while there are no
  others): *This device* and *Other device 1, 2, …*, ordered by device id so
  the numbers stay put, each with when it last synced. *Remove* on one forgets
  it (see **Forgetting a device**) after a confirmation that it is not deleted
  from that device and can join again with the sync code. *Add another
  device* offers a fresh invite for 7 days, with no password, the code behind
  *Show sync code* — unless the relay has dropped the mailbox after 180 days
  unused, when it asks for the server password and claims the same mailbox
  again, so the code the other devices hold still works;
  *Turn off sync* stops syncing, after saying nothing is deleted, and keeps
  the phrase.

The relay's address is compiled in — `--dart-define=RAVEN_RELAY=https://…`,
which `scripts/build-web.sh` passes from the environment. On every platform
but the web, where the page's policy allows only the relay it was built with,
it can be changed under Settings → *Advanced* → *Sync server address*, for
somebody who runs their own. A build with neither says sync isn't available
in this version of the app.

A phrase typed for file sync (in the CLI) or Wi-Fi sync (an older release of the
app) is not one the relay accepts. Setting up sync replaces it with a
generated one; a device that is on with one is told to join again.

## Deploying the relay

Whoever owns the books runs their own relay, on Cloudflare's free plan. The
full notes are in [relay/README.md](../relay/README.md); in short:

```sh
nvm install 22             # wrangler needs Node 22 or later; 20 will not run it
cd relay
npm ci
npx wrangler login         # once; opens a browser
npx wrangler secret put CLAIM_KEY   # the relay key: long and random, kept by you
npx wrangler deploy
```

It deploys to `https://raven-relay.<your-subdomain>.workers.dev`. That is the
address the app is built with — `RAVEN_RELAY=https://… scripts/build-web.sh`
for the web, `--dart-define=RAVEN_RELAY=…` for anything else — and the relay
key is typed into the device that starts online sync when it asks, which is
the only place it goes. Neither the key nor anything identifying the
Cloudflare account belongs in this repository.

To try it on one machine, `npx wrangler dev --port 8787` serves it on
`http://localhost:8787`, which is the one place plain http is allowed; put
`CLAIM_KEY=…` in `relay/.dev.vars`, which is ignored.
