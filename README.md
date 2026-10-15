# Raven Budgeting

A local-first expense tracker and budgeting app. Rust core, Flutter app.

## What it does

Record receipts as they happen — including while traveling — have that spending
automatically become "actual" against a budget, and export everything to a spreadsheet
filterable by month and year. Budgets handle annually-paid items like insurance without
wrecking a single month's report.

Unlike bank-sync apps, this captures **line-item receipt data**. A bank only ever sees
`KROGER $142.87`; this sees what was actually in the basket.

Your records live on your devices and nowhere else. In the app they sync on
their own through a relay you run yourself on Cloudflare's free plan
([docs/relay.md](docs/relay.md)): Settings → *Sync* → *Set up sync* on one
device, *Join with a sync code* on the others. The `raven` CLI can also sync by
a sealed file carried by hand. Everything that leaves a device is sealed
first, under a phrase only your devices know: the relay sees scrambled bytes,
device ids, sizes and timing, and cannot read a receipt.

## Sales tax

Receipts are entered as a subtotal per category; the tax is worked out from where
the store is. Those rates come from the Utah State Tax Commission's [quarterly
publication][utah-rates] — every taxing jurisdiction in the state, not a list
typed in by hand — and unprepared food is taxed at Utah's reduced 3% rather than
the general rate, so a $7.28 grocery subtotal owes $0.22 and not $0.53.

**Utah only, for now.** The rates are one state's publication in one state's file
format. Another state means another publisher, schedule and layout, so the honest
scope is the one state whose file is actually read. Anywhere else can still be
named with its rate typed in.

Rates change on the first day of each quarter. The app checks once the quarter
turns and downloads the new file if it can reach the network; being offline is
normal rather than an error, and the setup screen names the quarter on screen so
a table that stopped updating is visible. `raven rates` shows the same thing, and
`raven rates --update` fetches on demand.

None of this rewrites history: every transaction records the rate used when it
was entered, so a refresh changes what the *next* receipt is taxed at and never
what last March's was.

[utah-rates]: https://tax.utah.gov/business/sales-tax/sales/rates/

## Layout

```
crates/raven-core/   The product: domain, storage, export. No UI.
crates/raven-cli/    `raven` — headless CLI. Debug tool and boundary enforcer.
app/                 The Flutter app. `app/rust/` is its bridge to the core.
```

`raven-core` never touches a UI framework, an async runtime, a path-discovery
crate, or the system clock. See the crate docs for why — each rule maps to a mobile
portability failure.

## Development

Requires the toolchain pinned in `rust-toolchain.toml` (installed automatically by
rustup), plus Flutter for the app.

```sh
cargo test --workspace                 # core + CLI
cargo run -p raven-cli -- --help
cargo install --path crates/raven-cli  # installs `raven`
```

### The Flutter app

The frontend, and the one that goes to Android and iOS. It reads the same
`raven.db` layout the CLI does, so `raven doctor`, `raven export` and `raven backup`
all work against it — point `--db` at the app data directory.
`docs/flutter-port.md` records how it got here and what is left.

A database from before the name Raven Budgeting is moved into place on first
run; see [docs/legacy-database.md](docs/legacy-database.md).

Needs Flutter on `PATH` and `flutter_rust_bridge_codegen` from cargo. The
generated Dart under `app/lib/src/rust/` is committed and never edited by
hand; regenerate it with `flutter_rust_bridge_codegen generate` after changing
anything under `app/rust/src/api/`.

```sh
cd app
flutter pub get
flutter test                                    # widget tests, no device
flutter test integration_test/ -d linux         # calls the real core
flutter run -d linux
```

On Linux the app keeps the sync code in the desktop's keyring, through
libsecret: building it needs `libsecret-1-dev` (`sudo apt install
libsecret-1-dev`; `libsecret-devel` on Fedora, `libsecret` on Arch), and
running it wants a keyring service — GNOME Keyring or KWallet, which a desktop
session usually starts. Without one the app still syncs, and keeps the code in
its database as the web build does (see [docs/relay.md](docs/relay.md)).

`app/rust` is a workspace member, so `cargo build --workspace` compiles it —
but that proves only that it compiles. It is a `cdylib`: nothing links it into
an application until Flutter's own build runs, so a change there is not tested
until `flutter test integration_test/` has run.

To build a throwaway database full of invented receipts and open the app on
it, see [docs/demo.md](docs/demo.md). The same app runs as a static web page;
see [docs/web.md](docs/web.md) for what differs in a browser, and how to build,
host and publish it.

## Documentation

- [docs/demo.md](docs/demo.md) — showing it off: the demo database and the separate Raven Demo app.
- [docs/relay.md](docs/relay.md) — syncing online: the relay you run yourself, which holds only sealed bundles, and deploying it.
- [docs/web.md](docs/web.md) — the web app: what is different in a browser, why your data can disappear, hosting on GitHub Pages and publishing.
- [docs/legacy-database.md](docs/legacy-database.md) — how a database from before the name Raven Budgeting is moved.
- [docs/flutter-port.md](docs/flutter-port.md) — how the Flutter app got here and what is left.

## Platform status

| Platform | Status |
|---|---|
| Linux | Primary target |
| Windows | Planned — build on Windows or CI, not cross-compiled |
| Android | Planned — buildable from Linux via `cargo-ndk` |
| iOS | Designed for, **not buildable without macOS** (Xcode is macOS-only) |
| Web | Static site on GitHub Pages — see [docs/web.md](docs/web.md) |
