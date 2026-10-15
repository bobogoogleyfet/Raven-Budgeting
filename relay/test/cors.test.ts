import { describe, expect, it } from "vitest";
import { corsHeaders, preflight } from "../src/cors";

// ALLOWED_ORIGINS is fixed for the Worker under test, so the listed case is
// tested on the functions directly.
const listed = { ALLOWED_ORIGINS: " https://a.example , https://b.example" } as Env;

describe("ALLOWED_ORIGINS", () => {
  it("allows any origin when empty", () => {
    expect(corsHeaders("https://x.example", {} as Env)).toEqual({ "Access-Control-Allow-Origin": "*" });
  });

  it("echoes a listed origin and varies on it", () => {
    expect(corsHeaders("https://b.example", listed)).toEqual({
      "Access-Control-Allow-Origin": "https://b.example",
      Vary: "Origin",
    });
  });

  it("refuses an unlisted origin's preflight", () => {
    expect(corsHeaders("https://x.example", listed)).toBeNull();
    const req = new Request("https://relay.test/v1/health", {
      method: "OPTIONS",
      headers: { Origin: "https://x.example" },
    });
    expect(preflight(req, listed).status).toBe(403);
  });
});
