use serde::{Deserialize, Serialize};

use crate::conceal::debug_concealing;
use crate::serde_util::int_enum;

/// A change to a subscription purchase.
///
/// The notification says only that something changed. Fetch the purchase with
/// [`purchase_token`](Self::purchase_token) to learn its current state.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SubscriptionNotification {
    /// Version of this notification, `"1.0"` at the time of writing.
    #[serde(default)]
    pub version: String,
    /// What happened to the subscription.
    #[serde(default)]
    pub notification_type: SubscriptionNotificationType,
    /// Token of the subscription purchase the notification is about.
    pub purchase_token: String,
    /// Product ID of the subscription.
    ///
    /// The current reference no longer lists this field, so it may be absent.
    /// The line items of the purchase are the reliable source of product IDs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_id: Option<String>,
}

debug_concealing! {
SubscriptionNotification {
    version,
    notification_type,
    purchase_token => "[purchase token]",
    subscription_id,
}
}

int_enum! {
    /// What a [`SubscriptionNotification`] reports.
    pub enum SubscriptionNotificationType {
        /// Recovered from account hold, or resumed from pause.
        Recovered = 1 => "SUBSCRIPTION_RECOVERED",
        /// An active subscription was renewed.
        Renewed = 2 => "SUBSCRIPTION_RENEWED",
        /// Cancelled, either by the user or by the system.
        Canceled = 3 => "SUBSCRIPTION_CANCELED",
        /// A new subscription was purchased.
        Purchased = 4 => "SUBSCRIPTION_PURCHASED",
        /// Entered account hold.
        OnHold = 5 => "SUBSCRIPTION_ON_HOLD",
        /// Entered the grace period.
        InGracePeriod = 6 => "SUBSCRIPTION_IN_GRACE_PERIOD",
        /// The user restored a cancelled subscription before it expired.
        Restarted = 7 => "SUBSCRIPTION_RESTARTED",
        /// The user confirmed a price change. Deprecated by Google, and still
        /// sent, next to `SUBSCRIPTION_PRICE_CHANGE_UPDATED`.
        PriceChangeConfirmed = 8 => "SUBSCRIPTION_PRICE_CHANGE_CONFIRMED",
        /// The next renewal was pushed back.
        Deferred = 9 => "SUBSCRIPTION_DEFERRED",
        /// Paused.
        Paused = 10 => "SUBSCRIPTION_PAUSED",
        /// The pause schedule changed.
        PauseScheduleChanged = 11 => "SUBSCRIPTION_PAUSE_SCHEDULE_CHANGED",
        /// Revoked from the user before the expiry time.
        Revoked = 12 => "SUBSCRIPTION_REVOKED",
        /// Expired.
        Expired = 13 => "SUBSCRIPTION_EXPIRED",
        /// An item in a subscription bundle changed. It came when an item was
        /// removed at the renewal, and when one was revoked. An item the user
        /// adds comes with a new purchase instead.
        ItemsChanged = 17 => "SUBSCRIPTION_ITEMS_CHANGED",
        /// An installment subscription was set to cancel when its commitment ends.
        /// With no payment of the commitment left, [`Canceled`](Self::Canceled)
        /// came instead.
        CancellationScheduled = 18 => "SUBSCRIPTION_CANCELLATION_SCHEDULED",
        /// The price change details of an item were updated.
        PriceChangeUpdated = 19 => "SUBSCRIPTION_PRICE_CHANGE_UPDATED",
        /// A pending subscription transaction was cancelled, or its payment was
        /// declined. If it was to change a subscription, that one goes on.
        PendingPurchaseCanceled = 20 => "SUBSCRIPTION_PENDING_PURCHASE_CANCELED",
        /// A plan transition was scheduled, is about to start, or was cancelled.
        PlanTransitionUpdated = 21 => "SUBSCRIPTION_PLAN_TRANSITION_UPDATED",
        /// The consent period for a price step-up began, or the user consented.
        PriceStepUpConsentUpdated = 22 => "SUBSCRIPTION_PRICE_STEP_UP_CONSENT_UPDATED",
    }
}

/// A change to a one-time product purchase.
///
/// Sent only when one-time product notifications are turned on for the app.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct OneTimeProductNotification {
    /// Version of this notification, `"1.0"` at the time of writing.
    #[serde(default)]
    pub version: String,
    /// What happened to the purchase.
    #[serde(default)]
    pub notification_type: OneTimeProductNotificationType,
    /// Token of the purchase or the reward the notification is about.
    pub purchase_token: String,
    /// Product ID of the one-time product. A purchase of several products at
    /// once has none here: fetch it to see them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
}

debug_concealing! {
OneTimeProductNotification {
    version,
    notification_type,
    purchase_token => "[purchase token]",
    sku,
}
}

int_enum! {
    /// What a [`OneTimeProductNotification`] reports.
    pub enum OneTimeProductNotificationType {
        /// The product was purchased.
        Purchased = 1 => "ONE_TIME_PRODUCT_PURCHASED",
        /// The purchase or the reward was cancelled or revoked.
        Canceled = 2 => "ONE_TIME_PRODUCT_CANCELED",
        /// The user was given the product as a Play Games reward.
        ///
        /// Fetch it by its purchase token and give the product as for a
        /// purchase, but do not count it as revenue. A reward has no order
        /// ID, so tell one from another by the purchase token. It came without
        /// the account ID of the app too: the user is the one whose app sends
        /// you the token. Google Play takes back a reward that is not
        /// acknowledged or consumed within three days.
        Rewarded = 3 => "ONE_TIME_PRODUCT_REWARDED",
    }
}

/// A purchase that was voided, for example by a refund or a chargeback.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct VoidedPurchaseNotification {
    /// Token of the voided purchase.
    pub purchase_token: String,
    /// Order that was voided. A subscription has one order per renewal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_id: Option<String>,
    /// Whether a subscription or a one-time product was voided.
    #[serde(default)]
    pub product_type: VoidedProductType,
    /// Whether the whole purchase or part of its quantity was voided.
    #[serde(default)]
    pub refund_type: VoidedRefundType,
}

debug_concealing! {
VoidedPurchaseNotification {
    purchase_token => "[purchase token]",
    order_id,
    product_type,
    refund_type,
}
}

int_enum! {
    /// The kind of product a [`VoidedPurchaseNotification`] is about.
    pub enum VoidedProductType {
        /// A subscription.
        Subscription = 1 => "PRODUCT_TYPE_SUBSCRIPTION",
        /// A one-time product.
        OneTime = 2 => "PRODUCT_TYPE_ONE_TIME",
    }
}

int_enum! {
    /// How much of a purchase a [`VoidedPurchaseNotification`] voided.
    ///
    /// A value that Google's reference does not list came too: `3`, for an
    /// order of which one item had been revoked, five minutes after that. The
    /// other item of the subscription went on.
    pub enum VoidedRefundType {
        /// The whole purchase.
        FullRefund = 1 => "REFUND_TYPE_FULL_REFUND",
        /// Part of the quantity of a multi-quantity purchase.
        QuantityBasedPartialRefund = 2 => "REFUND_TYPE_QUANTITY_BASED_PARTIAL_REFUND",
    }
}

/// A refund request that waits for the developer's review.
///
/// Google expects a refund suggestion within 24 hours, sent with the order
/// review-refund API and [`pending_refund_token`](Self::pending_refund_token).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PendingRefundReviewNotification {
    /// Version of this notification, `"1.0"` at the time of writing.
    #[serde(default)]
    pub version: String,
    /// Identifies the refund request under review.
    pub pending_refund_token: String,
    /// Order the refund was requested for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_id: Option<String>,
    /// Why the refund was requested.
    #[serde(default)]
    pub refund_reason: RefundReason,
    /// Obfuscated account ID the app supplied when the purchase was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obfuscated_account_id: Option<String>,
    /// Obfuscated profile ID the app supplied when the purchase was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obfuscated_profile_id: Option<String>,
}

debug_concealing! {
PendingRefundReviewNotification {
    version,
    pending_refund_token => "[refund token]",
    order_id,
    refund_reason,
    obfuscated_account_id => "[account ID]",
    obfuscated_profile_id => "[profile ID]",
}
}

int_enum! {
    /// Why a refund under review was requested.
    ///
    /// Google documents a single reason so far and says more may follow.
    pub enum RefundReason {
        /// The user disputed the charge with their payment provider.
        Chargeback = 7 => "CHARGEBACK",
    }
}

/// A test message sent from the Play Console to check the Pub/Sub setup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct TestNotification {
    /// Version of this notification, `"1.0"` at the time of writing.
    #[serde(default)]
    pub version: String,
}
