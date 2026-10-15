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
and Wi-Fi sync keep accepting a typed phrase, because they keep needing the
file or the room as well.

The relay stores `sha256(token)` the first time a mailbox is used and requires
the token on every request after. Knowing the mailbox address without the
token gets nothing.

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

Errors: `400` malformed input, `401` missing or wrong token, `404` unknown
bundle, `413` a body over 16 MiB, `429` more than 500 bundles waiting for one
device.

`at` is milliseconds since the epoch, the relay's clock. `id`s sort in the
order bundles arrived.

CORS allows any origin unless the Worker's `ALLOWED_ORIGINS` variable lists
them (comma-separated). There are no cookies, so a permissive origin exposes
nothing the token does not already guard.

### Watching

A browser cannot put a header on a WebSocket, so the token is the first
message instead: the client sends `{"token": "…"}`, and the relay closes the
socket with code `4401` if it is wrong. After that the relay sends
`{"type": "inbox"}` whenever a bundle is posted for that device, and the client
pulls. A socket that drops is reopened with backoff; nothing is lost while it
is down, because the inbox is the record and the socket is only a doorbell.

There is no reply to a correct token, so a client cannot tell the moment the
doorbell starts working. It pulls once straight after sending the token, which
covers anything posted in between.

### Keeping

A bundle nobody has fetched in 30 days is deleted, as is an invite after 7, and
a mailbox untouched for 180 days entirely — its token hash with it, so the next
device to use that address claims it afresh. A fetch restarts a bundle's 30
days, so one that fails to open, which devices leave in place, stays while they
keep trying. The relay is not a backup.

## What a device does

**Push**, for each known peer: export what that peer has not been sent; if it
carries no changes, stop; `POST` it; on `201`, mark it delivered. A bundle the
relay has accepted is somewhere the peer can read, which is exactly what
delivered means.

**Pull**: list the inbox; for each entry in order, fetch it, import it, and
delete it. A bundle that fails to open (wrong phrase, damaged) is left where it
is and reported — deleting it would lose its changes, and they are only sent
once.

**When**: on opening, on coming back to the foreground, whenever the watch
socket rings, a couple of seconds after a local change, and every five
minutes while open as a backstop.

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
empty: no invite, nothing waiting. A `401` means only that the relay and the
device disagree about what the phrase derives, which is a bug, not a typo. So
a screen that finds no invite says that the phrase may be mistyped, rather
than that the other device has not invited anyone.
