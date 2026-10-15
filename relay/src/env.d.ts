// The Worker's bindings, written by hand: there are few, and `wrangler types`
// would add a generated file to keep in step with wrangler.toml.

declare namespace Cloudflare {
  interface Env {
    MAILBOX: DurableObjectNamespace<import("./mailbox").Mailbox>;
    /**
     * The relay key: what a request must carry in X-Raven-Claim to claim an
     * unused mailbox. A secret, set with `wrangler secret put CLAIM_KEY` and
     * never in a file here. Unset, every claim is refused.
     */
    CLAIM_KEY?: string;
    /**
     * Limits claims and failed attempts per caller address. Optional: the
     * relay works without it, unlimited, if an account cannot have one.
     */
    RATE_LIMIT?: RateLimit;
    /** Comma-separated origins browsers may call from; empty allows any. */
    ALLOWED_ORIGINS?: string;
    // The caps below are unset in production, which uses the values in
    // mailbox.ts; the tests lower them.
    /** Bundles one device may have waiting (500). */
    INBOX_LIMIT?: string;
    /** Bytes of bundles one mailbox may hold (256 MiB). */
    MAILBOX_BYTES?: string;
    /** Devices one mailbox may hold bundles for (16). */
    RECIPIENT_LIMIT?: string;
    /** Watch sockets per device (4). */
    SOCKETS_PER_DEVICE?: string;
    /** Watch sockets per mailbox (32). */
    SOCKETS_PER_MAILBOX?: string;
  }
  interface GlobalProps {
    mainModule: typeof import("./index");
    durableNamespaces: "Mailbox";
  }
}

type Env = Cloudflare.Env;
