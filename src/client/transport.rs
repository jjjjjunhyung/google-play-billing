//! How the client sends its requests.

use std::fmt;
use std::future::Future;
use std::pin::Pin;

use http::{Request, Response};

use crate::BoxError;

/// The future returned by [`Transport::send`]: the response, once its status
/// and headers have arrived.
pub type TransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Response<ResponseBody<'a>>, TransportError>> + Send + 'a>>;

/// Sends the HTTP requests of the [`Client`](super::Client) and reads their
/// responses.
///
/// With the `reqwest` feature the client has a transport of its own,
/// `ReqwestTransport`, and without it the client needs one. Implement the
/// trait to send the requests some other way: through the HTTP client a
/// service already has, through middleware that logs, measures or retries
/// requests, or to canned responses in tests. Give the transport to
/// [`ClientBuilder::transport`](super::ClientBuilder::transport).
///
/// The client does not ask for access tokens through the transport: a
/// [`TokenSource`](super::TokenSource) gets them its own way. Behind a proxy
/// that matters: see [Credentials](crate::client#credentials).
///
/// The client hands over a whole request: method, URL, headers and body. It
/// has set the `authorization` header with the access token and the
/// `user-agent` header, the `content-type` of a request with a body, and a
/// `content-length` of zero on a `POST` without one. A transport sends the
/// request as it is. Once the status and the headers of the response have
/// arrived, whatever the status, it hands them back with a [`ResponseBody`]
/// that reads the rest.
///
/// A fetch is a `GET`, unless it has a query that makes the URL longer than
/// 8000 bytes, as for a [batch](super::Orders::batch_get) of more than about
/// 230 orders. Then it is a `POST` with the query in its body, and the header
/// `x-http-method-override: GET` has Google take it for the fetch it is.
///
/// The client reads the head and the body apart, so that a body that breaks
/// off does not take the status with it. A method that changes something,
/// such as a refund, is done once Google Play answers with a success status,
/// whatever becomes of the body. A body that is there at once goes back as
/// [`ResponseBody::from`] a `Vec<u8>`.
///
/// # What a transport must not do
///
/// The URL of a request can hold a purchase token, the body of a refund
/// review holds a refund token, and the `authorization` header holds the
/// access token. The client passes the errors of a transport on as they
/// are. So a transport:
///
/// - does not follow redirects, which would pass the URL on to another
///   server, in the `Referer` header among others. A redirect goes back to
///   the client as a response with its `3xx` status.
/// - keeps the URL, the headers and the body of a request out of the errors
///   it returns, their sources included, and out of what it logs. The
///   `authorization` header is marked as sensitive, so its `Debug` output
///   does not show the token.
///
/// Every request carries an [`Operation`](super::Operation) among its
/// extensions, which names the method it calls without the URL. Name
/// requests by it in logs and in metrics.
///
/// # Time limits
///
/// The client gives up on a request that takes longer than its [time
/// limit](super::ClientBuilder::timeout), head and body together, and drops
/// the future it waits on. A transport needs no limit of its own. The limit
/// ends a wait only where the future gives control back: a transport that
/// blocks its thread is not cut short.
///
/// # Sending a request again
///
/// A transport can send a request again when it found no connection, which
/// [`TransportError::is_connect`] says: the request was not sent, so sending
/// it again repeats nothing. `request.clone()` keeps a copy to send. Leave
/// other failures to the caller, which sees the status and how long Google
/// asked to wait ([`ApiError::retry_after`](super::ApiError::retry_after)),
/// unless the [`Operation`](super::Operation) of the request changes nothing.
/// The time limit of the client covers every attempt together.
///
/// With [`ClientBuilder::fetch_retries`](super::ClientBuilder::fetch_retries)
/// the client hands a fetch that failed to the transport again by itself, and
/// each attempt has a time limit of its own.
///
/// # Examples
///
/// A transport that answers every request with the same body, for a test. The
/// `test-util` feature has one that can do more, `test_util::FakeGooglePlay`.
///
/// ```
/// use google_play_billing::client::http::{Request, Response};
/// use google_play_billing::client::{Transport, TransportFuture};
///
/// struct Canned(&'static str);
///
/// impl Transport for Canned {
///     fn send(&self, _request: Request<Vec<u8>>) -> TransportFuture<'_> {
///         let response = Response::new(self.0.as_bytes().to_vec().into());
///         Box::pin(std::future::ready(Ok(response)))
///     }
/// }
/// ```
///
/// A transport that logs each request by its operation, with the status and
/// how long Google took to answer, and leaves the sending to the transport of
/// the `reqwest` feature:
///
#[cfg_attr(feature = "reqwest", doc = "```no_run")]
#[cfg_attr(not(feature = "reqwest"), doc = "```ignore")]
/// use std::time::Instant;
///
/// use google_play_billing::client::http::Request;
/// use google_play_billing::client::{
///     Client, Error, Operation, ReqwestTransport, StaticToken, Transport, TransportFuture,
/// };
///
/// struct Timed(ReqwestTransport);
///
/// impl Transport for Timed {
///     fn send(&self, request: Request<Vec<u8>>) -> TransportFuture<'_> {
///         // Not the URL, which can hold the purchase token.
///         let name = request
///             .extensions()
///             .get::<Operation>()
///             .map_or("unknown", Operation::id);
///         Box::pin(async move {
///             let started = Instant::now();
///             let answer = self.0.send(request).await;
///             let status = answer.as_ref().ok().map(|response| response.status());
///             println!("{name} {status:?} in {:?}", started.elapsed());
///             answer
///         })
///     }
/// }
///
/// # fn client(access_token: &str) -> Result<Client, Error> {
/// let client = Client::with_transport(Timed(ReqwestTransport::new()?))
///     .token_source(StaticToken::new(access_token))
///     .build()?;
/// # Ok(client)
/// # }
/// ```
pub trait Transport: Send + Sync {
    /// Sends `request`, and hands back the response once its status and
    /// headers have arrived.
    fn send(&self, request: Request<Vec<u8>>) -> TransportFuture<'_>;
}

/// The body of a response a [`Transport`] hands back: there already, or
/// still on its way.
pub struct ResponseBody<'a>(State<'a>);

/// The future that reads a body to its end.
type Reading<'a> = Pin<Box<dyn Future<Output = Result<Vec<u8>, TransportError>> + Send + 'a>>;

enum State<'a> {
    There(Vec<u8>),
    OnItsWay(Reading<'a>),
}

impl<'a> ResponseBody<'a> {
    /// A body that `read` reads to its end.
    pub fn reading(
        read: impl Future<Output = Result<Vec<u8>, TransportError>> + Send + 'a,
    ) -> Self {
        Self(State::OnItsWay(Box::pin(read)))
    }

    /// Reads the body to its end.
    ///
    /// # Errors
    ///
    /// The [`TransportError`] of a body that breaks off.
    pub async fn read(self) -> Result<Vec<u8>, TransportError> {
        match self.0 {
            State::There(bytes) => Ok(bytes),
            State::OnItsWay(reading) => reading.await,
        }
    }
}

impl From<Vec<u8>> for ResponseBody<'_> {
    /// A body that is there already.
    fn from(bytes: Vec<u8>) -> Self {
        Self(State::There(bytes))
    }
}

impl Default for ResponseBody<'_> {
    /// An empty body.
    fn default() -> Self {
        Self::from(Vec::new())
    }
}

impl fmt::Debug for ResponseBody<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A body describes a purchase and its buyer, so it is left out.
        match &self.0 {
            State::There(bytes) => write!(formatter, "ResponseBody({} bytes)", bytes.len()),
            State::OnItsWay(_) => formatter.write_str("ResponseBody(on its way)"),
        }
    }
}

/// Why a [`Transport`] could not send a request or read its response.
///
/// What went wrong is told by the constructor that made the error. The
/// client reads it back to decide what the failure means: a request that
/// found no connection was not sent, and one that took too long after its
/// connection was made may have been carried out.
///
/// The client passes the error on as it is, its source included, so keep
/// the tokens of the request out of it: see [`Transport`].
#[derive(Debug)]
pub struct TransportError {
    connect: bool,
    timeout: bool,
    source: BoxError,
}

impl TransportError {
    /// A failure the other constructors do not describe. The request may or
    /// may not have reached the server.
    pub fn new(source: impl Into<BoxError>) -> Self {
        Self {
            connect: false,
            timeout: false,
            source: source.into(),
        }
    }

    /// No connection to the server could be made, so the request was not
    /// sent.
    pub fn connect(source: impl Into<BoxError>) -> Self {
        Self {
            connect: true,
            ..Self::new(source)
        }
    }

    /// No connection to the server could be made in the time the transport
    /// allows, so the request was not sent.
    pub fn connect_timeout(source: impl Into<BoxError>) -> Self {
        Self {
            connect: true,
            timeout: true,
            ..Self::new(source)
        }
    }

    /// The request or its response took longer than the transport allows,
    /// after a connection was made.
    pub fn timeout(source: impl Into<BoxError>) -> Self {
        Self {
            timeout: true,
            ..Self::new(source)
        }
    }

    /// Whether no connection to the server could be made, in time or at
    /// all. The request was then not sent, so sending it again cannot repeat
    /// it.
    pub fn is_connect(&self) -> bool {
        self.connect
    }

    /// Whether something took too long: the connection, or the request and
    /// its response. Unless [`is_connect`](Self::is_connect) says the
    /// connection was not made, the request may have been carried out all
    /// the same.
    pub fn is_timeout(&self) -> bool {
        self.timeout
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match (self.connect, self.timeout) {
            (true, true) => "no connection to the server could be made in time",
            (true, false) => "no connection to the server could be made",
            (false, true) => "the request took too long",
            (false, false) => "the request or its response failed",
        })
    }
}

impl std::error::Error for TransportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.source)
    }
}

#[cfg(feature = "reqwest")]
pub use reqwest_transport::ReqwestTransport;

#[cfg(feature = "reqwest")]
mod reqwest_transport {
    use std::fmt;

    use http::{Request, Response};

    use super::{ResponseBody, Transport, TransportError, TransportFuture};
    use crate::client::{Error, USER_AGENT};

    /// The transport a client uses unless it is given another, built on
    /// `reqwest` with `rustls`.
    ///
    /// It follows no redirect and adds no `Referer` header itself, and it
    /// keeps the URL out of its errors. It sets no time limit of its own: the
    /// client's applies.
    ///
    /// Make one to wrap it in a transport of your own, which can log,
    /// measure or retry the requests and leave the sending to this one. See
    /// [`Transport`] for an example.
    pub struct ReqwestTransport(reqwest::Client);

    impl ReqwestTransport {
        /// Makes the transport, with a pool of connections of its own.
        ///
        /// It sends a request a second time only when the server did not take
        /// the first: the connection had closed before the request went out,
        /// or the server turned the request away over HTTP/2
        /// (`REFUSED_STREAM`, or a graceful `GOAWAY`).
        ///
        /// # Errors
        ///
        /// [`Error::Configuration`] if `reqwest` cannot set up its TLS.
        pub fn new() -> Result<Self, Error> {
            // The user agent goes with the CONNECT request to an HTTPS proxy
            // too, which does not carry the headers of the request.
            build(guarded(reqwest::Client::builder().user_agent(USER_AGENT)))
        }

        /// Makes the transport from a `reqwest` client builder set up the way
        /// you need: a proxy, the pool of connections, TLS. The `gcp-auth`
        /// feature does not ask for access tokens through that proxy: see
        /// [Credentials](crate::client#credentials).
        ///
        /// Whatever the builder says, the transport
        ///
        /// - follows no redirect, so that the purchase token in the path of a
        ///   request stays with Google;
        /// - logs no bytes of its connections, which carry the tokens of the
        ///   requests (`connection_verbose` stays off);
        /// - sends each request once. A retry policy of the builder could
        ///   refund an order twice, and could turn a request that was sent
        ///   and lost into one that reads as never sent
        ///   ([`TransportError::is_connect`]).
        ///
        /// The other settings of the builder stay as they are. Headers it adds
        /// to every request go out as they are, so put no token among them.
        /// Its user agent is the one `reqwest` sends with the `CONNECT`
        /// request to an HTTPS proxy, while the requests themselves carry the
        /// user agent of this crate.
        ///
        /// The builder is one of `reqwest` 0.13, which
        /// [`client::reqwest`](crate::client::reqwest) re-exports.
        ///
        /// ```no_run
        /// use std::time::Duration;
        ///
        /// use google_play_billing::client::{ReqwestTransport, reqwest};
        ///
        /// # fn transport() -> Result<ReqwestTransport, google_play_billing::client::Error> {
        /// let transport = ReqwestTransport::from_builder(
        ///     reqwest::Client::builder()
        ///         .pool_idle_timeout(Duration::from_secs(30))
        ///         .connect_timeout(Duration::from_secs(5)),
        /// )?;
        /// # Ok(transport)
        /// # }
        /// ```
        ///
        /// # Errors
        ///
        /// [`Error::Configuration`] if `reqwest` cannot build the client, for
        /// example when it cannot set up its TLS.
        pub fn from_builder(builder: reqwest::ClientBuilder) -> Result<Self, Error> {
            build(guarded(builder).retry(reqwest::retry::never()))
        }
    }

    /// Settings that keep the tokens of a request where they belong.
    fn guarded(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
        builder
            // A redirect would carry the request path, and with it the
            // purchase token, to another server in the Referer header.
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            // The bytes of a connection hold the purchase token, the access
            // token and the body of a refund review.
            .connection_verbose(false)
    }

    fn build(builder: reqwest::ClientBuilder) -> Result<ReqwestTransport, Error> {
        let client = builder
            .build()
            .map_err(|error| Error::Configuration(error.into()))?;
        Ok(ReqwestTransport(client))
    }

    impl fmt::Debug for ReqwestTransport {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter
                .debug_struct("ReqwestTransport")
                .finish_non_exhaustive()
        }
    }

    impl Transport for ReqwestTransport {
        fn send(&self, request: Request<Vec<u8>>) -> TransportFuture<'_> {
            Box::pin(async move {
                // The URL can hold a purchase token, so it is kept out of
                // the errors.
                let request = reqwest::Request::try_from(request)
                    .map_err(|error| TransportError::new(error.without_url()))?;
                let response = self.0.execute(request).await.map_err(failure)?;
                let status = response.status();
                let version = response.version();
                let headers = response.headers().clone();
                let body = ResponseBody::reading(async move {
                    let bytes = response.bytes().await.map_err(failure)?;
                    Ok(Vec::from(bytes))
                });
                let mut head = Response::new(body);
                *head.status_mut() = status;
                *head.version_mut() = version;
                *head.headers_mut() = headers;
                Ok(head)
            })
        }
    }

    /// Says what kind of failure a request met.
    fn failure(error: reqwest::Error) -> TransportError {
        let (connect, timed_out) = (error.is_connect(), error.is_timeout());
        let error = error.without_url();
        match (connect, timed_out) {
            (true, true) => TransportError::connect_timeout(error),
            (true, false) => TransportError::connect(error),
            (false, true) => TransportError::timeout(error),
            (false, false) => TransportError::new(error),
        }
    }
}
