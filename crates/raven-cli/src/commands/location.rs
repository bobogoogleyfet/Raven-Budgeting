//! `raven location`: store locations and their sales-tax rates.

use std::path::Path;

use clap::Args;
use raven_core::repo::{locations, tax_areas};

use crate::database::open_existing;
use crate::parse::parse_percent_ppm;
use crate::render::format_ppm;

#[derive(Args)]
pub(crate) struct LocationArgs {
    /// The location to create or update. Omit to list them all.
    #[arg(long, value_name = "NAME")]
    name: Option<String>,

    /// Sales-tax rate as a percent, e.g. `7.75`. Stored as parts-per-million,
    /// so 9.4375% is exact rather than rounded to two decimals.
    #[arg(long, value_name = "PERCENT", value_parser = parse_percent_ppm)]
    rate: Option<u32>,

    /// Make this the default location for receipts that name none.
    #[arg(long)]
    home: bool,
}

/// List locations, or create/update one.
///
/// This exists because without it the app gives advice it makes impossible to
/// take. The seeded `Home` location carries a 0% rate, so every receipt that
/// names no rate reconciles to $0.00 tax and `preview_transaction` warns "no
/// tax was applied: this location has no tax rate set" — and until now there
/// was no command that could set one. The alternatives were passing `--rate`
/// on every single receipt forever, or creating a second location just to
/// carry a rate the first one should have had.
///
/// The rate is only ever a *prefill* for an editable estimate. A receipt
/// prints the real tax, and the real tax always wins; nothing here can
/// overwrite a figure the user typed.
pub(crate) fn run_location(path: &Path, args: &LocationArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;

    let Some(name) = args.name.as_deref() else {
        if args.rate.is_some() || args.home {
            anyhow::bail!("--rate and --home need a --name to apply to");
        }
        return list_locations(&db);
    };

    // Created at the given rate, or 0 when none was supplied. `get_or_create`
    // deliberately does not overwrite an existing location's rate, so the
    // writes below are what make this command able to *change* one.
    let location = locations::get_or_create(&db, name, args.rate.unwrap_or(0))?;
    let published = tax_areas::find_by_name(&db, name)?;
    match (args.rate, &published) {
        // An explicit --rate is a correction and wins over the publication,
        // and `set_rate` unlinks the location so the next quarterly refresh
        // does not put the published figure back.
        (Some(rate), _) => locations::set_rate(&db, location.id, rate)?,
        // A name the state publishes brings all three of its rates and keeps
        // following them, which is what makes `--update` reach this location.
        (None, Some(area)) => locations::adopt_area(
            &db,
            location.id,
            &area.code,
            area.combined_rate_ppm,
            area.food_rate_ppm,
            area.restaurant_rate_ppm,
        )?,
        (None, None) => {}
    }
    if args.home {
        // Moves the flag rather than adding a second home: the schema's
        // ux_location_home index permits only one.
        locations::set_home(&db, location.id)?;
    }

    list_locations(&db)
}

fn list_locations(db: &raven_core::Db) -> anyhow::Result<()> {
    let all = locations::list(db)?;
    if all.is_empty() {
        outln!("no locations yet — `raven location --name NAME --rate PERCENT` adds one");
        return Ok(());
    }

    let width = all.iter().map(|l| l.name.len()).max().unwrap_or(4);
    for location in &all {
        outln!(
            "  {:<width$}  {:>18}{}",
            location.name,
            format_ppm(location.tax_rate_ppm),
            if location.is_home { "  (home)" } else { "" },
        );
    }
    outln!();
    outln!(
        "A rate only prefills an editable estimate. The receipt's own tax always wins,\n\
         and `--tax` on `raven add` is never overwritten."
    );
    Ok(())
}
