# Showing it off

`scripts/demo.sh` builds a throwaway database and opens the app on it — eight
months of receipts, twenty-one budgets, a fund waiting to be set aside and an
inbox with work in it. Every row goes in through `raven`, so the figures on
screen are the real core's arithmetic and only the receipts are invented.

```sh
scripts/demo.sh                    # build, then run on the Linux desktop
scripts/demo.sh --device android   # build, install, and push to a connected phone
scripts/demo.sh --build-only       # just the database
```

It writes to `$TMPDIR/raven-demo-$(id -u)/raven.db` — named for your user
because `/tmp` is shared — never to the database the app normally opens, and
rebuilds it from nothing every run. Set `RAVEN_DEMO_DIR` to put it elsewhere.

The demo is its own app, **Raven Demo**, on every platform, so it can be open
beside Raven Budgeting and never sees the real app's data. One flag does it:
`--dart-define=RAVEN_DEMO=true`, which `demo.sh` passes. On Android the build
is `com.tannerhathaway.app.demo`, installed beside the real app rather than
over it. On Linux it is GTK application `com.tannerhathaway.app.demo` in a
window titled Raven Demo; on Windows the window and the file properties say
Raven Demo; on macOS the bundle is `com.tannerhathaway.app.demo`. An iOS demo
also needs the id as a build setting, which the build asks for rather than
guess — `FLUTTER_XCODE_PRODUCT_BUNDLE_IDENTIFIER=com.tannerhathaway.app.demo`
(see `scripts/demo-bundle.sh`).

Every debug build is the demo too, so plain `flutter run` opens Raven Demo
and never the real books. That matters most on a phone: the real app there is
signed with the release key, and a debug build under the same package would
not install over it — the flutter tool's answer to that is to uninstall the
real app, data and all. Under the demo's package the two sit side by side. A
debug build starts with an empty database; `scripts/demo.sh --device android`
fills it, and a later `flutter run` installs over it and keeps what is there.
To run the real app from source, use `flutter run --release`; `--profile` is
signed with the debug key under the real package, so it has the same problem.

On the desktop the demo keeps its data in `raven-budgeting-demo` beside
the real `raven-budgeting` directory, and reads `$RAVEN_DEMO_DB` rather
than `$RAVEN_DB` — which names the real books, so a demo that honoured it could
open them. `demo.sh` sets `RAVEN_DEMO_DB` to the database it just built.

The amounts wander so the screens do not read as generated, but they wander
identically every time: a demo that shows different figures on each run
cannot be rehearsed.
