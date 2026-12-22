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
//! mirror revision `20261216` of the API, and each keeps the name of the
//! schema it mirrors. Fields that are absent, fields the crate does not know
//! and times are handled as in [`purchases`](crate::purchases).
//!
//! [`OrdersReviewRefundRequest`] is what Google Play is told about a
//! chargeback it asks the developer to review.
//!
//! # Logging
//!
//! An order holds the purchase token and the buyer's address. A refund
//! review holds the refund token and, in its usage events, the user's IP
//! address, location and account IDs. Keep them out of your logs. The `Debug`
//! output of either shows that each is there and not what it is, but for the
//! country of an address or a location.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::conceal::debug_concealing;
pub use crate::purchases::Money;
use crate::serde_util::{is_default, string_enum};

/// One transaction on Google Play, as returned by `orders.get` and
/// `orders.batchGet`.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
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

debug_concealing! {
Order {
    order_id,
    purchase_token => "[purchase token]",
    state,
    create_time,
    last_event_time,
    buyer_address,
    total,
    tax,
    order_details,
    order_history,
    line_items,
    points_details,
    sales_channel,
    developer_revenue_in_buyer_currency,
}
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
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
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

debug_concealing! {
BuyerAddress {
    buyer_country,
    buyer_state => "[state]",
    buyer_postcode => "[postcode]",
}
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

/// What the developer tells Google Play about a chargeback under review: the
/// body of `orders.reviewrefund`.
///
/// Google Play asks for it with a pending refund review notification, which
/// carries the token the request has to hold.
///
/// ```
/// use google_play_billing::orders::{
///     ConsumptionUsageEvent, OrdersReviewRefundRequest, RefundPreference,
/// };
///
/// let mut download = ConsumptionUsageEvent::default();
/// download.consumption_time = Some("2026-12-01T09:30:00Z".parse().unwrap());
/// download.consumption_item_description = Some("Downloaded the album".to_owned());
///
/// let request = OrdersReviewRefundRequest::new("refund-token", RefundPreference::Decline)
///     .with_consumption_percentage_milliunits(100_000)
///     .with_consumption_usage_events(vec![download]);
/// assert_eq!(request.consumption_usage_events.len(), 1);
/// ```
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct OrdersReviewRefundRequest {
    /// The token of the pending refund review notification. Google Play
    /// requires it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_refund_token: Option<String>,
    /// Whether the developer would have Google Play grant the refund.
    /// Google Play requires one.
    #[serde(skip_serializing_if = "is_default")]
    pub refund_preference: RefundPreference,
    /// Whether the user got a free sample, a trial or a description of what
    /// the product does before buying. Google Play requires the member, so
    /// it is always written.
    pub sample_content_provided: bool,
    /// How much of the purchase the user has consumed, in thousandths of a
    /// percent: from 0 to 100,000, where 45,200 is 45.2%. Not needed for a
    /// paid app.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consumption_percentage_milliunits: Option<i32>,
    /// The times the user consumed or used what was bought. Google Play
    /// takes up to 1000 of them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub consumption_usage_events: Vec<ConsumptionUsageEvent>,
}

debug_concealing! {
OrdersReviewRefundRequest {
    pending_refund_token => "[refund token]",
    refund_preference,
    sample_content_provided,
    consumption_percentage_milliunits,
    consumption_usage_events,
}
}

impl OrdersReviewRefundRequest {
    /// A review for the notification that carried `pending_refund_token`,
    /// which says that no sample was provided and lists no usage.
    pub fn new(
        pending_refund_token: impl Into<String>,
        refund_preference: RefundPreference,
    ) -> Self {
        Self {
            pending_refund_token: Some(pending_refund_token.into()),
            refund_preference,
            ..Self::default()
        }
    }

    /// Says that the user got a free sample, a trial or a description of
    /// what the product does before buying.
    pub fn with_sample_content_provided(mut self) -> Self {
        self.sample_content_provided = true;
        self
    }

    /// Says how much of the purchase the user has consumed, in thousandths
    /// of a percent.
    pub fn with_consumption_percentage_milliunits(mut self, milliunits: i32) -> Self {
        self.consumption_percentage_milliunits = Some(milliunits);
        self
    }

    /// Lists the times the user consumed or used what was bought.
    pub fn with_consumption_usage_events(mut self, events: Vec<ConsumptionUsageEvent>) -> Self {
        self.consumption_usage_events = events;
        self
    }
}

string_enum! {
    /// Whether the developer would have Google Play grant a refund.
    pub enum RefundPreference {
        /// Not specified.
        Unspecified => "REFUND_PREFERENCE_UNSPECIFIED",
        /// The refund should be declined.
        Decline => "DECLINE",
        /// The refund should be granted in full.
        Approve => "APPROVE",
        /// The developer has no preference.
        Neutral => "NEUTRAL",
    }
}

/// One time the user consumed or used what was bought.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ConsumptionUsageEvent {
    /// When the user consumed, used, downloaded, opened or streamed the
    /// content.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub consumption_time: Option<Timestamp>,
    /// What was consumed, in the developer's own words. Up to 5000
    /// characters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consumption_item_description: Option<String>,
    /// The IP address the content was consumed from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip_address: Option<String>,
    /// Where the content was consumed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<CoarseLocation>,
    /// The obfuscated ID of the user's account in the app.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obfuscated_account_id: Option<String>,
    /// The obfuscated ID of the user's profile in the app.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obfuscated_profile_id: Option<String>,
}

debug_concealing! {
ConsumptionUsageEvent {
    consumption_time,
    consumption_item_description => "[description]",
    ip_address => "[IP address]",
    location,
    obfuscated_account_id => "[account ID]",
    obfuscated_profile_id => "[profile ID]",
}
}

/// Roughly where content was consumed.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct CoarseLocation {
    /// CLDR region code of the country or region, for example `CH` for
    /// Switzerland. Google Play requires it in a location.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region_code: Option<String>,
    /// The highest subdivision that postal addresses of the country use,
    /// such as a state or a province.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub administrative_area: Option<String>,
    /// The city or town.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locality: Option<String>,
    /// A part of the city or town, such as a neighbourhood or a district.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sublocality: Option<String>,
}

debug_concealing! {
CoarseLocation {
    region_code,
    administrative_area => "[administrative area]",
    locality => "[locality]",
    sublocality => "[sublocality]",
}
}

/// The body of an `orders.batchGet` response.
#[cfg(feature = "client")]
#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct BatchGetOrdersResponse {
    pub(crate) orders: Vec<Order>,
}
