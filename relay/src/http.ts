// Small response helpers, shared by the front door and the mailbox.

export function text(status: number, body: string): Response {
  return new Response(body, { status, headers: { "Content-Type": "text/plain; charset=utf-8" } });
}

export function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

export function empty(status: number): Response {
  return new Response(null, { status });
}

/** What `raven_core::db::new_uuid` mints: lowercase and hyphenated. */
export const DEVICE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

export class TooLarge extends Error {}

/**
 * The whole body, refusing anything over `limit` bytes.
 *
 * Content-Length is checked first so an honest oversized upload is turned
 * away before it is sent; the running count catches one that is chunked or
 * lies about its length.
 */
export async function readBody(request: Request, limit: number): Promise<Uint8Array> {
  const declared = request.headers.get("Content-Length");
  if (declared !== null && Number(declared) > limit) throw new TooLarge();
  if (request.body === null) return new Uint8Array(0);

  const parts: Uint8Array[] = [];
  let total = 0;
  const reader = request.body.getReader();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > limit) {
      await reader.cancel();
      throw new TooLarge();
    }
    parts.push(value);
  }
  const body = new Uint8Array(total);
  let at = 0;
  for (const part of parts) {
    body.set(part, at);
    at += part.byteLength;
  }
  return body;
}

/**
 * Let go of a body nobody read.
 *
 * An answer given before the body was read — a refused claim, a 413, a wrong
 * method — leaves the upload still arriving. workerd then complains that it
 * cannot read from a request stream after the response was sent, and the
 * next request on the same connection fails with a 500: one refused upload
 * would break somebody else's sync. Cancelling the stream ends the upload
 * cleanly instead.
 */
export async function release(request: Request): Promise<void> {
  if (request.body !== null && !request.bodyUsed) {
    try {
      await request.body.cancel();
    } catch {
      // Already closed or locked by a reader that gave up; nothing to release.
    }
  }
}
