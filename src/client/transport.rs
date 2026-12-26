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
/// whatever becomes of the body. Only [`defer`](super::Subscriptions::defer) and
/// [`schedule_plan_transition`](super::Subscriptions::schedule_plan_transition)
/// fail without it, as it is what they return. A body that is there at once goes
/// back as [`ResponseBody::from`] a `Vec<u8>`.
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
/// - hands back no answer that repeats a secret which the transport itself
///   added to the request, such as the password of a proxy. The client quotes
///   an answer in its errors, and leaves out only what it sent itself.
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

/// Among the extensions of a response: the request itself told a proxy who asks,
/// with a password. The answer can repeat that, in words of the proxy too.
#[cfg_attr(not(feature = "reqwest"), allow(dead_code))]
#[derive(Clone)]
pub(crate) struct ToldProxyWhoAsks;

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
pub use reqwest_transport::{ReqwestTransport, ReqwestTransportBuilder};

#[cfg(feature = "reqwest")]
mod reqwest_transport {
    use std::fmt;
    use std::time::Duration;

    use http::uri::Scheme;
    use http::{Request, Response, Uri};
    use hyper_util::client::proxy::matcher::Matcher;
    use url::Url;

    use super::{ResponseBody, ToldProxyWhoAsks, Transport, TransportError, TransportFuture};
    use crate::BoxError;
    use crate::client::{Error, LONGEST_LIMIT, USER_AGENT};

    /// The transport a client uses unless it is given another, built on
    /// `reqwest` with `rustls`.
    ///
    /// It follows no redirect and adds no `Referer` header itself, and it
    /// keeps the URL out of its errors, and the text a server sends when it
    /// closes an HTTP/2 connection. It sets no time limit of its own unless it
    /// is told to: the client's applies.
    ///
    /// Make one to give it a proxy or certificates of your own, with
    /// [`builder`](Self::builder), or to wrap it in a transport of your own,
    /// which can log, measure or retry the requests and leave the sending to
    /// this one. See [`Transport`] for an example.
    pub struct ReqwestTransport {
        client: reqwest::Client,
        /// The proxies that `client` goes through.
        proxies: Matcher,
    }

    impl ReqwestTransport {
        /// Makes the transport, with a pool of connections of its own.
        ///
        /// It sends a request a second time only when the server did not take
        /// the first: the connection had closed before the request went out,
        /// or the server turned the request away over HTTP/2
        /// (`REFUSED_STREAM`, or a graceful `GOAWAY`).
        ///
        /// A connection can die without a word, as when a firewall forgets it.
        /// So the transport pings the server on an HTTP/2 connection that has
        /// been silent for 10 seconds, and gives the connection up if the
        /// answer to that takes another 10. The requests that wait on it fail,
        /// not always with an error that
        /// [`is_timeout`](TransportError::is_timeout), and the next one makes a
        /// new connection. With a
        /// [`timeout`](crate::client::ClientBuilder::timeout) shorter than
        /// these 20 seconds, requests can run into it on the dead connection
        /// until then, each retry too. The [`builder`](Self::builder) can have
        /// it ping sooner.
        ///
        /// # Errors
        ///
        /// [`Error::Configuration`] if `reqwest` cannot set up its TLS.
        pub fn new() -> Result<Self, Error> {
            Self::builder().build()
        }

        /// Starts building a transport like the one [`new`](Self::new) makes,
        /// with settings of your own.
        ///
        /// ```no_run
        /// use std::time::Duration;
        ///
        /// use google_play_billing::client::{Client, Error, ReqwestTransport, StaticToken};
        ///
        /// # fn client(access_token: &str) -> Result<Client, Error> {
        /// let transport = ReqwestTransport::builder()
        ///     .proxy("http://proxy.example.com:3128")
        ///     .connect_timeout(Duration::from_secs(2))
        ///     .build()?;
        /// let client = Client::with_transport(transport)
        ///     .token_source(StaticToken::new(access_token))
        ///     .build()?;
        /// # Ok(client)
        /// # }
        /// ```
        pub fn builder() -> ReqwestTransportBuilder {
            const SILENCE: Duration = Duration::from_secs(10);
            ReqwestTransportBuilder {
                connect_timeout: None,
                keep_alive_interval: SILENCE,
                keep_alive_timeout: SILENCE,
                proxy: None,
                root_certificates: Vec::new(),
            }
        }
    }

    /// Builds a [`ReqwestTransport`].
    ///
    /// For what cannot be set here, such as a SOCKS proxy or a client
    /// certificate, write a [`Transport`] around an HTTP client of your own.
    pub struct ReqwestTransportBuilder {
        connect_timeout: Option<Duration>,
        keep_alive_interval: Duration,
        keep_alive_timeout: Duration,
        proxy: Option<String>,
        root_certificates: Vec<Vec<u8>>,
    }

    impl ReqwestTransportBuilder {
        /// Gives up on a connection that is not made in `timeout`, from the
        /// lookup of the host to the end of the TLS handshake. Without it only
        /// the [time limit](crate::client::ClientBuilder::timeout) of the
        /// client ends the wait. A limit of more than thirty years is no limit.
        ///
        /// A request that fails this way was not sent, and
        /// [`Error::is_connect`] says so. It does not if the time limit of the
        /// client ends the wait.
        pub fn connect_timeout(mut self, timeout: Duration) -> Self {
            self.connect_timeout = Some(timeout);
            self
        }

        /// Pings the server on an HTTP/2 connection that has been silent for
        /// `interval`, to find out whether it still works. It is 10 seconds
        /// unless you set it. With more than thirty years, such as
        /// [`Duration::MAX`], there are no pings.
        pub fn http2_keep_alive_interval(mut self, interval: Duration) -> Self {
            self.keep_alive_interval = interval;
            self
        }

        /// Gives up an HTTP/2 connection if the answer to a ping takes longer
        /// than `timeout`. It is 10 seconds unless you set it, and thirty years
        /// at most.
        pub fn http2_keep_alive_timeout(mut self, timeout: Duration) -> Self {
            self.keep_alive_timeout = timeout;
            self
        }

        /// Sends every request through the HTTP proxy at `url`, such as
        /// `http://user:password@proxy.example.com:3128`. As in any URL, the
        /// user name and the password are percent-encoded. No error repeats
        /// them, also if the proxy does.
        ///
        /// It takes the place of the proxy that the environment names, such as
        /// in `HTTPS_PROXY`, which the transport uses otherwise. `NO_PROXY`
        /// makes no exception to it. The `gcp-auth` feature does not ask for
        /// access tokens through it: see
        /// [Credentials](crate::client#credentials).
        pub fn proxy(mut self, url: impl Into<String>) -> Self {
            self.proxy = Some(url.into());
            self
        }

        /// Trusts the certificates in `pem` too, beside those of the system:
        /// that of a proxy that opens TLS connections, or a bundle of them for
        /// a container that has none. A line that starts with `#` is a comment.
        /// Call it again to add more.
        ///
        /// The `gcp-auth` feature does not ask for access tokens with them:
        /// see [Credentials](crate::client#credentials).
        pub fn root_certificates_pem(mut self, pem: impl Into<Vec<u8>>) -> Self {
            self.root_certificates.push(pem.into());
            self
        }

        /// Makes the transport, with a pool of connections of its own.
        ///
        /// # Errors
        ///
        /// [`Error::Configuration`] if
        ///
        /// - the URL of the proxy does not use `http` or `https`, names no
        ///   usable host, or has a path, a query or a fragment;
        /// - a text given as certificates holds none, or one that cannot be
        ///   read;
        /// - one of the times is zero;
        /// - `reqwest` cannot set up its TLS.
        pub fn build(self) -> Result<ReqwestTransport, Error> {
            let (settings, proxies) = self.settings()?;
            finish(settings, proxies)
        }

        /// The settings as `reqwest` takes them, and the proxies it goes through
        /// with them.
        fn settings(self) -> Result<(reqwest::ClientBuilder, Matcher), Error> {
            let times = [self.keep_alive_interval, self.keep_alive_timeout];
            if times
                .iter()
                .chain(&self.connect_timeout)
                .any(Duration::is_zero)
            {
                return Err(Error::Configuration(
                    "a time that was set for the transport is zero".into(),
                ));
            }
            let can_be_kept = |time: &Duration| *time <= LONGEST_LIMIT;
            let mut builder = reqwest::Client::builder()
                // Any crate can turn on the `native-tls` feature of `reqwest`,
                // which would take over otherwise.
                .tls_backend_rustls()
                // It goes with the CONNECT request to an HTTPS proxy too, which
                // does not carry the headers of the request.
                .user_agent(USER_AGENT)
                // A redirect would carry the request path, and with it the
                // purchase token, to another server in the Referer header.
                .redirect(reqwest::redirect::Policy::none())
                .referer(false)
                .http2_keep_alive_interval(Some(self.keep_alive_interval).filter(can_be_kept))
                .http2_keep_alive_timeout(self.keep_alive_timeout.min(LONGEST_LIMIT))
                // Without this, a new connection whose first request gets no
                // answer at all is not pinged either.
                .http2_keep_alive_while_idle(true);
            if let Some(timeout) = self.connect_timeout.filter(can_be_kept) {
                builder = builder.connect_timeout(timeout);
            }
            let proxies = if let Some(url) = &self.proxy {
                let url = proxy_url(url)?;
                let proxies = Matcher::builder().all(url.as_str()).build();
                let proxy = reqwest::Proxy::all(url)
                    .map_err(|error| Error::Configuration(error.without_url().into()))?;
                builder = builder.proxy(proxy);
                proxies
            } else {
                Matcher::from_system()
            };
            for pem in &self.root_certificates {
                builder = builder.tls_certs_merge(certificates(pem)?);
            }
            Ok((builder, proxies))
        }
    }

    impl fmt::Debug for ReqwestTransportBuilder {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter
                .debug_struct("ReqwestTransportBuilder")
                .field("connect_timeout", &self.connect_timeout)
                .field("http2_keep_alive_interval", &self.keep_alive_interval)
                .field("http2_keep_alive_timeout", &self.keep_alive_timeout)
                // Its URL can hold a password.
                .field("proxy", &self.proxy.is_some())
                .finish_non_exhaustive()
        }
    }

    /// The URL of a proxy. `reqwest` passes over one that it cannot use and
    /// connects without a proxy, so such a URL is refused here.
    fn proxy_url(url: &str) -> Result<Url, Error> {
        let refused = |why: &str| Error::Configuration(format!("the proxy URL {why}").into());
        // The error of the parser does not quote the URL.
        let url = Url::parse(url).map_err(|error| refused(&format!("is unusable: {error}")))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(refused("must use http or https"));
        }
        if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
            return Err(refused("must not have a path, a query or a fragment"));
        }
        if url.as_str().parse::<Uri>().is_err() {
            return Err(refused("names a host that cannot be used"));
        }
        Ok(url)
    }

    /// The certificates in `pem`, of which there has to be one at least.
    /// `reqwest` passes over one whose markers do not start a line, as when
    /// two files were joined without a line break, so each line with a marker
    /// is counted here. Only a comment may hold one that starts nothing.
    fn certificates(pem: &[u8]) -> Result<Vec<reqwest::Certificate>, Error> {
        const MARKER: &[u8] = b"CERTIFICATE-----";
        let certificates = reqwest::Certificate::from_pem_bundle(pem)
            .map_err(|error| Error::Configuration(error.into()))?;
        let markers = pem
            .split(|byte| matches!(byte, b'\n' | b'\r'))
            .filter(|line| !line.starts_with(b"#"))
            .filter(|line| line.windows(MARKER.len()).any(|text| text == MARKER));
        if markers.count() != 2 * certificates.len() {
            return Err(Error::Configuration(
                "a root certificate cannot be read: it has to stand between \
                 the lines -----BEGIN CERTIFICATE----- and \
                 -----END CERTIFICATE-----"
                    .into(),
            ));
        }
        if certificates.is_empty() {
            return Err(Error::Configuration(
                "the PEM text of the root certificates holds none".into(),
            ));
        }
        Ok(certificates)
    }

    fn finish(
        settings: reqwest::ClientBuilder,
        proxies: Matcher,
    ) -> Result<ReqwestTransport, Error> {
        let client = settings
            .build()
            .map_err(|error| Error::Configuration(error.into()))?;
        Ok(ReqwestTransport { client, proxies })
    }

    impl fmt::Debug for ReqwestTransport {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter
                .debug_struct("ReqwestTransport")
                .finish_non_exhaustive()
        }
    }

    impl ReqwestTransport {
        /// Whether a request to `uri` itself tells a proxy who asks. One to an
        /// `https` URL does not: the CONNECT request before it does, and no error
        /// shows the answer to that.
        fn tells_proxy_who_asks(&self, uri: &Uri) -> bool {
            let proxy = self.proxies.intercept(uri);
            uri.scheme() == Some(&Scheme::HTTP)
                && proxy.is_some_and(|proxy| proxy.basic_auth().is_some())
        }
    }

    impl Transport for ReqwestTransport {
        fn send(&self, request: Request<Vec<u8>>) -> TransportFuture<'_> {
            Box::pin(async move {
                let tells_proxy_who_asks = self.tells_proxy_who_asks(request.uri());
                // The URL can hold a purchase token, so it is kept out of
                // the errors.
                let request = reqwest::Request::try_from(request)
                    .map_err(|error| TransportError::new(error.without_url()))?;
                let response = self.client.execute(request).await.map_err(failure)?;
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
                if tells_proxy_who_asks {
                    head.extensions_mut().insert(ToldProxyWhoAsks);
                }
                Ok(head)
            })
        }
    }

    /// Says what kind of failure a request met.
    fn failure(error: reqwest::Error) -> TransportError {
        let (connect, timed_out) = (error.is_connect(), error.is_timeout());
        let source: BoxError = match reason_to_go_away(&error) {
            Some(reason) => Box::new(ClosedByServer(reason)),
            None => Box::new(error.without_url()),
        };
        match (connect, timed_out) {
            (true, true) => TransportError::connect_timeout(source),
            (true, false) => TransportError::connect(source),
            (false, true) => TransportError::timeout(source),
            (false, false) => TransportError::new(source),
        }
    }

    /// The server closed the HTTP/2 connection.
    ///
    /// This takes the place of the error of `h2`, which shows the text a server
    /// may send along. That can quote the path of any request on the
    /// connection, and with it a purchase token, and every request on the
    /// connection gets the same text.
    #[derive(Debug)]
    struct ClosedByServer(h2::Reason);

    impl fmt::Display for ClosedByServer {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(formatter, "the server closed the connection: {}", self.0)
        }
    }

    impl std::error::Error for ClosedByServer {}

    /// Why the server closed the HTTP/2 connection, if `error` came of that.
    fn reason_to_go_away(error: &reqwest::Error) -> Option<h2::Reason> {
        let mut next: Option<&(dyn std::error::Error + 'static)> = Some(error);
        while let Some(error) = next {
            if let Some(error) = error.downcast_ref::<h2::Error>() {
                return error
                    .reason()
                    .filter(|_| error.is_go_away() && error.is_remote());
            }
            next = error.source();
        }
        None
    }

    #[cfg(test)]
    mod tests {
        use std::net::SocketAddr;
        use std::sync::Arc;

        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio::net::{TcpListener, TcpStream};
        use tokio::sync::Notify;

        use super::*;

        /// What a server got on its connections.
        #[derive(Default)]
        struct Heard {
            request: Notify,
            ping: Notify,
        }

        /// Starts an HTTP/2 server that answers the first request of a
        /// connection, and then takes in what comes without a word. On its
        /// first `mute` connections it does not answer that one either.
        async fn server_that_falls_silent(mute: usize, heard: &Arc<Heard>) -> SocketAddr {
            let heard = Arc::clone(heard);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let mut connections = 0;
                while let Ok((stream, _)) = listener.accept().await {
                    connections += 1;
                    tokio::spawn(serve(stream, connections <= mute, Arc::clone(&heard)));
                }
            });
            address
        }

        async fn serve(
            mut stream: TcpStream,
            is_mute: bool,
            heard: Arc<Heard>,
        ) -> std::io::Result<()> {
            const HEADERS: u8 = 1;
            const PING: u8 = 6;
            const EMPTY_SETTINGS: [u8; 9] = [0, 0, 0, 4, 0, 0, 0, 0, 0];
            // The end of the headers and of the first stream. The one byte of
            // the headers says `:status: 200`.
            const ANSWER: [u8; 10] = [0, 0, 1, HEADERS, 5, 0, 0, 0, 1, 0x88];

            stream.write_all(&EMPTY_SETTINGS).await?;
            let mut preface = [0; 24];
            stream.read_exact(&mut preface).await?;
            let mut is_silent = is_mute;
            loop {
                let mut head = [0; 9];
                stream.read_exact(&mut head).await?;
                let length = u32::from_be_bytes([0, head[0], head[1], head[2]]);
                let mut payload = vec![0; length as usize];
                stream.read_exact(&mut payload).await?;
                if head[3] == PING {
                    heard.ping.notify_one();
                }
                if head[3] == HEADERS {
                    heard.request.notify_one();
                    if !is_silent {
                        is_silent = true;
                        stream.write_all(&ANSWER).await?;
                    }
                }
            }
        }

        /// Starts an HTTP/2 server that closes the connection once `requests`
        /// requests are on it, and says `text` along with that. If `answers`,
        /// it sends the head of an answer to each first.
        async fn server_that_goes_away(
            requests: usize,
            text: &'static str,
            answers: bool,
        ) -> SocketAddr {
            const HEADERS: u8 = 1;
            const GOAWAY: u8 = 7;
            const ENHANCE_YOUR_CALM: u8 = 11;

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let serve = async move {
                let (mut stream, _) = listener.accept().await?;
                stream.write_all(&[0, 0, 0, 4, 0, 0, 0, 0, 0]).await?;
                stream.read_exact(&mut [0; 24]).await?;
                let mut asked = 0;
                while asked < requests {
                    let mut head = [0; 9];
                    stream.read_exact(&mut head).await?;
                    let length = u32::from_be_bytes([0, head[0], head[1], head[2]]);
                    stream.read_exact(&mut vec![0; length as usize]).await?;
                    if head[3] == HEADERS {
                        asked += 1;
                        if answers {
                            let id = &head[5..];
                            let answer = [&[0, 0, 1, HEADERS, 4], id, &[0x88]].concat();
                            stream.write_all(&answer).await?;
                        }
                    }
                }
                let length = u8::try_from(8 + text.len()).unwrap();
                let mut frame = vec![0, 0, length, GOAWAY, 0, 0, 0, 0, 0];
                frame.extend([0, 0, 0, 0, 0, 0, 0, ENHANCE_YOUR_CALM]);
                frame.extend(text.as_bytes());
                stream.write_all(&frame).await?;
                stream.read_to_end(&mut Vec::new()).await
            };
            tokio::spawn(serve);
            address
        }

        /// Everything an error shows, down to its last source.
        fn all_text(error: &TransportError) -> String {
            let mut text = format!("{error} {error:?}");
            let mut next = std::error::Error::source(error);
            while let Some(error) = next {
                text += &format!(" {error} {error:?}");
                next = error.source();
            }
            text
        }

        #[tokio::test]
        async fn does_not_repeat_what_a_server_says_that_closes_the_connection() {
            for answers in [false, true] {
                let address = server_that_goes_away(2, "/tokens/PURCH4SE", answers).await;
                let transport = transport();
                let read = async || {
                    let request = Request::get(format!("http://{address}/"));
                    let answer = transport.send(request.body(Vec::new()).unwrap()).await?;
                    answer.into_body().read().await
                };

                // Both get to hear what may be about one of them.
                let (one, other) = tokio::join!(read(), read());

                for error in [one.unwrap_err(), other.unwrap_err()] {
                    let text = all_text(&error);
                    assert!(!text.contains("PURCH4SE"), "{answers}: {text}");
                    assert!(text.contains("ENHANCE_YOUR_CALM"), "{answers}: {text}");
                }
            }
        }

        /// The status the server at `address` answers a request with.
        async fn status(
            transport: &ReqwestTransport,
            address: SocketAddr,
        ) -> Result<u16, TransportError> {
            let request = Request::get(format!("http://{address}/"));
            let answer = transport.send(request.body(Vec::new()).unwrap()).await?;
            Ok(answer.status().as_u16())
        }

        fn transport() -> ReqwestTransport {
            without_tls(ReqwestTransport::builder())
        }

        /// Has the transport speak HTTP/2 to a server without TLS.
        fn without_tls(builder: ReqwestTransportBuilder) -> ReqwestTransport {
            let (settings, proxies) = builder.settings().unwrap();
            finish(settings.http2_prior_knowledge().no_proxy(), proxies).unwrap()
        }

        /// The error of a request that gets no answer, if it fails within
        /// `seconds`. The clock runs ahead once the request is on its way.
        async fn failure_within(
            seconds: u64,
            transport: &ReqwestTransport,
            address: SocketAddr,
            heard: &Heard,
        ) -> Option<TransportError> {
            let waits = async {
                heard.request.notified().await;
                tokio::time::pause();
                tokio::time::sleep(Duration::from_secs(seconds)).await;
            };
            let failure = tokio::select! {
                answer = status(transport, address) => Some(answer.unwrap_err()),
                () = waits => None,
            };
            tokio::time::resume();
            failure
        }

        #[tokio::test]
        async fn gives_up_a_connection_that_does_not_answer() {
            let sooner = ReqwestTransport::builder()
                .http2_keep_alive_interval(Duration::from_secs(4))
                .http2_keep_alive_timeout(Duration::from_secs(2));

            for (builder, seconds) in [(ReqwestTransport::builder(), 21), (sooner, 7)] {
                let heard = Arc::default();
                let address = server_that_falls_silent(1, &heard).await;
                let transport = without_tls(builder);

                let error = failure_within(seconds, &transport, address, &heard)
                    .await
                    .expect("the connection was kept");

                assert!(!error.is_connect(), "{error:?}");
                // On a new connection.
                assert_eq!(status(&transport, address).await.unwrap(), 200);
            }
        }

        #[tokio::test]
        async fn keeps_a_silent_connection_if_told_to() {
            for builder in [
                ReqwestTransport::builder().http2_keep_alive_interval(Duration::MAX),
                ReqwestTransport::builder().http2_keep_alive_timeout(Duration::MAX),
            ] {
                let heard = Arc::default();
                let address = server_that_falls_silent(1, &heard).await;
                let transport = without_tls(builder.connect_timeout(Duration::MAX));

                let failure = failure_within(60, &transport, address, &heard).await;

                assert!(failure.is_none(), "{failure:?}");
            }
        }

        #[tokio::test]
        async fn pings_sooner_if_told_to() {
            let heard = Arc::default();
            let address = server_that_falls_silent(1, &heard).await;
            let builder = ReqwestTransport::builder();
            let transport =
                without_tls(builder.http2_keep_alive_interval(Duration::from_millis(20)));
            let limit = Duration::from_secs(5);

            tokio::select! {
                answer = status(&transport, address) => panic!("{answer:?}"),
                pinged = tokio::time::timeout(limit, heard.ping.notified()) => {
                    pinged.expect("the server was not pinged");
                }
            }
        }

        /// The status the server at `address` answers a request with over TLS.
        async fn status_over_tls(
            builder: ReqwestTransportBuilder,
            address: SocketAddr,
        ) -> Result<u16, TransportError> {
            let (settings, proxies) = builder.settings().unwrap();
            let transport = finish(settings.no_proxy(), proxies).unwrap();
            let request = Request::get(format!("https://{address}/"));
            let answer = transport.send(request.body(Vec::new()).unwrap()).await?;
            Ok(answer.status().as_u16())
        }

        #[tokio::test]
        async fn gives_up_on_a_connection_that_is_not_made_in_time() {
            // Takes connections and never says a word, so TLS does not get
            // started.
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let builder = ReqwestTransport::builder().connect_timeout(Duration::from_millis(50));

            let limit = Duration::from_secs(5);
            let answer = tokio::time::timeout(limit, status_over_tls(builder, address)).await;

            let error = answer.expect("it went on waiting").unwrap_err();
            assert!(error.is_connect(), "{error:?}");
            assert!(error.is_timeout(), "{error:?}");
        }

        #[test]
        fn only_a_request_over_http_tells_a_proxy_who_asks() {
            for (proxy, over_http) in [
                ("http://someone:hunter%242@127.0.0.1", true),
                ("http://127.0.0.1", false),
            ] {
                let transport = ReqwestTransport::builder().proxy(proxy).build().unwrap();
                let tells = |uri| transport.tells_proxy_who_asks(&Uri::from_static(uri));

                assert_eq!(tells("http://play.example/"), over_http, "{proxy}");
                assert!(!tells("https://play.example/"), "{proxy}");
            }
        }

        /// Signed the certificate of [`server_behind_tls`]. Both were made for
        /// this test, and the key of this one was thrown away.
        const ROOT_CERTIFICATE: &str = include_str!("../../tests/certificates/root.pem");

        /// Starts a server that answers each request with a 200, behind TLS.
        async fn server_behind_tls() -> SocketAddr {
            use tokio_rustls::rustls::ServerConfig;
            use tokio_rustls::rustls::pki_types::pem::PemObject as _;
            use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

            let certificate = include_bytes!("../../tests/certificates/server.pem");
            let key = include_bytes!("../../tests/certificates/server.key");
            let config = ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from_pem_slice(certificate).unwrap()],
                    PrivateKeyDer::from_pem_slice(key).unwrap(),
                )
                .unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    // A client that does not trust the certificate ends it here.
                    if let Ok(mut stream) = acceptor.accept(stream).await {
                        let _ = stream.read(&mut [0; 1024]).await;
                        let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
                        let _ = stream.write_all(answer).await;
                    }
                }
            });
            address
        }

        #[tokio::test]
        async fn trusts_the_root_certificates_it_was_given() {
            let address = server_behind_tls().await;
            let bundle = format!(
                "# Each ends with -----END CERTIFICATE-----\n{ROOT_CERTIFICATE}{ROOT_CERTIFICATE}"
            );
            let trusting = ReqwestTransport::builder().root_certificates_pem(bundle);

            let refused = status_over_tls(ReqwestTransport::builder(), address).await;
            let answered = status_over_tls(trusting, address).await;

            let error = refused.unwrap_err();
            assert!(error.is_connect(), "{error:?}");
            assert_eq!(answered.unwrap(), 200);
        }

        #[tokio::test]
        async fn sends_nothing_on_a_connection_that_died_at_rest() {
            let address = server_that_falls_silent(0, &Arc::default()).await;
            let transport = transport();
            assert_eq!(status(&transport, address).await.unwrap(), 200);

            tokio::time::pause();
            tokio::time::sleep(Duration::from_secs(21)).await;
            tokio::time::resume();

            let limit = Duration::from_secs(5);
            let answered = tokio::time::timeout(limit, status(&transport, address)).await;
            assert_eq!(answered.expect("the connection was kept").unwrap(), 200);
        }
    }
}
