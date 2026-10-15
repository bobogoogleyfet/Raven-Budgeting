# relay

The sync relay: a Cloudflare Worker with one SQLite-backed Durable Object per
mailbox, holding sealed bundles for devices that cannot reach each other
directly. It cannot read what it holds. The protocol is
[docs/relay.md](../docs/relay.md); this directory is its server half, and
whoever owns the books runs their own copy on Cloudflare's free plan.

```
src/index.ts    the front door: CORS, /v1/health, finding the mailbox
src/mailbox.ts  the Durable Object: claim, token, queue, caps, invite, watch sockets, expiry
src/cors.ts     CORS and ALLOWED_ORIGINS
src/http.ts     small shared helpers
```

## Development

Requires Node 22 or later (current Wrangler does not run on 20).

```sh
npm install
npm test            # runs inside the Workers runtime, via Miniflare
npm run check       # type-check
npx wrangler dev    # serves on http://localhost:8787
curl http://localhost:8787/v1/health
```

The tests give the Worker a relay key of their own, named as test-only, in
`vitest.config.ts`. For `wrangler dev`, put one in `relay/.dev.vars`, which is
ignored:

```sh
echo "CLAIM_KEY=$(openssl rand -hex 32)" > .dev.vars
```

## Deploying

```sh
npx wrangler login               # once; opens a browser
openssl rand -hex 32             # the relay key: copy it somewhere safe
npx wrangler secret put CLAIM_KEY  # paste it when asked
npx wrangler deploy
```

It deploys to `https://raven-relay.<your-subdomain>.workers.dev`; that URL is
what the app is given. The Durable Object class is declared by the migration
in `wrangler.toml`, and the rate limiter by its `[[ratelimits]]` block.

The **relay key** is what opening a new mailbox takes. Type it once into the
device that starts online sync; devices joining by phrase never need it. A
relay with no `CLAIM_KEY` set refuses every claim, so nothing can sync through
it until the key is set. To change the key, run `wrangler secret put
CLAIM_KEY` again: mailboxes already claimed keep working, and only the next
claim needs the new one.

To limit which web pages may call it, set `ALLOWED_ORIGINS` to a
comma-separated list, either in `wrangler.toml` under `[vars]` or in the
dashboard (Workers → raven-relay → Settings → Variables). Left empty, any
origin is allowed. That is safe — there are no cookies, and every request
still needs the token — and only the web build of the app is affected:
native clients send no Origin and are never limited.

### Rate limiting

Claims, and requests that fail to authenticate, are limited to 10 a minute
per address (`CF-Connecting-IP`) through Workers' Rate Limiting binding,
`RATE_LIMIT` in `wrangler.toml`; past that they are answered `429`. Requests
with a good token are never limited.

The binding is optional. Cloudflare's documentation does not say whether it
is available on the free plan, so if `wrangler deploy` refuses the
`[[ratelimits]]` block, delete it and deploy again: the relay then runs
without the limit, and the relay key and the 256-bit tokens remain what keep
a stranger out. The counter is approximate and kept per Cloudflare location,
so it slows guessing and abuse rather than stopping them exactly. Locally it
works under both `npm test` and `wrangler dev`, but a request there carries no
`CF-Connecting-IP`, and one without it is not limited.

## What stays out of this repository

The repository is public. Nothing in it identifies a Cloudflare account:
`wrangler.toml` has no `account_id`, zone, route or custom domain (its
`namespace_id` only names the rate-limit counter within whatever account
deploys it), and `wrangler deploy` uses the credentials `wrangler login` keeps
in your home directory. `.wrangler/`, `.dev.vars*` and `.env*` are ignored,
here and anywhere else in the repository.

The relay key is a secret and must never be committed — not in
`wrangler.toml`, not in a `[vars]` block, not in the app's source or a build.
It lives in Cloudflare (`wrangler secret put CLAIM_KEY`) and on the one device
that started sync. Anyone holding it can open mailboxes on your relay and fill
its storage. Any other secret the relay ever needs is handled the same way:
`npx wrangler secret put NAME`, and for `wrangler dev`, `relay/.dev.vars`.

## Limits

The relay's own caps, per mailbox, answered as the protocol says:

- a bundle or invite over 16 MiB: `413`;
- more than 500 bundles waiting for one device: `429`;
- more than 256 MiB of bundles in all, or bundles for more than 16 devices:
  `507`;
- more than 4 watch sockets for one device, or 32 in all: the oldest is
  closed with code `4000`.

Bundles do not expire: one stays until the device it is for deletes it, and
the caps above are what bound storage. An invite goes after 7 days, and a
mailbox untouched for 180 days is forgotten, token and all — it is then
unclaimed, stores nothing, and needs the relay key to be claimed again.
Nothing here is a backup.

## Free-plan limits that matter

- **Requests: 100,000 a day** across Workers and Durable Objects. A device
  syncs on open, on change, when rung, and every five minutes while open —
  a few hundred a day each, well inside the limit.
- **Durable Object storage: 5 GB in total; 100,000 rows written a day.**
  Bundles are stored in 1 MiB chunks (a single SQLite value is capped near
  2 MB), so a 16 MiB bundle is 17 rows. The mailbox's last-used time is
  rewritten at most hourly rather than on every request, for the same reason.
  A mailbox nobody has claimed writes nothing at all.
- **WebSockets** use the hibernation API: an idle watch socket keeps no object
  in memory and costs nothing. The token is checked before the socket is
  accepted, and clients send nothing on it after; anything they do send is
  ignored.
- **Request bodies: 100 MB.** The relay's own limit, 16 MiB, is far below it.
