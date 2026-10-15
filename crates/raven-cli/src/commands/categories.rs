//! `raven categories`: the category taxonomy.

use std::path::Path;

use raven_core::repo::categories;

use crate::database::open_existing;

pub(crate) fn run_categories(path: &Path) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let groups = categories::list_groups(&db)?;
    let all = categories::list(&db)?;

    for group in &groups {
        let members: Vec<&raven_core::Category> =
            all.iter().filter(|c| c.group_id == group.id).collect();
        if members.is_empty() {
            continue;
        }
        outln!(
            "{}{}",
            group.name,
            if group.is_hidden { " (hidden)" } else { "" }
        );
        for category in members {
            outln!("  {}", category.name);
        }
    }
    outln!();
    outln!(
        "{} categories in {} groups. --category takes a name, a unique prefix, or Group/Name.",
        all.len(),
        groups.len()
    );
    Ok(())
}
