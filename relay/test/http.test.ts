import { runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import {
  type Listed,
  bytes,
  claimKey,
  claimed,
  client,
  newDevice,
  newMailbox,
  newToken,
  relay,
  stored,
  stub,
} from "./helpers";

describe("claiming", () => {
  it("answers the health check without a token", async () => {
    const res = await relay("/v1/health");
    expect(res.status).toBe(200);
    expect(await res.text()).toBe("ok");
  });

  it("lets a token with the relay key claim a mailbox and refuses any other after", async () => {
    const mailbox = newMailbox();
    const token = newToken();
    const device = newDevice();
    expect((await client(mailbox, token, claimKey()).list(device)).status).toBe(200);
    // Claimed: the token alone opens it now, and the key changes nothing.
    expect((await client(mailbox, token).list(device)).status).toBe(200);

    const stranger = client(mailbox, newToken());
    expect((await stranger.list(device)).status).toBe(401);
    expect((await stranger.post(device, newDevice(), bytes(10))).status).toBe(401);
    // Not even with the key: a claimed mailbox is not claimed again.
    const keyed = client(mailbox, newToken(), claimKey());
    expect((await keyed.list(device)).status).toBe(401);
  });

  it("lets go of the body of an upload it refuses, so the next request is unharmed", async () => {
    const device = newDevice();
    const refused = client(newMailbox(), newToken(), "wrong");
    expect((await refused.putInvite(device, bytes(2 * 1024 * 1024))).status).toBe(403);
    const malformed = await relay(`/v1/not-a-mailbox/invite`, { method: "PUT", body: bytes(1024) });
    expect(malformed.status).toBe(400);
    expect((await client(newMailbox(), newToken(), claimKey()).list(device)).status).toBe(200);
  });

  it("answers 401 to a token without the key on an unclaimed mailbox", async () => {
    const mailbox = newMailbox();
    expect((await client(mailbox, newToken()).list(newDevice())).status).toBe(401);
    expect((await stored(mailbox)).tables).toEqual([]);
  });

  it("refuses a claim with a wrong or empty key with 403", async () => {
    const mailbox = newMailbox();
    const device = newDevice();
    expect((await client(mailbox, newToken(), "wrong").list(device)).status).toBe(403);
    expect((await client(mailbox, newToken(), "").list(device)).status).toBe(403);
    expect((await client(mailbox, newToken(), `${claimKey()}x`).list(device)).status).toBe(403);
    // Still unclaimed, so the right key takes it.
    await claimed(mailbox);
  });

  it("refuses every claim when no CLAIM_KEY is configured", async () => {
    const mailbox = newMailbox();
    const req = (key: string) =>
      new Request(`https://relay.test/v1/${mailbox}/inbox/${newDevice()}`, {
        headers: { Authorization: `Bearer ${newToken()}`, "X-Raven-Claim": key },
      });
    const statuses = await runInDurableObject(stub(mailbox), async (instance) => {
      // The same object, with a relay that was never given a key.
      const self = instance as unknown as { env: Env };
      const configured = self.env;
      const out: number[] = [];
      for (const unset of [undefined, ""]) {
        self.env = { ...configured, CLAIM_KEY: unset };
        for (const key of ["", "undefined", claimKey()]) out.push((await instance.fetch(req(key))).status);
      }
      self.env = configured;
      return out;
    });
    expect(statuses).toEqual([403, 403, 403, 403, 403, 403]);
    expect((await stored(mailbox)).tables).toEqual([]);
  });

  it("refuses a missing or malformed token without claiming", async () => {
    const mailbox = newMailbox();
    const device = newDevice();
    expect(
      (await relay(`/v1/${mailbox}/inbox/${device}`, { headers: { "X-Raven-Claim": claimKey() } }))
        .status,
    ).toBe(401);
    expect((await client(mailbox, "not-hex", claimKey()).list(device)).status).toBe(401);
    await claimed(mailbox);
  });

  it("does not let a request for an unknown path claim the mailbox", async () => {
    const mailbox = newMailbox();
    const res = await relay(`/v1/${mailbox}/nothing`, {
      headers: { Authorization: `Bearer ${newToken()}`, "X-Raven-Claim": claimKey() },
    });
    expect(res.status).toBe(404);
    await claimed(mailbox);
  });

  it("stores nothing for an unclaimed mailbox, whatever is asked of it", async () => {
    const mailbox = newMailbox();
    const [me, peer] = [newDevice(), newDevice()];
    const tokenOnly = client(mailbox, newToken());
    const wrongKey = client(mailbox, newToken(), "wrong");
    const noToken = { headers: { "X-Raven-From": me } };
    const answers = [
      await tokenOnly.post(peer, me, bytes(100)),
      await tokenOnly.list(peer),
      await tokenOnly.get("0000000000000001"),
      await tokenOnly.drop("0000000000000001"),
      await tokenOnly.putInvite(me, bytes(100)),
      await tokenOnly.getInvite(),
      await tokenOnly.dropInvite(),
      await wrongKey.post(peer, me, bytes(100)),
      await wrongKey.putInvite(me, bytes(100)),
      await relay(`/v1/${mailbox}/inbox/${peer}`, { method: "POST", body: bytes(10), ...noToken }),
      await relay(`/v1/${mailbox}/watch/${peer}`, {
        headers: { Upgrade: "websocket", "Sec-WebSocket-Protocol": `raven.v1, bearer.${newToken()}` },
      }),
    ];
    expect(answers.map((r) => r.status)).toEqual([401, 401, 401, 401, 401, 401, 401, 403, 403, 401, 401]);

    const after = await stored(mailbox);
    expect(after.tables).toEqual([]);
    expect(after.alarm).toBeNull();
    // The same size as a database nothing was ever written to.
    expect(after.size).toBe((await stored(newMailbox())).size);
  });

  it("rejects a malformed mailbox or device id", async () => {
    const token = newToken();
    expect((await client("ABC", token).list(newDevice())).status).toBe(400);
    expect((await client(newMailbox().toUpperCase(), token).list(newDevice())).status).toBe(400);
    expect((await client(newMailbox(), token).list("not-a-uuid")).status).toBe(400);
    const res = await (await claimed()).post(newDevice(), "nope", bytes(4));
    expect(res.status).toBe(400);
  });
});

describe("bundles", () => {
  it("round-trips post, list, get and delete, oldest first", async () => {
    const c = await claimed();
    const [me, peer, other] = [newDevice(), newDevice(), newDevice()];

    const ids: string[] = [];
    for (let i = 0; i < 3; i++) {
      const res = await c.post(peer, me, bytes(100 + i, i + 1));
      expect(res.status).toBe(201);
      ids.push(((await res.json()) as { id: string }).id);
    }
    expect((await c.post(other, me, bytes(5))).status).toBe(201);
    expect([...ids].sort()).toEqual(ids);

    const listed = (await (await c.list(peer)).json()) as Listed[];
    expect(listed.map((l) => l.id)).toEqual(ids);
    expect(listed.map((l) => l.size)).toEqual([100, 101, 102]);
    expect(listed.every((l) => l.from === me && typeof l.at === "number")).toBe(true);

    const got = await c.get(ids[1]);
    expect(got.status).toBe(200);
    expect(got.headers.get("Content-Type")).toBe("application/octet-stream");
    expect(new Uint8Array(await got.arrayBuffer())).toEqual(bytes(101, 2));

    expect((await c.drop(ids[1])).status).toBe(204);
    expect((await c.get(ids[1])).status).toBe(404);
    const after = (await (await c.list(peer)).json()) as Listed[];
    expect(after.map((l) => l.id)).toEqual([ids[0], ids[2]]);
  });

  it("keeps ids in arrival order after the newest is deleted", async () => {
    const c = await claimed();
    const [me, peer] = [newDevice(), newDevice()];
    const first = ((await (await c.post(peer, me, bytes(1))).json()) as { id: string }).id;
    await c.drop(first);
    const second = ((await (await c.post(peer, me, bytes(1))).json()) as { id: string }).id;
    expect(second > first).toBe(true);
  });

  it("round-trips a body spanning several chunks byte for byte", async () => {
    const c = await claimed();
    const [me, peer] = [newDevice(), newDevice()];
    const body = bytes(2 * 1024 * 1024 + 12345, 7);
    const res = await c.post(peer, me, body);
    expect(res.status).toBe(201);
    const { id } = (await res.json()) as { id: string };
    const got = new Uint8Array(await (await c.get(id)).arrayBuffer());
    expect(got.byteLength).toBe(body.byteLength);
    expect(got).toEqual(body);
  });

  it("accepts 16 MiB exactly and refuses a byte more with 413", async () => {
    const c = await claimed();
    const [me, peer] = [newDevice(), newDevice()];
    const limit = 16 * 1024 * 1024;
    expect((await c.post(peer, me, bytes(limit + 1))).status).toBe(413);
    expect((await c.post(peer, me, bytes(limit))).status).toBe(201);
    expect(((await (await c.list(peer)).json()) as Listed[]).length).toBe(1);
  });

  it("refuses a post past the queue limit with 429, per device", async () => {
    // The tests run with INBOX_LIMIT=5 (vitest.config.ts); production is 500.
    const c = await claimed();
    const [me, peer, other] = [newDevice(), newDevice(), newDevice()];
    for (let i = 0; i < 5; i++) expect((await c.post(peer, me, bytes(1))).status).toBe(201);
    expect((await c.post(peer, me, bytes(1))).status).toBe(429);
    expect((await c.post(other, me, bytes(1))).status).toBe(201);

    const [oldest] = (await (await c.list(peer)).json()) as Listed[];
    await c.drop(oldest.id);
    expect((await c.post(peer, me, bytes(1))).status).toBe(201);
  });

  it("refuses a post past the mailbox's byte cap with 507", async () => {
    // MAILBOX_BYTES is 20 MiB under test; production is 256 MiB.
    const c = await claimed();
    const [me, peer, other] = [newDevice(), newDevice(), newDevice()];
    const cap = 20 * 1024 * 1024;
    const { id } = (await (await c.post(peer, me, bytes(16 * 1024 * 1024))).json()) as { id: string };
    expect((await c.post(other, me, bytes(cap - 16 * 1024 * 1024))).status).toBe(201);
    // Full to the byte: one more is refused, for any device.
    expect((await c.post(other, me, bytes(1))).status).toBe(507);
    expect((await c.post(peer, me, bytes(1))).status).toBe(507);
    // Deleting makes room again.
    expect((await c.drop(id)).status).toBe(204);
    expect((await c.post(peer, me, bytes(1024))).status).toBe(201);
  });

  it("refuses bundles for one device more than the recipient cap with 507", async () => {
    // RECIPIENT_LIMIT is 4 under test; production is 16.
    const c = await claimed();
    const me = newDevice();
    const devices = [newDevice(), newDevice(), newDevice(), newDevice()];
    const ids: string[] = [];
    for (const d of devices) {
      const res = await c.post(d, me, bytes(1));
      expect(res.status).toBe(201);
      ids.push(((await res.json()) as { id: string }).id);
    }
    expect((await c.post(newDevice(), me, bytes(1))).status).toBe(507);
    // A device already holding bundles may still be sent more.
    expect((await c.post(devices[0], me, bytes(1))).status).toBe(201);
    // Once a device's inbox is emptied, it no longer counts.
    expect((await c.drop(ids[3])).status).toBe(204);
    expect((await c.post(newDevice(), me, bytes(1))).status).toBe(201);
  });

  it("answers 204 to deleting a bundle that is already gone", async () => {
    const c = await claimed();
    const [me, peer] = [newDevice(), newDevice()];
    const { id } = (await (await c.post(peer, me, bytes(3))).json()) as { id: string };
    expect((await c.drop(id)).status).toBe(204);
    expect((await c.drop(id)).status).toBe(204);
    expect((await c.drop("0000000000009999")).status).toBe(204);
  });

  it("rejects a malformed bundle id and an empty body", async () => {
    const c = await claimed();
    expect((await c.get("abc")).status).toBe(400);
    expect((await c.post(newDevice(), newDevice(), new Uint8Array(0))).status).toBe(400);
  });
});

describe("invite", () => {
  it("puts, gets, replaces and deletes", async () => {
    const c = await claimed();
    const me = newDevice();
    expect((await c.getInvite()).status).toBe(404);

    expect((await c.putInvite(me, bytes(3000, 1))).status).toBe(204);
    expect(new Uint8Array(await (await c.getInvite()).arrayBuffer())).toEqual(bytes(3000, 1));

    // A replacement shorter by a whole chunk must not keep the old tail.
    expect((await c.putInvite(me, bytes(2 * 1024 * 1024, 2))).status).toBe(204);
    expect((await c.putInvite(me, bytes(10, 3))).status).toBe(204);
    expect(new Uint8Array(await (await c.getInvite()).arrayBuffer())).toEqual(bytes(10, 3));

    expect((await c.dropInvite()).status).toBe(204);
    expect((await c.getInvite()).status).toBe(404);
    expect((await c.dropInvite()).status).toBe(204);
  });

  it("requires X-Raven-From", async () => {
    const c = await claimed();
    const res = await relay(`/v1/${c.mailbox}/invite`, {
      method: "PUT",
      headers: { Authorization: `Bearer ${c.token}` },
      body: bytes(10),
    });
    expect(res.status).toBe(400);
  });
});

describe("rate limiting", () => {
  // The RATE_LIMIT binding from wrangler.toml: 10 a minute per address.
  it("limits failed attempts from one address with 429", async () => {
    const mailbox = newMailbox();
    const ip = `198.51.100.${Math.floor(Math.random() * 250) + 1}`;
    const attempt = () =>
      relay(`/v1/${mailbox}/inbox/${newDevice()}`, {
        headers: { Authorization: `Bearer ${newToken()}`, "CF-Connecting-IP": ip },
      });
    const statuses: number[] = [];
    for (let i = 0; i < 12; i++) statuses.push((await attempt()).status);
    expect(statuses.slice(0, 10)).toEqual(Array(10).fill(401));
    expect(statuses.slice(10)).toEqual([429, 429]);
    // Another address is not affected, and the attempts stored nothing.
    const other = await relay(`/v1/${mailbox}/inbox/${newDevice()}`, {
      headers: { Authorization: `Bearer ${newToken()}`, "CF-Connecting-IP": "203.0.113.9" },
    });
    expect(other.status).toBe(401);
    expect((await stored(mailbox)).tables).toEqual([]);
  });

  it("limits claims from one address, right key or not", async () => {
    const ip = `192.0.2.${Math.floor(Math.random() * 250) + 1}`;
    const claim = (key: string) =>
      relay(`/v1/${newMailbox()}/inbox/${newDevice()}`, {
        headers: { Authorization: `Bearer ${newToken()}`, "X-Raven-Claim": key, "CF-Connecting-IP": ip },
      });
    const statuses: number[] = [];
    for (let i = 0; i < 5; i++) statuses.push((await claim("wrong")).status);
    for (let i = 0; i < 5; i++) statuses.push((await claim(claimKey())).status);
    statuses.push((await claim(claimKey())).status);
    expect(statuses).toEqual([...Array(5).fill(403), ...Array(5).fill(200), 429]);
  });

  it("does not limit a device that authenticates", async () => {
    const c = await claimed();
    const ip = `192.0.2.${Math.floor(Math.random() * 250) + 1}`;
    for (let i = 0; i < 15; i++) {
      const res = await relay(`/v1/${c.mailbox}/inbox/${newDevice()}`, {
        headers: { Authorization: `Bearer ${c.token}`, "CF-Connecting-IP": ip },
      });
      expect(res.status).toBe(200);
    }
  });
});

describe("CORS", () => {
  it("answers a preflight for Authorization, X-Raven-From and X-Raven-Claim", async () => {
    const res = await relay(`/v1/${newMailbox()}/inbox/${newDevice()}`, {
      method: "OPTIONS",
      headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "POST",
        "Access-Control-Request-Headers": "authorization, x-raven-from, x-raven-claim",
      },
    });
    expect(res.status).toBe(204);
    expect(res.headers.get("Access-Control-Allow-Origin")).toBe("*");
    const allowed = res.headers.get("Access-Control-Allow-Headers")!.toLowerCase();
    expect(allowed).toContain("authorization");
    expect(allowed).toContain("x-raven-from");
    expect(allowed).toContain("x-raven-claim");
    expect(res.headers.get("Access-Control-Allow-Methods")).toContain("DELETE");
  });

  it("puts the origin header on ordinary answers, errors included", async () => {
    const headers = { Origin: "https://app.example" };
    expect((await relay("/v1/health", { headers })).headers.get("Access-Control-Allow-Origin")).toBe(
      "*",
    );
    const denied = await relay(`/v1/${newMailbox()}/inbox/${newDevice()}`, { headers });
    expect(denied.status).toBe(401);
    expect(denied.headers.get("Access-Control-Allow-Origin")).toBe("*");
  });
});
