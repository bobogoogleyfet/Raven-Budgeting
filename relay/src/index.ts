// The relay's front door: CORS, the health check, and finding the mailbox.
//
// Everything that needs the mailbox's state — the token, the queue, the
// sockets, the claim and its rate limit — happens inside its Durable Object
// (./mailbox.ts). This file only decides which object a request belongs to,
// so a malformed address never reaches one. A well-formed address does: the
// object is addressed by name, so only it can tell whether it was claimed,
// and it answers an unclaimed address without storing anything.

import { corsHeaders, preflight } from "./cors";
import { TooLarge, readBody, release, text } from "./http";
import { MAX_BODY } from "./mailbox";

export { Mailbox } from "./mailbox";

const MAILBOX = /^[0-9a-f]{32}$/;

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    if (request.method === "OPTIONS") return preflight(request, env);
    const response = await route(request, env);
    return withCors(response, request, env);
  },
} satisfies ExportedHandler<Env>;

async function route(request: Request, env: Env): Promise<Response> {
  const { response, handedOn } = await answer(request, env);
  // Turned away before the mailbox saw it, so nothing read the body. The
  // mailbox releases what it is handed itself.
  if (!handedOn) await release(request);
  return response;
}

async function answer(
  request: Request,
  env: Env,
): Promise<{ response: Response; handedOn: boolean }> {
  const answeredHere = (response: Response) => ({ response, handedOn: false });
  const url = new URL(request.url);
  if (url.pathname === "/v1/health") {
    return answeredHere(request.method === "GET" ? text(200, "ok") : text(405, "method not allowed"));
  }

  // /v1/{mailbox}/{rest...}
  const match = /^\/v1\/([^/]+)\/(.+)$/.exec(url.pathname);
  if (!match) return answeredHere(text(404, "not found"));
  const mailbox = match[1];
  if (!MAILBOX.test(mailbox)) return answeredHere(text(400, "malformed mailbox"));

  // Browsers do not apply CORS to WebSockets, so for a socket the origin list
  // is enforced here; otherwise ALLOWED_ORIGINS would stop a foreign page's
  // fetches and wave its sockets through. A client that sends no Origin at
  // all is not a browser page, and is not limited.
  if (request.headers.get("Upgrade")?.toLowerCase() === "websocket") {
    const origin = request.headers.get("Origin");
    if (origin && !corsHeaders(origin, env)) return answeredHere(text(403, "origin not allowed"));
  }

  // An upload is read here in full, up to the cap, before the mailbox sees
  // it. The mailbox often answers without wanting the body — a refused claim,
  // a full inbox — and an answer sent while a body is still streaming in
  // breaks that connection's next request with a 500 under workerd, which
  // would let one refused upload fail somebody else's sync. Buffered, the
  // mailbox is handed bytes that are already all here.
  let forward = request;
  if (request.body !== null) {
    let body: Uint8Array;
    try {
      body = await readBody(request, MAX_BODY);
    } catch (e) {
      if (e instanceof TooLarge) return answeredHere(text(413, "body over 16 MiB"));
      throw e;
    }
    forward = new Request(request.url, { method: request.method, headers: request.headers, body });
  }
  const stub = env.MAILBOX.get(env.MAILBOX.idFromName(mailbox));
  return { response: await stub.fetch(forward), handedOn: true };
}

function withCors(response: Response, request: Request, env: Env): Response {
  // A 101 carries the socket itself and cannot be rebuilt; browsers do not
  // read CORS headers on it anyway.
  if (response.status === 101) return response;
  const headers = corsHeaders(request.headers.get("Origin"), env);
  if (!headers) return response;
  const out = new Response(response.body, response);
  for (const [name, value] of Object.entries(headers)) out.headers.set(name, value);
  return out;
}
