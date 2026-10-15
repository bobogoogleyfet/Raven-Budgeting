# The web app

The same app as a static page: the core compiled to WebAssembly, the database
SQLite inside the browser's IndexedDB. There is no account, no analytics, and
no fonts or scripts from anybody else's servers. The page talks to its own
origin and, when it was built with one, to the sync relay its owner runs
([relay.md](relay.md)) — which is handed only bundles already sealed under
the sync phrase, and sees nothing but scrambled bytes, device ids, sizes and
timing. Its Content-Security-Policy (in `app/web/index.html`) has the browser
enforce that rather than take the code's word for it: `build-web.sh` adds the
relay's origin, https and wss, to `connect-src` and nothing else.

```sh
RAVEN_RELAY=https://raven-relay.<you>.workers.dev \
  scripts/build-web.sh                 # Rust → app/web/pkg/, Flutter → app/build/web, then checks
scripts/publish-web.sh ../raven-site   # copy into a clone of the site repo; prints the git commands
```

`build-web.sh` needs what `scripts/build-web-bridge.sh` lists (the
`wasm32-unknown-unknown` target, clang, `wasm-bindgen-cli`), and fails the
build if the output mentions a host it has not been told about, has lost its
policy, or contains anything shaped like data. The relay has to be
`https://` (a relay on this machine excepted), and is the one host the
checks accept beyond the usual few; without `RAVEN_RELAY` the page has no
online sync, and its policy stays at its own origin. To try a build locally:
`python3 -m http.server -d app/build/web 8080` and open
`http://localhost:8080` — localhost, because the storage and locking APIs the
app needs exist only in a secure context, and a LAN address is not one.

What is different in a browser:

- **Sync is automatic through the relay**, when the build has one. Join with
  the phrase the device with your records shows (Settings → *Online* →
  *Start syncing online* there, *Join with a phrase* here) and from then on
  the tab keeps up on its own: when it opens, when you come back to it, when
  the relay says something has arrived, and a couple of seconds after each
  change. There is no Wi-Fi sync: a page has no sockets.
- **The sealed file still works**, relay or not. Export downloads it and
  Import opens the browser's file picker. A page cannot tell a saved download
  from a cancelled one, so an export is not counted as sent until you press
  *Mark as sent*.
- **Without a relay, a new browser starts by joining with a file.** On the desktop or phone
  that has your records, Settings → Sync → *For a new device* writes a copy
  of everything; in the browser, *Join with a file* takes that copy in place
  of the starting categories it seeded. The ordinary export file will not do
  for this — once a device is paired it holds only what changed since the
  last exchange — and joining from it is refused before anything is replaced.
  After joining, the two exchange files as usual.
- **Rates come from a file you download.** The Tax Commission's server does
  not allow pages from other sites to read it, and the policy would not let
  the page ask. In Settings, *Import rate workbook…* installs the quarter's
  spreadsheet once you have downloaded it from tax.utah.gov.
- **One tab at a time.** Each tab keeps its own copy of the database in memory
  and writes it back, so two at once would corrupt it. A second tab is turned
  away with a message saying so; close the other and reload.
- Characters outside Roboto — CJK, emoji — show as boxes. The engine would
  otherwise fetch fallback fonts from Google.

## Your data can disappear

A browser's storage belongs to the browser. **Safari deletes everything a site
has stored after seven days of use without a visit to it**, on macOS and iOS
alike. Clearing browsing data deletes it in any browser, and a private window
forgets it on closing. The app asks for persistent storage, which Chrome, Edge
and Firefox may grant, but nothing overrides Safari's rule. Settings says so
beside the sync section; treat the browser as one device of a pair, never the
only copy.

## Hosting: a GitHub organisation of its own

GitHub Pages is free and serves static files, which is all this needs. The
catch is the origin. A browser keeps storage per origin, and every Pages site
under one account shares that account's: `<user>.github.io/raven` and
`<user>.github.io/anything-else` are the same origin, so any page ever
published under the account could open Raven's database and read the ledger
in it. So the site gets an origin nobody else can publish to:

1. Create a free GitHub organisation used for this and nothing else — no other
   repositories with Pages, now or later.
2. In it, create a **public** repository named `<org>.github.io` (free Pages
   needs a public repository). It holds the built site only: never source,
   never data. `publish-web.sh` refuses to copy anything that looks like a
   database, a sync file or an export, into it or out of the build.
3. In its settings, under Pages, deploy from the `main` branch, root folder.
4. Clone it beside this repository. Each release is then `build-web.sh`,
   `publish-web.sh ../<org>.github.io`, a look at `git status`, a commit and a
   push.

The app is served from the root of `https://<org>.github.io/`, which is why
the build's base href is `/`. The source repository stays wherever it is and
is never published.

Pages cannot set response headers, so the policy is a `<meta>` tag, and a
`<meta>` policy cannot forbid framing. Another site can embed the page, but in
current browsers an embedded copy gets storage of its own — an empty
database — rather than yours.
