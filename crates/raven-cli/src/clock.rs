//! The clock, read here and never in `raven-core`.

use chrono::{Local, Utc};
use raven_core::YearMonth;

/// An ISO-8601 UTC timestamp in the same shape as the schema's `strftime`
/// default, so hand-written rows and app-written rows sort together.
///
/// The clock is read here rather than in the core. Rule 3 forbids the *core*
/// from doing it — a frontend is exactly the layer that is allowed to know
/// what time it is.
pub(crate) fn now_iso() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// Milliseconds since the epoch, for the sync clock.
///
/// Read here for the same reason [`now_iso`] is: the core is not allowed to
/// ask what time it is, and a frontend is.
pub(crate) fn now_millis() -> u64 {
    u64::try_from(Utc::now().timestamp_millis()).unwrap_or(0)
}

/// The month the user means when they do not say.
///
/// The clock is read here, never in `raven-core`: rule 3 forbids the core
/// from deriving dates from it, and a frontend is exactly the layer that is
/// allowed to know what month it is.
pub(crate) fn current_month() -> YearMonth {
    YearMonth::from_date(Local::now().date_naive())
}
