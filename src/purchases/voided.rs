use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::conceal::debug_concealing;
use crate::serde_util::{int_enum, is_default};

/// One page of voided purchases, as returned by
/// `purchases.voidedpurchases.list`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct VoidedPurchasesListResponse {
    /// Counts for the page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_info: Option<PageInfo>,
    /// The tokens of the neighbouring pages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_pagination: Option<TokenPagination>,
    /// The voided purchases of the page.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub voided_purchases: Vec<VoidedPurchase>,
}

impl VoidedPurchasesListResponse {
    /// The token that asks for the next page. `None` on the last page.
    ///
    /// `VoidedPurchases::pages` of the client goes through the pages by itself.
    pub fn next_page_token(&self) -> Option<&str> {
        self.token_pagination
            .as_ref()
            .and_then(|pagination| pagination.next_page_token.as_deref())
    }
}

/// The tokens that lead from one page of a list to its neighbours.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct TokenPagination {
    /// Asks for the next page. Absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page_token: Option<String>,
    /// Asks for the previous page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_page_token: Option<String>,
}

/// Counts for one page of a list.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct PageInfo {
    /// How many results there are in all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_results: Option<i32>,
    /// How many results the page holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_per_page: Option<i32>,
    /// Index of the first result of the page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_index: Option<i32>,
}

/// A purchase that was voided: cancelled, charged back, or refunded and
/// taken back from the user.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct VoidedPurchase {
    /// Resource kind, `androidpublisher#voidedPurchase`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Token of the voided purchase. Every renewal of a subscription shares
    /// the token of the subscription.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_token: Option<String>,
    /// ID of the voided order. A one-time purchase has one order, and a
    /// subscription one for the purchase and one for each renewal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_id: Option<String>,
    /// When the purchase was made.
    #[serde(
        rename = "purchaseTimeMillis",
        with = "crate::serde_util::option_millis",
        skip_serializing_if = "Option::is_none"
    )]
    pub purchase_time: Option<Timestamp>,
    /// When the purchase was cancelled, refunded or charged back.
    #[serde(
        rename = "voidedTimeMillis",
        with = "crate::serde_util::option_millis",
        skip_serializing_if = "Option::is_none"
    )]
    pub voided_time: Option<Timestamp>,
    /// Who voided the purchase.
    #[serde(skip_serializing_if = "is_default")]
    pub voided_source: VoidedSource,
    /// Why the purchase was voided.
    #[serde(skip_serializing_if = "is_default")]
    pub voided_reason: VoidedReason,
    /// How many items a refund of part of a multi-quantity purchase voided.
    /// Such refunds are listed only when the request asks for them. Absent
    /// when the purchase is void as a whole, and also for an order of which
    /// one subscription item was revoked: nothing in the entry says that the
    /// other items go on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voided_quantity: Option<i32>,
}

debug_concealing! {
VoidedPurchase {
    kind,
    purchase_token => "[purchase token]",
    order_id,
    purchase_time,
    voided_time,
    voided_source,
    voided_reason,
    voided_quantity,
}
}

int_enum! {
    /// Who voided a purchase.
    pub enum VoidedSource {
        /// The user.
        User = 0 => "User",
        /// The developer.
        Developer = 1 => "Developer",
        /// Google.
        Google = 2 => "Google",
    }
}

int_enum! {
    /// Why a purchase was voided.
    pub enum VoidedReason {
        /// A reason other than the ones below.
        Other = 0 => "Other",
        /// The user regretted the purchase.
        Remorse = 1 => "Remorse",
        /// The user did not get what was bought.
        NotReceived = 2 => "Not_received",
        /// What was bought did not work.
        Defective = 3 => "Defective",
        /// The purchase was made by accident.
        AccidentalPurchase = 4 => "Accidental_purchase",
        /// The purchase was fraudulent.
        Fraud = 5 => "Fraud",
        /// The buyer disputed a purchase they made themselves.
        FriendlyFraud = 6 => "Friendly_fraud",
        /// The buyer disputed the charge with their payment provider.
        Chargeback = 7 => "Chargeback",
        /// The purchase was not acknowledged in time.
        UnacknowledgedPurchase = 8 => "Unacknowledged_purchase",
    }
}
