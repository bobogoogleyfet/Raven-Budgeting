// The relay's front door: CORS, the health check, and finding the mailbox.
//
// Everything that needs the mailbox's state — the token, the queue, the
// sockets, the claim and its rate limit — happens inside its Durable Object
// (./mailbox.ts). This file only decides which object a request belongs to,
// so a malformed address never reaches one. A well-formed address does: the
// object is addressed by name, so only it can tell whether it was claimed,
// and it answers an unclaimed address without storing anything.

import { corsHeaders, preflight } from "./cors";
import { text } from "./http";

export { Mailbox } from "./mailbox";

const MAILBOX = /^[0-9a-f]{32}$/;

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    if (request.method === "OPTIONS") return preflight(request, env);
    return withCors(await route(request, env), request, env);
  },
} satisfies ExportedHandler<Env>;

async function route(request: Request, env: Env): Promise<Response> {
  const url = new URL(request.url);
  if (url.pathname === "/v1/health") {
    return request.method === "GET" ? text(200, "ok") : text(405, "method not allowed");
  }

  // /v1/{mailbox}/{rest...}
  const match = /^\/v1\/([^/]+)\/(.+)$/.exec(url.pathname);
  if (!match) return text(404, "not found");
  const mailbox = match[1];
  if (!MAILBOX.test(mailbox)) return text(400, "malformed mailbox");

  // Browsers do not apply CORS to WebSockets, so for a socket the origin list
  // is enforced here; otherwise ALLOWED_ORIGINS would stop a foreign page's
  // fetches and wave its sockets through. A client that sends no Origin at
  // all is not a browser page, and is not limited.
  if (request.headers.get("Upgrade")?.toLowerCase() === "websocket") {
    const origin = request.headers.get("Origin");
    if (origin && !corsHeaders(origin, env)) return text(403, "origin not allowed");
  }

  const stub = env.MAILBOX.get(env.MAILBOX.idFromName(mailbox));
  return stub.fetch(request);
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
