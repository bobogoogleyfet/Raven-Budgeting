import { describe, expect, it } from "vitest";
import {
  type Listed,
  bytes,
  client,
  newDevice,
  newMailbox,
  newToken,
  relay,
} from "./helpers";

describe("auth", () => {
  it("answers the health check without a token", async () => {
    const res = await relay("/v1/health");
    expect(res.status).toBe(200);
    expect(await res.text()).toBe("ok");
  });

  it("lets the first token claim a mailbox and refuses any other after", async () => {
    const mailbox = newMailbox();
    const owner = client(mailbox, newToken());
    const device = newDevice();
    expect((await owner.list(device)).status).toBe(200);
    expect((await owner.list(device)).status).toBe(200);

    const stranger = client(mailbox, newToken());
    expect((await stranger.list(device)).status).toBe(401);
    expect((await stranger.post(device, newDevice(), bytes(10))).status).toBe(401);
  });

  it("refuses a missing or malformed token without claiming", async () => {
    const mailbox = newMailbox();
    const device = newDevice();
    expect((await relay(`/v1/${mailbox}/inbox/${device}`)).status).toBe(401);
    expect((await client(mailbox, "not-hex").list(device)).status).toBe(401);
    // Still unclaimed, so a proper token takes it.
    expect((await client(mailbox, newToken()).list(device)).status).toBe(200);
  });

  it("does not let a request for an unknown path claim the mailbox", async () => {
    const mailbox = newMailbox();
    const res = await relay(`/v1/${mailbox}/nothing`, {
      headers: { Authorization: `Bearer ${newToken()}` },
    });
    expect(res.status).toBe(404);
    expect((await client(mailbox, newToken()).list(newDevice())).status).toBe(200);
  });

  it("rejects a malformed mailbox or device id", async () => {
    const token = newToken();
    expect((await client("ABC", token).list(newDevice())).status).toBe(400);
    expect((await client(newMailbox().toUpperCase(), token).list(newDevice())).status).toBe(400);
    expect((await client(newMailbox(), token).list("not-a-uuid")).status).toBe(400);
    const res = await client(newMailbox(), token).post(newDevice(), "nope", bytes(4));
    expect(res.status).toBe(400);
  });
});

describe("bundles", () => {
  it("round-trips post, list, get and delete, oldest first", async () => {
    const c = client(newMailbox(), newToken());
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
    const c = client(newMailbox(), newToken());
    const [me, peer] = [newDevice(), newDevice()];
    const first = ((await (await c.post(peer, me, bytes(1))).json()) as { id: string }).id;
    await c.drop(first);
    const second = ((await (await c.post(peer, me, bytes(1))).json()) as { id: string }).id;
    expect(second > first).toBe(true);
  });

  it("round-trips a body spanning several chunks byte for byte", async () => {
    const c = client(newMailbox(), newToken());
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
    const c = client(newMailbox(), newToken());
    const [me, peer] = [newDevice(), newDevice()];
    const limit = 16 * 1024 * 1024;
    expect((await c.post(peer, me, bytes(limit + 1))).status).toBe(413);
    expect((await c.post(peer, me, bytes(limit))).status).toBe(201);
    expect(((await (await c.list(peer)).json()) as Listed[]).length).toBe(1);
  });

  it("refuses a post past the queue limit with 429, per device", async () => {
    // The tests run with INBOX_LIMIT=5 (vitest.config.ts); production is 500.
    const c = client(newMailbox(), newToken());
    const [me, peer, other] = [newDevice(), newDevice(), newDevice()];
    for (let i = 0; i < 5; i++) expect((await c.post(peer, me, bytes(1))).status).toBe(201);
    expect((await c.post(peer, me, bytes(1))).status).toBe(429);
    expect((await c.post(other, me, bytes(1))).status).toBe(201);

    const [oldest] = (await (await c.list(peer)).json()) as Listed[];
    await c.drop(oldest.id);
    expect((await c.post(peer, me, bytes(1))).status).toBe(201);
  });

  it("answers 204 to deleting a bundle that is already gone", async () => {
    const c = client(newMailbox(), newToken());
    const [me, peer] = [newDevice(), newDevice()];
    const { id } = (await (await c.post(peer, me, bytes(3))).json()) as { id: string };
    expect((await c.drop(id)).status).toBe(204);
    expect((await c.drop(id)).status).toBe(204);
    expect((await c.drop("0000000000009999")).status).toBe(204);
  });

  it("rejects a malformed bundle id and an empty body", async () => {
    const c = client(newMailbox(), newToken());
    expect((await c.get("abc")).status).toBe(400);
    expect((await c.post(newDevice(), newDevice(), new Uint8Array(0))).status).toBe(400);
  });
});

describe("invite", () => {
  it("puts, gets, replaces and deletes", async () => {
    const c = client(newMailbox(), newToken());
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
    const token = newToken();
    const mailbox = newMailbox();
    const res = await relay(`/v1/${mailbox}/invite`, {
      method: "PUT",
      headers: { Authorization: `Bearer ${token}` },
      body: bytes(10),
    });
    expect(res.status).toBe(400);
  });
});

describe("CORS", () => {
  it("answers a preflight for Authorization and X-Raven-From", async () => {
    const res = await relay(`/v1/${newMailbox()}/inbox/${newDevice()}`, {
      method: "OPTIONS",
      headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "POST",
        "Access-Control-Request-Headers": "authorization, x-raven-from",
      },
    });
    expect(res.status).toBe(204);
    expect(res.headers.get("Access-Control-Allow-Origin")).toBe("*");
    const allowed = res.headers.get("Access-Control-Allow-Headers")!.toLowerCase();
    expect(allowed).toContain("authorization");
    expect(allowed).toContain("x-raven-from");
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
