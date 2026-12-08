import { runDurableObjectAlarm, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { KEEP_INVITE, KEEP_MAILBOX } from "../src/mailbox";
import {
  type Listed,
  bytes,
  claimKey,
  claimed,
  client,
  newDevice,
  newToken,
  stored,
  stub,
} from "./helpers";

// Alarms are real but months are long, so these tests move the stored clocks
// back instead of time forward, then run the alarm.

const DAY = 24 * 60 * 60 * 1000;

/** Make one kind of thing in the mailbox look `ms` older than it is. */
async function age(mailbox: string, ms: number, what: "bundle" | "invite" | "mailbox") {
  await runInDurableObject(stub(mailbox), (_, state) => {
    const sql = state.storage.sql;
    if (what === "bundle") sql.exec("UPDATE bundle SET at = at - ?", ms);
    if (what === "invite") sql.exec("UPDATE invite SET at = at - ?", ms);
    if (what === "mailbox") sql.exec("UPDATE mailbox SET touched = touched - ?", ms);
  });
}

const chunks = (mailbox: string) =>
  runInDurableObject(stub(mailbox), (_, state) =>
    state.storage.sql.exec<{ n: number }>("SELECT count(*) AS n FROM chunk").one().n,
  );

describe("keeping", () => {
  it("keeps a bundle however long it waits, until it is deleted", async () => {
    const c = await claimed();
    const [me, peer] = [newDevice(), newDevice()];
    const body = bytes(2 * 1024 * 1024 + 5);
    const { id } = (await (await c.post(peer, me, body)).json()) as { id: string };
    // Two months in a drawer, and the mailbox itself still in use.
    await age(c.mailbox, 60 * DAY, "bundle");
    await runDurableObjectAlarm(stub(c.mailbox));

    const left = (await (await c.list(peer)).json()) as Listed[];
    expect(left.map((l) => l.id)).toEqual([id]);
    expect(new Uint8Array(await (await c.get(id)).arrayBuffer())).toEqual(body);
    expect(await chunks(c.mailbox)).toBe(3);
  });

  it("sets no alarm for bundles", async () => {
    const c = await claimed();
    await c.post(newDevice(), newDevice(), bytes(8));
    const alarm = await runInDurableObject(stub(c.mailbox), (_, state) => state.storage.getAlarm());
    // The only thing due is the mailbox's own 180 days.
    expect(alarm).toBeGreaterThan(Date.now() + KEEP_MAILBOX - 60_000);
  });

  it("drops an invite after 7 days", async () => {
    const c = await claimed();
    await c.putInvite(newDevice(), bytes(100));
    await age(c.mailbox, KEEP_INVITE + 1000, "invite");
    expect(await runDurableObjectAlarm(stub(c.mailbox))).toBe(true);
    expect((await c.getInvite()).status).toBe(404);
    expect(await chunks(c.mailbox)).toBe(0);
  });

  it("forgets a mailbox untouched for 180 days, leaving it unclaimed and empty", async () => {
    const c = await claimed();
    const [me, peer] = [newDevice(), newDevice()];
    await c.post(peer, me, bytes(100));
    await c.putInvite(me, bytes(100));
    await age(c.mailbox, KEEP_MAILBOX + 1000, "mailbox");
    expect(await runDurableObjectAlarm(stub(c.mailbox))).toBe(true);

    // Nothing left, not even tables, and no alarm.
    let after = await stored(c.mailbox);
    expect(after.tables).toEqual([]);
    expect(after.alarm).toBeNull();

    // The old token no longer opens it, and trying recreates nothing.
    expect((await c.list(peer)).status).toBe(401);
    expect((await client(c.mailbox, newToken()).list(peer)).status).toBe(401);
    after = await stored(c.mailbox);
    expect(after.tables).toEqual([]);
    expect(after.alarm).toBeNull();

    // Only a claim with the relay key opens it again, and it is empty.
    const next = client(c.mailbox, newToken(), claimKey());
    expect(await (await next.list(peer)).json()).toEqual([]);
    expect((await next.getInvite()).status).toBe(404);
  });

  it("keeps a mailbox that has been used since the alarm was set", async () => {
    const c = await claimed();
    const peer = newDevice();
    await c.list(peer);
    expect(await runDurableObjectAlarm(stub(c.mailbox))).toBe(true);
    expect((await c.list(peer)).status).toBe(200);
    // ...and set itself again for later.
    const next = await runInDurableObject(stub(c.mailbox), (_, state) => state.storage.getAlarm());
    expect(next).toBeGreaterThan(Date.now() + KEEP_MAILBOX - 60_000);
  });
});
