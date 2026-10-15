import { env, exports } from "cloudflare:workers";

function hex(bytes: number): string {
  return Array.from(crypto.getRandomValues(new Uint8Array(bytes)), (b) =>
    b.toString(16).padStart(2, "0"),
  ).join("");
}

/** A fresh mailbox address, so no test sees another's state. */
export const newMailbox = () => hex(16);
export const newToken = () => hex(32);
export const newDevice = () => crypto.randomUUID();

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

/** The device's side of the protocol, for one mailbox and token. */
export function client(mailbox: string, token: string) {
  const auth = { Authorization: `Bearer ${token}` };
  const base = `/v1/${mailbox}`;
  return {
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

export interface Listed {
  id: string;
  from: string;
  size: number;
  at: number;
}
