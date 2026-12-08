# The database from before Raven Budgeting

Releases from before the name Raven Budgeting kept the books in
`personal-accounting/pacc.db` (and as `pacc.db` in a phone's app directory),
and read `$PACC_DB`. The first time the CLI or the app looks for its default
database and finds only the old one, it moves it, with its `-wal` and `-shm`,
to `raven-budgeting/raven.db`; it never overwrites a file already there, and
never moves anything for the demo or for a path given with `--db` or
`$RAVEN_DB`. A `$PACC_DB` in a shell profile is no longer read — rename it to
`$RAVEN_DB`. The web app keeps its database's old name inside the browser.
