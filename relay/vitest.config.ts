import { cloudflareTest } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vitest/config";

/**
 * The relay key the tests claim with. Not a secret: it exists only in the
 * Worker under test. The real one is set with `wrangler secret put` and is
 * never in this repository.
 */
export const TEST_ONLY_CLAIM_KEY = "test-only-claim-key-not-a-secret";

export default defineConfig({
  plugins: [
    cloudflareTest({
      wrangler: { configPath: "./wrangler.toml" },
      miniflare: {
        bindings: {
          CLAIM_KEY: TEST_ONLY_CLAIM_KEY,
          // The caps are lowered so reaching them takes a handful of requests
          // rather than hundreds; the code under test is the same. The byte
          // cap stays above one 16 MiB bundle so the 413 test still holds.
          INBOX_LIMIT: "5",
          MAILBOX_BYTES: String(20 * 1024 * 1024),
          RECIPIENT_LIMIT: "4",
          SOCKETS_PER_DEVICE: "2",
          SOCKETS_PER_MAILBOX: "3",
        },
      },
    }),
  ],
});
