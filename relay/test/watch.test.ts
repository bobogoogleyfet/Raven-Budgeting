import { evictDurableObject, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { bytes, client, newDevice, newMailbox, newToken, relay, stub } from "./helpers";

async function open(mailbox: string, device: string): Promise<WebSocket> {
  const res = await relay(`/v1/${mailbox}/watch/${device}`, { headers: { Upgrade: "websocket" } });
  expect(res.status).toBe(101);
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

/**
 * Wait until the relay has accepted the socket's token. The protocol sends no
 * acknowledgement, so the test looks inside the object instead.
 */
async function authed(mailbox: string, device: string): Promise<void> {
  for (let i = 0; i < 100; i++) {
    const ok = await runInDurableObject(stub(mailbox), (_, state) =>
      state
        .getWebSockets(device)
        .some((ws) => (ws.deserializeAttachment() as { authed: boolean } | null)?.authed),
    );
    if (ok) return;
    await new Promise((r) => setTimeout(r, 10));
  }
  throw new Error("socket never authenticated");
}

const settle = () => new Promise((r) => setTimeout(r, 50));

describe("watch", () => {
  it("closes with 4401 on a wrong token", async () => {
    const mailbox = newMailbox();
    const device = newDevice();
    await client(mailbox, newToken()).list(device); // claim it

    const ws = await open(mailbox, device);
    const done = closed(ws);
    ws.send(JSON.stringify({ token: newToken() }));
    expect((await done).code).toBe(4401);
  });

  it("closes with 4401 when the first message is not a token", async () => {
    const ws = await open(newMailbox(), newDevice());
    const done = closed(ws);
    ws.send("hello");
    expect((await done).code).toBe(4401);
  });

  it("rings the watched device, and only that device", async () => {
    const mailbox = newMailbox();
    const token = newToken();
    const c = client(mailbox, token);
    const [me, watched, other] = [newDevice(), newDevice(), newDevice()];

    const ws = await open(mailbox, watched);
    const got = inbox(ws);
    ws.send(JSON.stringify({ token }));
    await authed(mailbox, watched);

    expect((await c.post(other, me, bytes(4))).status).toBe(201);
    await settle();
    expect(got).toEqual([]);

    expect((await c.post(watched, me, bytes(4))).status).toBe(201);
    for (let i = 0; i < 100 && got.length === 0; i++) await settle();
    expect(got.map((m) => JSON.parse(m))).toEqual([{ type: "inbox" }]);
    ws.close(1000);
  });

  it("still rings after the object has hibernated", async () => {
    const mailbox = newMailbox();
    const token = newToken();
    const c = client(mailbox, token);
    const [me, watched] = [newDevice(), newDevice()];
    const ws = await open(mailbox, watched);
    const got = inbox(ws);
    ws.send(JSON.stringify({ token }));
    await authed(mailbox, watched);

    // Evicted with its sockets hibernated: the instance is gone, and what it
    // knew about the socket must come back from the attachment.
    await evictDurableObject(stub(mailbox));
    expect((await c.post(watched, me, bytes(4))).status).toBe(201);
    for (let i = 0; i < 100 && got.length === 0; i++) await settle();
    expect(got.map((m) => JSON.parse(m))).toEqual([{ type: "inbox" }]);
    ws.close(1000);
  });

  it("does not ring a socket that has not authenticated", async () => {
    const mailbox = newMailbox();
    const c = client(mailbox, newToken());
    const [me, watched] = [newDevice(), newDevice()];
    const ws = await open(mailbox, watched);
    const got = inbox(ws);
    expect((await c.post(watched, me, bytes(4))).status).toBe(201);
    await settle();
    expect(got).toEqual([]);
    ws.close(1000);
  });

  it("refuses a request that is not an upgrade, and a malformed device", async () => {
    const mailbox = newMailbox();
    expect((await relay(`/v1/${mailbox}/watch/${newDevice()}`)).status).toBe(400);
    const res = await relay(`/v1/${mailbox}/watch/nope`, { headers: { Upgrade: "websocket" } });
    expect(res.status).toBe(400);
  });
});
