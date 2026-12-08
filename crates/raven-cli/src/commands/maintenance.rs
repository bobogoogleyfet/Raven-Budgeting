//! Looking after the database file itself: `raven init`, `doctor` and
//! `backup`.

use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::Args;
use raven_core::db::integrity::Severity;
use raven_core::db::{Db, SCHEMA_VERSION, check_all, seed_defaults};
use raven_core::repo::tax_areas;
use raven_core::service::rates as rates_service;

use crate::database::{ensure_parent_dir, open_existing};

#[derive(Args)]
pub(crate) struct BackupArgs {
    /// Destination file. Must not already exist.
    #[arg(long = "to", value_name = "PATH")]
    pub(crate) to: PathBuf,
}

pub(crate) fn run_init(path: &Path) -> anyhow::Result<()> {
    ensure_parent_dir(path)?;
    let existed = path.exists();

    let db = Db::open(path).with_context(|| format!("could not open {}", path.display()))?;
    seed_defaults(&db).context("could not install the default categories")?;
    // `init` is also the upgrade path — it reports "updated" on a database that
    // already existed — and these are the gaps an upgrade leaves. A migration
    // can add the rate table but cannot fill it, because the data is a
    // compiled-in snapshot rather than SQL; and it cannot know that a location
    // called "Provo, UT" is the jurisdiction the state calls "Provo".
    rates_service::ensure_installed(&db).context("could not install the bundled rate table")?;
    let linked = raven_core::adopt_published_areas(&db)
        .context("could not link locations to their published rates")?;

    let counts = Counts::read(&db)?;
    outln!(
        "{} {}",
        if existed { "updated" } else { "created" },
        path.display()
    );
    outln!("  schema     user_version={}", db.user_version()?);
    outln!(
        "  seeded     {} groups, {} categories, {} stores, {} locations",
        counts.groups,
        counts.categories,
        counts.merchants,
        counts.locations
    );
    match tax_areas::release(&db)? {
        Some(release) => outln!(
            "  rates      {} ({} jurisdictions)",
            release.quarter,
            tax_areas::count(&db)?
        ),
        None => outln!("  rates      none"),
    }
    if linked > 0 {
        outln!(
            "  linked     {} location{} to published rates",
            linked,
            if linked == 1 { "" } else { "s" }
        );
    }
    Ok(())
}

/// Returns `true` when the database is healthy.
pub(crate) fn run_doctor(path: &Path) -> anyhow::Result<bool> {
    let db = open_existing(path)?;
    let counts = Counts::read(&db)?;
    let user_version = db.user_version()?;
    let journal_mode = db.journal_mode()?;
    let foreign_keys = db.foreign_keys_enabled()?;

    outln!("database        {}", path.display());
    outln!("user_version    {user_version}");
    outln!("journal_mode    {journal_mode}");
    outln!(
        "foreign_keys    {}",
        if foreign_keys { "on" } else { "off" }
    );
    outln!("category_groups {}", counts.groups);
    outln!("categories      {}", counts.categories);
    outln!("locations       {}", counts.locations);
    outln!("merchants       {}", counts.merchants);
    outln!("transactions    {}", counts.txns);
    outln!("splits          {}", counts.splits);

    // Errors and warnings are counted separately on purpose. A warning is
    // legitimate user behaviour — archiving a category you have historical
    // spend in produces one — so folding warnings into a single total would
    // make "0 invariant violations" drift away from meaning "healthy" as soon
    // as the database sees real use, and a number that is never zero stops
    // being read at all.
    let violations = check_all(&db).context("integrity check failed")?;
    let (errors, warnings): (Vec<_>, Vec<_>) = violations
        .iter()
        .partition(|v| v.severity() == Severity::Error);

    outln!();
    outln!("{} errors, {} warnings", errors.len(), warnings.len());
    for v in errors.iter().chain(&warnings) {
        outln!("  [{:?}] {v}", v.severity());
    }

    // Only errors make the database unhealthy, and only errors set the exit
    // code. Warnings are reported and then got out of the way of.
    let mut healthy = errors.is_empty();

    if usize::try_from(user_version).unwrap_or(usize::MAX) != SCHEMA_VERSION {
        outln!("  [Error] user_version is {user_version}, expected {SCHEMA_VERSION}");
        healthy = false;
    }
    if !foreign_keys {
        // Should be impossible via Db::open; if it ever happens, every
        // REFERENCES clause in the schema is decorative.
        outln!("  [Error] foreign_keys is off");
        healthy = false;
    }

    Ok(healthy)
}

pub(crate) fn run_backup(path: &Path, dest: &Path) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    ensure_parent_dir(dest)?;
    db.backup(dest)
        .with_context(|| format!("could not back up to {}", dest.display()))?;
    outln!("backed up {} -> {}", path.display(), dest.display());
    Ok(())
}

struct Counts {
    groups: i64,
    categories: i64,
    locations: i64,
    merchants: i64,
    txns: i64,
    splits: i64,
}

impl Counts {
    fn read(db: &Db) -> anyhow::Result<Counts> {
        let n = |table: &str| -> anyhow::Result<i64> {
            // Table names are literals from the call below, never user input.
            Ok(db
                .conn()
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?)
        };
        Ok(Counts {
            groups: n("category_group")?,
            categories: n("category")?,
            locations: n("location")?,
            merchants: n("merchant")?,
            txns: n("txn")?,
            splits: n("txn_split")?,
        })
    }
}
