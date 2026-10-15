// One sync group's mailbox: a Durable Object addressed by `idFromName(mailbox)`.
//
// It holds sealed bundles it cannot read, queued per recipient device, plus at
// most one invite, and rings any watching socket when something arrives. See
// docs/relay.md for the protocol; this file is that document's server half.

import { DurableObject } from "cloudflare:workers";
import { DEVICE, TooLarge, empty, json, readBody, text } from "./http";

const MIB = 1024 * 1024;
const DAY = 24 * 60 * 60 * 1000;

/** The largest bundle or invite accepted. */
export const MAX_BODY = 16 * MIB;
/**
 * Bundles are stored in pieces of this size. A single SQLite value in a
 * Durable Object is capped at about 2 MB, and a bundle may be 16 MiB.
 */
export const CHUNK = MIB;
const INBOX_LIMIT = 500;

export const KEEP_BUNDLE = 30 * DAY;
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

/** What a watch socket remembers across hibernation. */
interface Attachment {
  authed: boolean;
}

export class Mailbox extends DurableObject<Env> {
  private sql: SqlStorage;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    this.createTables();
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
        at        INTEGER NOT NULL,
        kept      INTEGER NOT NULL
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
    const url = new URL(request.url);
    // The front door has already checked /v1/{mailbox}/; only the rest matters.
    const [, , , ...rest] = url.pathname.split("/");
    const [kind, arg, extra] = rest;
    if (extra !== undefined) return text(404, "not found");

    // The watch socket authenticates by its first message, not a header,
    // because a browser cannot set one on a WebSocket.
    if (kind === "watch" && arg !== undefined) {
      if (request.method !== "GET") return text(405, "method not allowed");
      return this.watch(request, arg);
    }

    // Routed before the token is checked, so that a request for nothing
    // cannot be the one that claims a mailbox.
    const handler = this.route(request, kind, arg);
    if (handler instanceof Response) return handler;
    if (!(await this.authorize(bearer(request)))) return text(401, "unauthorized");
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

    const limit = Number(this.env.INBOX_LIMIT) || INBOX_LIMIT;
    if (this.waiting(to) >= limit) return text(429, "too many bundles waiting");

    const body = await readBodyOr413(request);
    if (body instanceof Response) return body;

    // Checked again after the await: other posts may have run while the body
    // was arriving, and the limit is a promise about what is stored.
    if (this.waiting(to) >= limit) return text(429, "too many bundles waiting");

    const now = Date.now();
    const id = this.ctx.storage.transactionSync(() => {
      const seq = this.sql
        .exec<{ seq: number }>(
          "INSERT INTO bundle (recipient, sender, size, at, kept) VALUES (?, ?, ?, ?, ?) RETURNING seq",
          to,
          from,
          body.byteLength,
          now,
          now,
        )
        .one().seq;
      const id = formatId(seq);
      this.storeChunks(id, body);
      return id;
    });
    await this.schedule();

    for (const ws of this.ctx.getWebSockets(to)) {
      if (!attachment(ws).authed) continue;
      try {
        ws.send(RING);
      } catch {
        // Already closing. The inbox is the record; the client will pull.
      }
    }
    return json(201, { id });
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
    const seq = Number(id);
    const found = this.sql.exec("SELECT 1 FROM bundle WHERE seq = ?", seq).toArray().length > 0;
    if (!found) return text(404, "no such bundle");
    // "A bundle nobody has fetched in 30 days": a fetch restarts the clock.
    // That matters for one that fails to open on the device — it is left in
    // place to be reported, and should not quietly vanish while it is.
    this.sql.exec("UPDATE bundle SET kept = ? WHERE seq = ?", Date.now(), seq);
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

  // ---- The token -----------------------------------------------------------

  /**
   * Whether `token` opens this mailbox, claiming the mailbox for it if nobody
   * has yet. Only its hash is kept, so the stored row is no use to anyone
   * who reads it.
   */
  private async authorize(token: string | null): Promise<boolean> {
    if (token === null || !TOKEN.test(token)) return false;
    // Hashed before looking anything up: the claim below must not be split
    // by an await, or two first requests with different tokens could both
    // see an empty mailbox and both believe they own it.
    const hash = await sha256(token);
    const now = Date.now();
    const row = this.sql
      .exec<{ token_hash: ArrayBuffer; touched: number }>("SELECT token_hash, touched FROM mailbox")
      .toArray()[0];
    if (row === undefined) {
      this.sql.exec("INSERT INTO mailbox (only, token_hash, touched) VALUES (1, ?, ?)", hash, now);
      await this.schedule();
      return true;
    }
    // Both sides are 32-byte digests, so the lengths match and the
    // comparison takes the same time whatever the token.
    if (!crypto.subtle.timingSafeEqual(hash, row.token_hash)) return false;
    if (now - row.touched > TOUCH_EVERY) this.sql.exec("UPDATE mailbox SET touched = ?", now);
    return true;
  }

  // ---- Watching ------------------------------------------------------------

  private watch(request: Request, device: string): Response {
    if (!DEVICE.test(device)) return text(400, "malformed device id");
    if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      return text(400, "expected a WebSocket upgrade");
    }
    const pair = new WebSocketPair();
    const [client, server] = [pair[0], pair[1]];
    // Accepted through the hibernation API, tagged with the device it watches
    // for, so an idle socket costs nothing and `post` can find it by tag.
    this.ctx.acceptWebSocket(server, [device]);
    server.serializeAttachment({ authed: false } satisfies Attachment);
    return new Response(null, { status: 101, webSocket: client });
  }

  async webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): Promise<void> {
    // After the token, the client has nothing to say; anything else it sends
    // is ignored rather than treated as a reason to hang up.
    if (attachment(ws).authed) return;
    let token: string | null = null;
    if (typeof message === "string") {
      try {
        const parsed: unknown = JSON.parse(message);
        if (typeof parsed === "object" && parsed !== null && "token" in parsed) {
          const t = (parsed as { token: unknown }).token;
          if (typeof t === "string") token = t;
        }
      } catch {
        // Not JSON: not a token either.
      }
    }
    if (await this.authorize(token)) {
      ws.serializeAttachment({ authed: true } satisfies Attachment);
    } else {
      ws.close(4401, "unauthorized");
    }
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

  private nextDue(): number | null {
    const row = this.sql
      .exec<{ mailbox: number | null; bundle: number | null; invite: number | null }>(
        `SELECT (SELECT touched FROM mailbox) AS mailbox,
                (SELECT min(kept) FROM bundle) AS bundle,
                (SELECT at FROM invite)        AS invite`,
      )
      .one();
    const due = [
      row.mailbox === null ? null : row.mailbox + KEEP_MAILBOX,
      row.bundle === null ? null : row.bundle + KEEP_BUNDLE,
      row.invite === null ? null : row.invite + KEEP_INVITE,
    ].filter((d): d is number => d !== null);
    return due.length === 0 ? null : Math.min(...due);
  }

  async alarm(): Promise<void> {
    const now = Date.now();
    const touched = this.sql
      .exec<{ touched: number }>("SELECT touched FROM mailbox")
      .toArray()[0]?.touched;

    if (touched !== undefined && touched + KEEP_MAILBOX <= now) {
      // Forgotten entirely, token included: the next device to use this
      // address claims it afresh. Sockets are let go too — whatever they
      // were authorised against no longer exists.
      for (const ws of this.ctx.getWebSockets()) {
        try {
          ws.close(1000, "mailbox expired");
        } catch {
          // Already closed.
        }
      }
      await this.ctx.storage.deleteAlarm();
      await this.ctx.storage.deleteAll();
      // deleteAll drops the tables too, but this instance lives on and will
      // not run its constructor again.
      this.createTables();
      return;
    }

    this.ctx.storage.transactionSync(() => {
      this.sql.exec(
        `DELETE FROM chunk WHERE owner IN
           (SELECT printf('%016d', seq) FROM bundle WHERE kept + ? <= ?)`,
        KEEP_BUNDLE,
        now,
      );
      this.sql.exec("DELETE FROM bundle WHERE kept + ? <= ?", KEEP_BUNDLE, now);
      const inviteGone = this.sql
        .exec("DELETE FROM invite WHERE at + ? <= ? RETURNING 1", KEEP_INVITE, now)
        .toArray().length > 0;
      if (inviteGone) this.sql.exec("DELETE FROM chunk WHERE owner = ?", INVITE);
    });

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

async function sha256(token: string): Promise<ArrayBuffer> {
  return crypto.subtle.digest("SHA-256", new TextEncoder().encode(token));
}

function formatId(seq: number): string {
  return String(seq).padStart(16, "0");
}

function attachment(ws: WebSocket): Attachment {
  return (ws.deserializeAttachment() as Attachment | null) ?? { authed: false };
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
