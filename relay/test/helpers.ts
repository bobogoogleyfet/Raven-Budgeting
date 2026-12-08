import { runInDurableObject } from "cloudflare:test";
import { env, exports } from "cloudflare:workers";
import { expect } from "vitest";

function hex(bytes: number): string {
  return Array.from(crypto.getRandomValues(new Uint8Array(bytes)), (b) =>
    b.toString(16).padStart(2, "0"),
  ).join("");
}

/** A fresh mailbox address, so no test sees another's state. */
export const newMailbox = () => hex(16);
export const newToken = () => hex(32);
export const newDevice = () => crypto.randomUUID();

/** The relay key the Worker under test was given (vitest.config.ts). */
export const claimKey = () => env.CLAIM_KEY!;

export function relay(path: string, init?: RequestInit): Promise<Response> {
  return exports.default.fetch(new Request(`https://relay.test${path}`, init));
}

export function stub(mailbox: string) {
  return env.MAILBOX.get(env.MAILBOX.idFromName(mailbox));
}

export function bytes(length: number, seed = 1): Uint8Array {
  const out = new Uint8Array(length);
  let x = seed;
  for (let i = 0; i < length; i++) {
    x = (x * 1103515245 + 12345) >>> 0;
    out[i] = x >>> 24;
  }
  return out;
}

/**
 * The device's side of the protocol, for one mailbox and token. With `claim`,
 * every request carries it as X-Raven-Claim, as the device that starts sync
 * sends the relay key.
 */
export function client(mailbox: string, token: string, claim?: string) {
  const auth: Record<string, string> = { Authorization: `Bearer ${token}` };
  if (claim !== undefined) auth["X-Raven-Claim"] = claim;
  const base = `/v1/${mailbox}`;
  return {
    mailbox,
    token,
    post: (to: string, from: string, body: Uint8Array) =>
      relay(`${base}/inbox/${to}`, {
        method: "POST",
        headers: { ...auth, "X-Raven-From": from, "Content-Type": "application/octet-stream" },
        body,
      }),
    list: (device: string) => relay(`${base}/inbox/${device}`, { headers: auth }),
    get: (id: string) => relay(`${base}/bundle/${id}`, { headers: auth }),
    drop: (id: string) => relay(`${base}/bundle/${id}`, { method: "DELETE", headers: auth }),
    putInvite: (from: string, body: Uint8Array) =>
      relay(`${base}/invite`, { method: "PUT", headers: { ...auth, "X-Raven-From": from }, body }),
    getInvite: () => relay(`${base}/invite`, { headers: auth }),
    dropInvite: () => relay(`${base}/invite`, { method: "DELETE", headers: auth }),
  };
}

/** A fresh mailbox, claimed with the relay key; the client sends no key after. */
export async function claimed(mailbox = newMailbox(), token = newToken()) {
  const res = await client(mailbox, token, claimKey()).list(newDevice());
  expect(res.status).toBe(200);
  // Read to the end: an unread body keeps the request open, and an object
  // with a request open cannot be evicted.
  await res.arrayBuffer();
  return client(mailbox, token);
}

/** The user tables in a mailbox's database, and whether an alarm is set. */
export function stored(mailbox: string) {
  return runInDurableObject(stub(mailbox), async (_, state) => ({
    tables: state.storage.sql
      .exec<{ name: string }>(
        "SELECT name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' AND name NOT LIKE '_cf_%'",
      )
      .toArray()
      .map((r) => r.name),
    alarm: await state.storage.getAlarm(),
    size: state.storage.sql.databaseSize,
  }));
}

export interface Listed {
  id: string;
  from: string;
  size: number;
  at: number;
}
