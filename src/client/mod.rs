//! A client for the purchases and orders parts of the Google Play Developer
//! API.
//!
//! The client fetches the state of a purchase and acknowledges or consumes
//! it. It also changes subscriptions: it cancels, revokes or defers them,
//! schedules their plan transitions and targets offers at them. It lists the
//! purchases that were voided, fetches and refunds orders, answers refund
//! reviews, and reports external transactions. It needs an OAuth 2.0 access
//! token for an account that has access to the app in the Play Console,
//! usually a service account.
//!
#![cfg_attr(all(feature = "reqwest", feature = "gcp-auth"), doc = "```no_run")]
#![cfg_attr(not(all(feature = "reqwest", feature = "gcp-auth")), doc = "```ignore")]
//! use google_play_billing::client::Client;
//!
//! # async fn example() -> Result<(), google_play_billing::client::Error> {
//! let client = Client::builder()
//!     .service_account_file("service-account.json")?
//!     .build()?;
//! let app = client.app("com.example.app");
//!
//! let purchase = app.subscriptions().get("purchase-token").await?;
//! // Store the product ID and the expiry time of each of
//! // `purchase.items_granting_access()` for the user the purchase belongs to,
//! // also when there are none any more. Only then acknowledge it.
//! record(&purchase).await?;
//! let product_id = purchase
//!     .items_granting_access()
//!     .find_map(|item| item.product_id.as_deref());
//! if let (true, Some(product_id)) = (purchase.needs_acknowledgement(), product_id) {
//!     app.subscriptions()
//!         .acknowledge(product_id, "purchase-token")
//!         .await?;
//! }
//! # Ok(())
//! # }
//! # use google_play_billing::{client::Error, purchases::SubscriptionPurchaseV2};
//! # async fn record(_: &SubscriptionPurchaseV2) -> Result<(), Error> { Ok(()) }
//! ```
//!
//! # Credentials
//!
//! `ClientBuilder::service_account_file` takes the key of a service account,
//! and `ClientBuilder::application_default_credentials` picks up the
//! environment instead. Both come with the `gcp-auth` feature.
//! [`ClientBuilder::token_source`] takes any other source of access tokens.
//!
//! `gcp_auth` asks for the tokens with an HTTP client of its own, which takes
//! nothing from the [`Transport`]. It trusts the root certificates of the
//! system, or a list of its own if you turn on its `webpki-roots` feature. It
//! uses no proxy, not even one that the environment names, such as in
//! `HTTPS_PROXY`. Only the `gcloud` tool, the last thing
//! `ClientBuilder::application_default_credentials` tries, has proxy settings,
//! its own. Where only a proxy reaches Google, get the tokens your own way and
//! pass a [`TokenSource`].
//!
//! `gcp_auth` caches an access token until it expires. Should Google refuse
//! the token before that, with a `401`, the next request asks for a new one. A
//! [`TokenSource`] of your own hears of the refusal through
//! [`TokenSource::discard_access_token`].
//!
//! An error that [`ApiError::is_permission_denied`] tells means the Play
//! Console does not let the account do what it asked: give it access to the
//! app, and the permissions the method needs. Google Play can take a while to
//! go by what was changed there: some twenty minutes when it was tried.
//!
//! # Answers as Google sent them
//!
//! A method that answers with a resource, such as
//! [`Subscriptions::get`], returns a [`Call`]. Awaiting it gives the
//! resource. [`Call::raw`] gives the body of the answer as well, the JSON
//! text untouched by this crate, for keeping it or for decoding it your own
//! way.
//!
//! An answer this crate cannot read is an [`Error::Decode`], which names the
//! member it stopped at. With [`ClientBuilder::skip_unreadable_details`] a
//! purchase is read all the same if that member is only a detail.
//!
//! # Sending requests
//!
//! The client sends its requests through a [`Transport`]. With the
//! `reqwest` feature, on by default, it has one of its own, and
//! `ReqwestTransport::builder` makes one with a proxy, certificates or a time
//! limit for its connections. Give the client another with
//! [`ClientBuilder::transport`] to send the requests through an HTTP client of
//! your own, or through middleware that logs, measures or retries them.
//!
//! # Runtime
//!
//! The client runs on Tokio, whose timer keeps its time limits. The runtime
//! needs its time driver, and its I/O driver for the transport of the
//! `reqwest` feature and for the tokens of the `gcp-auth` feature.
//! `#[tokio::main]` and `tokio::runtime::Builder::enable_all` turn both on.
//! On a runtime without the time driver a request panics.
//!
//! # Failures
//!
//! An error status or a failed request comes back as it is.
//! [`ApiError::is_retryable`] tells whether trying again later can help, and
//! [`ApiError::retry_after`] how long to wait if Google said so.
//! [`Error::is_connect`] tells a request that was not sent from one that
//! may have been.
//!
//! The client does not retry by itself. Set [`ClientBuilder::fetch_retries`] to
//! have it try a fetch again. The transport of the `reqwest` feature sends a
//! request a second time only when the server did not take the first: the
//! connection had closed before the request went out, or the server turned the
//! request away over HTTP/2 (`REFUSED_STREAM`, or a graceful `GOAWAY`).
//!
//! A method that changes something, such as an acknowledgement, a
//! cancellation or a refund, is done once Google Play answers with a success
//! status, and the client reports it as done even if the rest of that answer
//! does not arrive, also when the time limit runs out while it is on its
//! way. Not so [`Subscriptions::defer`] and
//! [`Subscriptions::schedule_plan_transition`]: their answer says what was
//! changed, and without it they fail, although the change was made. A request
//! that fails without an answer, as one that times out does, may have been
//! carried out all the same. In both cases, fetch the purchase or the order to
//! find out.
//!
//! So sending a change again is up to you. Google Play has not carried out a
//! request that [`Error::is_connect`] says was not sent, nor one that it turned
//! down for another change of the purchase under way
//! ([`ApiError::is_concurrent_update`]):
//!
//! ```no_run
//! use std::time::Duration;
//!
//! use google_play_billing::client::{ApiError, Client, Error};
//!
//! /// Consumes a purchase, and tries up to twice more if that was not done.
//! async fn consume(
//!     client: &Client,
//!     product_id: &str,
//!     purchase_token: &str,
//! ) -> Result<(), Error> {
//!     let products = client.app("com.example.app").products();
//!     for seconds in [1, 4] {
//!         match products.consume(product_id, purchase_token).await {
//!             Err(error) if was_not_done(&error) => {
//!                 tokio::time::sleep(Duration::from_secs(seconds)).await;
//!             }
//!             result => return result,
//!         }
//!     }
//!     products.consume(product_id, purchase_token).await
//! }
//!
//! fn was_not_done(error: &Error) -> bool {
//!     let answer = error.as_api_error();
//!     error.is_connect() || answer.is_some_and(ApiError::is_concurrent_update)
//! }
//! ```
//!
//! After any other failure, the table below says what a request does that is
//! sent again.
//!
//! Redirects are not followed, so that the purchase token in the request
//! path is not passed on to another server. A redirect comes back as an
//! [`ApiError`] with its `3xx` status.
//!
//! Getting the access token and sending the request each have a time limit
//! of 30 seconds, unless [`ClientBuilder::token_timeout`] and
//! [`ClientBuilder::timeout`] say otherwise. A limit ends a wait only where
//! the future gives control back: a token source or a transport that blocks
//! its thread is not cut short.
//!
//! ## What Google Play answers
//!
//! Google Play gave these answers in December 2026, for purchases made with a
//! test card. Google's reference lists more errors, and some of these under
//! another name:
//!
//! | Request | Answer |
//! | --- | --- |
//! | Fetch a purchase by a made-up token | `400`, `invalid` |
//! | Fetch a one-time product by the token of a subscription | `404`, `unsupportedDocType` |
//! | Fetch a subscription by the token of a one-time product | `404`, `notFound` |
//! | Fetch a subscription that Google Play no longer has | `410`, `subscriptionPurchaseNoLongerAvailable` |
//! | Anything, for an account not invited in the Play Console, or invited minutes ago | `401`, `permissionDenied` |
//! | Fetch the subscriptions of one user six times a second, for some 15 seconds | `429`, `rateLimitExceeded` |
//! | Fetch an order that does not exist, or a batch with one | `404`, `notFound` |
//! | Fetch an external transaction that does not exist | `404`, `notFound` |
//! | Report an external transaction with a token that the app was not given | `400`, `badRequest` |
//! | Report a refund of an external transaction that does not exist | `400`, `failedPrecondition` |
//! | Acknowledge a purchase again | Success |
//! | Consume one product of a purchase of several | Success, and all of them are consumed |
//! | Consume a purchase again, or another product of it | `400`, `productNotOwnedByUser` |
//! | Acknowledge a purchase that was consumed | `400`, `invalidPurchaseState` |
//! | Acknowledge or consume a purchase that was refunded or has ended, or with the ID of another product | `400`, `productNotOwnedByUser` |
//! | Acknowledge, consume or revoke a purchase whose payment is pending | `400`, `invalidPurchaseState` |
//! | Refund an order whose payment is pending | `400`, `failedPrecondition` |
//! | Cancel a subscription again, or one that has ended | Success |
//! | Cancel a prepaid plan | `400`, `prepaidSubscriptionNotSupported` |
//! | Revoke with a prorated refund: a prepaid plan, or a subscription that is paused, on hold or in its grace period, whose latest order was refunded, or that has only the time left which a deferral added | `400`, `failedPrecondition` |
//! | Refund an order again, with or without revoking | Success, and nothing more is refunded |
//! | Refund and revoke an order of a subscription with add-ons | `400`, `failedPrecondition` |
//! | Revoke, defer or schedule a plan transition for a subscription that has ended | `400`, `subscriptionExpired` or `failedPrecondition` |
//! | Revoke one item of a subscription again, or once that has ended | Success, and nothing is refunded |
//! | Revoke a second item that was paid for with the same order | Success, and nothing is revoked |
//! | Revoke an item that the subscription does not have, or any while it is paused, on hold or in its grace period | `500`, `backendError` |
//! | Schedule a plan transition where one is scheduled, for a plan without a target, or for an item that has moved to another product | `400`, `failedPrecondition` |
//! | Cancel a plan transition where none is scheduled, or a definite one | `400`, `failedPrecondition` |
//! | Make an offer available that has never been active | `400`, `badRequest` |
//! | Make an offer available again, or take one back that was not available | Success |
//! | Answer a refund review again, also with another preference | Success |
//! | Cancel, revoke or defer a subscription, or schedule or cancel its plan transition, with the `etag` it had before a change | `400`, `failedPrecondition` |
//! | Defer a subscription twice at the same time | `409`, `concurrentUpdate`, for one of the two |
//!
//! So nothing is refunded, revoked, consumed or deferred twice when the same
//! request is sent again. A consumption then fails as it does for a purchase
//! that was refunded. Fetch the purchase to tell the two apart: one that was
//! consumed is still
//! [purchased](crate::purchases::ProductPurchaseV2::is_purchased). Fetch it too
//! after the revocation of an item, which may have done nothing: see
//! [`RevocationContext::item_based_refund`](crate::purchases::RevocationContext::item_based_refund).
//!
//! A subscription has another `etag` after each cancellation, and each time an
//! offer is made available or taken back. Of several cancellations, the last
//! one counts: see [`Subscriptions::cancel`].
//!
//! [`ApiError::is_invalid_purchase_token`] tells the first four rows,
//! [`ApiError::is_permission_denied`] the fifth, and
//! [`ApiError::is_concurrent_update`] the last. The `500` for an item comes
//! each time, though [`ApiError::is_retryable`] is true for it.

mod auth;
mod call;
mod error;
mod members;
mod operation;
mod retry;
#[cfg(feature = "tracing")]
pub(crate) mod trace;
#[cfg(not(feature = "tracing"))]
pub(crate) mod trace {
    //! Without the `tracing` feature, requests run as they are and the
    //! status of an answer is noted nowhere.

    use std::future::Future;

    use super::{Error, Operation};

    pub(crate) struct Request;

    impl Request {
        pub(crate) const fn new(_operation: Operation) -> Self {
            Self
        }

        pub(crate) fn note(&self, _status: u16) {}
    }

    pub(crate) async fn client_request<T>(
        _request: &Request,
        run: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        run.await
    }

    pub(crate) fn skipped(_detail: &str) {}

    #[cfg(feature = "push-auth")]
    pub(crate) async fn fetch<T>(
        _request: &Request,
        run: impl Future<Output = Result<T, crate::BoxError>>,
    ) -> Result<T, crate::BoxError> {
        run.await
    }
}
mod transport;

use std::collections::HashSet;
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use http::Method;
use http::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HeaderValue, RETRY_AFTER};
use jiff::Timestamp;
use serde::Serialize;
use serde::de::DeserializeOwned;
use url::Url;

pub use auth::{SCOPE, StaticToken, TokenFuture, TokenSource};
pub use call::{Call, RawResponse};
pub use error::{ApiError, Error, ErrorReason};
pub use operation::Operation;
#[cfg(feature = "reqwest")]
pub use transport::{ReqwestTransport, ReqwestTransportBuilder};
pub use transport::{ResponseBody, Transport, TransportError, TransportFuture};

/// The `http` crate, whose types a [`Transport`] takes and gives back.
pub use http;

use call::{Decoder, Prepared};
pub(crate) use error::TimedOut;
use error::{ACCOUNT_ID, Blotter, BodyText, DEVELOPER_PAYLOAD, PROFILE_ID, Secret};
pub(crate) use operation::methods;
use transport::ToldProxyWhoAsks;

use crate::clock;
use crate::external_transactions::{ExternalTransaction, RefundExternalTransactionRequest};
use crate::orders::{BatchGetOrdersResponse, Order, OrdersReviewRefundRequest};
use crate::purchases::{
    CancelPlanTransitionRequest, CancellationContext, DeferSubscriptionPurchaseResponse,
    DeferralContext, ExternalAccountIds, ProductPurchaseV2, RevocationContext,
    SchedulePlanTransitionRequest, SchedulePlanTransitionResponse, SubscriptionPurchaseV2,
    SubscriptionPurchasesAcknowledgeRequest, VoidedPurchasesListResponse,
};

const DEFAULT_BASE_URL: &str = "https://androidpublisher.googleapis.com/";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const USER_AGENT: &str = concat!("google-play-billing-rs/", env!("CARGO_PKG_VERSION"));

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
    transport: Box<dyn Transport>,
    base_url: Url,
    tokens: Box<dyn TokenSource>,
    timeout: Duration,
    token_timeout: Duration,
    fetch_retries: u32,
    skip_unreadable_details: bool,
}

impl Client {
    /// Starts building a client.
    ///
    /// The client sends its requests through the transport of the `reqwest`
    /// feature unless it is given another. Without that feature there is no
    /// transport to fall back on, and this method is deprecated there: start
    /// from [`with_transport`](Self::with_transport), so that a missing
    /// transport shows when the code is compiled rather than when the client
    /// is built.
    #[cfg_attr(
        not(feature = "reqwest"),
        deprecated(
            note = "without the `reqwest` feature a client has no transport of its own: start from `Client::with_transport`, or turn the feature on"
        )
    )]
    pub fn builder() -> ClientBuilder {
        ClientBuilder::new()
    }

    /// Starts building a client that sends its requests through
    /// `transport`.
    ///
    /// This is where a client starts without the `reqwest` feature. With it,
    /// this is [`builder`](Self::builder) followed by
    /// [`ClientBuilder::transport`].
    pub fn with_transport(transport: impl Transport + 'static) -> ClientBuilder {
        ClientBuilder::new().transport(transport)
    }

    /// The purchases and orders of one app, named by its package name, for
    /// example `com.example.app`.
    pub fn app<'a>(&'a self, package_name: &'a str) -> App<'a> {
        App {
            client: self,
            package_name,
        }
    }

    /// Reads the body of a purchase the way the client was told to: `skipping`
    /// the details it cannot read, or not.
    fn purchase_decoder<T: DeserializeOwned>(&self, skipping: Decoder<T>) -> Decoder<T> {
        if self.inner.skip_unreadable_details {
            skipping
        } else {
            error::decode
        }
    }

    /// Sends a request, a fetch as often as [`retry`] says and once more with
    /// another access token if Google refused the first, and hands the body
    /// of a success response to `read`, or the error that kept the body from
    /// arriving. `body` is the JSON body of a method that takes one, and
    /// `secret` is the token the request carries in its path or its body, if
    /// it carries one.
    async fn send<T>(
        &self,
        operation: &'static Operation,
        method: Method,
        url: Url,
        body: Option<String>,
        secret: Secret<'_>,
        read: impl Fn(Result<Vec<u8>, Error>, &mut Blotter<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let limit = self.inner.fetch_retries;
        let mut sent_again = 0;
        let mut tokens = AccessTokens::default();
        let mut may_renew_token = !operation.changes_state() && limit > 0;
        loop {
            let traced = trace::Request::new(*operation);
            let (method, url, body) = (method.clone(), url.clone(), body.clone());
            let exchange = self.exchange(
                operation,
                method,
                url,
                body,
                secret,
                &read,
                &mut tokens,
                &traced,
            );
            let error = match trace::client_request(&traced, exchange).await {
                Ok(answer) => return Ok(answer),
                Err(error) => error,
            };
            if let Some(refused) = tokens.refused.take() {
                if !may_renew_token || sent_again >= limit {
                    return Err(error);
                }
                may_renew_token = false;
                match self.access_token().await {
                    Ok(token) if token != refused => tokens.next = Some(token),
                    // The refusal says more than what kept the source from
                    // giving another token.
                    _ => return Err(error),
                }
            } else {
                match retry::wait_before_retry(operation, &error, sent_again, limit) {
                    Some(wait) => tokio::time::sleep(wait).await,
                    None => return Err(error),
                }
            }
            sent_again += 1;
        }
    }

    /// Asks the token source for an access token, within the time limit.
    async fn access_token(&self) -> Result<String, Error> {
        let limit = self.inner.token_timeout;
        within(deadline(limit), self.inner.tokens.access_token())
            .await
            .ok_or_else(|| {
                Error::Auth(Box::new(TimedOut {
                    what: "getting the access token",
                    limit,
                }))
            })?
            .map_err(Error::Auth)
    }

    /// Sends a request once, from getting the access token to reading the
    /// answer, noting its status for `traced`.
    #[allow(clippy::too_many_arguments)]
    async fn exchange<T>(
        &self,
        operation: &'static Operation,
        method: Method,
        url: Url,
        body: Option<String>,
        secret: Secret<'_>,
        read: impl Fn(Result<Vec<u8>, Error>, &mut Blotter<'_>) -> Result<T, Error>,
        tokens: &mut AccessTokens,
        traced: &trace::Request,
    ) -> Result<T, Error> {
        let inner = &self.inner;
        let access_token = match tokens.next.take() {
            Some(token) => token,
            None => self.access_token().await?,
        };
        if !tokens.sent.contains(&access_token) {
            tokens.sent.push(access_token.clone());
        }
        let request = http_request(operation, method, url, body, &access_token)?;
        // One limit for the head and the body of the response together.
        let ends = deadline(inner.timeout);
        let too_long = || {
            TransportError::timeout(TimedOut {
                what: "the request",
                limit: inner.timeout,
            })
        };
        let head = within(ends, inner.transport.send(request))
            .await
            .unwrap_or_else(|| Err(too_long()))
            .map_err(Error::Transport)?;
        let (head, body) = head.into_parts();
        traced.note(head.status.as_u16());
        let body = within(ends, body.read())
            .await
            .unwrap_or_else(|| Err(too_long()));
        // A server can repeat in its answer what the request carried.
        let mut blotter = Blotter::for_request(secret, &tokens.sent);
        if head.status.is_success() {
            // Google Play did what was asked. Whether the caller needs the
            // body that came with the status is for `read` to say.
            read(body.map_err(Error::Transport), &mut blotter)
        } else {
            // The status says what went wrong even when the body that came
            // with it could not be read to its end.
            let mut error = ApiError::from_response(
                operation,
                head.status.as_u16(),
                body.as_deref().unwrap_or_default(),
                head.headers.get(RETRY_AFTER).map(|value| value.as_bytes()),
                clock::now(),
                &mut blotter,
            );
            if head.extensions.get::<ToldProxyWhoAsks>().is_some() {
                error.keep_known_names();
            }
            if error.refuses_access_token {
                inner.tokens.discard_access_token(&access_token);
                tokens.refused = Some(access_token);
            }
            Err(Error::Api(error))
        }
    }
}

/// The access tokens of one call, which can send its request several times.
#[derive(Default)]
struct AccessTokens {
    /// The one to send next, if there is one already.
    next: Option<String>,
    /// Those sent so far, each once. An answer can repeat an earlier one too,
    /// such as one that a proxy kept.
    sent: Vec<String>,
    /// The one sent last, if Google refused it.
    refused: Option<String>,
}

/// The longest time limit the timer is given: thirty years. It could not keep
/// every longer one, as it rounds a time up and has an end of its own.
const LONGEST_LIMIT: Duration = Duration::from_secs(30 * 365 * 24 * 60 * 60);

/// When a time limit that starts now runs out. One that is longer than the
/// timer can keep is no limit.
pub(crate) fn deadline(limit: Duration) -> Option<tokio::time::Instant> {
    if limit > LONGEST_LIMIT {
        return None;
    }
    tokio::time::Instant::now().checked_add(limit)
}

/// Waits for `future` until `deadline`, if there is one. Gives nothing if the
/// deadline comes first.
pub(crate) async fn within<F: Future>(
    deadline: Option<tokio::time::Instant>,
    future: F,
) -> Option<F::Output> {
    match deadline {
        Some(deadline) => tokio::time::timeout_at(deadline, future).await.ok(),
        None => Some(future.await),
    }
}

/// How long the URL of a fetch may be, in bytes, before its query goes into the
/// body instead: as long as HTTP recommends that everyone takes at the least
/// (RFC 9110, section 4.1). Google takes about twice that, and answers a longer
/// one with an HTML page.
const LONGEST_URL: usize = 8000;

/// Writes the HTTP request a transport sends, with `operation` among its
/// extensions.
///
/// A fetch with a query that makes its URL too long becomes a `POST` with the
/// query in its body, which tells Google to take it for a `GET`. Google's own
/// client libraries do the same.
fn http_request(
    operation: &'static Operation,
    method: Method,
    mut url: Url,
    body: Option<String>,
    access_token: &str,
) -> Result<http::Request<Vec<u8>>, Error> {
    let query = url
        .query()
        .filter(|_| method == Method::GET && url.as_str().len() > LONGEST_URL)
        .map(str::to_owned);
    if query.is_some() {
        url.set_query(None);
    }
    let uri: http::Uri = url
        .as_str()
        .parse()
        .map_err(|_| Error::InvalidArgument("the request URL cannot be sent"))?;
    let mut authorization = HeaderValue::try_from(format!("Bearer {access_token}"))
        .map_err(|_| Error::Auth("the access token cannot be sent in a header".into()))?;
    authorization.set_sensitive(true);
    let mut request = http::Request::builder()
        .uri(uri)
        .header(AUTHORIZATION, authorization)
        .header(http::header::USER_AGENT, USER_AGENT)
        .extension(*operation);
    let (method, body) = match (query, body) {
        (Some(query), _) => {
            request = request
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header("x-http-method-override", "GET");
            (Method::POST, query.into_bytes())
        }
        (None, Some(body)) => {
            request = request.header(CONTENT_TYPE, "application/json");
            (method, body.into_bytes())
        }
        (None, None) => {
            // Over HTTP/1.1 Google answers 411 to a POST that states no
            // length.
            if method == Method::POST {
                request = request.header(CONTENT_LENGTH, "0");
            }
            (method, Vec::new())
        }
    };
    request
        .method(method)
        .body(body)
        .map_err(|_| Error::InvalidArgument("the request cannot be written"))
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
    transport: Option<Box<dyn Transport>>,
    base_url: String,
    timeout: Duration,
    token_timeout: Duration,
    fetch_retries: u32,
    skip_unreadable_details: bool,
}

impl ClientBuilder {
    fn new() -> Self {
        Self {
            tokens: None,
            transport: None,
            base_url: DEFAULT_BASE_URL.to_owned(),
            timeout: DEFAULT_TIMEOUT,
            token_timeout: DEFAULT_TIMEOUT,
            fetch_retries: 0,
            skip_unreadable_details: false,
        }
    }

    /// Takes access tokens from `source`.
    pub fn token_source(mut self, source: impl TokenSource + 'static) -> Self {
        self.tokens = Some(Box::new(source));
        self
    }

    /// Takes access tokens for the service account whose JSON key is given.
    ///
    /// # Errors
    ///
    /// [`Error::Configuration`] for a key that cannot be used, or when
    /// `gcp_auth` cannot set up the HTTPS client it fetches tokens with, as
    /// when it finds no root certificates on the system. It says what is wrong
    /// without quoting from the key.
    #[cfg(feature = "gcp-auth")]
    pub fn service_account_json(self, key: &str) -> Result<Self, Error> {
        let source = auth::GcpAuthSource::from_key(key).map_err(Error::Configuration)?;
        Ok(self.token_source(source))
    }

    /// Takes access tokens for the service account whose JSON key file is at
    /// `path`.
    ///
    /// # Errors
    ///
    /// [`Error::Configuration`] for a file that cannot be read or a key that
    /// cannot be used, or when `gcp_auth` cannot set up the HTTPS client it
    /// fetches tokens with, as when it finds no root certificates on the
    /// system. It says what is wrong without quoting from the key.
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
    /// For credentials this does not cover, such as those of Workload
    /// Identity Federation, pass a [`TokenSource`] to
    /// [`token_source`](Self::token_source).
    ///
    /// The search has no time limit of its own: a metadata server that takes
    /// the connection and does not answer holds it up for as long as it likes.
    /// Set one with `tokio::time::timeout`. The search then ends there, and
    /// nothing else is tried:
    ///
    /// ```no_run
    /// use std::time::Duration;
    ///
    /// use google_play_billing::client::ClientBuilder;
    ///
    /// async fn with_credentials(
    ///     builder: ClientBuilder,
    /// ) -> Result<ClientBuilder, Box<dyn std::error::Error>> {
    ///     let search = builder.application_default_credentials();
    ///     Ok(tokio::time::timeout(Duration::from_secs(10), search).await??)
    /// }
    /// ```
    ///
    /// `gcp_auth` waits for the `gcloud` tool on its thread, so a limit does
    /// not cut that short: see [`token_timeout`](Self::token_timeout).
    ///
    /// # Errors
    ///
    /// [`Error::Configuration`] when `gcp_auth` finds no credentials it can
    /// use, also when `GOOGLE_APPLICATION_CREDENTIALS` names another kind of
    /// file, when it cannot set up the HTTPS client it fetches tokens with, and
    /// when it panics on what a server answers. In a program built with
    /// `panic = "abort"`, such a panic ends the program.
    #[cfg(feature = "gcp-auth")]
    pub async fn application_default_credentials(self) -> Result<Self, Error> {
        let source = auth::GcpAuthSource::from_environment()
            .await
            .map_err(Error::Configuration)?;
        Ok(self.token_source(source))
    }

    /// Sets how long a request to the API may take, from connecting to
    /// reading the whole response, the head from [`Transport::send`] and the
    /// [`ResponseBody`] after it. The default is 30 seconds.
    ///
    /// Getting the access token has a limit of its own: see
    /// [`token_timeout`](Self::token_timeout). A limit of more than thirty
    /// years is no limit.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sets how long getting the access token for a request may take. The
    /// default is 30 seconds.
    ///
    /// A token source that is not cached, or one whose server does not
    /// answer, would hold up every request without the limit. A limit of
    /// more than thirty years is no limit.
    ///
    /// The limit ends a wait only where the token source gives control back.
    /// When Application Default Credentials come from the `gcloud` tool,
    /// `gcp_auth` waits for the tool on its thread. The client gets those
    /// tokens on a task of their own, which it cancels when it stops
    /// waiting, so the limit ends the request as long as a thread of the
    /// runtime is free to keep the time. A runtime with one thread, or one
    /// whose threads all wait for the tool, cannot.
    pub fn token_timeout(mut self, timeout: Duration) -> Self {
        self.token_timeout = timeout;
        self
    }

    /// Tries a fetch again after a failure that may pass, up to `times` times.
    /// Without this, or with 0, the client sends each request once.
    ///
    /// A fetch is a request that changes nothing, such as [`Subscriptions::get`]
    /// or [`Orders::batch_get`]: [`Operation::changes_state`] tells. A request
    /// that changes something is never sent again, whatever is set here.
    /// [Failures](crate::client#failures) shows how to do that yourself.
    ///
    /// A failure that may pass is an answer that [`ApiError::is_retryable`]
    /// tells, or an [`Error::Transport`]: no answer came, or not all of it. Any
    /// other error comes back at once, an [`Error::Auth`] too, except for a
    /// `401` that refuses the access token (see below).
    ///
    /// Before it tries again the client waits: up to 200 ms the first time,
    /// then up to twice as long each time, and no more than 12.8 seconds. If
    /// Google asks for a longer wait ([`ApiError::retry_after`]), it waits that
    /// long, but an error that asks for more than 30 seconds comes back at
    /// once. So does one that asks for a wait which `retry_after` leaves out.
    ///
    /// When Google refuses the access token, the client asks the
    /// [`TokenSource`] for another. If it gives one, the fetch is sent again
    /// with it, without a wait. That happens once for each call and counts as
    /// one of the `times`. If it gives none, because it fails or takes too long
    /// or has only the refused one, the refusal comes back: a `401`, and not the
    /// [`Error::Auth`] of the source.
    ///
    /// Each try has the whole [`timeout`](Self::timeout), and its access token
    /// the whole [`token_timeout`](Self::token_timeout). So with
    /// `fetch_retries(2)`, a call whose requests all run into their time limit
    /// takes over 90 seconds.
    pub fn fetch_retries(mut self, times: u32) -> Self {
        self.fetch_retries = times;
        self
    }

    /// Reads a purchase also when a detail of it cannot be read, such as a
    /// time that is not one. Without this the whole purchase is then an
    /// [`Error::Decode`].
    ///
    /// The detail is left out, as if Google had not sent it.
    /// [`RawResponse::skipped_details`] names what was left out, and with the
    /// `tracing` feature so does an event at the level `WARN`:
    ///
    /// ```no_run
    /// # use google_play_billing::client::{ClientBuilder, Error};
    /// #
    /// # async fn example(builder: ClientBuilder) -> Result<(), Error> {
    /// let client = builder.skip_unreadable_details().build()?;
    ///
    /// let subscriptions = client.app("com.example.app").subscriptions();
    /// let answer = subscriptions.get("purchase-token").raw().await?;
    /// if !answer.skipped_details().is_empty() {
    ///     // Keep `answer.body()` to look into it.
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// It goes for [`Subscriptions::get`] and [`Products::get`], and the
    /// details are these members:
    ///
    /// - Of a subscription: `kind`, `regionCode`, `startTime`,
    ///   `pausedStateContext` and its `autoResumeTime`, `canceledStateContext`
    ///   and its `cancelTime` and `cancelSurveyResult`,
    ///   `inGracePeriodStateContext`, `onHoldStateContext` and
    ///   `subscribeWithGoogleInfo`.
    /// - Of its line items: `recurringPrice`, `priceChangeDetails`,
    ///   `priceStepUpConsentDetails`, `installmentDetails`,
    ///   `planTransitionDetails`, `allowExtendAfterTime`, `offerPhase`,
    ///   `signupPromotion`, `itemReplacement`, `deferredItemReplacement`,
    ///   `deferredItemRemoval` and `developerTargetedOffers`.
    /// - Of a one-time product purchase: `kind`, `regionCode`,
    ///   `purchaseCompletionTime`, `offerToken` and `preorderReleaseTime`.
    ///
    /// What is left out is the smallest of them that holds what cannot be read.
    /// A purchase with more than 100 to leave out is an [`Error::Decode`] all
    /// the same. Any other member still has to be readable: they say what the
    /// purchase gives, until when and to whom, whether it is acknowledged or a
    /// test purchase, and which purchase it follows. So do `startTime` and
    /// `deferredItemReplacement` where the purchase would look, without them,
    /// like a change of plan that was never paid for.
    pub fn skip_unreadable_details(mut self) -> Self {
        self.skip_unreadable_details = true;
        self
    }

    /// Sends the requests through `transport` instead of the transport the
    /// `reqwest` feature provides.
    ///
    /// See [`Transport`] for what a transport must and must not do.
    pub fn transport(mut self, transport: impl Transport + 'static) -> Self {
        self.transport = Some(Box::new(transport));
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
    /// # Errors
    ///
    /// [`Error::Configuration`] if no token source was set or the base URL is
    /// unusable.
    #[cfg_attr(
        feature = "reqwest",
        doc = "So it is if no transport was set and the one of the `reqwest` feature cannot be made."
    )]
    #[cfg_attr(
        not(feature = "reqwest"),
        doc = "So it is if no transport was set: without the `reqwest` feature there is none to fall back on."
    )]
    pub fn build(self) -> Result<Client, Error> {
        let tokens = self
            .tokens
            .ok_or_else(|| Error::Configuration("no token source was set".into()))?;
        let base_url = parse_base_url(&self.base_url)?;
        let transport = match self.transport {
            Some(transport) => transport,
            None => default_transport()?,
        };
        Ok(Client {
            inner: Arc::new(Inner {
                transport,
                base_url,
                tokens,
                timeout: self.timeout,
                token_timeout: self.token_timeout,
                fetch_retries: self.fetch_retries,
                skip_unreadable_details: self.skip_unreadable_details,
            }),
        })
    }
}

/// The transport of a client, or of a push verifier, that was given none.
#[cfg(feature = "reqwest")]
pub(crate) fn default_transport() -> Result<Box<dyn Transport>, Error> {
    Ok(Box::new(ReqwestTransport::new()?))
}

/// The transport of a client, or of a push verifier, that was given none.
#[cfg(not(feature = "reqwest"))]
pub(crate) fn default_transport() -> Result<Box<dyn Transport>, Error> {
    Err(Error::Configuration(
        "no transport was set, and the `reqwest` feature that provides one is off".into(),
    ))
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
            .field("token_timeout", &self.token_timeout)
            .field("fetch_retries", &self.fetch_retries)
            .field("skip_unreadable_details", &self.skip_unreadable_details)
            .field("own_transport", &self.transport.is_some())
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
    ExternalTransactionId,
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
                Self::ExternalTransactionId => "the external transaction ID is empty",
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
                Self::ExternalTransactionId => {
                    "the external transaction ID is `.` or `..` or holds a control character"
                }
            }
        } else {
            return Ok(());
        };
        Err(Error::InvalidArgument(complaint))
    }
}

/// The most orders Google Play looks up in one request.
const MOST_ORDER_IDS: usize = 1000;

/// The most characters Google Play takes for an account ID or a profile ID.
const LONGEST_ACCOUNT_ID: usize = 64;

/// Refuses IDs longer than Google Play takes.
fn check_account_ids(ids: &ExternalAccountIds) -> Result<(), Error> {
    let too_long = |id: &Option<String>| {
        id.as_ref()
            .is_some_and(|id| id.chars().count() > LONGEST_ACCOUNT_ID)
    };
    if too_long(&ids.obfuscated_account_id) {
        return Err(Error::InvalidArgument(
            "the obfuscated account ID is longer than 64 characters",
        ));
    }
    if too_long(&ids.obfuscated_profile_id) {
        return Err(Error::InvalidArgument(
            "the obfuscated profile ID is longer than 64 characters",
        ));
    }
    Ok(())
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

/// What the body of an acknowledgement says of the user.
fn of_the_user(
    request: &SubscriptionPurchasesAcknowledgeRequest,
) -> Result<Vec<BodyText<'_>>, Error> {
    let ids = request.external_account_ids.as_ref();
    let texts = [
        (
            ids.and_then(|ids| ids.obfuscated_account_id.as_deref()),
            ACCOUNT_ID,
        ),
        (
            ids.and_then(|ids| ids.obfuscated_profile_id.as_deref()),
            PROFILE_ID,
        ),
        (request.developer_payload.as_deref(), DEVELOPER_PAYLOAD),
    ];
    let given = texts
        .into_iter()
        .filter_map(|(text, stand_in)| Some((text?, stand_in)));
    given
        .map(|(text, stand_in)| {
            let once = json_spelling(text)?;
            let twice = json_spelling(&once)?;
            Ok(BodyText {
                text,
                in_json: [once, twice],
                stand_in,
            })
        })
        .collect()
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

    /// The external transactions of the app: what it sold through a
    /// billing system other than Google Play's, and reports to Google Play.
    pub fn external_transactions(self) -> ExternalTransactions<'a> {
        ExternalTransactions { app: self }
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

    /// A call that fetches what is at `url`, or that fails with the error
    /// that refused its arguments. `purchase_token` is the token in the
    /// path, if it holds one.
    fn get<T: DeserializeOwned>(
        self,
        operation: &'static Operation,
        url: Result<Url, Error>,
        purchase_token: Option<&str>,
        decode: Decoder<T>,
    ) -> Call<'a, T> {
        let request = url.map(|url| Prepared {
            operation,
            method: Method::GET,
            url,
            body: None,
            purchase_token: purchase_token.map(str::to_owned),
        });
        Call::new(self.client, request, decode)
    }

    /// Posts to `url`, with a JSON body if the method takes one. `secret` is
    /// the token in the path or in the body, if there is one.
    ///
    /// The methods posted to answer with nothing the caller needs, so the
    /// success status is the whole answer: Google Play has done what was
    /// asked, also when the body that came with the status broke off.
    async fn post(
        self,
        operation: &'static Operation,
        url: Url,
        body: Option<String>,
        secret: Secret<'_>,
    ) -> Result<(), Error> {
        self.client
            .send(operation, Method::POST, url, body, secret, |_, _| Ok(()))
            .await
    }

    /// A call that posts `body` to `url`, for a method whose answer the
    /// caller needs. Without the body of the answer there is nothing to hand
    /// back, so a body that breaks off is an error here, unlike for
    /// [`post`](Self::post).
    fn post_for<T: DeserializeOwned>(
        self,
        operation: &'static Operation,
        request: Result<(Url, String), Error>,
        purchase_token: &str,
    ) -> Call<'a, T> {
        let request = request.map(|(url, body)| Prepared {
            operation,
            method: Method::POST,
            url,
            body: Some(body),
            purchase_token: Some(purchase_token.to_owned()),
        });
        Call::new(self.client, request, error::decode::<T>)
    }
}

/// The subscription purchases of an app. Made by [`App::subscriptions`].
#[derive(Debug, Clone, Copy)]
pub struct Subscriptions<'a> {
    app: App<'a>,
}

impl<'a> Subscriptions<'a> {
    /// Fetches the state of a subscription purchase
    /// (`purchases.subscriptionsv2.get`).
    ///
    /// A token that is not one of a subscription of the app fails with an
    /// error that [`ApiError::is_invalid_purchase_token`] tells.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    ///
    /// /// Prints what a subscription gives its user now, and until when.
    /// async fn show(client: &Client, purchase_token: &str) -> Result<(), Error> {
    ///     let subscriptions = client.app("com.example.app").subscriptions();
    ///     let purchase = subscriptions.get(purchase_token).await?;
    ///     for item in purchase.items_granting_access() {
    ///         if let (Some(product_id), Some(expiry)) = (&item.product_id, item.expiry_time) {
    ///             println!("{product_id} until {expiry}");
    ///         }
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// [Storing a subscription](crate::purchases#storing-a-subscription) says
    /// what to keep of the answer.
    pub fn get(self, purchase_token: &str) -> Call<'a, SubscriptionPurchaseV2> {
        let url = Argument::PurchaseToken
            .check(purchase_token)
            .and_then(|()| {
                self.app
                    .url(&["purchases", "subscriptionsv2", "tokens", purchase_token])
            });
        self.app.get(
            &methods::SUBSCRIPTIONS_V2_GET,
            url,
            Some(purchase_token),
            self.app
                .client
                .purchase_decoder(error::decode_subscription_skipping_details),
        )
    }

    /// Acknowledges a subscription purchase
    /// (`purchases.subscriptions.acknowledge`).
    ///
    /// Acknowledge a purchase once it is recorded for the user it belongs
    /// to: see
    /// [`needs_acknowledgement`](SubscriptionPurchaseV2::needs_acknowledgement).
    /// Renewals need no acknowledgement. For a resubscription made in the
    /// Play Store, [`acknowledge_with`](Self::acknowledge_with) can tell
    /// Google Play whose it is.
    ///
    /// `subscription_id` is the product ID of the subscription, as found in
    /// the line items of the purchase. Google's reference says that since
    /// May 21, 2025 the ID is "not required, and not recommended for
    /// subscription with add-ons", yet the ID is a required part of the path
    /// and the reference shows no request without it. So this method always
    /// sends the ID it is given.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    /// use google_play_billing::purchases::SubscriptionPurchaseV2;
    ///
    /// /// Acknowledges a purchase that is stored for its user.
    /// async fn acknowledge(
    ///     client: &Client,
    ///     purchase: &SubscriptionPurchaseV2,
    ///     purchase_token: &str,
    /// ) -> Result<(), Error> {
    ///     // The purchase says which product it is of.
    ///     let product_id = purchase
    ///         .items_granting_access()
    ///         .find_map(|item| item.product_id.as_deref());
    ///     if let (true, Some(product_id)) = (purchase.needs_acknowledgement(), product_id) {
    ///         client
    ///             .app("com.example.app")
    ///             .subscriptions()
    ///             .acknowledge(product_id, purchase_token)
    ///             .await?;
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] before anything is sent, for a package name,
    /// subscription ID or purchase token that is empty, `.` or `..`, or holds
    /// an ASCII control character. [`Error::InvalidArgument`] also, after the
    /// access token is fetched and before the request goes to Google Play, for
    /// a request URL that cannot be sent, as one too long for HTTP. Otherwise
    /// an [`Error::Auth`], [`Error::Transport`] or [`Error::Api`], as for any
    /// request: see [Failures](crate::client#failures).
    pub async fn acknowledge(
        self,
        subscription_id: &str,
        purchase_token: &str,
    ) -> Result<(), Error> {
        let request = SubscriptionPurchasesAcknowledgeRequest::default();
        self.acknowledge_with(subscription_id, purchase_token, &request)
            .await
    }

    /// Acknowledges a subscription purchase and tells Google Play whose it is
    /// (`purchases.subscriptions.acknowledge`).
    ///
    /// This is for a resubscription made in the Play Store after the
    /// subscription expired. It starts outside the app, so the app attaches
    /// no IDs to it. Once you have found its user, you can send their IDs
    /// with the acknowledgement. Google's guide calls that optional:
    /// [`acknowledge`](Self::acknowledge) does without.
    ///
    /// Google Play takes IDs of up to 64 characters, and for a resubscription
    /// only. One that is still to be acknowledged has an
    /// [`out_of_app_purchase_context`](SubscriptionPurchaseV2::out_of_app_purchase_context).
    /// The acknowledgement takes that away, and the purchase then has the IDs
    /// you sent as its
    /// [`external_account_identifiers`](SubscriptionPurchaseV2::external_account_identifiers):
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    /// use google_play_billing::purchases::{
    ///     ExternalAccountIds, SubscriptionPurchaseV2, SubscriptionPurchasesAcknowledgeRequest,
    /// };
    ///
    /// /// Acknowledges a purchase that is stored for the user whose app calls
    /// /// `setObfuscatedAccountId` with `account_id`.
    /// async fn acknowledge(
    ///     client: &Client,
    ///     purchase: &SubscriptionPurchaseV2,
    ///     subscription_id: &str,
    ///     purchase_token: &str,
    ///     account_id: &str,
    /// ) -> Result<(), Error> {
    ///     if !purchase.needs_acknowledgement() {
    ///         return Ok(());
    ///     }
    ///     let subscriptions = client.app("com.example.app").subscriptions();
    ///     if purchase.out_of_app_purchase_context.is_none() {
    ///         return subscriptions
    ///             .acknowledge(subscription_id, purchase_token)
    ///             .await;
    ///     }
    ///     let ids = ExternalAccountIds::new(account_id);
    ///     let request = SubscriptionPurchasesAcknowledgeRequest::new(ids);
    ///     subscriptions
    ///         .acknowledge_with(subscription_id, purchase_token, &request)
    ///         .await
    /// }
    /// ```
    ///
    /// `subscription_id` is what it is for [`acknowledge`](Self::acknowledge).
    ///
    /// The IDs and the developer payload are kept out of the errors of this
    /// method like the purchase token, also where Google Play quotes the body of
    /// the request. If the request has any of them, an answer that is not in
    /// Google's error format, as a proxy may send, is reported by its status
    /// alone.
    ///
    /// # Errors
    ///
    /// Those of [`acknowledge`](Self::acknowledge), and
    /// [`Error::InvalidArgument`] before anything is sent for an account ID or
    /// a profile ID longer than 64 characters.
    pub async fn acknowledge_with(
        self,
        subscription_id: &str,
        purchase_token: &str,
        request: &SubscriptionPurchasesAcknowledgeRequest,
    ) -> Result<(), Error> {
        Argument::SubscriptionId.check(subscription_id)?;
        Argument::PurchaseToken.check(purchase_token)?;
        if let Some(ids) = &request.external_account_ids {
            check_account_ids(ids)?;
        }
        let body = json_body(request)?;
        let action = format!("{purchase_token}:acknowledge");
        let url = self.app.url(&[
            "purchases",
            "subscriptions",
            subscription_id,
            "tokens",
            &action,
        ])?;
        let of_the_user = of_the_user(request)?;
        let secret = if of_the_user.is_empty() {
            Secret::PurchaseToken(purchase_token)
        } else {
            Secret::Acknowledgement {
                purchase_token,
                of_the_user: &of_the_user,
            }
        };
        self.app
            .post(&methods::SUBSCRIPTIONS_ACKNOWLEDGE, url, Some(body), secret)
            .await
    }

    /// Cancels a subscription purchase
    /// (`purchases.subscriptionsv2.cancel`).
    ///
    /// A cancellation stops the next renewal, for every item of the
    /// subscription. It refunds nothing and takes nothing back: the user keeps
    /// the subscription until it expires. One that is paused or on hold gives
    /// no access, and expires at once. A prepaid plan does not renew, and
    /// Google Play refuses to cancel it. `context` says who asked for it, which
    /// decides whether the user can restore the subscription, and whether the
    /// commitment of an installment plan is still charged: see
    /// [`CancellationType`](crate::purchases::CancellationType).
    ///
    /// Google Play also accepts this for a subscription that is cancelled
    /// already, and then the last cancellation counts. The purchase told of its
    /// type alone, and no notification came. If the user had cancelled in the
    /// Play Store before, the reason they gave there was gone. So fetch the
    /// purchase first, and cancel only what is not
    /// [cancelled](crate::purchases::SubscriptionState::Canceled) yet. If you
    /// give its `etag` along, Google Play refuses the request when the
    /// subscription has changed since. Then fetch it again.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    /// use google_play_billing::purchases::{
    ///     CancellationContext, CancellationType, SubscriptionState,
    /// };
    ///
    /// /// Stops the renewals of a user who asked for that outside the Play Store.
    /// async fn stop_renewals(client: &Client, purchase_token: &str) -> Result<(), Error> {
    ///     let subscriptions = client.app("com.example.app").subscriptions();
    ///     let purchase = subscriptions.get(purchase_token).await?;
    ///     if purchase.subscription_state == SubscriptionState::Canceled {
    ///         return Ok(());
    ///     }
    ///     let context = CancellationContext::new(CancellationType::UserRequestedStopRenewals)
    ///         .with_etag(purchase.etag.unwrap_or_default());
    ///     subscriptions.cancel(purchase_token, &context).await
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] before anything is sent, for a package name
    /// or purchase token that is empty, `.` or `..`, or holds an ASCII control
    /// character. [`Error::InvalidArgument`] also, after the access token is
    /// fetched and before the request goes to Google Play, for a request URL
    /// that cannot be sent, as one too long for HTTP. Otherwise an
    /// [`Error::Auth`], [`Error::Transport`] or [`Error::Api`], as for any
    /// request: see [Failures](crate::client#failures).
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
            .post(
                &methods::SUBSCRIPTIONS_V2_CANCEL,
                url,
                Some(body),
                Secret::PurchaseToken(purchase_token),
            )
            .await
    }

    /// Revokes a subscription purchase
    /// (`purchases.subscriptionsv2.revoke`).
    ///
    /// What is revoked ends at once, and the user is refunded the way
    /// `context` says: in full, for the time that was left, or for one item
    /// of a subscription with add-ons. See [`RevocationContext`].
    ///
    /// A `SUBSCRIPTION_REVOKED` notification follows, or
    /// `SUBSCRIPTION_ITEMS_CHANGED` if other items go on. Do not wait for a
    /// voided purchase: one came when the revocation refunded the latest order
    /// in full, and minutes after that of one item. When it refunded the time
    /// that was left, none came, neither as a notification nor on the
    /// [list](VoidedPurchases::list).
    ///
    /// A subscription that is paused, on hold or in its grace period, or that
    /// has only the time left which a deferral added, could be revoked with a
    /// [full refund](RevocationContext::full_refund) only.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    /// use google_play_billing::purchases::RevocationContext;
    ///
    /// /// Ends the subscription now and refunds the time that was left.
    /// async fn end_subscription(client: &Client, purchase_token: &str) -> Result<(), Error> {
    ///     client
    ///         .app("com.example.app")
    ///         .subscriptions()
    ///         .revoke(purchase_token, &RevocationContext::prorated_refund())
    ///         .await
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] before anything is sent, for a package name
    /// or purchase token that is empty, `.` or `..`, or holds an ASCII control
    /// character. [`Error::InvalidArgument`] also, after the access token is
    /// fetched and before the request goes to Google Play, for a request URL
    /// that cannot be sent, as one too long for HTTP. Otherwise an
    /// [`Error::Auth`], [`Error::Transport`] or [`Error::Api`], as for any
    /// request: see [Failures](crate::client#failures).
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
            .post(
                &methods::SUBSCRIPTIONS_V2_REVOKE,
                url,
                Some(body),
                Secret::PurchaseToken(purchase_token),
            )
            .await
    }

    /// Defers the renewal of a subscription purchase
    /// (`purchases.subscriptionsv2.defer`).
    ///
    /// Every item of the subscription expires later by the duration
    /// `context` names, and the user keeps the subscription for that time
    /// without being charged. Google's guide speaks of one day to one year
    /// a call. The answer says when each item expires now. An item that had
    /// ended stayed as it was, and the answer left it out.
    ///
    /// A [dry run](DeferralContext::dry_run) answers the same and changes
    /// nothing.
    ///
    /// A deferral can stand in the way of the app. With a test card, once a
    /// subscription was deferred by a day, the Play Store refused each change
    /// of plan and each top-up that the app asked for.
    ///
    /// ```no_run
    /// use std::time::Duration;
    ///
    /// use google_play_billing::client::{Client, Error};
    /// use google_play_billing::purchases::DeferralContext;
    ///
    /// /// Gives a subscriber a week for free.
    /// async fn give_a_week(client: &Client, purchase_token: &str) -> Result<(), Error> {
    ///     let subscriptions = client.app("com.example.app").subscriptions();
    ///     let purchase = subscriptions.get(purchase_token).await?;
    ///     // The deferral holds for the purchase as it was fetched.
    ///     let etag = purchase.etag.unwrap_or_default();
    ///     let a_week = Duration::from_secs(7 * 24 * 60 * 60);
    ///     let deferred = subscriptions
    ///         .defer(purchase_token, &DeferralContext::new(a_week, etag))
    ///         .await?;
    ///     for item in deferred.item_expiry_time_details {
    ///         // Store the new `item.expiry_time` of `item.product_id`.
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// If the answer cannot be read, the error does not tell whether the
    /// deferral took place. Fetch the purchase to see when it expires, or send
    /// the same request again: a deferral changes the `etag` of the purchase,
    /// and Google Play refuses the one from before, so it is not deferred
    /// twice.
    pub fn defer(
        self,
        purchase_token: &str,
        context: &DeferralContext,
    ) -> Call<'a, DeferSubscriptionPurchaseResponse> {
        let body = DeferSubscriptionPurchaseRequest {
            deferral_context: context,
        };
        let request = self.action(purchase_token, "defer", &body);
        self.app
            .post_for(&methods::SUBSCRIPTIONS_V2_DEFER, request, purchase_token)
    }

    /// Schedules the move of a subscription item to the transition target
    /// of its plan (`purchases.subscriptionsv2.schedulePlanTransition`).
    ///
    /// The item moves at its first renewal at or after the time the request
    /// names, which Google Play wants 30 to 397 days ahead. For a purchase of
    /// a license tester, whose billing periods last minutes, ten minutes ahead
    /// are enough. Google Play refuses the request while a transition of the
    /// item is scheduled or in progress. The answer describes the transition as
    /// it is scheduled.
    ///
    /// The purchase keeps its token. If the target is a plan of another product,
    /// the purchase lists both products from then on: the old one, expired, and
    /// the new one. The new one was there as soon as the old one had expired, so
    /// [`items_granting_access`](crate::purchases::SubscriptionPurchaseV2::items_granting_access)
    /// went from the one to the other without a gap.
    ///
    /// ```no_run
    /// use google_play_billing::Timestamp;
    /// use google_play_billing::client::{Client, Error};
    /// use google_play_billing::purchases::SchedulePlanTransitionRequest;
    ///
    /// /// Moves a student to the regular plan once their studies end, unless they
    /// /// show until then that they go on.
    /// async fn end_student_plan(
    ///     client: &Client,
    ///     purchase_token: &str,
    ///     studies_end: Timestamp,
    /// ) -> Result<(), Error> {
    ///     let request = SchedulePlanTransitionRequest::tentative("student_plan", studies_end);
    ///     let scheduled = client
    ///         .app("com.example.app")
    ///         .subscriptions()
    ///         .schedule_plan_transition(purchase_token, &request)
    ///         .await?;
    ///     println!("{:?}", scheduled.plan_transition_details);
    ///     Ok(())
    /// }
    /// ```
    ///
    /// If the answer cannot be read, the error does not tell whether the
    /// transition was scheduled. Fetch the purchase to see its
    /// [`plan_transition_details`](crate::purchases::AutoRenewingPlan::plan_transition_details).
    pub fn schedule_plan_transition(
        self,
        purchase_token: &str,
        request: &SchedulePlanTransitionRequest,
    ) -> Call<'a, SchedulePlanTransitionResponse> {
        let request = self.action(purchase_token, "schedulePlanTransition", request);
        self.app.post_for(
            &methods::SUBSCRIPTIONS_V2_SCHEDULE_PLAN_TRANSITION,
            request,
            purchase_token,
        )
    }

    /// Cancels the plan transition of a subscription item
    /// (`purchases.subscriptionsv2.cancelPlanTransition`).
    ///
    /// Only a [tentative](SchedulePlanTransitionRequest::tentative)
    /// transition can be cancelled, and only until Google Play has made the
    /// renewal order of the billing period the item was to move in. For a
    /// purchase of a license tester that is up to a minute before the item
    /// moves.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    /// use google_play_billing::purchases::CancelPlanTransitionRequest;
    ///
    /// /// Leaves a user on the student plan who showed that they still study.
    /// async fn keep_student_plan(client: &Client, purchase_token: &str) -> Result<(), Error> {
    ///     client
    ///         .app("com.example.app")
    ///         .subscriptions()
    ///         .cancel_plan_transition(
    ///             purchase_token,
    ///             &CancelPlanTransitionRequest::new("student_plan"),
    ///         )
    ///         .await
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] before anything is sent, for a package name
    /// or purchase token that is empty, `.` or `..`, or holds an ASCII control
    /// character. [`Error::InvalidArgument`] also, after the access token is
    /// fetched and before the request goes to Google Play, for a request URL
    /// that cannot be sent, as one too long for HTTP. Otherwise an
    /// [`Error::Auth`], [`Error::Transport`] or [`Error::Api`], as for any
    /// request: see [Failures](crate::client#failures).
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
            .post(
                &methods::SUBSCRIPTIONS_V2_CANCEL_PLAN_TRANSITION,
                url,
                Some(body),
                Secret::PurchaseToken(purchase_token),
            )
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
    /// of the purchase list what is targeted. The purchase has another `etag`
    /// afterwards, so fetch it before you [defer](Self::defer) it.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    ///
    /// /// Lets a user who is about to leave have the offer `stay-for-less`.
    /// async fn ask_to_stay(client: &Client, purchase_token: &str) -> Result<(), Error> {
    ///     client
    ///         .app("com.example.app")
    ///         .subscriptions()
    ///         .activate_offer_targeting(purchase_token, "stay-for-less")
    ///         .await
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] before anything is sent, for a package name
    /// or purchase token that is empty, `.` or `..`, or holds an ASCII control
    /// character, and for an empty offer ID. [`Error::InvalidArgument`] also,
    /// after the access token is fetched and before the request goes to Google
    /// Play, for a request URL that cannot be sent, as one too long for HTTP.
    /// Otherwise an [`Error::Auth`], [`Error::Transport`] or [`Error::Api`], as
    /// for any request: see [Failures](crate::client#failures).
    pub async fn activate_offer_targeting(
        self,
        purchase_token: &str,
        offer_id: &str,
    ) -> Result<(), Error> {
        self.target_offer(
            &methods::SUBSCRIPTIONS_V2_ACTIVATE_OFFER_TARGETING,
            purchase_token,
            offer_id,
            "activateOfferTargeting",
        )
        .await
    }

    /// Takes an offer back from the user of one subscription purchase
    /// (`purchases.subscriptionsv2.deactivateOfferTargeting`).
    ///
    /// That succeeds for an offer that was not available too. The purchase has
    /// another `etag` afterwards in either case, so fetch it before you
    /// [defer](Self::defer) it.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    ///
    /// /// Ends the time in which a user could have the offer `stay-for-less`.
    /// async fn end_offer(client: &Client, purchase_token: &str) -> Result<(), Error> {
    ///     client
    ///         .app("com.example.app")
    ///         .subscriptions()
    ///         .deactivate_offer_targeting(purchase_token, "stay-for-less")
    ///         .await
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] before anything is sent, for a package name
    /// or purchase token that is empty, `.` or `..`, or holds an ASCII control
    /// character, and for an empty offer ID. [`Error::InvalidArgument`] also,
    /// after the access token is fetched and before the request goes to Google
    /// Play, for a request URL that cannot be sent, as one too long for HTTP.
    /// Otherwise an [`Error::Auth`], [`Error::Transport`] or [`Error::Api`], as
    /// for any request: see [Failures](crate::client#failures).
    pub async fn deactivate_offer_targeting(
        self,
        purchase_token: &str,
        offer_id: &str,
    ) -> Result<(), Error> {
        self.target_offer(
            &methods::SUBSCRIPTIONS_V2_DEACTIVATE_OFFER_TARGETING,
            purchase_token,
            offer_id,
            "deactivateOfferTargeting",
        )
        .await
    }

    /// The URL and the body of `purchases.subscriptionsv2.<action>` on a
    /// subscription purchase.
    fn action(
        self,
        purchase_token: &str,
        action: &str,
        body: &impl Serialize,
    ) -> Result<(Url, String), Error> {
        Argument::PurchaseToken.check(purchase_token)?;
        let body = json_body(body)?;
        let action = format!("{purchase_token}:{action}");
        let url = self
            .app
            .url(&["purchases", "subscriptionsv2", "tokens", &action])?;
        Ok((url, body))
    }

    async fn target_offer(
        self,
        operation: &'static Operation,
        purchase_token: &str,
        offer_id: &str,
        action: &str,
    ) -> Result<(), Error> {
        Argument::PurchaseToken.check(purchase_token)?;
        if offer_id.is_empty() {
            return Err(Error::InvalidArgument("the offer ID is empty"));
        }
        let body = json_body(&OfferTargetingRequest { offer_id })?;
        let action = format!("{purchase_token}:{action}");
        let url = self
            .app
            .url(&["purchases", "subscriptionsv2", "tokens", &action])?;
        self.app
            .post(
                operation,
                url,
                Some(body),
                Secret::PurchaseToken(purchase_token),
            )
            .await
    }
}

/// The one-time product purchases of an app. Made by [`App::products`].
#[derive(Debug, Clone, Copy)]
pub struct Products<'a> {
    app: App<'a>,
}

impl<'a> Products<'a> {
    /// Fetches the state of a one-time product purchase
    /// (`purchases.productsv2.getproductpurchasev2`).
    ///
    /// A token that is not one of a one-time product of the app fails with an
    /// error that [`ApiError::is_invalid_purchase_token`] tells.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    ///
    /// /// Whether the user bought the product `product_id` with a purchase. Not
    /// /// while its payment is pending, and not once it was cancelled. A test
    /// /// purchase counts too.
    /// async fn bought(
    ///     client: &Client,
    ///     product_id: &str,
    ///     purchase_token: &str,
    /// ) -> Result<bool, Error> {
    ///     let products = client.app("com.example.app").products();
    ///     let purchase = products.get(purchase_token).await?;
    ///     let mut items = purchase.product_line_item.iter();
    ///     Ok(purchase.is_purchased()
    ///         && items.any(|item| item.product_id.as_deref() == Some(product_id)))
    /// }
    /// ```
    pub fn get(self, purchase_token: &str) -> Call<'a, ProductPurchaseV2> {
        let url = Argument::PurchaseToken
            .check(purchase_token)
            .and_then(|()| {
                self.app
                    .url(&["purchases", "productsv2", "tokens", purchase_token])
            });
        self.app.get(
            &methods::PRODUCTS_V2_GET,
            url,
            Some(purchase_token),
            self.app
                .client
                .purchase_decoder(error::decode_skipping_details),
        )
    }

    /// Acknowledges a purchase of a product that is not consumed
    /// (`purchases.products.acknowledge`).
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    /// use google_play_billing::purchases::ProductPurchaseV2;
    ///
    /// /// Acknowledges a purchase of what a user buys once, when it is stored
    /// /// that they have it.
    /// async fn acknowledge(
    ///     client: &Client,
    ///     purchase: &ProductPurchaseV2,
    ///     purchase_token: &str,
    /// ) -> Result<(), Error> {
    ///     // The purchase says which product it is of.
    ///     let mut items = purchase.product_line_item.iter();
    ///     let product_id = items.find_map(|item| item.product_id.as_deref());
    ///     if let (true, Some(product_id)) = (purchase.needs_acknowledgement(), product_id) {
    ///         client
    ///             .app("com.example.app")
    ///             .products()
    ///             .acknowledge(product_id, purchase_token)
    ///             .await?;
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] before anything is sent, for a package name,
    /// product ID or purchase token that is empty, `.` or `..`, or holds an
    /// ASCII control character. [`Error::InvalidArgument`] also, after the
    /// access token is fetched and before the request goes to Google Play, for
    /// a request URL that cannot be sent, as one too long for HTTP. Otherwise
    /// an [`Error::Auth`], [`Error::Transport`] or [`Error::Api`], as for any
    /// request: see [Failures](crate::client#failures).
    pub async fn acknowledge(self, product_id: &str, purchase_token: &str) -> Result<(), Error> {
        Argument::ProductId.check(product_id)?;
        Argument::PurchaseToken.check(purchase_token)?;
        let action = format!("{purchase_token}:acknowledge");
        let url = self
            .app
            .url(&["purchases", "products", product_id, "tokens", &action])?;
        self.app
            .post(
                &methods::PRODUCTS_ACKNOWLEDGE,
                url,
                Some(EMPTY_OBJECT.to_owned()),
                Secret::PurchaseToken(purchase_token),
            )
            .await
    }

    /// Consumes a purchase of a consumable product, so that the user can buy
    /// it again (`purchases.products.consume`). This also acknowledges the
    /// purchase.
    ///
    /// One request is for the whole purchase: the ID of one of its products
    /// consumed the others too, and a second request was refused.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    /// use google_play_billing::purchases::ProductPurchaseV2;
    ///
    /// /// Tells Google Play that the user has what they bought, when that is
    /// /// stored with the purchase token.
    /// async fn settle(
    ///     client: &Client,
    ///     purchase: &ProductPurchaseV2,
    ///     purchase_token: &str,
    /// ) -> Result<(), Error> {
    ///     let products = client.app("com.example.app").products();
    ///     let mut items = purchase.product_line_item.iter();
    ///     let Some(product_id) = items.find_map(|item| item.product_id.as_deref()) else {
    ///         return Ok(());
    ///     };
    ///     if purchase.needs_consumption(|product_id| product_id == "coins") {
    ///         // Can be bought again once it is consumed, also if the app has
    ///         // acknowledged it.
    ///         products.consume(product_id, purchase_token).await?;
    ///     } else if purchase.needs_acknowledgement() {
    ///         // Is bought once.
    ///         products.acknowledge(product_id, purchase_token).await?;
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] before anything is sent, for a package name,
    /// product ID or purchase token that is empty, `.` or `..`, or holds an
    /// ASCII control character. [`Error::InvalidArgument`] also, after the
    /// access token is fetched and before the request goes to Google Play, for
    /// a request URL that cannot be sent, as one too long for HTTP. Otherwise
    /// an [`Error::Auth`], [`Error::Transport`] or [`Error::Api`], as for any
    /// request: see [Failures](crate::client#failures).
    pub async fn consume(self, product_id: &str, purchase_token: &str) -> Result<(), Error> {
        Argument::ProductId.check(product_id)?;
        Argument::PurchaseToken.check(purchase_token)?;
        let action = format!("{purchase_token}:consume");
        let url = self
            .app
            .url(&["purchases", "products", product_id, "tokens", &action])?;
        // The method takes no request body.
        self.app
            .post(
                &methods::PRODUCTS_CONSUME,
                url,
                None,
                Secret::PurchaseToken(purchase_token),
            )
            .await
    }
}

/// The purchases of an app that were voided. Made by
/// [`App::voided_purchases`].
#[derive(Debug, Clone, Copy)]
pub struct VoidedPurchases<'a> {
    app: App<'a>,
}

impl<'a> VoidedPurchases<'a> {
    /// Lists the purchases of the app that were voided
    /// (`purchases.voidedpurchases.list`): cancelled, charged back, or
    /// refunded and taken back from the user. A refund that left the user
    /// what was bought is not on the list, and neither was a subscription
    /// that was [revoked](Subscriptions::revoke) with a refund of the time it
    /// had left. An order of which one subscription item was revoked is, though
    /// the other items go on. So fetch the purchase, as for
    /// [`pages`](Self::pages).
    ///
    /// Google Play lists a voided purchase for 30 days, and a later call
    /// returns it again, so handle each entry once.
    ///
    /// One call answers one page, of up to 1000 purchases. Go through all of
    /// the list with [`pages`](Self::pages).
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error, VoidedPurchasesQuery};
    /// use google_play_billing::purchases::VoidedPurchasesListResponse;
    ///
    /// /// One page for a web page of your own that shows the list. Its link to
    /// /// the next one carries the `next_page_token`.
    /// async fn page(
    ///     client: &Client,
    ///     page_token: Option<&str>,
    /// ) -> Result<VoidedPurchasesListResponse, Error> {
    ///     let mut query = VoidedPurchasesQuery::new();
    ///     if let Some(token) = page_token {
    ///         query = query.page_token(token);
    ///     }
    ///     let app = client.app("com.example.app");
    ///     app.voided_purchases().list(&query).await
    /// }
    /// ```
    ///
    /// At the time of writing Google allows 6000 calls of this method a day,
    /// and 30 in any 30 seconds.
    pub fn list(self, query: &VoidedPurchasesQuery) -> Call<'a, VoidedPurchasesListResponse> {
        let url = self
            .app
            .url(&["purchases", "voidedpurchases"])
            .map(|mut url| {
                let parameters = query.parameters();
                add_query(
                    &mut url,
                    parameters
                        .iter()
                        .map(|(name, value)| (*name, value.as_str())),
                );
                url
            });
        self.app
            .get(&methods::VOIDED_PURCHASES_LIST, url, None, error::decode)
    }

    /// The pages of the [`list`](Self::list), from the one `query` asks for to
    /// the last.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error, VoidedPurchasesQuery};
    ///
    /// # async fn example(client: &Client) -> Result<(), Error> {
    /// let query = VoidedPurchasesQuery::new()
    ///     .with_subscriptions()
    ///     .with_quantity_based_partial_refunds();
    /// let app = client.app("com.example.app");
    /// let mut pages = app.voided_purchases().pages(&query);
    /// while let Some(page) = pages.next_page().await? {
    ///     for voided in &page.voided_purchases {
    ///         // Fetch the purchase by `voided.purchase_token`, and take back what
    ///         // the user has from it beyond what it still gives. Do not go by
    ///         // `voided.voided_quantity`: a notification of the same refund, or an
    ///         // earlier run, can have led to that already.
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [Giving a one-time product](crate::purchases#giving-a-one-time-product)
    /// shows how to tell what a purchase still gives, also after a refund that
    /// lets the user keep the product.
    pub fn pages(self, query: &VoidedPurchasesQuery) -> VoidedPurchasesPages<'a> {
        VoidedPurchasesPages {
            voided_purchases: self,
            next: Some(query.clone()),
        }
    }
}

/// The pages of the list of voided purchases, one after the other. Made by
/// [`VoidedPurchases::pages`].
#[derive(Debug, Clone)]
pub struct VoidedPurchasesPages<'a> {
    voided_purchases: VoidedPurchases<'a>,
    /// Asks for the next page. `None` once the last one was handed over.
    next: Option<VoidedPurchasesQuery>,
}

impl VoidedPurchasesPages<'_> {
    /// Fetches the next page. `None` once there is none left.
    ///
    /// # Errors
    ///
    /// Those of [`VoidedPurchases::list`]. The page that could not be fetched
    /// is still the next one, so call this again to go on.
    pub async fn next_page(&mut self) -> Result<Option<VoidedPurchasesListResponse>, Error> {
        let Some(query) = &self.next else {
            return Ok(None);
        };
        let page = self.voided_purchases.list(query).await?;
        self.next = page
            .next_page_token()
            .map(|token| query.clone().page_token(token));
        Ok(Some(page))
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
    /// A chargeback of a test card was recorded five minutes after its
    /// `voided_time`, for one. So a list that starts at the time of the one
    /// before leaves nothing out.
    ///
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
    /// paging of Google's reference. Google Play gave the list from its start
    /// all the same when this was tried in December 2026: the pages are reached
    /// with [`page_token`](Self::page_token).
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

impl<'a> Orders<'a> {
    /// Fetches an order (`orders.get`).
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    /// use google_play_billing::orders::OrderState;
    ///
    /// /// Whether the buyer got the money for an order back, or a part of it.
    /// async fn was_refunded(client: &Client, order_id: &str) -> Result<bool, Error> {
    ///     let order = client.app("com.example.app").orders().get(order_id).await?;
    ///     Ok(matches!(
    ///         order.state,
    ///         OrderState::Refunded | OrderState::PartiallyRefunded
    ///     ))
    /// }
    /// ```
    pub fn get(self, order_id: &str) -> Call<'a, Order> {
        let url = Argument::OrderId
            .check(order_id)
            .and_then(|()| self.app.url(&["orders", order_id]));
        self.app.get(&methods::ORDERS_GET, url, None, error::decode)
    }

    /// Fetches several orders in one request (`orders.batchGet`).
    ///
    /// Google Play takes from 1 to 1000 order IDs, all of them different. For
    /// others the call fails with [`Error::InvalidArgument`] before anything
    /// is sent. Google Play fails the whole request if one of the orders is
    /// not found or belongs to another app.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    /// use google_play_billing::orders::OrderState;
    ///
    /// /// Prints which of the orders were refunded.
    /// async fn refunded(client: &Client, order_ids: &[String]) -> Result<(), Error> {
    ///     let orders = client.app("com.example.app").orders();
    ///     for batch in order_ids.chunks(1000) {
    ///         for order in orders.batch_get(batch).await? {
    ///             if order.state == OrderState::Refunded {
    ///                 println!("{}", order.order_id.unwrap_or_default());
    ///             }
    ///         }
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// The example [`reconcile_orders`] looks for refunds this way, and gets
    /// past an order that is not found.
    ///
    /// [`reconcile_orders`]: https://github.com/jjjjjunhyung/google-play-billing/blob/main/examples/reconcile_orders.rs
    pub fn batch_get(self, order_ids: &[impl AsRef<str>]) -> Call<'a, Vec<Order>> {
        let url = self.batch_get_url(order_ids);
        self.app
            .get(&methods::ORDERS_BATCH_GET, url, None, |body, blotter| {
                error::decode::<BatchGetOrdersResponse>(body, blotter)
                    .map(|(response, skipped)| (response.orders, skipped))
            })
    }

    fn batch_get_url(self, order_ids: &[impl AsRef<str>]) -> Result<Url, Error> {
        if order_ids.is_empty() {
            return Err(Error::InvalidArgument("no order ID was given"));
        }
        if order_ids.len() > MOST_ORDER_IDS {
            return Err(Error::InvalidArgument(
                "more than 1000 order IDs were given",
            ));
        }
        let mut seen = HashSet::with_capacity(order_ids.len());
        for id in order_ids {
            if id.as_ref().is_empty() {
                return Err(Error::InvalidArgument("the order ID is empty"));
            }
            if !seen.insert(id.as_ref()) {
                return Err(Error::InvalidArgument("an order ID was given twice"));
            }
        }
        let mut url = self.app.url(&["orders:batchGet"])?;
        add_query(
            &mut url,
            order_ids.iter().map(|id| ("orderIds", id.as_ref())),
        );
        Ok(url)
    }

    /// Refunds an order (`orders.refund`).
    ///
    /// The user keeps what was bought. To take that back as well, use
    /// [`refund_and_revoke`](Self::refund_and_revoke). Google Play does not
    /// refund an order that is more than three years old.
    ///
    /// Record the refund yourself. When this was tried, Google Play sent no
    /// notification of it, and did not put it on the list of
    /// [voided purchases](VoidedPurchases::list). The order says it was
    /// refunded. The subscription it was for stayed active, but the purchase
    /// of a one-time product read as cancelled from then on.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    ///
    /// async fn refund_order(client: &Client, order_id: &str) -> Result<(), Error> {
    ///     client.app("com.example.app").orders().refund(order_id).await
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] before anything is sent, for a package name
    /// or order ID that is empty, `.` or `..`, or holds an ASCII control
    /// character. [`Error::InvalidArgument`] also, after the access token is
    /// fetched and before the request goes to Google Play, for a request URL
    /// that cannot be sent, as one too long for HTTP. Otherwise an
    /// [`Error::Auth`], [`Error::Transport`] or [`Error::Api`], as for any
    /// request: see [Failures](crate::client#failures).
    pub async fn refund(self, order_id: &str) -> Result<(), Error> {
        self.refund_with(order_id, false).await
    }

    /// Refunds an order and revokes what was bought (`orders.refund` with
    /// `revoke`).
    ///
    /// The user loses the subscription or the product at once, and a
    /// subscription takes no further payments. A product the app has
    /// already consumed is for the app to take back. A voided purchase
    /// notification follows. With the order of a top-up of a prepaid plan the
    /// user loses the time they had before as well, and only the top-up is
    /// refunded.
    ///
    /// Google Play refuses this for the order of a subscription with add-ons.
    /// [Revoke](Subscriptions::revoke) that by its purchase token.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    ///
    /// async fn undo_purchase(client: &Client, order_id: &str) -> Result<(), Error> {
    ///     let orders = client.app("com.example.app").orders();
    ///     orders.refund_and_revoke(order_id).await
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] before anything is sent, for a package name
    /// or order ID that is empty, `.` or `..`, or holds an ASCII control
    /// character. [`Error::InvalidArgument`] also, after the access token is
    /// fetched and before the request goes to Google Play, for a request URL
    /// that cannot be sent, as one too long for HTTP. Otherwise an
    /// [`Error::Auth`], [`Error::Transport`] or [`Error::Api`], as for any
    /// request: see [Failures](crate::client#failures).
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
    /// With the test card that charges back, the order says that it is refunded
    /// as soon as Google Play asks. The purchase was voided five minutes later,
    /// whatever the answer said.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    /// use google_play_billing::orders::{OrdersReviewRefundRequest, RefundPreference};
    /// use google_play_billing::rtdn::PendingRefundReviewNotification;
    ///
    /// async fn answer_a_refund_review(
    ///     client: &Client,
    ///     review: &PendingRefundReviewNotification,
    /// ) -> Result<(), Error> {
    ///     let Some(order_id) = review.order_id.as_deref() else {
    ///         return Ok(());
    ///     };
    ///     // Say what your records show: here, that the user used up the purchase.
    ///     let request = OrdersReviewRefundRequest::new(
    ///         review.pending_refund_token.as_str(),
    ///         RefundPreference::Decline,
    ///     )
    ///     .with_consumption_percentage_milliunits(100_000);
    ///     client
    ///         .app("com.example.app")
    ///         .orders()
    ///         .review_refund(order_id, &request)
    ///         .await
    /// }
    /// ```
    ///
    /// The refund token is kept out of the errors of this method like a
    /// purchase token, also where Google Play quotes the body of the
    /// request. An answer that is not in Google's error format, as a proxy
    /// may send, is reported by its status alone. If the request lists
    /// [`consumption_usage_events`](OrdersReviewRefundRequest::consumption_usage_events),
    /// which can hold IP addresses and places, the error has no message, and
    /// only names that this crate knows: see [`ApiError`].
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] before anything is sent, for a package name
    /// or order ID that is empty, `.` or `..`, or holds an ASCII control
    /// character. [`Error::InvalidArgument`] also, after the access token is
    /// fetched and before the request goes to Google Play, for a request URL
    /// that cannot be sent, as one too long for HTTP. Otherwise an
    /// [`Error::Auth`], [`Error::Transport`] or [`Error::Api`], as for any
    /// request: see [Failures](crate::client#failures).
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
        let mut reviewed = self
            .app
            .post(&methods::ORDERS_REVIEW_REFUND, url, Some(body), secret)
            .await;
        if let Err(Error::Api(error)) = &mut reviewed {
            if !request.consumption_usage_events.is_empty() {
                error.keep_known_names();
            }
        }
        reviewed
    }

    async fn refund_with(self, order_id: &str, revoke: bool) -> Result<(), Error> {
        Argument::OrderId.check(order_id)?;
        let action = format!("{order_id}:refund");
        let mut url = self.app.url(&["orders", &action])?;
        if revoke {
            add_query(&mut url, [("revoke", "true")]);
        }
        // The method takes no request body.
        self.app
            .post(&methods::ORDERS_REFUND, url, None, Secret::None)
            .await
    }
}

/// The external transactions of an app: what it sold through a billing
/// system other than Google Play's, and reports to Google Play. Made by
/// [`App::external_transactions`].
///
/// See the [`external_transactions`](crate::external_transactions) module
/// for what to report and when.
///
/// ```no_run
/// use google_play_billing::Timestamp;
/// use google_play_billing::client::{Client, Error};
/// use google_play_billing::external_transactions::{
///     ExternalSubscriptionType, ExternalTransaction, ExternalTransactionAddress, Price,
///     RecurringExternalTransaction, RefundExternalTransactionRequest,
/// };
///
/// async fn report(client: &Client, token: &str, paid: Timestamp) -> Result<(), Error> {
///     let transactions = client.app("com.example.app").external_transactions();
///     let payment = |recurring| {
///         ExternalTransaction::recurring(
///             recurring,
///             paid,
///             Price::new(12_634_000_000, "KRW"), // before tax
///             Price::new(1_263_000_000, "KRW"),  // tax
///             ExternalTransactionAddress::new("KR"),
///         )
///     };
///
///     // The first payment of a subscription, under an ID of your own.
///     let first = RecurringExternalTransaction::first(token, ExternalSubscriptionType::Recurring);
///     transactions.create("order-1001", &payment(first)).await?;
///
///     // A renewal names the first payment.
///     let renewal = RecurringExternalTransaction::later("order-1001", ExternalSubscriptionType::Recurring);
///     transactions.create("order-1002", &payment(renewal)).await?;
///
///     // A refund names the payment it refunds.
///     let refund = RefundExternalTransactionRequest::full(Timestamp::now());
///     transactions.refund("order-1002", &refund).await?;
///     Ok(())
/// }
/// ```
#[derive(Debug, Clone, Copy)]
pub struct ExternalTransactions<'a> {
    app: App<'a>,
}

impl<'a> ExternalTransactions<'a> {
    /// Reports a transaction under `external_transaction_id`
    /// (`externaltransactions.createexternaltransaction`).
    ///
    /// Report each transaction within 24 hours of its completion, under an
    /// ID of its own: 1 to 63 letters, digits, `_` and `-`. Keeping the ID
    /// unique within the app and free of personal information, which can get
    /// the requests blocked, is up to you. The members of the transaction
    /// Google Play sets are left out of the report.
    ///
    /// Google Play has the report once it answers with a success status, and
    /// the client reports it as done even if the rest of that answer does not
    /// arrive. A report that fails without an answer may have been recorded
    /// all the same: fetch the transaction by its ID to find out before you
    /// report it again. When Google Play turns a report away because it has
    /// a transaction under the ID, which [`ApiError::is_already_exists`]
    /// tells, an earlier attempt may have gone through: fetch that
    /// transaction and compare it with yours. [`get`](Self::get) also hands
    /// back what Google Play recorded, such as the state of the transaction
    /// and whether it was a test purchase.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Error, ExternalTransactions};
    /// use google_play_billing::external_transactions::ExternalTransaction;
    ///
    /// /// What became of a report.
    /// enum Report {
    ///     /// Google Play took it.
    ///     Taken,
    ///     /// Google Play holds a transaction under the ID, which an earlier attempt
    ///     /// may have reported. Compare it with yours.
    ///     Held(ExternalTransaction),
    /// }
    ///
    /// /// Reports a transaction. After an error it may not be known whether Google
    /// /// Play has the transaction, so call this again later with the same ID, once
    /// /// the cause is gone. `Error::InvalidArgument` comes before anything is sent:
    /// /// fix the input it names, such as the ID or the transaction.
    /// async fn report_once(
    ///     transactions: ExternalTransactions<'_>,
    ///     id: &str,
    ///     transaction: &ExternalTransaction,
    /// ) -> Result<Report, Error> {
    ///     let error = match transactions.create(id, transaction).await {
    ///         Ok(()) => return Ok(Report::Taken),
    ///         Err(error) => error,
    ///     };
    ///     let taken = error.as_api_error().is_some_and(|api| api.is_already_exists());
    ///     let unanswered = matches!(error, Error::Transport(_)) && !error.is_connect();
    ///     if !taken && !unanswered {
    ///         return Err(error);
    ///     }
    ///     match transactions.get(id).await {
    ///         Ok(held) => Ok(Report::Held(held)),
    ///         Err(lookup) if lookup.as_api_error().is_some_and(|api| api.is_not_found()) => {
    ///             Err(error)
    ///         }
    ///         Err(lookup) => Err(lookup),
    ///     }
    /// }
    /// ```
    ///
    /// Compare the time of the transaction, its amounts and, for a recurring
    /// one, the ID of the first transaction of the series: the first payment
    /// of a subscription and a renewal can share the rest. A member that the
    /// transaction Google Play holds leaves out tells nothing either way.
    /// Report a transaction under an ID of its own only once you know the ID
    /// holds another one.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] only when the request has not gone to Google
    /// Play. Before anything is sent, for:
    ///
    /// - an external transaction ID that is not 1 to 63 letters, digits, `_`
    ///   and `-`;
    /// - a transaction that is neither one-time nor recurring, or is both;
    /// - a transaction of the external offers program with a transaction
    ///   program code;
    /// - a package name that is empty, `.` or `..`, or holds an ASCII control
    ///   character.
    ///
    /// After the access token is fetched and before the request goes to Google
    /// Play, for a request URL that cannot be sent, as one too long for HTTP.
    ///
    /// Otherwise an [`Error::Auth`], [`Error::Transport`] or [`Error::Api`],
    /// as for any request: see [Failures](crate::client#failures).
    pub async fn create(
        self,
        external_transaction_id: &str,
        transaction: &ExternalTransaction,
    ) -> Result<(), Error> {
        check_new_external_transaction_id(external_transaction_id)?;
        match (
            &transaction.one_time_transaction,
            &transaction.recurring_transaction,
        ) {
            (Some(_), Some(_)) => {
                return Err(Error::InvalidArgument(
                    "an external transaction is one-time or recurring, not both",
                ));
            }
            // What ties a report to its purchase sits in one of the two: the
            // external transaction token, the ID of the first transaction of a
            // series, or the program of a subscription reported by hand before.
            (None, None) => {
                return Err(Error::InvalidArgument(
                    "an external transaction is one-time or recurring, and this one is neither",
                ));
            }
            _ => {}
        }
        if transaction.external_offer_details.is_some()
            && transaction.transaction_program_code.is_some()
        {
            return Err(Error::InvalidArgument(
                "a transaction of the external offers program takes no transaction program code",
            ));
        }
        let mut url = self.app.url(&["externalTransactions"])?;
        add_query(
            &mut url,
            [("externalTransactionId", external_transaction_id)],
        );
        let body = json_body(&transaction.as_report())?;
        // The body carries the token, which an error may quote.
        let token = transaction.external_transaction_token();
        let once = token.map(json_spelling).transpose()?;
        let twice = once.as_deref().map(json_spelling).transpose()?;
        let secret = match (token, &once, &twice) {
            (Some(token), Some(once), Some(twice)) => Secret::ExternalTransactionToken {
                token,
                in_json: [once, twice],
            },
            _ => Secret::None,
        };
        self.app
            .post(
                &methods::EXTERNAL_TRANSACTIONS_CREATE,
                url,
                Some(body),
                secret,
            )
            .await
    }

    /// Fetches a transaction by the ID it was reported with
    /// (`externaltransactions.getexternaltransaction`).
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    ///
    /// /// Prints what Google Play holds of a transaction that was reported.
    /// async fn show(client: &Client, id: &str) -> Result<(), Error> {
    ///     let transactions = client.app("com.example.app").external_transactions();
    ///     let transaction = transactions.get(id).await?;
    ///     println!("{}", transaction.transaction_state);
    ///     // What is left of the amount after refunds.
    ///     println!("{:?}", transaction.current_pre_tax_amount);
    ///     Ok(())
    /// }
    /// ```
    pub fn get(self, external_transaction_id: &str) -> Call<'a, ExternalTransaction> {
        let url = Argument::ExternalTransactionId
            .check(external_transaction_id)
            .and_then(|()| {
                self.app
                    .url(&["externalTransactions", external_transaction_id])
            });
        self.app.get(
            &methods::EXTERNAL_TRANSACTIONS_GET,
            url,
            None,
            error::decode,
        )
    }

    /// Reports a refund of the transaction reported as
    /// `external_transaction_id` (`externaltransactions.refundexternaltransaction`).
    ///
    /// A refund of a subscription names the payment it refunds, by the ID
    /// that payment was reported with. Google Play has the refund once it
    /// answers with a success status, and the client reports it as done even
    /// if the rest of that answer does not arrive. A refund that fails
    /// without an answer may have been recorded all the same: fetch the
    /// transaction to see what is left of it before you report the refund
    /// again.
    ///
    /// ```no_run
    /// use google_play_billing::Timestamp;
    /// use google_play_billing::client::{Client, Error};
    /// use google_play_billing::external_transactions::{Price, RefundExternalTransactionRequest};
    ///
    /// /// Reports that half of the ₩10,000 before tax went back to the buyer.
    /// async fn report_refund(client: &Client, refunded: Timestamp) -> Result<(), Error> {
    ///     let half = Price::new(5_000_000_000, "KRW");
    ///     let refund = RefundExternalTransactionRequest::partial(refunded, "refund-1", half);
    ///     client
    ///         .app("com.example.app")
    ///         .external_transactions()
    ///         .refund("order-1001", &refund)
    ///         .await
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] before anything is sent, for a package name
    /// or external transaction ID that is empty, `.` or `..`, or holds an ASCII
    /// control character. [`Error::InvalidArgument`] also, after the access
    /// token is fetched and before the request goes to Google Play, for a
    /// request URL that cannot be sent, as one too long for HTTP. Otherwise an
    /// [`Error::Auth`], [`Error::Transport`] or [`Error::Api`], as for any
    /// request: see [Failures](crate::client#failures).
    pub async fn refund(
        self,
        external_transaction_id: &str,
        request: &RefundExternalTransactionRequest,
    ) -> Result<(), Error> {
        Argument::ExternalTransactionId.check(external_transaction_id)?;
        let action = format!("{external_transaction_id}:refund");
        let url = self.app.url(&["externalTransactions", &action])?;
        let body = json_body(request)?;
        self.app
            .post(
                &methods::EXTERNAL_TRANSACTIONS_REFUND,
                url,
                Some(body),
                Secret::None,
            )
            .await
    }
}

/// Refuses an ID Google Play does not take for a new external transaction:
/// it takes 1 to 63 letters, digits, `_` and `-`.
fn check_new_external_transaction_id(id: &str) -> Result<(), Error> {
    let fits = (1..=63).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
    if fits {
        Ok(())
    } else {
        Err(Error::InvalidArgument(
            "an external transaction ID is 1 to 63 letters, digits, `_` and `-`",
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::deadline;

    #[test]
    fn takes_a_limit_of_more_than_thirty_years_for_none() {
        let thirty_years = Duration::from_secs(30 * 365 * 24 * 60 * 60);

        assert!(deadline(thirty_years).is_some());
        assert!(deadline(thirty_years + Duration::from_nanos(1)).is_none());
        assert!(deadline(Duration::MAX).is_none());
        assert!(deadline(Duration::ZERO).is_some());
    }
}
