//! One module per subcommand, or per group of closely related ones: each
//! holds its arguments and its handler.

pub(crate) mod budget;
pub(crate) mod calc;
pub(crate) mod categories;
pub(crate) mod entry;
pub(crate) mod export;
pub(crate) mod location;
pub(crate) mod maintenance;
pub(crate) mod rates;
pub(crate) mod report;
pub(crate) mod sync;
mod sync_relay;
pub(crate) mod transactions;
