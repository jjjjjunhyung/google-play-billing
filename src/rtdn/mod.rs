//! Real-time developer notifications (RTDN).
//!
//! Google Play publishes a [`DeveloperNotification`] to a Cloud Pub/Sub topic
//! each time a purchase changes. This module parses those messages. Parsing
//! needs no network access and no credentials.
//!
//! A notification says only *that* a purchase changed. Google's guidance is to
//! call the Google Play Developer API after every notification to get the
//! complete state of the purchase. Keep in mind that Pub/Sub can deliver a
//! message more than once and does not keep messages in order by default.
//!
//! # Push subscriptions
//!
//! A push subscription posts each message to your endpoint wrapped in a JSON
//! envelope. Parse the request body with [`PushEnvelope`]:
//!
//! ```
//! use google_play_billing::rtdn::{Notification, PushEnvelope, SubscriptionNotificationType};
//!
//! # fn main() -> Result<(), google_play_billing::rtdn::ParseError> {
//! let body = br#"{
//!   "message": {
//!     "data": "eyJ2ZXJzaW9uIjoiMS4wIiwicGFja2FnZU5hbWUiOiJjb20uc29tZS50aGluZyIsImV2ZW50VGltZU1pbGxpcyI6IjE1MDMzNDk1NjYxNjgiLCJzdWJzY3JpcHRpb25Ob3RpZmljYXRpb24iOnsidmVyc2lvbiI6IjEuMCIsIm5vdGlmaWNhdGlvblR5cGUiOjQsInB1cmNoYXNlVG9rZW4iOiJQVVJDSEFTRV9UT0tFTiJ9fQ==",
//!     "messageId": "136969346945"
//!   },
//!   "subscription": "projects/myproject/subscriptions/mysubscription"
//! }"#;
//!
//! let envelope = PushEnvelope::from_slice(body)?;
//! let notification = envelope.notification()?;
//! assert_eq!(notification.package_name, "com.some.thing");
//!
//! match &notification.payload {
//!     Notification::Subscription(subscription) => {
//!         assert_eq!(
//!             subscription.notification_type,
//!             SubscriptionNotificationType::Purchased
//!         );
//!         assert_eq!(subscription.purchase_token, "PURCHASE_TOKEN");
//!     }
//!     _ => unreachable!("the sample is a subscription notification"),
//! }
//! # Ok(())
//! # }
//! ```
//!
//! An endpoint that takes pushes can be called by anyone who finds it. Turn
//! on [authentication] for the push subscription: Pub/Sub then sends a token
//! Google signed, a JWT, in the `Authorization` header of each push. Before
//! you read the body, check that one of Google's keys signed the token, that
//! Google issued it (`https://accounts.google.com` or `accounts.google.com`),
//! that its audience is the one set on the subscription, that its email is
//! the service account set there and is verified, and that it has not
//! expired.
#![cfg_attr(feature = "push-auth", doc = "[`PushVerifier`] makes those checks.")]
#![cfg_attr(
    not(feature = "push-auth"),
    doc = "`PushVerifier`, behind the `push-auth` feature, makes those checks."
)]
//!
//! A notification says only that a purchase changed, so act on the purchase
//! you fetch, not on the notification: check that the package name is one of
//! your apps, and find the user from the purchase. Make handling the same
//! notification twice change nothing: store the state of a subscription as
//! you fetched it, and give a one-time product once for each purchase token.
//! A message can come more than once, and a forged notification can name a
//! real purchase. If you keep the
//! [`message_id`](PubsubMessage::message_id) of each message that is done with,
//! you can answer one that comes again without asking Google Play.
//!
#![cfg_attr(feature = "client", doc = "```no_run")]
#![cfg_attr(not(feature = "client"), doc = "```ignore")]
//! use google_play_billing::client::Client;
//! use google_play_billing::purchases::SubscriptionPurchaseV2;
//! use google_play_billing::rtdn::{Notification, PushEnvelope};
//!
//! type Error = Box<dyn std::error::Error>;
//!
//! async fn handle_push(client: &Client, body: &[u8]) -> Result<(), Error> {
//!     let notification = PushEnvelope::from_slice(body)?.notification()?;
//!     if notification.package_name != "com.example.app" {
//!         return Ok(()); // Not one of your apps.
//!     }
//!     let app = client.app(&notification.package_name);
//!
//!     match &notification.payload {
//!         Notification::Subscription(change) => {
//!             let purchase = app.subscriptions().get(&change.purchase_token).await?;
//!             // Store first. The acknowledgement comes after, and only if
//!             // storing worked.
//!             store_subscription(&change.purchase_token, &purchase).await?;
//!             let product_id = purchase
//!                 .items_granting_access()
//!                 .find_map(|item| item.product_id.as_deref());
//!             if let (true, Some(product_id)) = (purchase.needs_acknowledgement(), product_id) {
//!                 app.subscriptions()
//!                     .acknowledge(product_id, &change.purchase_token)
//!                     .await?;
//!             }
//!         }
//!         Notification::OneTimeProduct(change) => {
//!             let purchase = app.products().get(&change.purchase_token).await?;
//!             if purchase.is_purchased() {
//!                 // Give the product for this purchase token. If you already
//!                 // have, take back as many as were refunded since, if any.
//!                 // Then, if it can be bought again, consume it if
//!                 // `purchase.needs_consumption(..)`. If not, acknowledge the
//!                 // purchase if `purchase.needs_acknowledgement()`.
//!             } else {
//!                 // If it was cancelled, take back what you gave for this
//!                 // purchase token, if anything, unless you refunded it
//!                 // yourself and let the user keep it.
//!             }
//!         }
//!         Notification::VoidedPurchase(voided) => {
//!             // Refunded or charged back, as a whole or in part, and not for
//!             // the user to keep. Fetch the purchase by
//!             // `voided.purchase_token`, a subscription or a one-time product
//!             // as `voided.product_type` says, and go by it as above.
//!         }
//!         Notification::PendingRefundReview(review) => {
//!             // The user disputes a charge. Google Play waits 24 hours for
//!             // what you say to it: see `Orders::review_refund`.
//!         }
//!         Notification::Test(_) => println!("Pub/Sub is wired up"),
//!         _ => {}
//!     }
//!     Ok(())
//! }
//!
//! /// Stores what a subscription gives its user now, in place of what was stored
//! /// for the purchase token before: the product ID and the expiry time of each
//! /// of `purchase.items_granting_access()`. Once it has ended there are none.
//! async fn store_subscription(purchase_token: &str, purchase: &SubscriptionPurchaseV2) -> Result<(), Error> {
//!     // Find the user through your own record of `purchase_token`. If there is
//!     // none yet, go by `purchase.account_identifiers()`, or by your record of
//!     // `purchase.earlier_purchase_token()`. For a resubscription made in the
//!     // Play Store both come from the expired purchase, which Google Play drops
//!     // once the new purchase is acknowledged.
//!     //
//!     // Stop granting access by `purchase.replaced_purchase_token()`, if there
//!     // is one: this purchase took its place.
//!     todo!()
//! }
//! ```
//!
//! [Storing a subscription](crate::purchases#storing-a-subscription) and
//! [Giving a one-time product](crate::purchases#giving-a-one-time-product) say more
//! about that, and [A store in SQL](crate::purchases#a-store-in-sql) has tables for
//! both.
//!
//! If your app sells products of another app of yours by cross-sell, their
//! notifications have the package name of that other app, and so must the requests
//! about them.
//!
//! [authentication]: https://cloud.google.com/pubsub/docs/authenticate-push-subscriptions
//!
//! # How long a push may take
//!
//! Pub/Sub waits 10 seconds for the answer to a push, unless the subscription
//! sets a longer acknowledgement deadline, and then sends the message again.
//! The limits of this crate are longer: 30 seconds each for Google's public
//! keys, for an access token and for a request, and each retry has the last two
//! again. So put one limit around all that only reads, which is checking the
//! token, reading the body and fetching the purchase, with
//! `tokio::time::timeout`, and answer `503` when it runs out. Give the
//! `PushVerifier` a shorter one of its own, so that it notes that the keys
//! could not be fetched, and has the pushes after that fail at once for a
//! while. The [`push_endpoint`] example does both.
//!
//! Keep what changes something out of that limit, such as an acknowledgement.
//! Cut off while it is on its way, it may have been carried out, and you would
//! not learn of the answer. It has the time limits of the client.
//!
//! [`push_endpoint`]: https://github.com/jjjjjunhyung/google-play-billing/blob/main/examples/push_endpoint.rs
//!
//! # Pull subscriptions and unwrapped push
//!
//! A pull subscriber, or a push subscription with payload unwrapping, receives
//! the notification JSON directly. Parse it with
//! [`DeveloperNotification::from_slice`].
//!
//! # Test purchases
//!
//! Google Play can send the notifications of the purchases that license
//! testers make with test payment methods to a test topic of the app's own.
//! Once a test topic is set, every notification about a purchase, on either
//! topic, carries the attribute `is_test_purchase`: a push hands it over in
//! [`PubsubMessage::attributes`], and a pull subscriber finds it among the
//! attributes of the messages it pulls. The [`TestNotification`] that the Play
//! Console sends does not have it, so take messages without it too. The purchase
//! tells as well: a test purchase has
//! [`test_purchase`](crate::purchases::SubscriptionPurchaseV2::test_purchase)
//! or
//! [`test_purchase_context`](crate::purchases::ProductPurchaseV2::test_purchase_context)
//! set.
//!
//! # Values this crate does not know
//!
//! Google adds notification kinds and type codes over time. An unknown kind
//! parses to [`Notification::Unknown`] and an unknown code to the `Unknown`
//! variant of its enum, so a new value never turns into a parse error.
//!
//! # Integer fields
//!
//! Google's samples write `eventTimeMillis` as a string, while its reference
//! types the field as a number. `eventTimeMillis` and the type codes are
//! therefore read from a number that the JSON parser reads as an integer, or
//! from a string holding a decimal integer. A number with a fraction or an
//! exponent is rejected.
//!
//! # Logging
//!
//! Purchase tokens, refund tokens and the obfuscated account and profile IDs
//! identify a purchase or its buyer, so keep them out of your logs. The `Debug`
//! output of a notification says `[purchase token]` in place of the token, and
//! the like for the others. Of an unknown kind of notification it names the
//! members and leaves out what they hold, and of a push it leaves out the
//! data, the ordering key and the values of the attributes. The fields
//! themselves have the values, and so has the notification when it is
//! serialized.

#[cfg(feature = "push-auth")]
mod auth;
mod pubsub;
mod types;

use base64::engine::general_purpose::STANDARD;
use base64::{DecodeError, Engine as _};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{BoxError, json};

#[cfg(feature = "push-auth")]
pub use auth::{PushAuthError, PushToken, PushVerifier, PushVerifierBuilder};
pub use pubsub::{PubsubMessage, PushEnvelope};
pub use types::{
    OneTimeProductNotification, OneTimeProductNotificationType, PendingRefundReviewNotification,
    RefundReason, SubscriptionNotification, SubscriptionNotificationType, TestNotification,
    VoidedProductType, VoidedPurchaseNotification, VoidedRefundType,
};

/// The member names of a push envelope and of a notification, which an error
/// may repeat. Any other key is text that whoever made the document chose.
fn is_known(name: &str) -> bool {
    matches!(
        name,
        "message"
            | "subscription"
            | "deliveryAttempt"
            | "data"
            | "messageId"
            | "message_id"
            | "publishTime"
            | "publish_time"
            | "attributes"
            | "orderingKey"
            | "version"
            | "packageName"
            | "eventTimeMillis"
            | "subscriptionNotification"
            | "oneTimeProductNotification"
            | "voidedPurchaseNotification"
            | "pendingRefundReviewNotification"
            | "testNotification"
            | "notificationType"
            | "purchaseToken"
            | "subscriptionId"
            | "sku"
            | "orderId"
            | "productType"
            | "refundType"
            | "pendingRefundToken"
            | "refundReason"
            | "obfuscatedAccountId"
            | "obfuscatedProfileId"
    )
}

/// Why a notification could not be parsed.
///
/// The [`source`](std::error::Error::source) says what is wrong. For a JSON
/// document that could not be read, it names the member, the line and the
/// column. Neither it nor the `Debug` output quotes what was parsed, which can
/// hold a purchase token, and a member is named only if this crate knows its
/// name.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ParseError {
    /// The request body is not a Pub/Sub push envelope.
    #[error("invalid Pub/Sub push envelope")]
    Envelope(#[source] BoxError),
    /// The Pub/Sub message carries no data.
    #[error("Pub/Sub message has no data")]
    EmptyData,
    /// The data of the Pub/Sub message is not valid base64.
    #[error("Pub/Sub message data is not valid base64")]
    Base64(#[source] BoxError),
    /// The decoded data is not a developer notification.
    #[error("invalid developer notification")]
    Notification(#[source] BoxError),
}

/// A message Google Play sends when a purchase changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "WireNotification", into = "WireNotification")]
#[non_exhaustive]
pub struct DeveloperNotification {
    /// Version of the notification format, `"1.0"` at the time of writing.
    pub version: String,
    /// Package name of the app the notification is about.
    pub package_name: String,
    /// When the event happened.
    pub event_time: Timestamp,
    /// The part of the notification that depends on its kind.
    ///
    /// Google sends exactly one kind per notification. Should a message carry
    /// several, the first of subscription, one-time product, voided purchase,
    /// refund review and test is kept.
    pub payload: Notification,
}

/// The kind-specific part of a [`DeveloperNotification`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Notification {
    /// A subscription purchase changed.
    Subscription(SubscriptionNotification),
    /// A one-time product purchase changed.
    OneTimeProduct(OneTimeProductNotification),
    /// A purchase was voided.
    VoidedPurchase(VoidedPurchaseNotification),
    /// A refund request waits for the developer's review.
    PendingRefundReview(PendingRefundReviewNotification),
    /// A test message sent from the Play Console.
    Test(TestNotification),
    /// A kind of notification this version of the crate does not know.
    Unknown(UnknownNotification),
}

/// A notification of a kind this version of the crate does not know.
///
/// It comes only from parsing, which keeps the members the crate did not
/// recognise so that the notification can still be inspected or passed on.
#[derive(Clone, PartialEq, Eq)]
pub struct UnknownNotification {
    members: Map<String, Value>,
}

/// Shows the names of the members only: what they hold is not known, and may
/// be a token.
impl std::fmt::Debug for UnknownNotification {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        struct Names<'a>(&'a Map<String, Value>);

        impl std::fmt::Debug for Names<'_> {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.debug_set().entries(self.0.keys()).finish()
            }
        }

        let Self { members } = self;
        formatter
            .debug_struct("UnknownNotification")
            .field("members", &Names(members))
            .finish()
    }
}

impl UnknownNotification {
    /// The members the crate did not recognise, by their JSON name.
    ///
    /// Numbers are held as `serde_json` numbers, so an integer outside the
    /// 64-bit range loses precision.
    pub fn members(&self) -> &Map<String, Value> {
        &self.members
    }
}

impl DeveloperNotification {
    /// Parses the JSON document of a notification.
    ///
    /// This is the base64-decoded `data` of the Pub/Sub message.
    ///
    /// # Errors
    ///
    /// [`ParseError::Notification`] if the document is not a developer
    /// notification.
    pub fn from_slice(json: &[u8]) -> Result<Self, ParseError> {
        json::read(json, is_known)
            .map_err(|error| ParseError::Notification(error.describe("the notification").into()))
    }

    /// Decodes the base64 `data` of a Pub/Sub message and parses it.
    ///
    /// # Errors
    ///
    /// [`ParseError::EmptyData`] for no data, [`ParseError::Base64`] for data
    /// that is not base64, and [`ParseError::Notification`] if what it
    /// decodes to is not a developer notification.
    pub fn from_base64(data: &str) -> Result<Self, ParseError> {
        if data.is_empty() {
            return Err(ParseError::EmptyData);
        }
        let json = STANDARD
            .decode(data)
            .map_err(|error| ParseError::Base64(why_not_base64(&error).into()))?;
        Self::from_slice(&json)
    }

    /// The purchase token the notification refers to, if its kind carries one.
    pub fn purchase_token(&self) -> Option<&str> {
        match &self.payload {
            Notification::Subscription(notification) => Some(&notification.purchase_token),
            Notification::OneTimeProduct(notification) => Some(&notification.purchase_token),
            Notification::VoidedPurchase(notification) => Some(&notification.purchase_token),
            Notification::PendingRefundReview(_)
            | Notification::Test(_)
            | Notification::Unknown(_) => None,
        }
    }
}

/// What `error` says, without the symbol of the data that it quotes.
fn why_not_base64(error: &DecodeError) -> String {
    match error {
        DecodeError::InvalidByte(offset, _) | DecodeError::InvalidLastSymbol { offset, .. } => {
            format!("invalid symbol at offset {offset}")
        }
        DecodeError::InvalidLength(length) => format!("invalid length of {length} symbols"),
        DecodeError::InvalidPadding => "invalid padding".to_owned(),
    }
}

impl std::str::FromStr for DeveloperNotification {
    type Err = ParseError;

    fn from_str(json: &str) -> Result<Self, Self::Err> {
        Self::from_slice(json.as_bytes())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireNotification {
    #[serde(default)]
    version: String,
    package_name: String,
    #[serde(with = "crate::serde_util::millis")]
    event_time_millis: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subscription_notification: Option<SubscriptionNotification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    one_time_product_notification: Option<OneTimeProductNotification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    voided_purchase_notification: Option<VoidedPurchaseNotification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_refund_review_notification: Option<PendingRefundReviewNotification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    test_notification: Option<TestNotification>,
    #[serde(flatten)]
    other: Map<String, Value>,
}

impl From<WireNotification> for DeveloperNotification {
    fn from(wire: WireNotification) -> Self {
        // Google documents the kinds as mutually exclusive, so the order only
        // matters for a malformed message.
        let payload = if let Some(notification) = wire.subscription_notification {
            Notification::Subscription(notification)
        } else if let Some(notification) = wire.one_time_product_notification {
            Notification::OneTimeProduct(notification)
        } else if let Some(notification) = wire.voided_purchase_notification {
            Notification::VoidedPurchase(notification)
        } else if let Some(notification) = wire.pending_refund_review_notification {
            Notification::PendingRefundReview(notification)
        } else if let Some(notification) = wire.test_notification {
            Notification::Test(notification)
        } else {
            Notification::Unknown(UnknownNotification {
                members: wire.other,
            })
        };
        Self {
            version: wire.version,
            package_name: wire.package_name,
            event_time: wire.event_time_millis,
            payload,
        }
    }
}

impl From<DeveloperNotification> for WireNotification {
    fn from(notification: DeveloperNotification) -> Self {
        let mut wire = Self {
            version: notification.version,
            package_name: notification.package_name,
            event_time_millis: notification.event_time,
            subscription_notification: None,
            one_time_product_notification: None,
            voided_purchase_notification: None,
            pending_refund_review_notification: None,
            test_notification: None,
            other: Map::new(),
        };
        match notification.payload {
            Notification::Subscription(payload) => wire.subscription_notification = Some(payload),
            Notification::OneTimeProduct(payload) => {
                wire.one_time_product_notification = Some(payload);
            }
            Notification::VoidedPurchase(payload) => {
                wire.voided_purchase_notification = Some(payload);
            }
            Notification::PendingRefundReview(payload) => {
                wire.pending_refund_review_notification = Some(payload);
            }
            Notification::Test(payload) => wire.test_notification = Some(payload),
            // Parsing never leaves a named member in here, so nothing collides.
            Notification::Unknown(unknown) => wire.other = unknown.members,
        }
        wire
    }
}
