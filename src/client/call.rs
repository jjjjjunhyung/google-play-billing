//! Calls that answer with a resource.

use std::fmt;
use std::future::{Future, IntoFuture};
use std::pin::Pin;

use http::Method;
use url::Url;

use super::error::{Blotter, Secret};
use super::{Client, Error, Operation};

/// Reads the body of a success response into the value a call answers with.
/// Also hands back the way to each detail that was skipped.
pub(crate) type Decoder<T> = fn(&[u8], &mut Blotter<'_>) -> Result<(T, Vec<String>), Error>;

/// A request that is ready to be sent.
pub(crate) struct Prepared {
    pub(crate) operation: &'static Operation,
    pub(crate) method: Method,
    pub(crate) url: Url,
    pub(crate) body: Option<String>,
    /// The purchase token in the path, if there is one.
    pub(crate) purchase_token: Option<String>,
}

/// A call to the Google Play Developer API that answers with a `T`.
///
/// Await the call for the `T`. Await [`raw`](Self::raw) instead to get the
/// body of the answer as well, the JSON text as the transport received it:
/// to keep it, to read a member Google adds later, or to decode the body your
/// own way.
///
/// ```no_run
/// use google_play_billing::client::{Client, Error};
///
/// # async fn example(client: &Client) -> Result<(), Error> {
/// let app = client.app("com.example.app");
///
/// let purchase = app.subscriptions().get("purchase-token").await?;
///
/// let answer = app.subscriptions().get("purchase-token").raw().await?;
/// let (body, purchase) = answer.into_parts();
/// // Keep `body` with the decision made from `purchase?`.
/// # Ok(())
/// # }
/// ```
///
/// A call does nothing until it is awaited. Its arguments are checked when
/// it is made, and an argument it refuses comes back as an error once the
/// call is awaited, before anything is sent.
#[must_use = "a call does nothing until it is awaited"]
pub struct Call<'a, T> {
    client: &'a Client,
    request: Result<Prepared, Error>,
    decode: Decoder<T>,
}

impl<'a, T> Call<'a, T> {
    pub(crate) fn new(
        client: &'a Client,
        request: Result<Prepared, Error>,
        decode: Decoder<T>,
    ) -> Self {
        Self {
            client,
            request,
            decode,
        }
    }

    /// Sends the call, and hands back the body of a success answer together
    /// with what this crate makes of it.
    ///
    /// # Errors
    ///
    /// Those of the call itself: an [`Error::InvalidArgument`] the call
    /// refused, and an [`Error::Auth`], [`Error::Transport`] or [`Error::Api`]
    /// of the request. A body that does not decode is no error here: the
    /// [`RawResponse`] holds the body and the decoding error.
    pub async fn raw(self) -> Result<RawResponse<T>, Error> {
        let decode = self.decode;
        self.send(|body, blotter| {
            let body = body?;
            let (decoded, skipped_details) = match decode(&body, blotter) {
                Ok((value, skipped)) => (Ok(value), skipped),
                Err(error) => (Err(error), Vec::new()),
            };
            Ok(RawResponse {
                body,
                decoded,
                skipped_details,
            })
        })
        .await
    }

    async fn send<R>(
        self,
        read: impl Fn(Result<Vec<u8>, Error>, &mut Blotter<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let Prepared {
            operation,
            method,
            url,
            body,
            purchase_token,
        } = self.request?;
        let secret = match &purchase_token {
            Some(token) => Secret::PurchaseToken(token),
            None => Secret::None,
        };
        self.client
            .send(operation, method, url, body, secret, read)
            .await
    }
}

impl<'a, T: Send + 'a> IntoFuture for Call<'a, T> {
    type Output = Result<T, Error>;
    type IntoFuture = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

    fn into_future(self) -> Self::IntoFuture {
        let decode = self.decode;
        Box::pin(self.send(move |body, blotter| {
            let (value, _) = decode(&body?, blotter)?;
            Ok(value)
        }))
    }
}

impl<T> fmt::Debug for Call<'_, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The URL can hold a purchase token.
        let method = match &self.request {
            Ok(request) => request.method.as_str(),
            Err(_) => "<refused>",
        };
        formatter
            .debug_struct("Call")
            .field("method", &method)
            .finish_non_exhaustive()
    }
}

/// The answer to a [`Call`], as Google sent it and as this crate reads it.
/// Made by [`Call::raw`].
pub struct RawResponse<T> {
    body: Vec<u8>,
    decoded: Result<T, Error>,
    skipped_details: Vec<String>,
}

impl<T> RawResponse<T> {
    /// The body of the answer as the transport hands it over: the JSON text
    /// Google sent, members this crate does not know included, untouched by
    /// this crate. A transport that undoes a content coding, as `reqwest`
    /// does for `gzip` when another crate turns its `gzip` feature on, hands
    /// over the decoded text.
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// What this crate makes of the body.
    ///
    /// # Errors
    ///
    /// An [`Error::Decode`] that says where reading stopped, for a body that
    /// does not decode.
    pub fn decoded(&self) -> Result<&T, &Error> {
        self.decoded.as_ref()
    }

    /// The details of a purchase that were left out because they could not be
    /// read, each by the way to it, such as `lineItems[0].offerPhase`.
    ///
    /// Always empty unless the client was built with
    /// [`skip_unreadable_details`](super::ClientBuilder::skip_unreadable_details).
    pub fn skipped_details(&self) -> &[String] {
        &self.skipped_details
    }

    /// The body and what this crate makes of it.
    pub fn into_parts(self) -> (Vec<u8>, Result<T, Error>) {
        (self.body, self.decoded)
    }
}

impl<T> fmt::Debug for RawResponse<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The body and the value describe a purchase and its buyer, so they
        // are left out.
        struct Decoded<'a, T>(&'a Result<T, Error>);

        impl<T> fmt::Debug for Decoded<'_, T> {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self.0 {
                    Ok(_) => formatter.write_str("Ok(..)"),
                    Err(error) => formatter.debug_tuple("Err").field(error).finish(),
                }
            }
        }

        formatter
            .debug_struct("RawResponse")
            .field("body", &format_args!("{} bytes", self.body.len()))
            .field("decoded", &Decoded(&self.decoded))
            .field("skipped_details", &self.skipped_details)
            .finish()
    }
}
