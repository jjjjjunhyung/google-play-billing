//! The order resource of the Google Play Developer API.
//!
//! An [`Order`] is the record of one transaction: what was bought, what the
//! buyer paid, and what happened to the payment afterwards. A one-time
//! purchase has one order. A subscription has one for the purchase and one
//! for each renewal, and all of them share the purchase token of the
//! subscription.
//!
//! The types need no network access: parse a response body with
//! `serde_json`, or let the client of this crate fetch and parse it. They
//! mirror revision `20261210` of the API, and each keeps the name of the
//! schema it mirrors. Fields that are absent, fields the crate does not know
//! and times are handled as in [`purchases`](crate::purchases).
//!
//! # Logging
//!
//! An order holds the purchase token and the buyer's address. The `Debug`
//! output of an order contains them, so keep it out of your logs.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

pub use crate::purchases::Money;
use crate::serde_util::{is_default, string_enum};

/// One transaction on Google Play, as returned by `orders.get` and
/// `orders.batchGet`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct Order {
    /// ID of the order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_id: Option<String>,
    /// Token of the purchase the order belongs to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_token: Option<String>,
    /// The state of the order.
    #[serde(skip_serializing_if = "is_default")]
    pub state: OrderState,
    /// When the order was created.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub create_time: Option<Timestamp>,
    /// When the latest event of the order happened.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub last_event_time: Option<Timestamp>,
    /// The buyer's address, as far as taxes depend on it. Where Google is
    /// the merchant of record it holds the country only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buyer_address: Option<BuyerAddress>,
    /// What the buyer paid in the end, with discounts and taxes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<Money>,
    /// The tax that was part of the payment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tax: Option<Money>,
    /// How the order was set up when it was created.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_details: Option<OrderDetails>,
    /// The events that changed the order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_history: Option<OrderHistory>,
    /// The items of the order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub line_items: Vec<LineItem>,
    /// The Play Points that were applied to the order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub points_details: Option<PointsDetails>,
    /// Where the order was placed.
    #[serde(skip_serializing_if = "is_default")]
    pub sales_channel: SalesChannel,
    /// The developer's revenue from the order in the buyer's currency, after
    /// partial refunds, taxes and fees.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub developer_revenue_in_buyer_currency: Option<Money>,
}

string_enum! {
    /// The state of an order.
    pub enum OrderState {
        /// Not specified.
        Unspecified => "STATE_UNSPECIFIED",
        /// Created and waiting to be processed.
        Pending => "PENDING",
        /// Processed.
        Processed => "PROCESSED",
        /// Cancelled before it was processed.
        Canceled => "CANCELED",
        /// A refund was requested and waits to be processed.
        PendingRefund => "PENDING_REFUND",
        /// Part of the amount was refunded.
        PartiallyRefunded => "PARTIALLY_REFUNDED",
        /// The full amount was refunded.
        Refunded => "REFUNDED",
    }
}

string_enum! {
    /// Where an order was placed.
    pub enum SalesChannel {
        /// Not specified.
        Unspecified => "SALES_CHANNEL_UNSPECIFIED",
        /// In the app.
        InApp => "IN_APP",
        /// In the app, running in a PC emulator.
        PcEmulator => "PC_EMULATOR",
        /// In the native PC version of the app.
        NativePc => "NATIVE_PC",
        /// In the Google Play store.
        PlayStore => "PLAY_STORE",
        /// Outside the Google Play store.
        OutsidePlayStore => "OUTSIDE_PLAY_STORE",
    }
}

/// The buyer's address, as far as taxes depend on it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct BuyerAddress {
    /// ISO 3166-1 alpha-2 country code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buyer_country: Option<String>,
    /// The state, province or other top-level subdivision of the country.
    /// Absent where Google is the merchant of record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buyer_state: Option<String>,
    /// Postal code. Absent where Google is the merchant of record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buyer_postcode: Option<String>,
}

/// How an order was set up when it was created.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct OrderDetails {
    /// Whether the listed price included tax.
    #[serde(skip_serializing_if = "is_default")]
    pub tax_inclusive: bool,
}

/// The events that changed an order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct OrderHistory {
    /// Present once the order was processed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub processed_event: Option<ProcessedEvent>,
    /// Present once the order was cancelled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancellation_event: Option<CancellationEvent>,
    /// Present once the order was refunded in full.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refund_event: Option<RefundEvent>,
    /// The partial refunds of the order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub partial_refund_events: Vec<PartialRefundEvent>,
}

/// The processing of an order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ProcessedEvent {
    /// When the order was processed.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub event_time: Option<Timestamp>,
}

/// The cancellation of an order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct CancellationEvent {
    /// When the order was cancelled.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub event_time: Option<Timestamp>,
}

/// The full refund of an order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct RefundEvent {
    /// When the order was refunded.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub event_time: Option<Timestamp>,
    /// The amounts that were refunded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refund_details: Option<RefundDetails>,
    /// Why the order was refunded.
    #[serde(skip_serializing_if = "is_default")]
    pub refund_reason: RefundReason,
}

string_enum! {
    /// Why an order was refunded.
    pub enum RefundReason {
        /// Not specified.
        Unspecified => "REFUND_REASON_UNSPECIFIED",
        /// A reason other than the ones below.
        Other => "OTHER",
        /// The buyer disputed the charge with their payment provider.
        Chargeback => "CHARGEBACK",
    }
}

/// The amounts of a full or partial refund.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct RefundDetails {
    /// The amount that was refunded, tax included.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<Money>,
    /// The tax that was refunded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tax: Option<Money>,
}

/// A refund of part of an order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct PartialRefundEvent {
    /// When the partial refund was created.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub create_time: Option<Timestamp>,
    /// When the partial refund was processed.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub process_time: Option<Timestamp>,
    /// The state of the partial refund.
    #[serde(skip_serializing_if = "is_default")]
    pub state: PartialRefundState,
    /// The amounts that were refunded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refund_details: Option<RefundDetails>,
}

string_enum! {
    /// The state of a partial refund.
    pub enum PartialRefundState {
        /// Not specified.
        Unspecified => "STATE_UNSPECIFIED",
        /// Created but not processed yet.
        Pending => "PENDING",
        /// Processed.
        ProcessedSuccessfully => "PROCESSED_SUCCESSFULLY",
    }
}

/// One item of an order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct LineItem {
    /// The name the developer gave the product, in the buyer's language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_title: Option<String>,
    /// Product ID of the item, for example `monthly001`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
    /// The price the item was listed at in the Play Store, with or without
    /// tax. It leaves out the discounts Google paid for, and only those.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listing_price: Option<Money>,
    /// What the buyer paid for the item, with discounts and tax.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<Money>,
    /// The tax paid for the item.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tax: Option<Money>,
    /// Present if the item is a one-time purchase.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub one_time_purchase_details: Option<OneTimePurchaseDetails>,
    /// Present if the item is a subscription.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_details: Option<SubscriptionDetails>,
    /// Present if the item is a paid app.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paid_app_details: Option<PaidAppDetails>,
}

/// Details of a one-time purchase in an order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct OneTimePurchaseDetails {
    /// How many items were bought.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantity: Option<i32>,
    /// ID of the offer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_id: Option<String>,
    /// ID of the purchase option. For an offer, the purchase option the
    /// offer belongs to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_option_id: Option<String>,
    /// Present only for a rental.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rental_details: Option<RentalDetails>,
    /// Present only for a preorder, also after the preorder was fulfilled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preorder_details: Option<PreorderDetails>,
}

/// Marks a rental.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RentalDetails {}

/// Marks a preorder.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PreorderDetails {}

/// Marks a paid app.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PaidAppDetails {}

/// Details of a subscription in an order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct SubscriptionDetails {
    /// ID of the base plan.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_plan_id: Option<String>,
    /// ID of the offer the subscription is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_id: Option<String>,
    /// The pricing phase of the period the order paid for. Google has
    /// deprecated the field in favour of
    /// [`offer_phase_details`](Self::offer_phase_details).
    #[serde(skip_serializing_if = "is_default")]
    pub offer_phase: OfferPhase,
    /// The pricing phase of the period the order paid for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_phase_details: Option<OfferPhaseDetails>,
    /// When the period the order paid for begins.
    ///
    /// This and the end time are what they were when the order was
    /// processed, and are meant for accounting. The purchase tells when the
    /// subscription ends now: see
    /// [`SubscriptionPurchaseV2::expiry_time`](crate::purchases::SubscriptionPurchaseV2::expiry_time).
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub service_period_start_time: Option<Timestamp>,
    /// When the period the order paid for ends.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub service_period_end_time: Option<Timestamp>,
}

string_enum! {
    /// The pricing phase of a subscription period.
    pub enum OfferPhase {
        /// Not specified.
        Unspecified => "OFFER_PHASE_UNSPECIFIED",
        /// The base price.
        Base => "BASE",
        /// An introductory price.
        Introductory => "INTRODUCTORY",
        /// A free trial.
        FreeTrial => "FREE_TRIAL",
    }
}

/// The pricing phase of the period an order paid for. One member is set.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct OfferPhaseDetails {
    /// Set for a period at the base price.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_details: Option<BaseDetails>,
    /// Set for a period at an introductory price.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub introductory_price_details: Option<IntroductoryPriceDetails>,
    /// Set for a free trial.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_trial_details: Option<FreeTrialDetails>,
    /// Set for a proration period.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proration_period_details: Option<ProrationPeriodDetails>,
}

/// Marks a period at the base price.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BaseDetails {}

/// Marks a period at an introductory price.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct IntroductoryPriceDetails {}

/// Marks a free trial.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FreeTrialDetails {}

/// A proration period: one worked out when a plan changes, to cover what
/// the user already paid for, or one that brings the renewal date of an
/// add-on in line with the base item.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ProrationPeriodDetails {
    /// The pricing phase the proration period took in, if it took one in.
    #[serde(skip_serializing_if = "is_default")]
    pub original_offer_phase: OfferPhase,
}

/// The Play Points that were applied to an order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct PointsDetails {
    /// ID of the Play Points offer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub points_offer_id: Option<String>,
    /// What the coupon takes off the price. Present only when a Play Points
    /// coupon was used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub points_coupon_value: Option<Money>,
    /// The share of the cost the promotion takes off, in millionths: from 0
    /// to 1,000,000, where 500,000 is half.
    #[serde(
        with = "crate::serde_util::option_int64_string",
        skip_serializing_if = "Option::is_none"
    )]
    pub points_discount_rate_micros: Option<i64>,
    /// How many Play Points were spent on the order.
    #[serde(
        with = "crate::serde_util::option_int64_string",
        skip_serializing_if = "Option::is_none"
    )]
    pub points_spent: Option<i64>,
}

/// The body of an `orders.batchGet` response.
#[cfg(feature = "client")]
#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct BatchGetOrdersResponse {
    pub(crate) orders: Vec<Order>,
}
