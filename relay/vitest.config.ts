import { cloudflareTest } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [
    cloudflareTest({
      wrangler: { configPath: "./wrangler.toml" },
      // A queue limit of 500 would take 500 posts to test; the code under test
      // is the same at 5.
      miniflare: { bindings: { INBOX_LIMIT: "5" } },
    }),
  ],
});
