//! A client for the purchases part of the Google Play Developer API.
//!
//! The client fetches the state of a purchase and acknowledges or consumes
//! it. It needs an OAuth 2.0 access token for an account that has access to
//! the app in the Play Console, usually a service account.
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
//! Redirects are not followed, so that the purchase token in the request
//! path is not passed on to another server. A redirect comes back as an
//! [`ApiError`] with its `3xx` status.
//!
//! A request to the API times out after 30 seconds unless
//! [`ClientBuilder::timeout`] says otherwise. Getting the access token is not
//! part of that limit.

mod auth;
mod error;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE};
use reqwest::{Method, Url};
use serde::de::DeserializeOwned;

pub use auth::{SCOPE, StaticToken, TokenFuture, TokenSource};
pub use error::{ApiError, Error, ErrorReason};

use error::Blotter;

use crate::purchases::{ProductPurchaseV2, SubscriptionPurchaseV2};

const DEFAULT_BASE_URL: &str = "https://androidpublisher.googleapis.com/";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const USER_AGENT: &str = concat!("google-play-billing-rs/", env!("CARGO_PKG_VERSION"));

/// The body of a request that takes a JSON object and sets none of its
/// members.
const EMPTY_OBJECT: &str = "{}";

/// A client for the purchases part of the Google Play Developer API.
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

    /// The purchases of one app, named by its package name, for example
    /// `com.example.app`.
    pub fn app<'a>(&'a self, package_name: &'a str) -> App<'a> {
        App {
            client: self,
            package_name,
        }
    }

    /// Sends one request, and reads the body of a success response with
    /// `read`. `body` is the JSON body of a method that takes one, and
    /// `purchase_token` is the token in the path of `url`.
    async fn send<T>(
        &self,
        method: Method,
        url: Url,
        body: Option<&'static str>,
        purchase_token: &str,
        read: impl FnOnce(&[u8], &mut Blotter<'_>) -> Result<T, Error>,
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
        // The URL holds the purchase token, so it is kept out of the error.
        let response = request
            .send()
            .await
            .map_err(|error| Error::Transport(error.without_url().into()))?;
        let status = response.status();
        let body = response.bytes().await;
        // A server can repeat in its answer what the request carried.
        let mut blotter = Blotter::new(purchase_token, &access_token);
        if status.is_success() {
            let body = body.map_err(|error| Error::Transport(error.without_url().into()))?;
            read(&body, &mut blotter)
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
            }
        } else {
            return Ok(());
        };
        Err(Error::InvalidArgument(complaint))
    }
}

/// The purchases of one app. Made by [`Client::app`].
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

    /// Builds the URL of a purchases endpoint of the app. Each segment is
    /// percent-encoded, and [`Argument::check`] has refused the values that
    /// encoding does not keep in their segment.
    fn url(self, segments: &[&str]) -> Result<Url, Error> {
        Argument::PackageName.check(self.package_name)?;
        let mut url = self.client.inner.base_url.clone();
        url.path_segments_mut()
            .map_err(|()| Error::Configuration("the base URL cannot hold a path".into()))?
            .pop_if_empty()
            .extend([
                "androidpublisher",
                "v3",
                "applications",
                self.package_name,
                "purchases",
            ])
            .extend(segments);
        Ok(url)
    }

    async fn get<T: DeserializeOwned>(
        self,
        segments: &[&str],
        purchase_token: &str,
    ) -> Result<T, Error> {
        let url = self.url(segments)?;
        self.client
            .send(Method::GET, url, None, purchase_token, error::decode)
            .await
    }

    async fn post(
        self,
        segments: &[&str],
        body: Option<&'static str>,
        purchase_token: &str,
    ) -> Result<(), Error> {
        let url = self.url(segments)?;
        self.client
            .send(Method::POST, url, body, purchase_token, |_, _| Ok(()))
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
        self.app
            .get(
                &["subscriptionsv2", "tokens", purchase_token],
                purchase_token,
            )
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
        self.app
            .post(
                &["subscriptions", subscription_id, "tokens", &action],
                Some(EMPTY_OBJECT),
                purchase_token,
            )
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
        self.app
            .get(&["productsv2", "tokens", purchase_token], purchase_token)
            .await
    }

    /// Acknowledges a purchase of a product that is not consumed
    /// (`purchases.products.acknowledge`).
    pub async fn acknowledge(self, product_id: &str, purchase_token: &str) -> Result<(), Error> {
        Argument::ProductId.check(product_id)?;
        Argument::PurchaseToken.check(purchase_token)?;
        let action = format!("{purchase_token}:acknowledge");
        self.app
            .post(
                &["products", product_id, "tokens", &action],
                Some(EMPTY_OBJECT),
                purchase_token,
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
        // The method takes no request body.
        self.app
            .post(
                &["products", product_id, "tokens", &action],
                None,
                purchase_token,
            )
            .await
    }
}
