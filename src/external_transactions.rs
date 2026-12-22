//! External transactions: what an app sold through a billing system other
//! than Google Play's, and reports to Google Play.
//!
//! An app that offers alternative billing (user choice billing or
//! alternative billing only) or takes part in the external offers program
//! reports each transaction it makes outside Google Play's billing, within
//! 24 hours of its completion: new purchases, renewals, top-ups, upgrades,
//! downgrades and app downloads. It reports refunds too, for which Google's
//! guide sets no time limit. Google Play bills its service fee from these
//! reports. The service account needs the Play Console permission *Manage
//! orders and subscriptions*.
//!
//! The app gets an external transaction token from Google Play Billing when
//! the user goes through the alternative billing flow. The first transaction
//! of a purchase carries that token. A later transaction of the same
//! recurring purchase, such as a renewal, names the first transaction
//! instead, by the ID it was reported with:
//!
//! ```
//! use google_play_billing::Timestamp;
//! use google_play_billing::external_transactions::{
//!     ExternalSubscriptionType, ExternalTransaction, ExternalTransactionAddress, Price,
//!     RecurringExternalTransaction,
//! };
//!
//! let completed: Timestamp = "2026-02-22T12:45:00Z".parse().unwrap();
//! let amount = |micros| Price::new(micros, "KRW");
//!
//! // The first payment of a subscription, reported as `123-456-789`.
//! let first = ExternalTransaction::recurring(
//!     RecurringExternalTransaction::first("token-from-the-app", ExternalSubscriptionType::Recurring),
//!     completed,
//!     amount(12_634_000_000),
//!     amount(1_263_000_000),
//!     ExternalTransactionAddress::new("KR"),
//! );
//!
//! // A renewal, reported under an ID of its own.
//! let renewal = ExternalTransaction::recurring(
//!     RecurringExternalTransaction::later("123-456-789", ExternalSubscriptionType::Recurring),
//!     completed,
//!     amount(12_634_000_000),
//!     amount(1_263_000_000),
//!     ExternalTransactionAddress::new("KR"),
//! );
//! # let _ = (first, renewal);
//! ```
//!
//! The ID of each transaction is yours to choose: 1 to 63 letters, digits,
//! `_` and `-`, unique within the app, and without personal or confidential
//! information.
//!
//! The app gets the external transaction token when the user goes through
//! the alternative billing flow, before any payment. It does not show that
//! the user paid: report a transaction once your payment system says it is
//! complete. Record it in your own store first and report from there, so
//! that a report that fails is made again within the 24 hours.
//!
//! The token belongs to that user's purchase, so keep it out of your logs.
//! The errors of the client and the `Debug` output of the types here leave it
//! out.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::conceal::debug_concealing;
use crate::serde_util::{is_default, string_enum};

/// A transaction made outside Google Play's billing: what is reported with
/// `externaltransactions.createexternaltransaction`, and what Google Play
/// answers with.
///
/// Start a report from [`one_time`](Self::one_time) or
/// [`recurring`](Self::recurring), which set the members Google Play
/// requires. The members marked as set by Google Play are left out of a
/// report.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ExternalTransaction {
    /// Package name of the app. Set by Google Play.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_name: Option<String>,
    /// The ID the transaction was reported with. Set by Google Play.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_transaction_id: Option<String>,
    /// When the transaction was completed. Google Play requires it.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub transaction_time: Option<Timestamp>,
    /// When Google Play was told of the transaction. Set by Google Play.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub create_time: Option<Timestamp>,
    /// The amount before tax, as first reported, before any refund. Google
    /// Play requires it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_pre_tax_amount: Option<Price>,
    /// The tax, as first reported, before any refund. Google Play requires
    /// it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_tax_amount: Option<Price>,
    /// The amount before tax after the refunds so far. Set by Google Play.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_pre_tax_amount: Option<Price>,
    /// The tax after the refunds so far. Set by Google Play.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_tax_amount: Option<Price>,
    /// The state of the transaction. Set by Google Play.
    #[serde(skip_serializing_if = "is_default")]
    pub transaction_state: ExternalTransactionState,
    /// Present if the transaction was made with a test account. Google Play
    /// charges no fee for it. Set by Google Play.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_purchase: Option<ExternalTransactionTestPurchase>,
    /// Set for a transaction that is not part of a recurring series, such as
    /// the purchase of a one-time product or an app download.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub one_time_transaction: Option<OneTimeExternalTransaction>,
    /// Set for a transaction that is part of a recurring series, such as a
    /// payment of a subscription.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recurring_transaction: Option<RecurringExternalTransaction>,
    /// The address of the user, for the tax. Google Play requires it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_tax_address: Option<ExternalTransactionAddress>,
    /// The code of a partner program the app takes part in, which Google Play
    /// needs to work out its service fee. The Play Media Experience Program
    /// requires it on reports of alternative billing. A transaction of the
    /// external offers program takes none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transaction_program_code: Option<i32>,
    /// Details the external offers program needs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_offer_details: Option<ExternalOfferDetails>,
    /// Details the external content links program needs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_content_link_details: Option<ExternalContentLinkDetails>,
}

impl ExternalTransaction {
    /// A report of a transaction that is not part of a recurring series,
    /// such as the purchase of a one-time product or an app download, with
    /// the external transaction token the app got for it.
    pub fn one_time(
        external_transaction_token: impl Into<String>,
        transaction_time: Timestamp,
        pre_tax_amount: Price,
        tax_amount: Price,
        user_tax_address: ExternalTransactionAddress,
    ) -> Self {
        Self {
            one_time_transaction: Some(OneTimeExternalTransaction {
                external_transaction_token: Some(external_transaction_token.into()),
            }),
            ..Self::reported(
                transaction_time,
                pre_tax_amount,
                tax_amount,
                user_tax_address,
            )
        }
    }

    /// A report of a transaction that is part of a recurring series, such as
    /// a payment of a subscription.
    pub fn recurring(
        recurring: RecurringExternalTransaction,
        transaction_time: Timestamp,
        pre_tax_amount: Price,
        tax_amount: Price,
        user_tax_address: ExternalTransactionAddress,
    ) -> Self {
        Self {
            recurring_transaction: Some(recurring),
            ..Self::reported(
                transaction_time,
                pre_tax_amount,
                tax_amount,
                user_tax_address,
            )
        }
    }

    fn reported(
        transaction_time: Timestamp,
        pre_tax_amount: Price,
        tax_amount: Price,
        user_tax_address: ExternalTransactionAddress,
    ) -> Self {
        Self {
            transaction_time: Some(transaction_time),
            original_pre_tax_amount: Some(pre_tax_amount),
            original_tax_amount: Some(tax_amount),
            user_tax_address: Some(user_tax_address),
            ..Self::default()
        }
    }

    /// Reports the code of the partner program the app takes part in. A
    /// transaction of the external offers program takes none.
    pub fn with_transaction_program_code(mut self, code: i32) -> Self {
        self.transaction_program_code = Some(code);
        self
    }

    /// Adds the details the external offers program needs.
    pub fn with_external_offer_details(mut self, details: ExternalOfferDetails) -> Self {
        self.external_offer_details = Some(details);
        self
    }

    /// Adds the details the external content links program needs.
    pub fn with_external_content_link_details(
        mut self,
        details: ExternalContentLinkDetails,
    ) -> Self {
        self.external_content_link_details = Some(details);
        self
    }

    /// The transaction as a report sends it: without the members Google Play
    /// sets.
    #[cfg(any(feature = "client", test))]
    pub(crate) fn as_report(&self) -> Self {
        Self {
            package_name: None,
            external_transaction_id: None,
            create_time: None,
            current_pre_tax_amount: None,
            current_tax_amount: None,
            transaction_state: ExternalTransactionState::default(),
            test_purchase: None,
            ..self.clone()
        }
    }

    /// The external transaction token the transaction carries, if it is
    /// the first of its purchase and was reported with one.
    pub fn external_transaction_token(&self) -> Option<&str> {
        let one_time = self
            .one_time_transaction
            .as_ref()
            .and_then(|one_time| one_time.external_transaction_token.as_deref());
        let recurring = self
            .recurring_transaction
            .as_ref()
            .and_then(|recurring| recurring.external_transaction_token.as_deref());
        one_time.or(recurring)
    }
}

/// An amount of money, as external transactions give it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct Price {
    /// The amount in millionths of the base unit of the currency. For `USD`,
    /// `1_990_000` is $1.99. A report writes it also when it is zero, as
    /// Google's guide does for a free trial.
    #[serde(with = "crate::serde_util::int64_string")]
    pub price_micros: i64,
    /// Three-letter ISO 4217 currency code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
}

impl Price {
    /// An amount of `price_micros` millionths of the base unit of
    /// `currency`, a three-letter ISO 4217 code.
    ///
    /// ```
    /// use google_play_billing::external_transactions::Price;
    ///
    /// let price = Price::new(1_990_000, "USD"); // $1.99
    /// assert_eq!(price.price_micros, 1_990_000);
    /// ```
    pub fn new(price_micros: i64, currency: impl Into<String>) -> Self {
        Self {
            price_micros,
            currency: Some(currency.into()),
        }
    }
}

/// The address of the user, for the tax.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ExternalTransactionAddress {
    /// Two-letter ISO 3166-1 alpha-2 region code. Google Play requires it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region_code: Option<String>,
    /// The top-level administrative subdivision of the region, such as a
    /// state. Google Play requires it only for transactions in India, where
    /// it takes the names of the states and union territories in capitals,
    /// such as `KERALA`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub administrative_area: Option<String>,
}

debug_concealing! {
ExternalTransactionAddress {
    region_code,
    administrative_area => "[administrative area]",
}
}

impl ExternalTransactionAddress {
    /// The address in `region_code`, a two-letter ISO 3166-1 alpha-2 code.
    pub fn new(region_code: impl Into<String>) -> Self {
        Self {
            region_code: Some(region_code.into()),
            administrative_area: None,
        }
    }

    /// Adds the administrative area, which transactions in India need.
    pub fn with_administrative_area(mut self, area: impl Into<String>) -> Self {
        self.administrative_area = Some(area.into());
        self
    }
}

/// A transaction that is not part of a recurring series.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct OneTimeExternalTransaction {
    /// The token the app got when the user went through the alternative
    /// billing flow. Sent with the report only: Google Play does not answer
    /// with it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_transaction_token: Option<String>,
}

debug_concealing! {
OneTimeExternalTransaction {
    external_transaction_token => "[external transaction token]",
}
}

/// A transaction that is part of a recurring series, such as a payment of a
/// subscription or of a one-time product paid in several parts, like a
/// preorder.
///
/// Start from [`first`](Self::first) for the first transaction of the
/// series and from [`later`](Self::later) for the others.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct RecurringExternalTransaction {
    /// The token the app got when the user went through the alternative
    /// billing flow. Only the first transaction of a series carries it. Sent
    /// with the report only: Google Play does not answer with it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_transaction_token: Option<String>,
    /// The ID the first transaction of the series was reported with. Every
    /// later transaction of the series names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_external_transaction_id: Option<String>,
    /// Set for a subscription.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_subscription: Option<ExternalSubscription>,
    /// Set for a recurring product that is not a subscription, such as a
    /// preorder or a one-time product paid in several parts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_recurring_product: Option<OtherRecurringProduct>,
    /// The program of a subscription that was reported by hand before. Set
    /// only on the transaction that moves the subscription to these reports,
    /// in place of the token and of the initial transaction ID. Sent with
    /// the report only. Google means to retire it with reporting by hand.
    #[serde(skip_serializing_if = "is_default")]
    pub migrated_transaction_program: ExternalTransactionProgram,
}

debug_concealing! {
RecurringExternalTransaction {
    external_transaction_token => "[external transaction token]",
    initial_external_transaction_id,
    external_subscription,
    other_recurring_product,
    migrated_transaction_program,
}
}

impl RecurringExternalTransaction {
    /// The first transaction of a subscription, with the external
    /// transaction token the app got for it.
    pub fn first(
        external_transaction_token: impl Into<String>,
        subscription_type: ExternalSubscriptionType,
    ) -> Self {
        Self {
            external_transaction_token: Some(external_transaction_token.into()),
            external_subscription: Some(ExternalSubscription { subscription_type }),
            ..Self::default()
        }
    }

    /// A later transaction of a subscription, such as a renewal or a
    /// top-up, which names the first transaction by the ID it was reported
    /// with.
    pub fn later(
        initial_external_transaction_id: impl Into<String>,
        subscription_type: ExternalSubscriptionType,
    ) -> Self {
        Self {
            initial_external_transaction_id: Some(initial_external_transaction_id.into()),
            external_subscription: Some(ExternalSubscription { subscription_type }),
            ..Self::default()
        }
    }
}

/// The kind of an external subscription.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ExternalSubscription {
    /// Whether the subscription renews by itself or is prepaid. Google Play
    /// requires it.
    #[serde(skip_serializing_if = "is_default")]
    pub subscription_type: ExternalSubscriptionType,
}

string_enum! {
    /// Whether an external subscription renews by itself or is prepaid.
    pub enum ExternalSubscriptionType {
        /// Not specified.
        Unspecified => "SUBSCRIPTION_TYPE_UNSPECIFIED",
        /// It renews by itself until it is cancelled.
        Recurring => "RECURRING",
        /// It is paid for in advance and ends unless it is topped up.
        Prepaid => "PREPAID",
    }
}

/// Marks a recurring product that is not a subscription.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct OtherRecurringProduct {}

/// Marks a transaction made with a test account.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ExternalTransactionTestPurchase {}

string_enum! {
    /// The state of an external transaction.
    pub enum ExternalTransactionState {
        /// Not specified.
        Unspecified => "TRANSACTION_STATE_UNSPECIFIED",
        /// Reported to Google Play.
        Reported => "TRANSACTION_REPORTED",
        /// Refunded in full.
        Canceled => "TRANSACTION_CANCELED",
    }
}

string_enum! {
    /// The program of a subscription that was reported by hand before.
    pub enum ExternalTransactionProgram {
        /// Not specified.
        Unspecified => "EXTERNAL_TRANSACTION_PROGRAM_UNSPECIFIED",
        /// User choice billing.
        UserChoiceBilling => "USER_CHOICE_BILLING",
        /// Alternative billing only.
        AlternativeBillingOnly => "ALTERNATIVE_BILLING_ONLY",
    }
}

/// Details the external offers program needs.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ExternalOfferDetails {
    /// What the link the user followed led to. Required for an app download
    /// and for digital content bought in an app installed through Google
    /// Play.
    #[serde(skip_serializing_if = "is_default")]
    pub link_type: ExternalOfferLinkType,
    /// Package name of the app downloaded. Required for an app download.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_app_package: Option<String>,
    /// Category of the app downloaded, as given in the Play Console when the
    /// app was verified. Required for an app download.
    #[serde(skip_serializing_if = "is_default")]
    pub installed_app_category: ExternalOfferAppCategory,
    /// The ID the download of the app was reported with. Required for a
    /// transaction made in an app installed from outside Google Play.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_download_event_external_transaction_id: Option<String>,
}

string_enum! {
    /// What the link of an external offer led to.
    pub enum ExternalOfferLinkType {
        /// Not specified.
        Unspecified => "EXTERNAL_OFFER_LINK_TYPE_UNSPECIFIED",
        /// An offer of digital content.
        DigitalContentOffer => "LINK_TO_DIGITAL_CONTENT_OFFER",
        /// The download of an app.
        AppDownload => "LINK_TO_APP_DOWNLOAD",
    }
}

string_enum! {
    /// The category of an app downloaded through an external offer.
    pub enum ExternalOfferAppCategory {
        /// Not specified.
        Unspecified => "EXTERNAL_OFFER_APP_CATEGORY_UNSPECIFIED",
        /// An app.
        App => "APP",
        /// A game.
        Game => "GAME",
    }
}

/// Details the external content links program needs.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ExternalContentLinkDetails {
    /// What the link the user followed led to. Google Play requires it.
    #[serde(skip_serializing_if = "is_default")]
    pub link_type: ExternalContentLinkType,
    /// Package name of the app installed. Required for an app install.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_app_package: Option<String>,
    /// Category of the app installed, as given in the Play Console when the
    /// app was verified. Required for an app install.
    #[serde(skip_serializing_if = "is_default")]
    pub external_app_category: ExternalContentAppCategory,
}

string_enum! {
    /// What an external content link led to.
    pub enum ExternalContentLinkType {
        /// Not specified.
        Unspecified => "EXTERNAL_CONTENT_LINK_TYPE_UNSPECIFIED",
        /// An offer of digital content.
        DigitalContentOffer => "LINK_TO_DIGITAL_CONTENT_OFFER",
        /// The download of an app.
        AppDownload => "LINK_TO_APP_DOWNLOAD",
    }
}

string_enum! {
    /// The category of an app installed through an external content link.
    pub enum ExternalContentAppCategory {
        /// Not specified.
        Unspecified => "EXTERNAL_CONTENT_APP_CATEGORY_UNSPECIFIED",
        /// An app.
        App => "APP",
        /// A game.
        Game => "GAME",
    }
}

/// A refund of an external transaction: the body of
/// `externaltransactions.refundexternaltransaction`.
///
/// Google Play requires one kind of refund, so start from
/// [`full`](Self::full) or [`partial`](Self::partial). A refund of a
/// subscription names the payment it refunds, by the ID that payment was
/// reported with.
///
/// ```
/// use google_play_billing::Timestamp;
/// use google_play_billing::external_transactions::{Price, RefundExternalTransactionRequest};
///
/// let refunded: Timestamp = "2026-03-01T09:00:00Z".parse().unwrap();
/// let refund = RefundExternalTransactionRequest::partial(
///     refunded,
///     "refund-1",
///     Price::new(5_000_000_000, "KRW"),
/// );
/// assert!(refund.full_refund.is_none());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct RefundExternalTransactionRequest {
    /// When the transaction was refunded. Google Play requires it.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub refund_time: Option<Timestamp>,
    /// Set for a refund of what is left of the transaction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_refund: Option<FullRefund>,
    /// Set for a refund of part of the transaction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partial_refund: Option<PartialRefund>,
}

impl RefundExternalTransactionRequest {
    /// A refund of what is left of the transaction, made at `refund_time`.
    pub fn full(refund_time: Timestamp) -> Self {
        Self {
            refund_time: Some(refund_time),
            full_refund: Some(FullRefund {}),
            partial_refund: None,
        }
    }

    /// A refund of `pre_tax_amount`, made at `refund_time`. `refund_id`
    /// tells the refund from the others of the transaction: Google Play
    /// refuses a second refund with the same ID.
    pub fn partial(
        refund_time: Timestamp,
        refund_id: impl Into<String>,
        pre_tax_amount: Price,
    ) -> Self {
        Self {
            refund_time: Some(refund_time),
            full_refund: None,
            partial_refund: Some(PartialRefund {
                refund_id: Some(refund_id.into()),
                refund_pre_tax_amount: Some(pre_tax_amount),
            }),
        }
    }
}

/// Marks a refund of what is left of a transaction.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FullRefund {}

/// A refund of part of a transaction.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct PartialRefund {
    /// The ID of the refund, unique among the refunds of the transaction.
    /// Google Play requires it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refund_id: Option<String>,
    /// The amount refunded, before tax. It must be less than what is left of
    /// the transaction. Google Play requires it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refund_pre_tax_amount: Option<Price>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn completed() -> Timestamp {
        "2022-02-22T12:45:00Z".parse().unwrap()
    }

    #[test]
    fn writes_the_report_of_a_renewal_as_googles_guide_does() {
        let renewal = ExternalTransaction::recurring(
            RecurringExternalTransaction::later("123-456-789", ExternalSubscriptionType::Recurring),
            completed(),
            Price::new(12_634_000_000, "KRW"),
            Price::new(1_263_000_000, "KRW"),
            ExternalTransactionAddress::new("KR"),
        );
        assert_eq!(
            serde_json::to_value(&renewal).unwrap(),
            json!({
                "originalPreTaxAmount": { "priceMicros": "12634000000", "currency": "KRW" },
                "originalTaxAmount": { "priceMicros": "1263000000", "currency": "KRW" },
                "transactionTime": "2022-02-22T12:45:00Z",
                "recurringTransaction": {
                    "initialExternalTransactionId": "123-456-789",
                    "externalSubscription": { "subscriptionType": "RECURRING" },
                },
                "userTaxAddress": { "regionCode": "KR" },
            })
        );
    }

    #[test]
    fn writes_the_report_of_a_first_payment_and_of_an_app_download() {
        let first = ExternalTransaction::recurring(
            RecurringExternalTransaction::first("my_token", ExternalSubscriptionType::Prepaid),
            completed(),
            Price::new(0, "INR"),
            Price::new(0, "INR"),
            ExternalTransactionAddress::new("IN").with_administrative_area("KERALA"),
        )
        .with_transaction_program_code(42);
        assert_eq!(
            serde_json::to_value(&first).unwrap(),
            json!({
                "originalPreTaxAmount": { "priceMicros": "0", "currency": "INR" },
                "originalTaxAmount": { "priceMicros": "0", "currency": "INR" },
                "transactionTime": "2022-02-22T12:45:00Z",
                "recurringTransaction": {
                    "externalTransactionToken": "my_token",
                    "externalSubscription": { "subscriptionType": "PREPAID" },
                },
                "userTaxAddress": { "regionCode": "IN", "administrativeArea": "KERALA" },
                "transactionProgramCode": 42,
            })
        );
        assert_eq!(first.external_transaction_token(), Some("my_token"));

        let download = ExternalTransaction::one_time(
            "my_token",
            completed(),
            Price::new(0, "USD"),
            Price::new(0, "USD"),
            ExternalTransactionAddress::new("US"),
        )
        .with_external_offer_details(ExternalOfferDetails {
            link_type: ExternalOfferLinkType::AppDownload,
            installed_app_package: Some("my.external.app".to_owned()),
            installed_app_category: ExternalOfferAppCategory::App,
            app_download_event_external_transaction_id: None,
        });
        assert_eq!(
            serde_json::to_value(&download).unwrap(),
            json!({
                "originalPreTaxAmount": { "priceMicros": "0", "currency": "USD" },
                "originalTaxAmount": { "priceMicros": "0", "currency": "USD" },
                "transactionTime": "2022-02-22T12:45:00Z",
                "oneTimeTransaction": { "externalTransactionToken": "my_token" },
                "userTaxAddress": { "regionCode": "US" },
                "externalOfferDetails": {
                    "linkType": "LINK_TO_APP_DOWNLOAD",
                    "installedAppPackage": "my.external.app",
                    "installedAppCategory": "APP",
                },
            })
        );
        assert_eq!(download.external_transaction_token(), Some("my_token"));
    }

    #[test]
    fn writes_the_move_of_a_subscription_reported_by_hand() {
        let moved = RecurringExternalTransaction {
            external_subscription: Some(ExternalSubscription {
                subscription_type: ExternalSubscriptionType::Recurring,
            }),
            migrated_transaction_program: ExternalTransactionProgram::UserChoiceBilling,
            ..RecurringExternalTransaction::default()
        };
        assert_eq!(
            serde_json::to_value(&moved).unwrap(),
            json!({
                "externalSubscription": { "subscriptionType": "RECURRING" },
                "migratedTransactionProgram": "USER_CHOICE_BILLING",
            })
        );
    }

    #[test]
    fn reads_what_google_play_answers() {
        let answer = json!({
            "packageName": "com.myapp.android",
            "externalTransactionId": "abc-def-ghi",
            "transactionTime": "2022-02-22T12:45:00Z",
            "createTime": "2022-02-22T13:00:00.123Z",
            "originalPreTaxAmount": { "priceMicros": "12634000000", "currency": "KRW" },
            "originalTaxAmount": { "priceMicros": "1263000000", "currency": "KRW" },
            "currentPreTaxAmount": { "priceMicros": "7634000000", "currency": "KRW" },
            "currentTaxAmount": { "priceMicros": "763000000", "currency": "KRW" },
            "transactionState": "TRANSACTION_REPORTED",
            "testPurchase": {},
            "recurringTransaction": {
                "initialExternalTransactionId": "123-456-789",
                "externalSubscription": { "subscriptionType": "RECURRING" },
                "otherRecurringProduct": {},
            },
            "userTaxAddress": { "regionCode": "KR" },
            "externalContentLinkDetails": {
                "linkType": "LINK_TO_DIGITAL_CONTENT_OFFER",
                "externalAppCategory": "GAME",
            },
            "aMemberThisCrateDoesNotKnow": true,
        });
        let transaction: ExternalTransaction = serde_json::from_value(answer).unwrap();
        assert_eq!(
            transaction.external_transaction_id.as_deref(),
            Some("abc-def-ghi")
        );
        assert_eq!(
            transaction.create_time,
            Some("2022-02-22T13:00:00.123Z".parse().unwrap())
        );
        assert_eq!(
            transaction.current_pre_tax_amount,
            Some(Price::new(7_634_000_000, "KRW"))
        );
        assert_eq!(
            transaction.transaction_state,
            ExternalTransactionState::Reported
        );
        assert!(transaction.test_purchase.is_some());
        let recurring = transaction.recurring_transaction.as_ref().unwrap();
        assert!(recurring.other_recurring_product.is_some());
        assert_eq!(
            transaction
                .external_content_link_details
                .unwrap()
                .external_app_category,
            ExternalContentAppCategory::Game
        );
    }

    #[test]
    fn leaves_out_of_a_report_what_google_play_sets() {
        let answer: ExternalTransaction = serde_json::from_value(json!({
            "packageName": "com.myapp.android",
            "externalTransactionId": "abc-def-ghi",
            "createTime": "2022-02-22T13:00:00Z",
            "currentPreTaxAmount": { "priceMicros": "7634000000", "currency": "KRW" },
            "currentTaxAmount": { "priceMicros": "763000000", "currency": "KRW" },
            "transactionState": "TRANSACTION_REPORTED",
            "testPurchase": {},
            "transactionTime": "2022-02-22T12:45:00Z",
            "originalPreTaxAmount": { "priceMicros": "12634000000", "currency": "KRW" },
            "originalTaxAmount": { "priceMicros": "1263000000", "currency": "KRW" },
            "userTaxAddress": { "regionCode": "KR" },
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(answer.as_report()).unwrap(),
            json!({
                "transactionTime": "2022-02-22T12:45:00Z",
                "originalPreTaxAmount": { "priceMicros": "12634000000", "currency": "KRW" },
                "originalTaxAmount": { "priceMicros": "1263000000", "currency": "KRW" },
                "userTaxAddress": { "regionCode": "KR" },
            })
        );
    }

    #[test]
    fn reads_a_state_it_does_not_know_as_unknown() {
        let transaction: ExternalTransaction =
            serde_json::from_value(json!({ "transactionState": "TRANSACTION_SOMETHING_NEW" }))
                .unwrap();
        assert_eq!(
            transaction.transaction_state.as_str(),
            "TRANSACTION_SOMETHING_NEW"
        );
    }

    #[test]
    fn writes_full_and_partial_refunds() {
        let refunded: Timestamp = "2022-03-01T09:00:00Z".parse().unwrap();
        assert_eq!(
            serde_json::to_value(RefundExternalTransactionRequest::full(refunded)).unwrap(),
            json!({ "refundTime": "2022-03-01T09:00:00Z", "fullRefund": {} })
        );
        assert_eq!(
            serde_json::to_value(RefundExternalTransactionRequest::partial(
                refunded,
                "refund-1",
                Price::new(5_000_000_000, "KRW"),
            ))
            .unwrap(),
            json!({
                "refundTime": "2022-03-01T09:00:00Z",
                "partialRefund": {
                    "refundId": "refund-1",
                    "refundPreTaxAmount": { "priceMicros": "5000000000", "currency": "KRW" },
                },
            })
        );
    }
}
