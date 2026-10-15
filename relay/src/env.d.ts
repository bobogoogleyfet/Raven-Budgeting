// The Worker's bindings, written by hand: there are three, and `wrangler
// types` would add a generated file to keep in step with wrangler.toml.

declare namespace Cloudflare {
  interface Env {
    MAILBOX: DurableObjectNamespace<import("./mailbox").Mailbox>;
    /** Comma-separated origins browsers may call from; empty allows any. */
    ALLOWED_ORIGINS?: string;
    /** Bundles one device may have waiting. Unset in production (500); the tests lower it. */
    INBOX_LIMIT?: string;
  }
  interface GlobalProps {
    mainModule: typeof import("./index");
    durableNamespaces: "Mailbox";
  }
}

type Env = Cloudflare.Env;
