import { runDurableObjectAlarm, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { KEEP_BUNDLE, KEEP_INVITE, KEEP_MAILBOX } from "../src/mailbox";
import { type Listed, bytes, client, newDevice, newMailbox, newToken, stub } from "./helpers";

// Alarms are real but a month is long, so these tests move the stored clocks
// back instead of time forward, then run the alarm.

/** Make everything in the mailbox look `ms` older than it is. */
async function age(mailbox: string, ms: number, what: "bundle" | "invite" | "mailbox") {
  await runInDurableObject(stub(mailbox), (_, state) => {
    const sql = state.storage.sql;
    if (what === "bundle") sql.exec("UPDATE bundle SET kept = kept - ?, at = at - ?", ms, ms);
    if (what === "invite") sql.exec("UPDATE invite SET at = at - ?", ms);
    if (what === "mailbox") sql.exec("UPDATE mailbox SET touched = touched - ?", ms);
  });
}

const chunks = (mailbox: string) =>
  runInDurableObject(stub(mailbox), (_, state) =>
    state.storage.sql.exec<{ n: number }>("SELECT count(*) AS n FROM chunk").one().n,
  );

describe("keeping", () => {
  it("drops a bundle nobody has fetched in 30 days, chunks and all", async () => {
    const mailbox = newMailbox();
    const c = client(mailbox, newToken());
    const [me, peer] = [newDevice(), newDevice()];
    await c.post(peer, me, bytes(2 * 1024 * 1024));
    await age(mailbox, KEEP_BUNDLE + 1000, "bundle");
    const { id: fresh } = (await (await c.post(peer, me, bytes(8))).json()) as { id: string };

    expect(await runDurableObjectAlarm(stub(mailbox))).toBe(true);
    const left = (await (await c.list(peer)).json()) as Listed[];
    expect(left.map((l) => l.id)).toEqual([fresh]);
    expect(await chunks(mailbox)).toBe(1);
  });

  it("counts a fetch as keeping a bundle", async () => {
    const mailbox = newMailbox();
    const c = client(mailbox, newToken());
    const [me, peer] = [newDevice(), newDevice()];
    const { id } = (await (await c.post(peer, me, bytes(8))).json()) as { id: string };
    await age(mailbox, KEEP_BUNDLE + 1000, "bundle");
    expect((await c.get(id)).status).toBe(200);
    await runDurableObjectAlarm(stub(mailbox));
    expect((await c.get(id)).status).toBe(200);
  });

  it("drops an invite after 7 days", async () => {
    const mailbox = newMailbox();
    const c = client(mailbox, newToken());
    await c.putInvite(newDevice(), bytes(100));
    await age(mailbox, KEEP_INVITE + 1000, "invite");
    expect(await runDurableObjectAlarm(stub(mailbox))).toBe(true);
    expect((await c.getInvite()).status).toBe(404);
    expect(await chunks(mailbox)).toBe(0);
  });

  it("forgets a mailbox untouched for 180 days, token included", async () => {
    const mailbox = newMailbox();
    const c = client(mailbox, newToken());
    const [me, peer] = [newDevice(), newDevice()];
    await c.post(peer, me, bytes(100));
    await age(mailbox, KEEP_MAILBOX + 1000, "mailbox");
    expect(await runDurableObjectAlarm(stub(mailbox))).toBe(true);

    // A new token now claims it, and finds it empty.
    const next = client(mailbox, newToken());
    expect(await (await next.list(peer)).json()).toEqual([]);
    expect((await c.list(peer)).status).toBe(401);
  });

  it("keeps a mailbox that has been used since the alarm was set", async () => {
    const mailbox = newMailbox();
    const token = newToken();
    const c = client(mailbox, token);
    const peer = newDevice();
    await c.list(peer);
    expect(await runDurableObjectAlarm(stub(mailbox))).toBe(true);
    expect((await c.list(peer)).status).toBe(200);
    // ...and set itself again for later.
    const next = await runInDurableObject(stub(mailbox), (_, state) => state.storage.getAlarm());
    expect(next).toBeGreaterThan(Date.now() + KEEP_MAILBOX - 60_000);
  });
});
