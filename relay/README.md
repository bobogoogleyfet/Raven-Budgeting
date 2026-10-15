# relay

The sync relay: a Cloudflare Worker with one SQLite-backed Durable Object per
mailbox, holding sealed bundles for devices that cannot reach each other
directly. It cannot read what it holds. The protocol is
[docs/relay.md](../docs/relay.md); this directory is its server half, and
whoever owns the books runs their own copy on Cloudflare's free plan.

```
src/index.ts    the front door: CORS, /v1/health, finding the mailbox
src/mailbox.ts  the Durable Object: token, queue, invite, watch sockets, expiry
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

## Deploying

```sh
npx wrangler login     # once; opens a browser
npx wrangler deploy
```

It deploys to `https://raven-relay.<your-subdomain>.workers.dev`; that URL is
what the app is given. Nothing else needs creating — the Durable Object class
is declared by the migration in `wrangler.toml`.

To limit which web pages may call it, set `ALLOWED_ORIGINS` to a
comma-separated list, either in `wrangler.toml` under `[vars]` or in the
dashboard (Workers → raven-relay → Settings → Variables). Left empty, any
origin is allowed. That is safe — there are no cookies, and every request
still needs the token — and only the web build of the app is affected:
native clients send no Origin and are never limited.

## What stays out of this repository

The repository is public. Nothing in it identifies a Cloudflare account:
`wrangler.toml` has no `account_id`, zone, route or custom domain, and
`wrangler deploy` uses the credentials `wrangler login` keeps in your home
directory. `.wrangler/`, `.dev.vars*` and `.env*` are ignored.

The relay has no secrets of its own today. If it ever needs one, set it with
`npx wrangler secret put NAME`, never in a file here; for `wrangler dev`, put
it in `relay/.dev.vars`, which is ignored.

## Free-plan limits that matter

- **Requests: 100,000 a day** across Workers and Durable Objects. A device
  syncs on open, on change, when rung, and every five minutes while open —
  a few hundred a day each, well inside the limit.
- **Durable Object storage: 5 GB in total; 100,000 rows written a day.**
  Bundles are stored in 1 MiB chunks (a single SQLite value is capped near
  2 MB), so a 16 MiB bundle is 17 rows. The mailbox's last-used time is
  rewritten at most hourly rather than on every request, for the same reason.
- **WebSockets** use the hibernation API: an idle watch socket keeps no object
  in memory and costs nothing. Incoming socket messages count as requests
  (at 20 to 1); a client sends only one, its token.
- **Request bodies: 100 MB.** The relay's own limit, 16 MiB, is far below it.

Nothing here is a backup: unfetched bundles go after 30 days, an invite after
7, and a mailbox untouched for 180 days is forgotten, token and all.
