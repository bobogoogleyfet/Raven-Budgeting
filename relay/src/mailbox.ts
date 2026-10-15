// One sync group's mailbox: a Durable Object addressed by `idFromName(mailbox)`.
//
// It holds sealed bundles it cannot read, queued per recipient device, plus at
// most one invite, and rings any watching socket when something arrives. See
// docs/relay.md for the protocol; this file is that document's server half.
//
// Anyone can address a mailbox, so an unclaimed one stores nothing: no table,
// row or alarm exists until a request carrying the relay key claims it.

import { DurableObject } from "cloudflare:workers";
import { DEVICE, TooLarge, empty, json, readBody, release, text } from "./http";

const MIB = 1024 * 1024;
const DAY = 24 * 60 * 60 * 1000;

/** The largest bundle or invite accepted. */
export const MAX_BODY = 16 * MIB;
/**
 * Bundles are stored in pieces of this size. A single SQLite value in a
 * Durable Object is capped at about 2 MB, and a bundle may be 16 MiB.
 */
export const CHUNK = MIB;

// The mailbox's caps. They, not an expiry, are what bound its storage: a
// bundle stays until the device it is for deletes it. Each can be lowered
// through the environment, which only the tests do.
/** Bundles one device may have waiting. */
const INBOX_LIMIT = 500;
/** Bytes of bundles the whole mailbox may hold. */
const MAILBOX_BYTES = 256 * MIB;
/** Distinct devices the mailbox may hold bundles for. */
const RECIPIENT_LIMIT = 16;
/** Watch sockets one device may hold open; past it, its oldest is closed. */
const SOCKETS_PER_DEVICE = 4;
/** Watch sockets the whole mailbox may hold open; past it, the oldest is closed. */
const SOCKETS_PER_MAILBOX = 32;

export const KEEP_INVITE = 7 * DAY;
export const KEEP_MAILBOX = 180 * DAY;
/**
 * How stale `touched` may get before a request rewrites it. Writing it on
 * every request would double the writes of a pull, and the free plan counts
 * writes; to a 180-day clock, an hour is nothing.
 */
const TOUCH_EVERY = 60 * 60 * 1000;

/** Bundle ids: the arrival sequence, zero-padded so they also sort as strings. */
const ID = /^[0-9]{16}$/;
const INVITE = "invite";
const RING = JSON.stringify({ type: "inbox" });
/** The watch socket's subprotocol, and the prefix of the one carrying the token. */
const PROTOCOL = "raven.v1";
const BEARER = "bearer.";

/** What a watch socket remembers across hibernation: the order it was opened in. */
interface Attachment {
  n: number;
}

export class Mailbox extends DurableObject<Env> {
  private sql: SqlStorage;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    // No tables here: they are created by the claim, so that addressing a
    // mailbox nobody owns leaves nothing behind.
  }

  /**
   * Whether the mailbox has been claimed. Read-only: it asks sqlite_master
   * before touching a table, so asking about an unclaimed mailbox stores
   * nothing.
   */
  private claimed(): boolean {
    const hasTable =
      this.sql
        .exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'mailbox'")
        .toArray().length > 0;
    return hasTable && this.sql.exec("SELECT 1 FROM mailbox").toArray().length > 0;
  }

  private createTables(): void {
    // `owner` in `chunk` is a bundle's id or "invite": both are bodies, stored
    // the same way, and the two never collide because ids are all digits.
    //
    // AUTOINCREMENT, not a plain rowid, so a deleted bundle's id is never
    // handed out again: ids must keep sorting in arrival order even after
    // the newest bundle has been fetched and dropped.
    this.sql.exec(`
      CREATE TABLE IF NOT EXISTS mailbox (
        only       INTEGER PRIMARY KEY CHECK (only = 1),
        token_hash BLOB    NOT NULL,
        touched    INTEGER NOT NULL
      );
      CREATE TABLE IF NOT EXISTS bundle (
        seq       INTEGER PRIMARY KEY AUTOINCREMENT,
        recipient TEXT    NOT NULL,
        sender    TEXT    NOT NULL,
        size      INTEGER NOT NULL,
        at        INTEGER NOT NULL
      );
      CREATE INDEX IF NOT EXISTS bundle_recipient ON bundle (recipient, seq);
      CREATE TABLE IF NOT EXISTS invite (
        only   INTEGER PRIMARY KEY CHECK (only = 1),
        sender TEXT    NOT NULL,
        at     INTEGER NOT NULL
      );
      CREATE TABLE IF NOT EXISTS chunk (
        owner TEXT    NOT NULL,
        n     INTEGER NOT NULL,
        data  BLOB    NOT NULL,
        PRIMARY KEY (owner, n)
      );
    `);
  }

  async fetch(request: Request): Promise<Response> {
    const response = await this.answer(request);
    await release(request);
    return response;
  }

  private async answer(request: Request): Promise<Response> {
    const url = new URL(request.url);
    // The front door has already checked /v1/{mailbox}/; only the rest matters.
    const [, , , ...rest] = url.pathname.split("/");
    const [kind, arg, extra] = rest;
    if (extra !== undefined) return text(404, "not found");

    if (kind === "watch" && arg !== undefined) {
      if (request.method !== "GET") return text(405, "method not allowed");
      return this.watch(request, arg);
    }

    // Routed before the token is checked, so that a request for nothing
    // cannot be the one that claims a mailbox.
    const handler = this.route(request, kind, arg);
    if (handler instanceof Response) return handler;
    const refused = await this.authorize(request);
    if (refused !== null) return refused;
    return handler();
  }

  private route(
    request: Request,
    kind: string | undefined,
    arg: string | undefined,
  ): (() => Response | Promise<Response>) | Response {
    const method = request.method;
    if (kind === "inbox" && arg !== undefined) {
      if (!DEVICE.test(arg)) return text(400, "malformed device id");
      if (method === "POST") return () => this.post(request, arg);
      if (method === "GET") return () => this.list(arg);
      return text(405, "method not allowed");
    }
    if (kind === "bundle" && arg !== undefined) {
      if (!ID.test(arg)) return text(400, "malformed bundle id");
      if (method === "GET") return () => this.get(arg);
      if (method === "DELETE") return () => this.drop(arg);
      return text(405, "method not allowed");
    }
    if (kind === "invite" && arg === undefined) {
      if (method === "PUT") return () => this.putInvite(request);
      if (method === "GET") return () => this.getInvite();
      if (method === "DELETE") return () => this.dropInvite();
      return text(405, "method not allowed");
    }
    return text(404, "not found");
  }

  // ---- Bundles -------------------------------------------------------------

  private async post(request: Request, to: string): Promise<Response> {
    const from = request.headers.get("X-Raven-From");
    if (from === null || !DEVICE.test(from)) return text(400, "missing or malformed X-Raven-From");

    // Checked before the body is read, so a full mailbox is not sent 16 MiB
    // only to refuse it; a body is never empty, so it adds at least a byte.
    const early = this.refuse(to, 1);
    if (early !== null) return early;

    const body = await readBodyOr413(request);
    if (body instanceof Response) return body;

    // And again after the await: other posts may have run while the body was
    // arriving, and the caps are a promise about what is stored.
    const late = this.refuse(to, body.byteLength);
    if (late !== null) return late;

    const id = this.ctx.storage.transactionSync(() => {
      const seq = this.sql
        .exec<{ seq: number }>(
          "INSERT INTO bundle (recipient, sender, size, at) VALUES (?, ?, ?, ?) RETURNING seq",
          to,
          from,
          body.byteLength,
          Date.now(),
        )
        .one().seq;
      const id = formatId(seq);
      this.storeChunks(id, body);
      return id;
    });

    // Every socket here was authenticated before it was accepted.
    for (const ws of this.ctx.getWebSockets(to)) {
      try {
        ws.send(RING);
      } catch {
        // Already closing. The inbox is the record; the client will pull.
      }
    }
    return json(201, { id });
  }

  /** Why a bundle of `size` bytes for `to` may not be stored, or null if it may. */
  private refuse(to: string, size: number): Response | null {
    const waiting = this.waiting(to);
    if (waiting >= limit(this.env.INBOX_LIMIT, INBOX_LIMIT)) {
      return text(429, "too many bundles waiting");
    }
    const totals = this.sql
      .exec<{ bytes: number; recipients: number }>(
        "SELECT coalesce(sum(size), 0) AS bytes, count(DISTINCT recipient) AS recipients FROM bundle",
      )
      .one();
    if (waiting === 0 && totals.recipients >= limit(this.env.RECIPIENT_LIMIT, RECIPIENT_LIMIT)) {
      return text(507, "bundles waiting for too many devices");
    }
    if (totals.bytes + size > limit(this.env.MAILBOX_BYTES, MAILBOX_BYTES)) {
      return text(507, "mailbox full");
    }
    return null;
  }

  private list(device: string): Response {
    const rows = this.sql
      .exec<{ seq: number; sender: string; size: number; at: number }>(
        "SELECT seq, sender, size, at FROM bundle WHERE recipient = ? ORDER BY seq",
        device,
      )
      .toArray();
    return json(
      200,
      rows.map((r) => ({ id: formatId(r.seq), from: r.sender, size: r.size, at: r.at })),
    );
  }

  private get(id: string): Response {
    const found = this.sql.exec("SELECT 1 FROM bundle WHERE seq = ?", Number(id)).toArray().length > 0;
    if (!found) return text(404, "no such bundle");
    return this.body(id);
  }

  private drop(id: string): Response {
    this.ctx.storage.transactionSync(() => {
      this.sql.exec("DELETE FROM bundle WHERE seq = ?", Number(id));
      this.sql.exec("DELETE FROM chunk WHERE owner = ?", id);
    });
    return empty(204);
  }

  private waiting(device: string): number {
    return this.sql
      .exec<{ n: number }>("SELECT count(*) AS n FROM bundle WHERE recipient = ?", device)
      .one().n;
  }

  // ---- The invite ----------------------------------------------------------

  private async putInvite(request: Request): Promise<Response> {
    const from = request.headers.get("X-Raven-From");
    if (from === null || !DEVICE.test(from)) return text(400, "missing or malformed X-Raven-From");
    const body = await readBodyOr413(request);
    if (body instanceof Response) return body;

    this.ctx.storage.transactionSync(() => {
      this.sql.exec("DELETE FROM chunk WHERE owner = ?", INVITE);
      this.sql.exec(
        "INSERT OR REPLACE INTO invite (only, sender, at) VALUES (1, ?, ?)",
        from,
        Date.now(),
      );
      this.storeChunks(INVITE, body);
    });
    await this.schedule();
    return empty(204);
  }

  private getInvite(): Response {
    const found = this.sql.exec("SELECT 1 FROM invite").toArray().length > 0;
    if (!found) return text(404, "no invite");
    return this.body(INVITE);
  }

  private dropInvite(): Response {
    this.ctx.storage.transactionSync(() => {
      this.sql.exec("DELETE FROM invite");
      this.sql.exec("DELETE FROM chunk WHERE owner = ?", INVITE);
    });
    return empty(204);
  }

  // ---- Bodies --------------------------------------------------------------

  private storeChunks(owner: string, body: Uint8Array): void {
    for (let n = 0, at = 0; at < body.byteLength; n++, at += CHUNK) {
      this.sql.exec(
        "INSERT INTO chunk (owner, n, data) VALUES (?, ?, ?)",
        owner,
        n,
        body.slice(at, at + CHUNK).buffer,
      );
    }
  }

  private body(owner: string): Response {
    const parts = this.sql
      .exec<{ data: ArrayBuffer }>("SELECT data FROM chunk WHERE owner = ? ORDER BY n", owner)
      .toArray()
      .map((r) => r.data);
    return new Response(new Blob(parts), {
      status: 200,
      headers: { "Content-Type": "application/octet-stream" },
    });
  }

  // ---- The token and the claim ---------------------------------------------

  /**
   * Null if the request may go ahead, claiming the mailbox first if it is
   * unclaimed and the request carries the relay key; otherwise the refusal.
   * Nothing is written for a request that is refused.
   */
  private async authorize(request: Request): Promise<Response | null> {
    const token = bearer(request);
    if (token === null || !TOKEN.test(token)) return this.unauthorized(request);
    if (this.claimed()) return (await this.check(token)) ? null : this.unauthorized(request);

    const key = request.headers.get("X-Raven-Claim");
    if (key === null) return this.unauthorized(request);
    // Every claim counts against the rate limit, not only a failed one: the
    // key is what would be guessed.
    if (!(await allowed(this.env, request))) return text(429, "too many attempts");
    if (!(await claimKeyMatches(key, this.env.CLAIM_KEY))) return text(403, "claim refused");
    const hash = await sha256(token);

    // Looked at again after the awaits, and claimed without another in
    // between: a second claim may have landed while this one was hashing,
    // and two different tokens must not both come away owning the mailbox.
    if (this.claimed()) return (await this.check(token)) ? null : text(401, "unauthorized");
    this.ctx.storage.transactionSync(() => {
      this.createTables();
      this.sql.exec(
        "INSERT INTO mailbox (only, token_hash, touched) VALUES (1, ?, ?)",
        hash,
        Date.now(),
      );
    });
    await this.schedule();
    return null;
  }

  /** A 401, or a 429 once the caller's address has failed too often. */
  private async unauthorized(request: Request): Promise<Response> {
    if (!(await allowed(this.env, request))) return text(429, "too many attempts");
    return text(401, "unauthorized");
  }

  /**
   * Whether `token` opens this claimed mailbox. Only its hash is kept, so the
   * stored row is no use to anyone who reads it.
   */
  private async check(token: string): Promise<boolean> {
    const hash = await sha256(token);
    // Read after the await, so the row is the current one.
    const row = this.claimed()
      ? this.sql
          .exec<{ token_hash: ArrayBuffer; touched: number }>("SELECT token_hash, touched FROM mailbox")
          .toArray()[0]
      : undefined;
    if (row === undefined) return false;
    // Both sides are 32-byte digests, so the lengths match and the
    // comparison takes the same time whatever the token.
    if (!crypto.subtle.timingSafeEqual(hash, row.token_hash)) return false;
    const now = Date.now();
    if (now - row.touched > TOUCH_EVERY) this.sql.exec("UPDATE mailbox SET touched = ?", now);
    return true;
  }

  // ---- Watching ------------------------------------------------------------

  /**
   * Open a watch socket. A browser cannot set a header on a WebSocket, so
   * there the token comes as the subprotocol `bearer.{token}` beside
   * `raven.v1`. A native client sends it as `Authorization: Bearer` instead,
   * because `dart:io` follows redirects on a socket and copies the
   * subprotocols to wherever it is sent, but drops `Authorization` when the
   * redirect leaves the origin. Either way it is checked before the upgrade:
   * an unauthenticated socket is never held open.
   */
  private async watch(request: Request, device: string): Promise<Response> {
    if (!DEVICE.test(device)) return text(400, "malformed device id");
    if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      return text(400, "expected a WebSocket upgrade");
    }
    const offered = (request.headers.get("Sec-WebSocket-Protocol") ?? "")
      .split(",")
      .map((p) => p.trim());
    const token =
      offered.find((p) => p.startsWith(BEARER))?.slice(BEARER.length) ?? bearer(request) ?? undefined;
    if (!offered.includes(PROTOCOL) || token === undefined || !TOKEN.test(token)) {
      return this.unauthorized(request);
    }
    // A socket never claims: an unclaimed mailbox has no token to match.
    if (!this.claimed() || !(await this.check(token))) return this.unauthorized(request);

    const pair = new WebSocketPair();
    const [client, server] = [pair[0], pair[1]];
    const n = Math.max(0, ...this.ctx.getWebSockets().map((ws) => attachment(ws).n)) + 1;
    // Accepted through the hibernation API, tagged with the device it watches
    // for, so an idle socket costs nothing and `post` can find it by tag.
    this.ctx.acceptWebSocket(server, [device]);
    server.serializeAttachment({ n } satisfies Attachment);
    closeOldest(this.ctx.getWebSockets(device), limit(this.env.SOCKETS_PER_DEVICE, SOCKETS_PER_DEVICE));
    closeOldest(this.ctx.getWebSockets(), limit(this.env.SOCKETS_PER_MAILBOX, SOCKETS_PER_MAILBOX));
    return new Response(null, {
      status: 101,
      webSocket: client,
      headers: { "Sec-WebSocket-Protocol": PROTOCOL },
    });
  }

  async webSocketMessage(): Promise<void> {
    // The client has nothing to say: the socket is only a doorbell, and it
    // was authenticated before it opened. Whatever it sends is ignored.
  }

  async webSocketClose(ws: WebSocket, code: number, reason: string): Promise<void> {
    // Complete the closing handshake. Codes like 1005 ("none given") cannot
    // be sent back, so fall back to a plain close.
    try {
      ws.close(code, reason);
    } catch {
      try {
        ws.close();
      } catch {
        // Already closed.
      }
    }
  }

  // ---- Keeping -------------------------------------------------------------

  /**
   * Make sure an alarm is set no later than the earliest thing due to expire.
   *
   * An alarm that fires early does no harm — it deletes nothing that is not
   * due and sets the next one — so this only ever pulls the alarm earlier.
   * That keeps the common case (a fetch, a list) free of alarm writes.
   */
  private async schedule(): Promise<void> {
    const due = this.nextDue();
    if (due === null) return;
    const current = await this.ctx.storage.getAlarm();
    if (current === null || current > due) await this.ctx.storage.setAlarm(due);
  }

  /** Bundles never expire; only the invite and the mailbox itself do. */
  private nextDue(): number | null {
    if (!this.claimed()) return null;
    const row = this.sql
      .exec<{ mailbox: number | null; invite: number | null }>(
        `SELECT (SELECT touched FROM mailbox) AS mailbox,
                (SELECT at FROM invite)        AS invite`,
      )
      .one();
    const due = [
      row.mailbox === null ? null : row.mailbox + KEEP_MAILBOX,
      row.invite === null ? null : row.invite + KEEP_INVITE,
    ].filter((d): d is number => d !== null);
    return due.length === 0 ? null : Math.min(...due);
  }

  async alarm(): Promise<void> {
    if (!this.claimed()) return;
    const now = Date.now();
    const touched = this.sql.exec<{ touched: number }>("SELECT touched FROM mailbox").one().touched;

    if (touched + KEEP_MAILBOX <= now) {
      // Forgotten entirely, token included: the mailbox is unclaimed again,
      // and the next device to use this address must claim it with the relay
      // key. Sockets are let go too — whatever they were authorised against
      // no longer exists. No tables are recreated: an unclaimed mailbox
      // stores nothing.
      for (const ws of this.ctx.getWebSockets()) {
        try {
          ws.close(1000, "mailbox expired");
        } catch {
          // Already closed.
        }
      }
      await this.ctx.storage.deleteAlarm();
      await this.ctx.storage.deleteAll();
      return;
    }

    const inviteGone =
      this.sql.exec("DELETE FROM invite WHERE at + ? <= ? RETURNING 1", KEEP_INVITE, now).toArray()
        .length > 0;
    if (inviteGone) this.sql.exec("DELETE FROM chunk WHERE owner = ?", INVITE);

    const due = this.nextDue();
    if (due !== null) await this.ctx.storage.setAlarm(due);
  }
}

const TOKEN = /^[0-9a-f]{64}$/;

function bearer(request: Request): string | null {
  const header = request.headers.get("Authorization");
  const match = header === null ? null : /^Bearer (\S+)$/.exec(header);
  return match ? match[1] : null;
}

/**
 * Whether `offered` is the relay key. Fails closed: with no CLAIM_KEY set,
 * nothing matches. Both are hashed first so the constant-time comparison is
 * between equal lengths, and says nothing about the key's.
 */
async function claimKeyMatches(offered: string, key: string | undefined): Promise<boolean> {
  if (key === undefined || key === "") return false;
  const [a, b] = await Promise.all([sha256(offered), sha256(key)]);
  return crypto.subtle.timingSafeEqual(a, b);
}

async function sha256(value: string): Promise<ArrayBuffer> {
  return crypto.subtle.digest("SHA-256", new TextEncoder().encode(value));
}

/**
 * Whether the caller may make another claim or failed attempt, by the
 * RATE_LIMIT binding keyed on the caller's address. Without the binding, or
 * outside Cloudflare where there is no CF-Connecting-IP, nothing is limited.
 */
async function allowed(env: Env, request: Request): Promise<boolean> {
  const ip = request.headers.get("CF-Connecting-IP");
  if (env.RATE_LIMIT === undefined || ip === null) return true;
  return (await env.RATE_LIMIT.limit({ key: ip })).success;
}

/** A cap from the environment, or its production value when unset. */
function limit(configured: string | undefined, fallback: number): number {
  return Number(configured) || fallback;
}

/** Close the oldest of `sockets` until no more than `max` are open. */
function closeOldest(sockets: WebSocket[], max: number): void {
  const open = sockets
    .filter((ws) => ws.readyState === WebSocket.OPEN)
    .sort((a, b) => attachment(a).n - attachment(b).n);
  for (const ws of open.slice(0, Math.max(0, open.length - max))) {
    try {
      ws.close(4000, "replaced");
    } catch {
      // Already closing.
    }
  }
}

function formatId(seq: number): string {
  return String(seq).padStart(16, "0");
}

function attachment(ws: WebSocket): Attachment {
  return (ws.deserializeAttachment() as Attachment | null) ?? { n: 0 };
}

async function readBodyOr413(request: Request): Promise<Uint8Array | Response> {
  try {
    const body = await readBody(request, MAX_BODY);
    // A sealed bundle is never empty; an empty one is a client bug, and
    // storing it would hand the peer something that cannot open.
    if (body.byteLength === 0) return text(400, "empty body");
    return body;
  } catch (e) {
    if (e instanceof TooLarge) return text(413, "body over 16 MiB");
    throw e;
  }
}
