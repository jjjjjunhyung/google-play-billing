//! A client for the purchases and orders parts of the Google Play Developer
//! API.
//!
//! The client fetches the state of a purchase and acknowledges or consumes
//! it. It also changes subscriptions: it cancels, revokes or defers them,
//! schedules their plan transitions and targets offers at them. It lists the
//! purchases that were voided, fetches and refunds orders, and answers
//! refund reviews. It needs an OAuth 2.0 access token for an account that
//! has access to the app in the Play Console, usually a service account.
//!
#![cfg_attr(feature = "gcp-auth", doc = "```no_run")]
#![cfg_attr(not(feature = "gcp-auth"), doc = "```ignore")]
//! use google_play_billing::client::Client;
//!
//! # async fn example() -> Result<(), google_play_billing::client::Error> {
//! let client = Client::builder()
//!     .service_account_file("service-account.json")?
//!     .build()?;
//! let app = client.app("com.example.app");
//!
//! let purchase = app.subscriptions().get("purchase-token").await?;
//! // Store the purchase and `purchase.grants_access()` for the user it
//! // belongs to, and only then acknowledge it.
//! record(&purchase).await?;
//! if purchase.needs_acknowledgement() {
//!     app.subscriptions()
//!         .acknowledge("monthly001", "purchase-token")
//!         .await?;
//! }
//! # Ok(())
//! # }
//! # use google_play_billing::{client::Error, purchases::SubscriptionPurchaseV2};
//! # async fn record(_: &SubscriptionPurchaseV2) -> Result<(), Error> { Ok(()) }
//! ```
//!
//! # Runtime
//!
//! The client runs on Tokio, as `reqwest` does. The runtime needs its I/O and
//! time drivers, which `#[tokio::main]` and
//! `tokio::runtime::Builder::enable_all` turn on. On a runtime without the
//! time driver a request panics.
//!
//! # Failures
//!
//! The client does not retry. An error status or a failed request comes back
//! as it is, and [`ApiError::is_retryable`] tells whether trying again later
//! can help. Underneath, the HTTP stack sends a request a second time only
//! when the server did not take the first: the connection had closed before
//! the request went out, or the server turned the request away over HTTP/2
//! (`REFUSED_STREAM`, or a graceful `GOAWAY`).
//!
//! A method that changes something, such as an acknowledgement, a
//! cancellation or a refund, is done once Google Play answers with a success
//! status, and the client reports it as done even if the rest of that answer
//! does not arrive. A request that fails without an answer, as one that
//! times out does, may have been carried out all the same: fetch the
//! purchase or the order to find out.
//!
//! Redirects are not followed, so that the purchase token in the request
//! path is not passed on to another server. A redirect comes back as an
//! [`ApiError`] with its `3xx` status.
//!
//! A request to the API times out after 30 seconds unless
//! [`ClientBuilder::timeout`] says otherwise. Getting the access token is not
//! part of that limit.

mod auth;
mod error;
mod members;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE};
use reqwest::{Method, Url};
use serde::Serialize;
use serde::de::DeserializeOwned;

pub use auth::{SCOPE, StaticToken, TokenFuture, TokenSource};
pub use error::{ApiError, Error, ErrorReason};

use error::{Blotter, Secret};

use crate::orders::{BatchGetOrdersResponse, Order, OrdersReviewRefundRequest};
use crate::purchases::{
    CancelPlanTransitionRequest, CancellationContext, DeferSubscriptionPurchaseResponse,
    DeferralContext, ProductPurchaseV2, RevocationContext, SchedulePlanTransitionRequest,
    SchedulePlanTransitionResponse, SubscriptionPurchaseV2, VoidedPurchasesListResponse,
};

const DEFAULT_BASE_URL: &str = "https://androidpublisher.googleapis.com/";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const USER_AGENT: &str = concat!("google-play-billing-rs/", env!("CARGO_PKG_VERSION"));

/// The body of a request that takes a JSON object and sets none of its
/// members.
const EMPTY_OBJECT: &str = "{}";

/// A client for the purchases and orders parts of the Google Play Developer
/// API.
///
/// Cloning is cheap and the clones share connections and tokens, so build
/// one client and reuse it.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

struct Inner {
    http: reqwest::Client,
    base_url: Url,
    tokens: Box<dyn TokenSource>,
}

impl Client {
    /// Starts building a client.
    pub fn builder() -> ClientBuilder {
        ClientBuilder {
            tokens: None,
            base_url: DEFAULT_BASE_URL.to_owned(),
            timeout: DEFAULT_TIMEOUT,
        }
    }

    /// The purchases and orders of one app, named by its package name, for
    /// example `com.example.app`.
    pub fn app<'a>(&'a self, package_name: &'a str) -> App<'a> {
        App {
            client: self,
            package_name,
        }
    }

    /// Sends one request, and hands the body of a success response to
    /// `read`, or the error that kept the body from arriving. `body` is the
    /// JSON body of a method that takes one, and `secret` is the token the
    /// request carries in its path or its body, if it carries one.
    async fn send<T>(
        &self,
        method: Method,
        url: Url,
        body: Option<String>,
        secret: Secret<'_>,
        read: impl FnOnce(Result<&[u8], Error>, &mut Blotter<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let access_token = self
            .inner
            .tokens
            .access_token()
            .await
            .map_err(Error::Auth)?;
        let mut request = self
            .inner
            .http
            .request(method.clone(), url)
            .bearer_auth(&access_token);
        request = match body {
            Some(body) => request.header(CONTENT_TYPE, "application/json").body(body),
            // Over HTTP/1.1 Google answers 411 to a POST that states no length.
            None if method == Method::POST => request.header(CONTENT_LENGTH, "0"),
            None => request,
        };
        // The URL can hold a purchase token, so it is kept out of the error.
        let response = request
            .send()
            .await
            .map_err(|error| Error::Transport(error.without_url().into()))?;
        let status = response.status();
        let body = response.bytes().await;
        // A server can repeat in its answer what the request carried.
        let mut blotter = Blotter::for_request(secret, &access_token);
        if status.is_success() {
            match body {
                Ok(body) => read(Ok(&body), &mut blotter),
                Err(error) => read(
                    Err(Error::Transport(error.without_url().into())),
                    &mut blotter,
                ),
            }
        } else {
            // The status says what went wrong even when the body that came
            // with it could not be read to its end.
            let body = body.unwrap_or_default();
            Err(Error::Api(ApiError::from_response(
                status.as_u16(),
                &body,
                &mut blotter,
            )))
        }
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Client")
            .field("base_url", &self.inner.base_url.as_str())
            .finish_non_exhaustive()
    }
}

/// Configures and builds a [`Client`].
pub struct ClientBuilder {
    tokens: Option<Box<dyn TokenSource>>,
    base_url: String,
    timeout: Duration,
}

impl ClientBuilder {
    /// Takes access tokens from `source`.
    pub fn token_source(mut self, source: impl TokenSource + 'static) -> Self {
        self.tokens = Some(Box::new(source));
        self
    }

    /// Takes access tokens for the service account whose JSON key is given.
    ///
    /// The error for an unusable key says what is wrong with it without
    /// quoting from the key.
    #[cfg(feature = "gcp-auth")]
    pub fn service_account_json(self, key: &str) -> Result<Self, Error> {
        let source = auth::GcpAuthSource::from_key(key).map_err(Error::Configuration)?;
        Ok(self.token_source(source))
    }

    /// Takes access tokens for the service account whose JSON key file is at
    /// `path`.
    ///
    /// The error for an unusable key says what is wrong with it without
    /// quoting from the key.
    #[cfg(feature = "gcp-auth")]
    pub fn service_account_file(self, path: impl AsRef<std::path::Path>) -> Result<Self, Error> {
        let source =
            auth::GcpAuthSource::from_key_file(path.as_ref()).map_err(Error::Configuration)?;
        Ok(self.token_source(source))
    }

    /// Takes access tokens from Application Default Credentials.
    ///
    /// The `gcp_auth` crate looks the credentials up. If the
    /// `GOOGLE_APPLICATION_CREDENTIALS` variable is set, it has to name the
    /// key file of a service account: another kind of credentials file is
    /// refused there, and nothing else is tried. Without the variable the
    /// gcloud configuration is tried, then the metadata server, then the
    /// `gcloud` tool.
    ///
    /// For credentials this does not cover, get the access token yourself and
    /// pass a [`TokenSource`] to [`token_source`](Self::token_source).
    #[cfg(feature = "gcp-auth")]
    pub async fn application_default_credentials(self) -> Result<Self, Error> {
        let source = auth::GcpAuthSource::from_environment()
            .await
            .map_err(Error::Configuration)?;
        Ok(self.token_source(source))
    }

    /// Sets how long a request to the API may take, from connecting to
    /// reading the response. The default is 30 seconds.
    ///
    /// Getting the access token is not part of the limit.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sends requests to another server than Google's, for example a mock
    /// server in tests.
    ///
    /// The URL uses `http` or `https` and may end in a path, under which the
    /// API is then expected. It cannot hold a user name, a password, a query
    /// or a fragment.
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.base_url = url.into();
        self
    }

    /// Builds the client.
    ///
    /// Fails if no token source was set or the base URL is unusable.
    pub fn build(self) -> Result<Client, Error> {
        let tokens = self
            .tokens
            .ok_or_else(|| Error::Configuration("no token source was set".into()))?;
        let base_url = parse_base_url(&self.base_url)?;
        let http = reqwest::Client::builder()
            .timeout(self.timeout)
            .user_agent(USER_AGENT)
            // A redirect would carry the request path, and with it the
            // purchase token, to another server in the Referer header.
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .build()
            .map_err(|error| Error::Configuration(error.into()))?;
        Ok(Client {
            inner: Arc::new(Inner {
                http,
                base_url,
                tokens,
            }),
        })
    }
}

impl fmt::Debug for ClientBuilder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A base URL that would be refused may hold credentials.
        let base_url = match parse_base_url(&self.base_url) {
            Ok(url) => String::from(url),
            Err(_) => "<unusable>".to_owned(),
        };
        formatter
            .debug_struct("ClientBuilder")
            .field("base_url", &base_url)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

/// Parses a base URL and refuses what does not belong in one. A user name or
/// password would add a second `Authorization` header to every request.
fn parse_base_url(text: &str) -> Result<Url, Error> {
    let url = Url::parse(text).map_err(|error| Error::Configuration(error.into()))?;
    let complaint = if !matches!(url.scheme(), "http" | "https") {
        "the base URL must use http or https"
    } else if !url.username().is_empty() || url.password().is_some() {
        "the base URL must not hold a user name or password"
    } else if url.query().is_some() || url.fragment().is_some() {
        "the base URL must not have a query or fragment"
    } else {
        return Ok(url);
    };
    Err(Error::Configuration(complaint.into()))
}

/// A value the caller gives that becomes one segment of a request path.
#[derive(Clone, Copy)]
enum Argument {
    PackageName,
    SubscriptionId,
    ProductId,
    PurchaseToken,
    OrderId,
}

impl Argument {
    /// Refuses a value that cannot be one path segment.
    ///
    /// `Url` percent-encodes what it is given, but it leaves out a segment
    /// that is `.` or `..` and it strips tabs and newlines, so such a value
    /// would change the path instead of being part of it.
    fn check(self, value: &str) -> Result<(), Error> {
        let complaint = if value.is_empty() {
            match self {
                Self::PackageName => "the package name is empty",
                Self::SubscriptionId => "the subscription ID is empty",
                Self::ProductId => "the product ID is empty",
                Self::PurchaseToken => "the purchase token is empty",
                Self::OrderId => "the order ID is empty",
            }
        } else if matches!(value, "." | "..") || value.chars().any(|c| c.is_ascii_control()) {
            match self {
                Self::PackageName => "the package name is `.` or `..` or holds a control character",
                Self::SubscriptionId => {
                    "the subscription ID is `.` or `..` or holds a control character"
                }
                Self::ProductId => "the product ID is `.` or `..` or holds a control character",
                Self::PurchaseToken => {
                    "the purchase token is `.` or `..` or holds a control character"
                }
                Self::OrderId => "the order ID is `.` or `..` or holds a control character",
            }
        } else {
            return Ok(());
        };
        Err(Error::InvalidArgument(complaint))
    }
}

/// Adds query parameters to a URL. The values are percent-encoded. A URL
/// that gets no parameter is left without a `?`.
fn add_query<'a>(url: &mut Url, parameters: impl IntoIterator<Item = (&'a str, &'a str)>) {
    let mut parameters = parameters.into_iter().peekable();
    if parameters.peek().is_some() {
        url.query_pairs_mut().extend_pairs(parameters);
    }
}

/// Writes the body of a request as JSON.
fn json_body(body: &impl Serialize) -> Result<String, Error> {
    serde_json::to_string(body)
        .map_err(|_| Error::InvalidArgument("the request body cannot be written as JSON"))
}

/// How the JSON of a request body spells `text`, without the quotes around
/// it.
fn json_spelling(text: &str) -> Result<String, Error> {
    let quoted = json_body(&text)?;
    Ok(quoted[1..quoted.len() - 1].to_owned())
}

/// The body of `purchases.subscriptionsv2.cancel`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CancelSubscriptionPurchaseRequest<'a> {
    cancellation_context: &'a CancellationContext,
}

/// The body of `purchases.subscriptionsv2.revoke`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RevokeSubscriptionPurchaseRequest<'a> {
    revocation_context: &'a RevocationContext,
}

/// The body of `purchases.subscriptionsv2.defer`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeferSubscriptionPurchaseRequest<'a> {
    deferral_context: &'a DeferralContext,
}

/// The body of `purchases.subscriptionsv2.activateOfferTargeting` and of
/// `deactivateOfferTargeting`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OfferTargetingRequest<'a> {
    offer_id: &'a str,
}

/// The purchases and orders of one app. Made by [`Client::app`].
#[derive(Debug, Clone, Copy)]
pub struct App<'a> {
    client: &'a Client,
    package_name: &'a str,
}

impl<'a> App<'a> {
    /// The subscription purchases of the app.
    pub fn subscriptions(self) -> Subscriptions<'a> {
        Subscriptions { app: self }
    }

    /// The one-time product purchases of the app.
    pub fn products(self) -> Products<'a> {
        Products { app: self }
    }

    /// The purchases of the app that were voided.
    pub fn voided_purchases(self) -> VoidedPurchases<'a> {
        VoidedPurchases { app: self }
    }

    /// The orders of the app.
    pub fn orders(self) -> Orders<'a> {
        Orders { app: self }
    }

    /// Builds the URL of an endpoint of the app. Each segment is
    /// percent-encoded, and [`Argument::check`] has refused the values that
    /// encoding does not keep in their segment.
    fn url(self, segments: &[&str]) -> Result<Url, Error> {
        Argument::PackageName.check(self.package_name)?;
        let mut url = self.client.inner.base_url.clone();
        url.path_segments_mut()
            .map_err(|()| Error::Configuration("the base URL cannot hold a path".into()))?
            .pop_if_empty()
            .extend(["androidpublisher", "v3", "applications", self.package_name])
            .extend(segments);
        Ok(url)
    }

    /// Fetches what is at `url`. `secret` is the token in its path, if it
    /// holds one.
    async fn get<T: DeserializeOwned>(self, url: Url, secret: Secret<'_>) -> Result<T, Error> {
        self.client
            .send(Method::GET, url, None, secret, |body, blotter| {
                error::decode(body?, blotter)
            })
            .await
    }

    /// Posts to `url`, with a JSON body if the method takes one. `secret` is
    /// the token in the path or in the body, if there is one.
    ///
    /// The methods posted to answer with nothing the caller needs, so the
    /// success status is the whole answer: Google Play has done what was
    /// asked, also when the body that came with the status broke off.
    async fn post(self, url: Url, body: Option<String>, secret: Secret<'_>) -> Result<(), Error> {
        self.client
            .send(Method::POST, url, body, secret, |_, _| Ok(()))
            .await
    }

    /// Posts to `url` like [`post`](Self::post), for a method whose answer
    /// the caller needs. Without the body there is nothing to hand back, so
    /// a body that breaks off is an error here.
    async fn post_for<T: DeserializeOwned>(
        self,
        url: Url,
        body: String,
        secret: Secret<'_>,
    ) -> Result<T, Error> {
        self.client
            .send(Method::POST, url, Some(body), secret, |body, blotter| {
                error::decode(body?, blotter)
            })
            .await
    }
}

/// The subscription purchases of an app. Made by [`App::subscriptions`].
#[derive(Debug, Clone, Copy)]
pub struct Subscriptions<'a> {
    app: App<'a>,
}

impl Subscriptions<'_> {
    /// Fetches the state of a subscription purchase
    /// (`purchases.subscriptionsv2.get`).
    pub async fn get(self, purchase_token: &str) -> Result<SubscriptionPurchaseV2, Error> {
        Argument::PurchaseToken.check(purchase_token)?;
        let url = self
            .app
            .url(&["purchases", "subscriptionsv2", "tokens", purchase_token])?;
        self.app
            .get(url, Secret::PurchaseToken(purchase_token))
            .await
    }

    /// Acknowledges a subscription purchase
    /// (`purchases.subscriptions.acknowledge`).
    ///
    /// Acknowledge a purchase once it is recorded for the user it belongs
    /// to: see
    /// [`needs_acknowledgement`](SubscriptionPurchaseV2::needs_acknowledgement).
    /// Renewals need no acknowledgement.
    ///
    /// `subscription_id` is the product ID of the subscription, as found in
    /// the line items of the purchase. Google's reference says that since
    /// May 21, 2025 the ID is "not required, and not recommended for
    /// subscription with add-ons", yet the ID is a required part of the path
    /// and the reference shows no request without it. So this method always
    /// sends the ID it is given.
    pub async fn acknowledge(
        self,
        subscription_id: &str,
        purchase_token: &str,
    ) -> Result<(), Error> {
        Argument::SubscriptionId.check(subscription_id)?;
        Argument::PurchaseToken.check(purchase_token)?;
        let action = format!("{purchase_token}:acknowledge");
        let url = self.app.url(&[
            "purchases",
            "subscriptions",
            subscription_id,
            "tokens",
            &action,
        ])?;
        self.app
            .post(
                url,
                Some(EMPTY_OBJECT.to_owned()),
                Secret::PurchaseToken(purchase_token),
            )
            .await
    }

    /// Cancels a subscription purchase
    /// (`purchases.subscriptionsv2.cancel`).
    ///
    /// A cancellation stops the payments to come. It refunds nothing and
    /// takes nothing back: the user keeps the subscription until it expires.
    /// `context` says who asked for it, which decides whether the user can
    /// restore the subscription: see [`CancellationType`](crate::purchases::CancellationType).
    pub async fn cancel(
        self,
        purchase_token: &str,
        context: &CancellationContext,
    ) -> Result<(), Error> {
        Argument::PurchaseToken.check(purchase_token)?;
        let body = json_body(&CancelSubscriptionPurchaseRequest {
            cancellation_context: context,
        })?;
        let action = format!("{purchase_token}:cancel");
        let url = self
            .app
            .url(&["purchases", "subscriptionsv2", "tokens", &action])?;
        self.app
            .post(url, Some(body), Secret::PurchaseToken(purchase_token))
            .await
    }

    /// Revokes a subscription purchase
    /// (`purchases.subscriptionsv2.revoke`).
    ///
    /// What is revoked ends at once, and the user is refunded the way
    /// `context` says: in full, for the time that was left, or for one item
    /// of a subscription with add-ons. See [`RevocationContext`].
    pub async fn revoke(
        self,
        purchase_token: &str,
        context: &RevocationContext,
    ) -> Result<(), Error> {
        Argument::PurchaseToken.check(purchase_token)?;
        let body = json_body(&RevokeSubscriptionPurchaseRequest {
            revocation_context: context,
        })?;
        let action = format!("{purchase_token}:revoke");
        let url = self
            .app
            .url(&["purchases", "subscriptionsv2", "tokens", &action])?;
        self.app
            .post(url, Some(body), Secret::PurchaseToken(purchase_token))
            .await
    }

    /// Defers the renewal of a subscription purchase
    /// (`purchases.subscriptionsv2.defer`).
    ///
    /// Every item of the subscription expires later by the duration
    /// `context` names, and the user keeps the subscription for that time
    /// without being charged. Google's guide speaks of one day to one year
    /// a call. The answer says when each item expires now.
    ///
    /// A [dry run](DeferralContext::dry_run) answers the same and changes
    /// nothing.
    ///
    /// If the answer cannot be read, the error does not tell whether the
    /// deferral took place. Fetch the purchase to see when it expires.
    pub async fn defer(
        self,
        purchase_token: &str,
        context: &DeferralContext,
    ) -> Result<DeferSubscriptionPurchaseResponse, Error> {
        Argument::PurchaseToken.check(purchase_token)?;
        let body = json_body(&DeferSubscriptionPurchaseRequest {
            deferral_context: context,
        })?;
        let action = format!("{purchase_token}:defer");
        let url = self
            .app
            .url(&["purchases", "subscriptionsv2", "tokens", &action])?;
        self.app
            .post_for(url, body, Secret::PurchaseToken(purchase_token))
            .await
    }

    /// Schedules the move of a subscription item to the transition target
    /// of its plan (`purchases.subscriptionsv2.schedulePlanTransition`).
    ///
    /// The item moves at its first renewal at or after the time the request
    /// names, which Google Play wants 30 to 397 days ahead. Google Play
    /// refuses the request while a transition of the item is scheduled or
    /// in progress. The answer describes the transition as it is scheduled.
    ///
    /// If the answer cannot be read, the error does not tell whether the
    /// transition was scheduled. Fetch the purchase to see its
    /// [`plan_transition_details`](crate::purchases::AutoRenewingPlan::plan_transition_details).
    pub async fn schedule_plan_transition(
        self,
        purchase_token: &str,
        request: &SchedulePlanTransitionRequest,
    ) -> Result<SchedulePlanTransitionResponse, Error> {
        Argument::PurchaseToken.check(purchase_token)?;
        let body = json_body(request)?;
        let action = format!("{purchase_token}:schedulePlanTransition");
        let url = self
            .app
            .url(&["purchases", "subscriptionsv2", "tokens", &action])?;
        self.app
            .post_for(url, body, Secret::PurchaseToken(purchase_token))
            .await
    }

    /// Cancels the plan transition of a subscription item
    /// (`purchases.subscriptionsv2.cancelPlanTransition`).
    ///
    /// Only a [tentative](SchedulePlanTransitionRequest::tentative)
    /// transition can be cancelled, and only until Google Play has made the
    /// renewal order of the billing period the item was to move in.
    pub async fn cancel_plan_transition(
        self,
        purchase_token: &str,
        request: &CancelPlanTransitionRequest,
    ) -> Result<(), Error> {
        Argument::PurchaseToken.check(purchase_token)?;
        let body = json_body(request)?;
        let action = format!("{purchase_token}:cancelPlanTransition");
        let url = self
            .app
            .url(&["purchases", "subscriptionsv2", "tokens", &action])?;
        self.app
            .post(url, Some(body), Secret::PurchaseToken(purchase_token))
            .await
    }

    /// Makes an offer available to the user of one subscription purchase
    /// (`purchases.subscriptionsv2.activateOfferTargeting`).
    ///
    /// `offer_id` names a retention offer that the catalog targets user by
    /// user. Google Play refuses an offer that has never been active in the
    /// catalog. The targeting belongs to this purchase token: a plan change
    /// or a resubscription that makes a new token does not take it along. It
    /// stays until it is
    /// [deactivated](Self::deactivate_offer_targeting), or until 60 days
    /// after the subscription expired. The
    /// [`developer_targeted_offers`](crate::purchases::SubscriptionPurchaseLineItem::developer_targeted_offers)
    /// of the purchase list what is targeted.
    pub async fn activate_offer_targeting(
        self,
        purchase_token: &str,
        offer_id: &str,
    ) -> Result<(), Error> {
        self.target_offer(purchase_token, offer_id, "activateOfferTargeting")
            .await
    }

    /// Takes an offer back from the user of one subscription purchase
    /// (`purchases.subscriptionsv2.deactivateOfferTargeting`).
    pub async fn deactivate_offer_targeting(
        self,
        purchase_token: &str,
        offer_id: &str,
    ) -> Result<(), Error> {
        self.target_offer(purchase_token, offer_id, "deactivateOfferTargeting")
            .await
    }

    async fn target_offer(
        self,
        purchase_token: &str,
        offer_id: &str,
        action: &str,
    ) -> Result<(), Error> {
        Argument::PurchaseToken.check(purchase_token)?;
        let body = json_body(&OfferTargetingRequest { offer_id })?;
        let action = format!("{purchase_token}:{action}");
        let url = self
            .app
            .url(&["purchases", "subscriptionsv2", "tokens", &action])?;
        self.app
            .post(url, Some(body), Secret::PurchaseToken(purchase_token))
            .await
    }
}

/// The one-time product purchases of an app. Made by [`App::products`].
#[derive(Debug, Clone, Copy)]
pub struct Products<'a> {
    app: App<'a>,
}

impl Products<'_> {
    /// Fetches the state of a one-time product purchase
    /// (`purchases.productsv2.getproductpurchasev2`).
    pub async fn get(self, purchase_token: &str) -> Result<ProductPurchaseV2, Error> {
        Argument::PurchaseToken.check(purchase_token)?;
        let url = self
            .app
            .url(&["purchases", "productsv2", "tokens", purchase_token])?;
        self.app
            .get(url, Secret::PurchaseToken(purchase_token))
            .await
    }

    /// Acknowledges a purchase of a product that is not consumed
    /// (`purchases.products.acknowledge`).
    pub async fn acknowledge(self, product_id: &str, purchase_token: &str) -> Result<(), Error> {
        Argument::ProductId.check(product_id)?;
        Argument::PurchaseToken.check(purchase_token)?;
        let action = format!("{purchase_token}:acknowledge");
        let url = self
            .app
            .url(&["purchases", "products", product_id, "tokens", &action])?;
        self.app
            .post(
                url,
                Some(EMPTY_OBJECT.to_owned()),
                Secret::PurchaseToken(purchase_token),
            )
            .await
    }

    /// Consumes a purchase of a consumable product, so that the user can buy
    /// it again (`purchases.products.consume`). This also acknowledges the
    /// purchase.
    pub async fn consume(self, product_id: &str, purchase_token: &str) -> Result<(), Error> {
        Argument::ProductId.check(product_id)?;
        Argument::PurchaseToken.check(purchase_token)?;
        let action = format!("{purchase_token}:consume");
        let url = self
            .app
            .url(&["purchases", "products", product_id, "tokens", &action])?;
        // The method takes no request body.
        self.app
            .post(url, None, Secret::PurchaseToken(purchase_token))
            .await
    }
}

/// The purchases of an app that were voided. Made by
/// [`App::voided_purchases`].
#[derive(Debug, Clone, Copy)]
pub struct VoidedPurchases<'a> {
    app: App<'a>,
}

impl VoidedPurchases<'_> {
    /// Lists the purchases of the app that were voided
    /// (`purchases.voidedpurchases.list`): cancelled, charged back, or
    /// refunded and taken back from the user. A refund that left the user
    /// what was bought is not on the list.
    ///
    /// Google Play lists a voided purchase for 30 days, and a later call
    /// returns it again, so handle each entry once. One call answers one
    /// page, of up to 1000 purchases, and the token of a page leads to the
    /// next one:
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error, VoidedPurchasesQuery};
    ///
    /// # async fn example(client: &Client) -> Result<(), Error> {
    /// let app = client.app("com.example.app");
    /// let mut query = VoidedPurchasesQuery::new()
    ///     .with_subscriptions()
    ///     .with_quantity_based_partial_refunds();
    /// loop {
    ///     let page = app.voided_purchases().list(&query).await?;
    ///     for voided in &page.voided_purchases {
    ///         match voided.voided_quantity {
    ///             // That many items of the order `voided.order_id` were
    ///             // refunded. Take them back once, and record that in the
    ///             // same transaction: taking them back again on a later
    ///             // run would take too many. An order can have several
    ///             // such refunds, so its ID alone does not tell whether
    ///             // an entry was handled before.
    ///             Some(_quantity) => {}
    ///             // The order is void as a whole: take back what is left
    ///             // of what it gave the user.
    ///             None => {}
    ///         }
    ///     }
    ///     match page.next_page_token() {
    ///         Some(token) => query = query.page_token(token),
    ///         None => break,
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// At the time of writing Google allows 6000 calls of this method a day,
    /// and 30 in any 30 seconds.
    pub async fn list(
        self,
        query: &VoidedPurchasesQuery,
    ) -> Result<VoidedPurchasesListResponse, Error> {
        let mut url = self.app.url(&["purchases", "voidedpurchases"])?;
        let parameters = query.parameters();
        add_query(
            &mut url,
            parameters
                .iter()
                .map(|(name, value)| (*name, value.as_str())),
        );
        self.app.get(url, Secret::None).await
    }
}

/// Which voided purchases [`VoidedPurchases::list`] asks for: the parameters
/// of `purchases.voidedpurchases.list`.
///
/// A query that sets nothing asks for the one-time product purchases voided
/// in the last 30 days.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VoidedPurchasesQuery {
    start_time: Option<Timestamp>,
    end_time: Option<Timestamp>,
    max_results: Option<u32>,
    start_index: Option<u32>,
    page_token: Option<String>,
    subscriptions: bool,
    quantity_based_partial_refunds: bool,
}

impl VoidedPurchasesQuery {
    /// A query that sets nothing.
    pub fn new() -> Self {
        Self::default()
    }

    /// Leaves out what was voided before `time`. Google Play goes back 30
    /// days at most, and that far without this.
    ///
    /// The time that counts, here and for [`end_time`](Self::end_time), is
    /// the one at which Google Play recorded the purchase as voided, which
    /// need not be its [`voided_time`](crate::purchases::VoidedPurchase::voided_time).
    /// Both times go out in whole milliseconds, rounded down, so a start
    /// time that falls between two of them lets in the millisecond it falls
    /// in. Both are ignored when a page token is set.
    pub fn start_time(mut self, time: Timestamp) -> Self {
        self.start_time = Some(time);
        self
    }

    /// Leaves out what was voided after `time`, which cannot lie in the
    /// future. Without this the list runs up to now.
    pub fn end_time(mut self, time: Timestamp) -> Self {
        self.end_time = Some(time);
        self
    }

    /// Asks for at most `count` purchases a page. Google Play allows up to
    /// 1000, which is also what a page holds without this.
    pub fn max_results(mut self, count: u32) -> Self {
        self.max_results = Some(count);
        self
    }

    /// Asks for the purchases from the given index on, for the indexed
    /// paging of Google's reference. The pages of this list are reached with
    /// [`page_token`](Self::page_token).
    pub fn start_index(mut self, index: u32) -> Self {
        self.start_index = Some(index);
        self
    }

    /// Asks for the page a token leads to: the
    /// [`next_page_token`](VoidedPurchasesListResponse::next_page_token) of
    /// the page before it.
    pub fn page_token(mut self, token: impl Into<String>) -> Self {
        self.page_token = Some(token.into());
        self
    }

    /// Asks for voided subscription purchases as well. Without this only
    /// voided one-time product purchases are listed.
    ///
    /// Tell the entries apart by their order ID then: each renewal of a
    /// subscription has an order of its own, and all of them share the
    /// purchase token of the subscription.
    pub fn with_subscriptions(mut self) -> Self {
        self.subscriptions = true;
        self
    }

    /// Asks for refunds of part of a multi-quantity purchase as well. Their
    /// entries say how many items were refunded in
    /// [`voided_quantity`](crate::purchases::VoidedPurchase::voided_quantity).
    /// An entry without a quantity says that the purchase is void as a
    /// whole, also when entries before it took parts of it.
    pub fn with_quantity_based_partial_refunds(mut self) -> Self {
        self.quantity_based_partial_refunds = true;
        self
    }

    /// The parameters that are set, under the names the API gives them.
    fn parameters(&self) -> Vec<(&'static str, String)> {
        // Rounded down, as the times of a response are written.
        let millis = |time: Timestamp| time.as_nanosecond().div_euclid(1_000_000).to_string();
        let mut parameters = Vec::new();
        if let Some(time) = self.start_time {
            parameters.push(("startTime", millis(time)));
        }
        if let Some(time) = self.end_time {
            parameters.push(("endTime", millis(time)));
        }
        if let Some(count) = self.max_results {
            parameters.push(("maxResults", count.to_string()));
        }
        if let Some(index) = self.start_index {
            parameters.push(("startIndex", index.to_string()));
        }
        if let Some(token) = &self.page_token {
            parameters.push(("token", token.clone()));
        }
        if self.subscriptions {
            parameters.push(("type", "1".to_owned()));
        }
        if self.quantity_based_partial_refunds {
            parameters.push(("includeQuantityBasedPartialRefund", "true".to_owned()));
        }
        parameters
    }
}

/// The orders of an app. Made by [`App::orders`].
#[derive(Debug, Clone, Copy)]
pub struct Orders<'a> {
    app: App<'a>,
}

impl Orders<'_> {
    /// Fetches an order (`orders.get`).
    pub async fn get(self, order_id: &str) -> Result<Order, Error> {
        Argument::OrderId.check(order_id)?;
        let url = self.app.url(&["orders", order_id])?;
        self.app.get(url, Secret::None).await
    }

    /// Fetches several orders in one request (`orders.batchGet`).
    ///
    /// Google Play takes from 1 to 1000 order IDs, all of them different. It
    /// fails the whole request if one of them is not found or belongs to
    /// another app.
    pub async fn batch_get(self, order_ids: &[impl AsRef<str>]) -> Result<Vec<Order>, Error> {
        if order_ids.is_empty() {
            return Err(Error::InvalidArgument("no order ID was given"));
        }
        if order_ids.iter().any(|id| id.as_ref().is_empty()) {
            return Err(Error::InvalidArgument("the order ID is empty"));
        }
        let mut url = self.app.url(&["orders:batchGet"])?;
        add_query(
            &mut url,
            order_ids.iter().map(|id| ("orderIds", id.as_ref())),
        );
        let response: BatchGetOrdersResponse = self.app.get(url, Secret::None).await?;
        Ok(response.orders)
    }

    /// Refunds an order (`orders.refund`).
    ///
    /// The user keeps what was bought. To take that back as well, use
    /// [`refund_and_revoke`](Self::refund_and_revoke). Google Play does not
    /// refund an order that is more than three years old.
    pub async fn refund(self, order_id: &str) -> Result<(), Error> {
        self.refund_with(order_id, false).await
    }

    /// Refunds an order and revokes what was bought (`orders.refund` with
    /// `revoke`).
    ///
    /// The user loses the subscription or the product at once, and a
    /// subscription takes no further payments. A product the app has
    /// already consumed is for the app to take back.
    pub async fn refund_and_revoke(self, order_id: &str) -> Result<(), Error> {
        self.refund_with(order_id, true).await
    }

    /// Tells Google Play what the developer makes of a chargeback under
    /// review (`orders.reviewrefund`).
    ///
    /// Google Play asks with a pending refund review notification, which
    /// names the order and carries the token the request has to hold, and
    /// expects the answer within 24 hours. It keeps the first answer to a
    /// notification: a later one is accepted and ignored.
    ///
    /// The refund token is kept out of the errors of this method like a
    /// purchase token, also where Google Play quotes the body of the
    /// request. An answer that is not in Google's error format, as a proxy
    /// may send, is reported by its status alone. Other values of the
    /// request are not kept out, and Google Play may repeat one it refuses.
    pub async fn review_refund(
        self,
        order_id: &str,
        request: &OrdersReviewRefundRequest,
    ) -> Result<(), Error> {
        Argument::OrderId.check(order_id)?;
        let body = json_body(request)?;
        let action = format!("{order_id}:reviewrefund");
        let url = self.app.url(&["orders", &action])?;
        let token = request.pending_refund_token.as_deref();
        let once = token.map(json_spelling).transpose()?;
        let twice = once.as_deref().map(json_spelling).transpose()?;
        let secret = match (token, &once, &twice) {
            (Some(token), Some(once), Some(twice)) => Secret::RefundToken {
                token,
                in_json: [once, twice],
            },
            _ => Secret::None,
        };
        self.app.post(url, Some(body), secret).await
    }

    async fn refund_with(self, order_id: &str, revoke: bool) -> Result<(), Error> {
        Argument::OrderId.check(order_id)?;
        let action = format!("{order_id}:refund");
        let mut url = self.app.url(&["orders", &action])?;
        if revoke {
            add_query(&mut url, [("revoke", "true")]);
        }
        // The method takes no request body.
        self.app.post(url, None, Secret::None).await
    }
}
