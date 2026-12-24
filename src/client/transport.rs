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
    use std::time::Duration;

    use http::{Request, Response};

    use super::{ResponseBody, Transport, TransportError, TransportFuture};
    use crate::BoxError;
    use crate::client::{Error, USER_AGENT};

    /// The transport a client uses unless it is given another, built on
    /// `reqwest` with `rustls`.
    ///
    /// It follows no redirect and adds no `Referer` header itself, and it
    /// keeps the URL out of its errors, and the text a server sends when it
    /// closes an HTTP/2 connection. It sets no time limit of its own: the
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
        /// A connection can die without a word, as when a firewall forgets it.
        /// So the transport pings the server on an HTTP/2 connection that has
        /// been silent for 10 seconds, and gives the connection up if the
        /// answer to that takes another 10. The requests that wait on it fail,
        /// not always with an error that
        /// [`is_timeout`](TransportError::is_timeout), and the next one makes a
        /// new connection. With a
        /// [`timeout`](crate::client::ClientBuilder::timeout) shorter than
        /// these 20 seconds, requests can run into it on the dead connection
        /// until then, each retry too. A transport made
        /// [`from_builder`](Self::from_builder) can ping sooner.
        ///
        /// # Errors
        ///
        /// [`Error::Configuration`] if `reqwest` cannot set up its TLS.
        pub fn new() -> Result<Self, Error> {
            build(guarded(default_builder()))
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
        ///         .connect_timeout(Duration::from_secs(2))
        ///         // A builder pings only if told to.
        ///         .http2_keep_alive_interval(Duration::from_secs(4))
        ///         .http2_keep_alive_timeout(Duration::from_secs(2))
        ///         .http2_keep_alive_while_idle(true),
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

    /// What a transport is made from unless the caller brings a builder.
    fn default_builder() -> reqwest::ClientBuilder {
        const SILENCE: Duration = Duration::from_secs(10);
        reqwest::Client::builder()
            // It goes with the CONNECT request to an HTTPS proxy too, which
            // does not carry the headers of the request.
            .user_agent(USER_AGENT)
            .http2_keep_alive_interval(SILENCE)
            .http2_keep_alive_timeout(SILENCE)
            // Without this, a new connection whose first request gets no
            // answer at all is not pinged either.
            .http2_keep_alive_while_idle(true)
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

        /// Starts an HTTP/2 server that answers the first request of a
        /// connection, and then takes in what comes without a word. On its
        /// first `mute` connections it does not answer that one either.
        /// `asked` hears of each request.
        async fn server_that_falls_silent(mute: usize, asked: &Arc<Notify>) -> SocketAddr {
            let asked = Arc::clone(asked);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let mut connections = 0;
                while let Ok((stream, _)) = listener.accept().await {
                    connections += 1;
                    tokio::spawn(serve(stream, connections <= mute, Arc::clone(&asked)));
                }
            });
            address
        }

        async fn serve(
            mut stream: TcpStream,
            is_mute: bool,
            asked: Arc<Notify>,
        ) -> std::io::Result<()> {
            const HEADERS: u8 = 1;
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
                if head[3] == HEADERS {
                    asked.notify_one();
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
            let builder = default_builder().http2_prior_knowledge().no_proxy();
            build(guarded(builder)).unwrap()
        }

        #[tokio::test]
        async fn gives_up_a_connection_that_does_not_answer() {
            let asked = Arc::new(Notify::new());
            let address = server_that_falls_silent(1, &asked).await;
            let transport = transport();

            // The clock may only run ahead once the request is on its way.
            let waits = async {
                asked.notified().await;
                tokio::time::pause();
                tokio::time::sleep(Duration::from_secs(21)).await;
            };
            let error = tokio::select! {
                answer = status(&transport, address) => answer.unwrap_err(),
                () = waits => panic!("the connection was kept"),
            };
            tokio::time::resume();

            assert!(!error.is_connect(), "{error:?}");
            // On a new connection.
            assert_eq!(status(&transport, address).await.unwrap(), 200);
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
