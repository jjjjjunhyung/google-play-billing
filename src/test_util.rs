//! A stand-in for Google Play, to test code that uses this crate.
//!
//! Turn the `test-util` feature on for your tests alone:
//!
//! ```toml
//! [dev-dependencies]
//! google-play-billing = { version = "0.3.1", features = ["test-util"] }
//! ```
//!
//! [`FakeGooglePlay`] answers each request of its client with the next of the
//! answers the test gave it, and keeps the request. It does what the test
//! says and knows nothing of purchases: a purchase that was acknowledged is
//! not read as acknowledged unless the next answer says so.
//!
//! ```
//! use std::time::Duration;
//!
//! use google_play_billing::Timestamp;
//! use google_play_billing::client::{Client, Error};
//! use google_play_billing::purchases::SubscriptionState;
//! use google_play_billing::test_util::{self, Answer, FakeGooglePlay};
//!
//! /// The code under test: the products a subscription gives its user now.
//! async fn products(client: &Client, purchase_token: &str) -> Result<Vec<String>, Error> {
//!     let subscriptions = client.app("com.example.app").subscriptions();
//!     let purchase = subscriptions.get(purchase_token).await?;
//!     let items = purchase.items_granting_access();
//!     Ok(items.filter_map(|item| item.product_id.clone()).collect())
//! }
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() {
//! let play = FakeGooglePlay::new();
//! let client = play.client();
//! let next_month = Timestamp::now() + Duration::from_secs(30 * 86_400);
//! let mut purchase = test_util::active_subscription("premium", next_month);
//! play.will_answer(Answer::json(&purchase));
//! purchase.subscription_state = SubscriptionState::Paused;
//! play.will_answer(Answer::json(&purchase));
//!
//! assert_eq!(products(&client, "token").await.unwrap(), ["premium"]);
//! assert!(products(&client, "token").await.unwrap().is_empty());
//!
//! assert_eq!(play.called(), ["androidpublisher.purchases.subscriptionsv2.get"; 2]);
//! # }
//! ```
//!
//! Make up purchase tokens that are not part of a word, such as `made-up-token`.
//! The client blots the token of a request out of its errors wherever it stands.
//! With the token `a`, the reason `invalid` is no longer one the crate knows, and
//! [`is_invalid_purchase_token`](crate::client::ApiError::is_invalid_purchase_token)
//! is false.
//!
//! For the tests of an endpoint that takes the pushes of Pub/Sub, [`push_body`]
//! makes the body of a push. With the `push-auth` feature, `PushSigner` signs the
//! token that comes with it.

#[cfg(feature = "push-auth")]
mod push_signer;

use std::collections::VecDeque;
use std::fmt;
use std::ops::Deref;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http::{HeaderValue, Request, Response, StatusCode, header};
use serde::Serialize;
use serde_json::json;

use crate::Timestamp;
use crate::client::{
    Client, Operation, ResponseBody, StaticToken, Transport, TransportError, TransportFuture,
};
use crate::purchases::{
    AcknowledgementState, AutoRenewingPlan, ConsumptionState, ProductLineItem, ProductOfferDetails,
    ProductPurchaseV2, PurchaseState, PurchaseStateContext, SubscriptionPurchaseLineItem,
    SubscriptionPurchaseV2, SubscriptionState,
};
use crate::rtdn::{
    DeveloperNotification, Notification, OneTimeProductNotification,
    OneTimeProductNotificationType, SubscriptionNotification, SubscriptionNotificationType,
    VoidedProductType, VoidedPurchaseNotification, VoidedRefundType,
};

#[cfg(feature = "push-auth")]
pub use push_signer::PushSigner;

/// The order ID of the purchases made here.
const ORDER_ID: &str = "GPA.1234-5678-9012-34567";

/// The version Google gives its notifications.
const NOTIFICATION_VERSION: &str = "1.0";

/// A Google Play that gives the answers a test set, one for each request, and
/// keeps the requests.
///
/// A clone is the same Google Play. So give one to
/// [`Client::with_transport`] for a client with settings of your own, and
/// look at the requests through the other:
///
/// ```
/// use google_play_billing::client::{Client, StaticToken};
/// use google_play_billing::test_util::{Answer, FakeGooglePlay};
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() {
/// let play = FakeGooglePlay::new();
/// let client = Client::with_transport(play.clone())
///     .token_source(StaticToken::new("access-token"))
///     .fetch_retries(1)
///     .build()
///     .unwrap();
///
/// play.will_answer(Answer::error(503, "backendError"));
/// play.will_answer(Answer::error(400, "invalid"));
/// let error = client
///     .app("com.example.app")
///     .subscriptions()
///     .get("made-up-token")
///     .await
///     .unwrap_err();
///
/// assert!(error.as_api_error().unwrap().is_invalid_purchase_token());
/// assert_eq!(play.requests().len(), 2);
/// # }
/// ```
///
/// # Panics
///
/// A request panics if no answer is left for it.
#[derive(Clone, Default)]
pub struct FakeGooglePlay {
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    answers: VecDeque<Answer>,
    requests: Vec<SentRequest>,
}

impl FakeGooglePlay {
    /// A Google Play that has no answer yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Answers the next request that has no answer yet with `answer`.
    pub fn will_answer(&self, answer: Answer) {
        self.state().answers.push_back(answer);
    }

    /// A client that sends its requests here.
    pub fn client(&self) -> Client {
        Client::with_transport(self.clone())
            .token_source(StaticToken::new("access-token"))
            .build()
            .expect("the client has all it needs")
    }

    /// The methods of the API that were called, in order, each by its
    /// [`Operation::id`].
    pub fn called(&self) -> Vec<&'static str> {
        let state = self.state();
        state.requests.iter().map(SentRequest::called).collect()
    }

    /// The requests that were sent, in order.
    pub fn requests(&self) -> Vec<SentRequest> {
        self.state().requests.clone()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Transport for FakeGooglePlay {
    fn send(&self, request: Request<Vec<u8>>) -> TransportFuture<'_> {
        let request = SentRequest(request);
        let called = request.called();
        let mut state = self.state();
        state.requests.push(request);
        let answer = state.answers.pop_front();
        drop(state);
        let Some(Answer(answer)) = answer else {
            panic!("no answer is left for {called}: `FakeGooglePlay::will_answer` gives one");
        };
        let answer = answer.map(|response| response.map(ResponseBody::from));
        Box::pin(std::future::ready(answer))
    }
}

/// Shows what was called, but not the requests: they carry tokens.
impl fmt::Debug for FakeGooglePlay {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FakeGooglePlay")
            .field("called", &self.called())
            .field("answers_left", &self.state().answers.len())
            .finish()
    }
}

/// A request a [`FakeGooglePlay`] was sent.
///
/// It dereferences to the [`http::Request`], so a test can look at the path, the
/// headers and the body. Its own `Debug` output tells only which method of the
/// API was called: a request carries tokens.
#[derive(Clone)]
pub struct SentRequest(Request<Vec<u8>>);

impl SentRequest {
    fn called(&self) -> &'static str {
        let operation = self.extensions().get::<Operation>();
        operation.map_or("unknown", Operation::id)
    }
}

impl Deref for SentRequest {
    type Target = Request<Vec<u8>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl fmt::Debug for SentRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SentRequest")
            .field("called", &self.called())
            .finish_non_exhaustive()
    }
}

/// What a [`FakeGooglePlay`] answers a request with.
pub struct Answer(Result<Response<Vec<u8>>, TransportError>);

impl Answer {
    /// Any status with any body, such as a body Google Play once sent, or the
    /// page of a proxy.
    ///
    /// # Panics
    ///
    /// If `status` is not from 100 to 999.
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        let mut response = Response::new(body.into());
        *response.status_mut() = StatusCode::from_u16(status).expect("a status from 100 to 999");
        Self(Ok(response))
    }

    /// A success with `value` as its JSON body: the purchase or the order that
    /// is asked for. For [`batch_get`](crate::client::Orders::batch_get) it is
    /// `serde_json::json!({ "orders": orders })`.
    ///
    /// # Panics
    ///
    /// If `value` cannot be written as JSON.
    pub fn json(value: &impl Serialize) -> Self {
        Self::new(200, serde_json::to_vec(value).expect("a value for JSON"))
    }

    /// A success without a body, for a method that changes something.
    pub fn empty() -> Self {
        Self::new(204, [])
    }

    /// An error in Google's format, by its status and its reason: `400` and
    /// `invalid` for a purchase token that is none, for example. [What Google
    /// Play answers](crate::client#what-google-play-answers) lists more.
    ///
    /// It names no status, such as `PERMISSION_DENIED`, as some errors of Google
    /// do. For one of those, give the body to [`new`](Self::new).
    ///
    /// # Panics
    ///
    /// If `status` is not from 100 to 999.
    pub fn error(status: u16, reason: &str) -> Self {
        let message = format!("Made up for a test: {reason}.");
        let body = json!({
            "error": {
                "code": status,
                "message": message,
                "errors": [{ "message": message, "domain": "global", "reason": reason }],
            }
        });
        Self::new(status, body.to_string())
    }

    /// Asks to wait for `wait`, in whole seconds, before the request is sent
    /// again. A request that [`failed`](Self::failed) has no answer to ask in.
    pub fn retry_after(mut self, wait: Duration) -> Self {
        if let Ok(response) = &mut self.0 {
            let wait = HeaderValue::from(wait.as_secs());
            response.headers_mut().insert(header::RETRY_AFTER, wait);
        }
        self
    }

    /// No answer: the request fails with `error`, such as
    /// [`TransportError::connect`] or [`TransportError::timeout`].
    pub fn failed(error: TransportError) -> Self {
        Self(Err(error))
    }
}

/// Shows the status, but only the length of the body: it can hold a token.
impl fmt::Debug for Answer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut answer = formatter.debug_struct("Answer");
        match &self.0 {
            Ok(response) => answer
                .field("status", &response.status().as_u16())
                .field("body", &format_args!("{} bytes", response.body().len())),
            Err(error) => answer.field("failed", error),
        };
        answer.finish()
    }
}

/// A subscription the user has just bought: active until `expiry_time`, set to
/// renew, and not acknowledged yet. It has one item, for `product_id`.
///
/// It has only the members that say so. Set the others that your code reads:
///
/// ```
/// use google_play_billing::purchases::{ExternalAccountIdentifiers, SubscriptionState};
/// use google_play_billing::test_util;
///
/// let expiry_time = "2027-03-01T00:00:00Z".parse().unwrap();
/// let mut purchase = test_util::active_subscription("premium", expiry_time);
/// // The user cancelled it, and has access until it expires.
/// purchase.subscription_state = SubscriptionState::Canceled;
/// // The app attached the ID of the account to it.
/// let mut identifiers = ExternalAccountIdentifiers::default();
/// identifiers.obfuscated_external_account_id = Some("account-1".to_owned());
/// purchase.external_account_identifiers = Some(identifiers);
/// ```
pub fn active_subscription(product_id: &str, expiry_time: Timestamp) -> SubscriptionPurchaseV2 {
    let plan = AutoRenewingPlan {
        auto_renew_enabled: true,
        ..Default::default()
    };
    let item = SubscriptionPurchaseLineItem {
        product_id: Some(product_id.to_owned()),
        expiry_time: Some(expiry_time),
        auto_renewing_plan: Some(plan),
        latest_successful_order_id: Some(ORDER_ID.to_owned()),
        ..Default::default()
    };
    SubscriptionPurchaseV2 {
        line_items: vec![item],
        subscription_state: SubscriptionState::Active,
        acknowledgement_state: AcknowledgementState::Pending,
        ..Default::default()
    }
}

/// A one-time product the user has just bought one of: paid for, and neither
/// acknowledged nor consumed yet.
///
/// It has only the members that say so. Set the others that your code reads.
pub fn purchased_product(product_id: &str) -> ProductPurchaseV2 {
    let offer = ProductOfferDetails {
        quantity: Some(1),
        refundable_quantity: Some(1),
        consumption_state: ConsumptionState::YetToBeConsumed,
        ..Default::default()
    };
    let item = ProductLineItem {
        product_id: Some(product_id.to_owned()),
        product_offer_details: Some(offer),
    };
    ProductPurchaseV2 {
        product_line_item: vec![item],
        purchase_state_context: Some(PurchaseStateContext {
            purchase_state: PurchaseState::Purchased,
        }),
        order_id: Some(ORDER_ID.to_owned()),
        acknowledgement_state: AcknowledgementState::Pending,
        ..Default::default()
    }
}

/// A notification that a subscription changed.
///
/// The time of the event is made up: set
/// [`event_time`](DeveloperNotification::event_time) if your code reads it.
pub fn subscription_notification(
    package_name: &str,
    notification_type: SubscriptionNotificationType,
    purchase_token: &str,
) -> DeveloperNotification {
    let change = SubscriptionNotification {
        version: NOTIFICATION_VERSION.to_owned(),
        notification_type,
        purchase_token: purchase_token.to_owned(),
        subscription_id: None,
    };
    notification(package_name, Notification::Subscription(change))
}

/// A notification that the purchase of the one-time product `product_id`
/// changed.
///
/// The time of the event is made up: set
/// [`event_time`](DeveloperNotification::event_time) if your code reads it.
pub fn one_time_product_notification(
    package_name: &str,
    notification_type: OneTimeProductNotificationType,
    purchase_token: &str,
    product_id: &str,
) -> DeveloperNotification {
    let change = OneTimeProductNotification {
        version: NOTIFICATION_VERSION.to_owned(),
        notification_type,
        purchase_token: purchase_token.to_owned(),
        sku: Some(product_id.to_owned()),
    };
    notification(package_name, Notification::OneTimeProduct(change))
}

/// A notification that the order `order_id` of a purchase was voided as a
/// whole.
///
/// The time of the event is made up: set
/// [`event_time`](DeveloperNotification::event_time) if your code reads it.
pub fn voided_purchase_notification(
    package_name: &str,
    product_type: VoidedProductType,
    purchase_token: &str,
    order_id: &str,
) -> DeveloperNotification {
    let voided = VoidedPurchaseNotification {
        purchase_token: purchase_token.to_owned(),
        order_id: Some(order_id.to_owned()),
        product_type,
        refund_type: VoidedRefundType::FullRefund,
    };
    notification(package_name, Notification::VoidedPurchase(voided))
}

fn notification(package_name: &str, payload: Notification) -> DeveloperNotification {
    DeveloperNotification {
        version: NOTIFICATION_VERSION.to_owned(),
        package_name: package_name.to_owned(),
        event_time: Timestamp::UNIX_EPOCH,
        payload,
    }
}

/// The body of the push Pub/Sub sends a notification with. `message_id` is the
/// ID of the message: Pub/Sub can send one more than once.
///
/// ```
/// use google_play_billing::rtdn::{PushEnvelope, SubscriptionNotificationType};
/// use google_play_billing::test_util;
///
/// let renewed = test_util::subscription_notification(
///     "com.example.app",
///     SubscriptionNotificationType::Renewed,
///     "token",
/// );
/// let body = test_util::push_body("message-1", &renewed);
///
/// // What your endpoint does with it:
/// let envelope = PushEnvelope::from_slice(&body).unwrap();
/// assert_eq!(envelope.message.message_id, "message-1");
/// assert_eq!(envelope.notification().unwrap(), renewed);
/// ```
pub fn push_body(message_id: &str, notification: &DeveloperNotification) -> Vec<u8> {
    let data = serde_json::to_vec(notification).expect("a notification is JSON");
    let body = json!({
        "message": {
            "data": STANDARD.encode(data),
            "messageId": message_id,
            "publishTime": notification.event_time,
        },
        "subscription": "projects/example/subscriptions/rtdn",
    });
    body.to_string().into_bytes()
}
