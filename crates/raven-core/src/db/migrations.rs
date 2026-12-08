//! Schema migrations, versioned by `PRAGMA user_version`.
//!
//! Every migration file is listed **explicitly** below. Globbing a directory
//! would hide the ordering in the filesystem, where a rename silently reorders
//! the schema. A literal list is reviewable in a diff.
//!
//! # Shipped migrations are immutable
//!
//! Once a migration has run against a real database, editing it makes fresh
//! installs diverge from existing ones with no error anywhere — `user_version`
//! still says 1, so nothing re-runs. Additions go in a new file.
//! [`MIGRATION_SOURCES`] is public so the test suite can hash each one and
//! fail loudly if that rule is broken.

use rusqlite::Connection;

use crate::error::{CoreError, Result};

/// Every shipped migration, as `(file name, SQL)`, in application order.
///
/// The file name is carried alongside the text so a hash-mismatch failure can
/// name the offending file instead of an index.
pub const MIGRATION_SOURCES: &[(&str, &str)] = &[
    ("001_init.sql", include_str!("schema/001_init.sql")),
    (
        "002_food_rate.sql",
        include_str!("schema/002_food_rate.sql"),
    ),
    (
        "003_utah_rates.sql",
        include_str!("schema/003_utah_rates.sql"),
    ),
    ("004_taxable.sql", include_str!("schema/004_taxable.sql")),
    (
        "005_restaurant_rate.sql",
        include_str!("schema/005_restaurant_rate.sql"),
    ),
    (
        "006_budget_contribution.sql",
        include_str!("schema/006_budget_contribution.sql"),
    ),
    (
        "007_group_obligation.sql",
        include_str!("schema/007_group_obligation.sql"),
    ),
    ("008_sync.sql", include_str!("schema/008_sync.sql")),
    (
        "009_sync_baseline.sql",
        include_str!("schema/009_sync_baseline.sql"),
    ),
    (
        "010_sync_resend.sql",
        include_str!("schema/010_sync_resend.sql"),
    ),
    (
        "011_sync_forwarding.sql",
        include_str!("schema/011_sync_forwarding.sql"),
    ),
    (
        "012_category_kind.sql",
        include_str!("schema/012_category_kind.sql"),
    ),
    (
        "013_sync_ledger.sql",
        include_str!("schema/013_sync_ledger.sql"),
    ),
];

/// The `user_version` a fully migrated database reports.
pub const SCHEMA_VERSION: usize = MIGRATION_SOURCES.len();

/// Brings the database to [`SCHEMA_VERSION`], or leaves it untouched on error.
///
/// `user_version` counts the migrations applied. Everything pending runs in one
/// transaction, so a failure part-way cannot leave a half-migrated file.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    let current: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let current = current as usize;
    if current > SCHEMA_VERSION {
        return Err(CoreError::Migration(format!(
            "the database is at schema version {current}, newer than this build's {SCHEMA_VERSION}"
        )));
    }
    if current == SCHEMA_VERSION {
        return Ok(());
    }

    let tx = conn.transaction()?;
    for (name, sql) in &MIGRATION_SOURCES[current..] {
        tx.execute_batch(sql)
            .map_err(|e| CoreError::Migration(format!("{name}: {e}")))?;
    }
    tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_from_a_newer_build_is_refused() {
        let mut conn = Connection::open_in_memory().expect("in-memory database");
        conn.execute_batch(&format!("PRAGMA user_version = {}", SCHEMA_VERSION + 1))
            .expect("set user_version");
        assert!(matches!(migrate(&mut conn), Err(CoreError::Migration(_))));
    }

    #[test]
    fn a_failed_migration_rolls_everything_back() {
        // 001 creates tables that 002 onward expect, so starting at 1 on an
        // empty database has to fail, and has to leave user_version alone.
        let mut conn = Connection::open_in_memory().expect("in-memory database");
        conn.pragma_update(None, "user_version", 1)
            .expect("set user_version");
        assert!(matches!(migrate(&mut conn), Err(CoreError::Migration(_))));
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .expect("read user_version");
        assert_eq!(version, 1);
    }

    #[test]
    fn schema_version_tracks_the_file_list() {
        assert_eq!(SCHEMA_VERSION, 13);
        assert_eq!(MIGRATION_SOURCES[0].0, "001_init.sql");
        assert_eq!(MIGRATION_SOURCES[1].0, "002_food_rate.sql");
        assert_eq!(MIGRATION_SOURCES[2].0, "003_utah_rates.sql");
        assert_eq!(MIGRATION_SOURCES[3].0, "004_taxable.sql");
        assert_eq!(MIGRATION_SOURCES[4].0, "005_restaurant_rate.sql");
        assert_eq!(MIGRATION_SOURCES[5].0, "006_budget_contribution.sql");
        assert_eq!(MIGRATION_SOURCES[6].0, "007_group_obligation.sql");
        assert_eq!(MIGRATION_SOURCES[7].0, "008_sync.sql");
        assert_eq!(MIGRATION_SOURCES[8].0, "009_sync_baseline.sql");
        assert_eq!(MIGRATION_SOURCES[9].0, "010_sync_resend.sql");
        assert_eq!(MIGRATION_SOURCES[10].0, "011_sync_forwarding.sql");
        assert_eq!(MIGRATION_SOURCES[11].0, "012_category_kind.sql");
        assert_eq!(MIGRATION_SOURCES[12].0, "013_sync_ledger.sql");
        assert!(MIGRATION_SOURCES.iter().all(|(_, sql)| !sql.is_empty()));
    }
}
