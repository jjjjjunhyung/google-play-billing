use serde::{Deserialize, Serialize};

use crate::serde_util::{is_default, string_enum};

string_enum! {
    /// Whether a purchase has been acknowledged.
    ///
    /// Google Play refunds and revokes a new purchase that stays
    /// unacknowledged for three days. For a prepaid subscription plan shorter
    /// than a week the limit is half the duration of the plan.
    pub enum AcknowledgementState {
        /// Not specified.
        Unspecified => "ACKNOWLEDGEMENT_STATE_UNSPECIFIED",
        /// Not acknowledged yet.
        Pending => "ACKNOWLEDGEMENT_STATE_PENDING",
        /// Acknowledged.
        Acknowledged => "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED",
    }
}

/// An amount of money in one currency.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct Money {
    /// Three-letter ISO 4217 currency code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency_code: Option<String>,
    /// Whole units of the amount. For `USD`, one unit is one dollar.
    #[serde(
        with = "crate::serde_util::int64_string",
        skip_serializing_if = "is_default"
    )]
    pub units: i64,
    /// Billionths of a unit, from -999,999,999 to 999,999,999. It carries the
    /// same sign as `units` unless `units` is zero.
    #[serde(skip_serializing_if = "is_default")]
    pub nanos: i32,
}
