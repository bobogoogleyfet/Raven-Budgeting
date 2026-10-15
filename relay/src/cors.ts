// CORS, for the browser build of the app.
//
// Any origin is allowed unless ALLOWED_ORIGINS lists some. That is safe
// because nothing here rides on ambient credentials: there are no cookies, and
// a page from anywhere still needs the token, which only the pairing phrase
// yields.

const ALLOW_HEADERS = "Authorization, Content-Type, X-Raven-From, X-Raven-Claim";
const ALLOW_METHODS = "GET, POST, PUT, DELETE, OPTIONS";

/**
 * The headers to answer `origin` with, or null when it may not call at all.
 * A request with no Origin is not from a browser page, and gets the open
 * answer: there is nothing for CORS to protect it from.
 */
export function corsHeaders(origin: string | null, env: Env): Record<string, string> | null {
  const allowed = allowedOrigins(env);
  if (allowed === null) return { "Access-Control-Allow-Origin": "*" };
  if (origin === null) return {};
  if (!allowed.includes(origin)) return null;
  // The answer depends on who asked, so caches must not hand one origin's
  // answer to another.
  return { "Access-Control-Allow-Origin": origin, Vary: "Origin" };
}

export function preflight(request: Request, env: Env): Response {
  const headers = corsHeaders(request.headers.get("Origin"), env);
  if (!headers) return new Response(null, { status: 403 });
  return new Response(null, {
    status: 204,
    headers: {
      ...headers,
      "Access-Control-Allow-Methods": ALLOW_METHODS,
      "Access-Control-Allow-Headers": ALLOW_HEADERS,
      "Access-Control-Max-Age": "86400",
    },
  });
}

function allowedOrigins(env: Env): string[] | null {
  const list = (env.ALLOWED_ORIGINS ?? "")
    .split(",")
    .map((o) => o.trim())
    .filter((o) => o !== "");
  return list.length === 0 ? null : list;
}
