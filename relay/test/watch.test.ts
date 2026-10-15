import { evictDurableObject, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { bytes, claimed, newDevice, newMailbox, newToken, relay, stored, stub } from "./helpers";

function upgrade(
  mailbox: string,
  device: string,
  protocols?: string,
  authorization?: string,
): Promise<Response> {
  const headers: Record<string, string> = { Upgrade: "websocket" };
  if (protocols !== undefined) headers["Sec-WebSocket-Protocol"] = protocols;
  if (authorization !== undefined) headers.Authorization = authorization;
  return relay(`/v1/${mailbox}/watch/${device}`, { headers });
}

async function open(mailbox: string, device: string, token: string): Promise<WebSocket> {
  const res = await upgrade(mailbox, device, `raven.v1, bearer.${token}`);
  expect(res.status).toBe(101);
  // Only the protocol is echoed, never the token.
  expect(res.headers.get("Sec-WebSocket-Protocol")).toBe("raven.v1");
  const ws = res.webSocket!;
  ws.accept();
  return ws;
}

function closed(ws: WebSocket): Promise<CloseEvent> {
  return new Promise((resolve) => ws.addEventListener("close", resolve, { once: true }));
}

/** Every message the socket receives, as it arrives. */
function inbox(ws: WebSocket): string[] {
  const got: string[] = [];
  ws.addEventListener("message", (e) => {
    got.push(e.data as string);
  });
  return got;
}

const sockets = (mailbox: string) =>
  runInDurableObject(stub(mailbox), (_, state) => state.getWebSockets().length);

const settle = () => new Promise((r) => setTimeout(r, 50));

async function rung(got: string[]): Promise<void> {
  for (let i = 0; i < 100 && got.length === 0; i++) await settle();
  expect(got.map((m) => JSON.parse(m))).toEqual([{ type: "inbox" }]);
}

describe("watch", () => {
  it("answers 401 without a socket to a missing, wrong or malformed token", async () => {
    const c = await claimed();
    const device = newDevice();
    for (const protocols of [
      undefined,
      "raven.v1",
      `bearer.${c.token}`, // without raven.v1
      `raven.v1, bearer.${newToken()}`,
      "raven.v1, bearer.not-a-token",
      `raven.v2, bearer.${c.token}`,
    ]) {
      const res = await upgrade(c.mailbox, device, protocols);
      expect(res.status).toBe(401);
      expect(res.webSocket).toBeNull();
    }
    expect(await sockets(c.mailbox)).toBe(0);
  });

  it("takes the token from Authorization too, as a native client sends it", async () => {
    const c = await claimed();
    const device = newDevice();
    const ok = await upgrade(c.mailbox, device, "raven.v1", `Bearer ${c.token}`);
    expect(ok.status).toBe(101);
    expect(ok.headers.get("Sec-WebSocket-Protocol")).toBe("raven.v1");
    ok.webSocket!.accept();
    ok.webSocket!.close(1000);

    for (const [protocols, authorization] of [
      ["raven.v1", `Bearer ${newToken()}`],
      ["raven.v1", `bearer ${c.token}`],
      [undefined, `Bearer ${c.token}`], // still has to ask for raven.v1
    ] as const) {
      const res = await upgrade(c.mailbox, device, protocols, authorization);
      expect(res.status).toBe(401);
      expect(res.webSocket).toBeNull();
    }
  });

  it("answers 401 for an unclaimed mailbox, and does not claim it", async () => {
    const mailbox = newMailbox();
    const res = await upgrade(mailbox, newDevice(), `raven.v1, bearer.${newToken()}`);
    expect(res.status).toBe(401);
    expect(res.webSocket).toBeNull();
    expect((await stored(mailbox)).tables).toEqual([]);
  });

  it("rings the watched device, and only that device", async () => {
    const c = await claimed();
    const [me, watched, other] = [newDevice(), newDevice(), newDevice()];

    const ws = await open(c.mailbox, watched, c.token);
    const got = inbox(ws);

    expect((await c.post(other, me, bytes(4))).status).toBe(201);
    await settle();
    expect(got).toEqual([]);

    expect((await c.post(watched, me, bytes(4))).status).toBe(201);
    await rung(got);
    ws.close(1000);
  });

  it("ignores whatever the client sends", async () => {
    const c = await claimed();
    const [me, watched] = [newDevice(), newDevice()];
    const ws = await open(c.mailbox, watched, c.token);
    const got = inbox(ws);
    ws.send("hello");
    ws.send(JSON.stringify({ token: newToken() }));
    ws.send(new Uint8Array([1, 2, 3]));
    await settle();
    expect((await c.post(watched, me, bytes(4))).status).toBe(201);
    await rung(got);
    ws.close(1000);
  });

  it("still rings after the object has hibernated", async () => {
    const c = await claimed();
    const [me, watched] = [newDevice(), newDevice()];
    const ws = await open(c.mailbox, watched, c.token);
    const got = inbox(ws);

    // Evicted with its sockets hibernated: the instance is gone, and the
    // socket must still be found by its tag.
    await evictDurableObject(stub(c.mailbox));
    expect((await c.post(watched, me, bytes(4))).status).toBe(201);
    await rung(got);
    ws.close(1000);
  });

  it("closes a device's oldest socket past its cap", async () => {
    // SOCKETS_PER_DEVICE is 2 under test; production is 4.
    const c = await claimed();
    const [me, device] = [newDevice(), newDevice()];
    const first = await open(c.mailbox, device, c.token);
    const firstClosed = closed(first);
    const second = await open(c.mailbox, device, c.token);
    const third = await open(c.mailbox, device, c.token);

    const event = await firstClosed;
    expect(event.code).toBe(4000);
    expect(event.reason).toBe("replaced");

    const [got2, got3] = [inbox(second), inbox(third)];
    expect((await c.post(device, me, bytes(4))).status).toBe(201);
    await rung(got2);
    await rung(got3);
    second.close(1000);
    third.close(1000);
  });

  it("closes the mailbox's oldest socket past its cap", async () => {
    // SOCKETS_PER_MAILBOX is 3 under test; production is 32.
    const c = await claimed();
    const [a, b] = [newDevice(), newDevice()];
    const a1 = await open(c.mailbox, a, c.token);
    const a1Closed = closed(a1);
    const a2 = await open(c.mailbox, a, c.token);
    const b1 = await open(c.mailbox, b, c.token);
    let a2Closed = false;
    a2.addEventListener("close", () => {
      a2Closed = true;
    });
    const b2 = await open(c.mailbox, b, c.token);

    const event = await a1Closed;
    expect(event.code).toBe(4000);
    expect(event.reason).toBe("replaced");
    await settle();
    expect(a2Closed).toBe(false);
    for (const ws of [a2, b1, b2]) ws.close(1000);
  });

  it("refuses a request that is not an upgrade, and a malformed device", async () => {
    const mailbox = newMailbox();
    expect((await relay(`/v1/${mailbox}/watch/${newDevice()}`)).status).toBe(400);
    const res = await upgrade(mailbox, "nope", `raven.v1, bearer.${newToken()}`);
    expect(res.status).toBe(400);
  });
});
