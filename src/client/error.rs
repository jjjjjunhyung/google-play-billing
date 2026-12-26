use std::fmt;
use std::time::Duration;

use jiff::Timestamp;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::operation::Operation;
use super::transport::TransportError;
use super::{members, trace};
use crate::BoxError;
use crate::json::{self, Unreadable};
use crate::purchases::SubscriptionPurchaseV2;

/// The reasons that say that a quota ran out.
const QUOTA_REASONS: [&str; 5] = [
    "rateLimitExceeded",
    "userRateLimitExceeded",
    "quotaExceeded",
    "dailyLimitExceeded",
    // The one of an `ErrorInfo`.
    "RATE_LIMIT_EXCEEDED",
];

/// The reasons that say that the caller may not do what it asked.
const PERMISSION_REASONS: [&str; 2] = ["permissionDenied", "userInsufficientPermission"];

/// The reason that says that something else was changing the purchase.
const CONCURRENT_UPDATE: &str = "concurrentUpdate";

/// The reasons that say that there is no purchase under a purchase token, each
/// after the status it comes with.
const NO_PURCHASE_REASONS: [(u16, &str); 8] = [
    (400, "invalid"),
    (400, "invalidValue"),
    (400, "purchaseTokenMismatch"),
    (404, "notFound"),
    (404, "unsupportedDocType"),
    (410, "purchaseTokenNoLongerValid"),
    (410, "subscriptionNoLongerAvailable"),
    (410, "subscriptionPurchaseNoLongerAvailable"),
];

/// What stands in an error for a purchase token the server echoed.
const PURCHASE_TOKEN: &str = "[purchase token]";

/// What stands in an error for a refund token the server echoed.
const REFUND_TOKEN: &str = "[refund token]";

/// What stands in an error for an external transaction token the server
/// echoed.
const EXTERNAL_TRANSACTION_TOKEN: &str = "[external transaction token]";

/// What stands in an error for an account ID the server echoed.
pub(super) const ACCOUNT_ID: &str = "[account ID]";

/// What stands in an error for a profile ID the server echoed.
pub(super) const PROFILE_ID: &str = "[profile ID]";

/// What stands in an error for a developer payload the server echoed.
pub(super) const DEVELOPER_PAYLOAD: &str = "[developer payload]";

/// What stands in an error for an access token the server echoed.
const ACCESS_TOKEN: &str = "[access token]";

/// How many layers of percent-encoding a token the server echoed is still
/// found under.
const ENCODING_LAYERS: usize = 2;

/// How many ways of reading one stretch of text are followed at a time. Text
/// has more than one reading only around a `%` of the token itself.
const MOST_READINGS: usize = 8;

/// How much of one text the server sent is kept, in bytes.
const KEPT_BYTES: usize = 1024;

/// How many times a byte of a token is held against the texts of one response
/// before the search is given up. An error response of ordinary size takes a
/// few thousand.
const MOST_COMPARISONS: usize = 100_000;

/// An error from the [`Client`](super::Client).
///
/// The tokens of the request are kept out of the messages: the access token,
/// and the purchase token, or the token in the body of a refund review or of
/// the report of an external transaction. Request URLs are stripped from
/// transport errors. Where the answer of a server repeats one of the tokens,
/// as a proxy may do when it quotes the request, the token is blotted out,
/// whether it is written as it was given or percent-encoded, once or twice.
/// A token in the body of the request is also blotted out the way the JSON
/// of the body spells it, and the way JSON spells that once more, as when a
/// server quotes the body inside a JSON text of its own. There is no telling
/// how else a server may write a body it repeats, so an answer to a request
/// with a token in its body that is not in Google's error format is not
/// quoted at all.
///
/// What the body of an acknowledgement or of a refund review says of the user
/// is kept out as well: see
/// [`acknowledge_with`](super::Subscriptions::acknowledge_with) and
/// [`review_refund`](super::Orders::review_refund).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The client could not be built from the given settings.
    #[error("invalid client configuration")]
    Configuration(#[source] BoxError),
    /// An argument was unusable, for example an empty purchase token.
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),
    /// No access token could be obtained, also when getting one took longer
    /// than the [time limit](super::ClientBuilder::token_timeout).
    #[error("failed to get an access token")]
    Auth(#[source] BoxError),
    /// The request could not be sent or the response could not be read.
    #[error("request to the Google Play Developer API failed")]
    Transport(#[source] TransportError),
    /// The API answered with a status other than success. That includes a
    /// redirect, which the client does not follow.
    #[error("{0}")]
    Api(ApiError),
    /// The API answered with a body that could not be decoded.
    ///
    /// The source says where in the body reading stopped: the member, the
    /// line and the column. It does not quote the body, and it names a member
    /// only by the names this crate knows.
    #[error("failed to decode the response of the Google Play Developer API")]
    Decode(#[source] BoxError),
}

impl Error {
    /// The error status the API answered with, if that is what went wrong.
    pub fn as_api_error(&self) -> Option<&ApiError> {
        match self {
            Self::Api(error) => Some(error),
            _ => None,
        }
    }

    /// Whether something took longer than its time limit: getting the
    /// access token, making the connection, or the request and its response.
    ///
    /// Unless [`is_connect`](Self::is_connect) says the connection was not
    /// made, a request that timed out may have been carried out all the
    /// same.
    pub fn is_timeout(&self) -> bool {
        match self {
            Self::Transport(error) => error.is_timeout(),
            Self::Auth(error) => error.is::<TimedOut>(),
            _ => false,
        }
    }

    /// Whether no connection to the server could be made. The request was
    /// then not sent, so sending it again cannot repeat it, also for a
    /// method that changes something.
    pub fn is_connect(&self) -> bool {
        match self {
            Self::Transport(error) => error.is_connect(),
            _ => false,
        }
    }
}

/// A time limit of the client ran out.
#[derive(Debug)]
pub(crate) struct TimedOut {
    /// What took too long.
    pub(crate) what: &'static str,
    pub(crate) limit: Duration,
}

impl fmt::Display for TimedOut {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} took longer than {:?}", self.what, self.limit)
    }
}

impl std::error::Error for TimedOut {}

/// Reads the body of a success response, all of it: the list next to the value
/// is empty.
///
/// A server can put into the body what the request carried: the purchase
/// token, or the access token. The error does not quote the body, and names
/// the member where reading stopped by the member names of the responses only.
/// Nothing keeps a token from reading like one of those, so the tokens are
/// blotted out of the names like out of any other text.
pub(crate) fn decode<T: DeserializeOwned>(
    body: &[u8],
    blotter: &mut Blotter<'_>,
) -> Result<(T, Vec<String>), Error> {
    match json::read(body, members::is_known) {
        Ok(value) => Ok((value, Vec::new())),
        Err(unreadable) => Err(undecodable(unreadable, blotter)),
    }
}

/// Reads the body of a purchase as [`decode`] does, but skips the details it
/// cannot read. The list names each by the way to it, with nothing in it that
/// reads like a token of the request, as in an error.
pub(crate) fn decode_skipping_details<T: DeserializeOwned>(
    body: &[u8],
    blotter: &mut Blotter<'_>,
) -> Result<(T, Vec<String>), Error> {
    let read = json::read_skipping(body, members::is_known, members::DETAILS);
    name_what_was_skipped(read, blotter)
}

/// Reads the body of a subscription as [`decode_skipping_details`] does. If the
/// purchase then looks like a change that was never paid for, it can do so for
/// want of what was skipped. So it is read again without skipping that.
pub(crate) fn decode_subscription_skipping_details(
    body: &[u8],
    blotter: &mut Blotter<'_>,
) -> Result<(SubscriptionPurchaseV2, Vec<String>), Error> {
    let mut read: Result<(SubscriptionPurchaseV2, _), _> =
        json::read_skipping(body, members::is_known, members::DETAILS);
    if matches!(&read, Ok((purchase, _)) if purchase.is_unpaid_change()) {
        let details: Vec<_> = members::DETAILS
            .iter()
            .copied()
            .filter(|detail| !members::DETAILS_OF_A_PAID_CHANGE.contains(detail))
            .collect();
        read = json::read_skipping(body, members::is_known, &details);
    }
    name_what_was_skipped(read, blotter)
}

fn name_what_was_skipped<T>(
    read: Result<(T, Vec<String>), Unreadable>,
    blotter: &mut Blotter<'_>,
) -> Result<(T, Vec<String>), Error> {
    let (value, mut skipped) = read.map_err(|unreadable| undecodable(unreadable, blotter))?;
    for detail in &mut skipped {
        *detail = blotter.blot(detail);
        trace::skipped(detail);
    }
    Ok((value, skipped))
}

fn undecodable(mut unreadable: Unreadable, blotter: &mut Blotter<'_>) -> Error {
    unreadable.member = blotter.blot(&unreadable.member);
    Error::Decode(unreadable.describe("the response").into())
}

/// An error status answered by the Google Play Developer API.
///
/// The texts are the ones the server sent, with two changes. The tokens of
/// the request are blotted out of them, and so is what an
/// [acknowledgement](super::Subscriptions::acknowledge_with) says of the user.
/// A text longer than 1024 bytes is cut. A response that would take too much
/// work to search for the tokens loses the texts that were not searched.
///
/// The error of a [refund review](super::Orders::review_refund) that lists how
/// the user used the purchase has less, as any text can repeat that. It has no
/// message, the name of the status only if it is one of Google's canonical
/// codes, and only the reasons that the methods here look for. These have no
/// domain and no message. The same holds for a request that itself tells a
/// proxy a password, as one to an `http`
/// [`base_url`](super::ClientBuilder::base_url) can.
///
/// The `Debug` output shows whether there is a
/// [`retry_after`](Self::retry_after), and not how long it is: the number
/// comes from the server, and nothing keeps it from spelling a token of the
/// request.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApiError {
    /// HTTP status code of the response.
    pub status: u16,
    /// The message Google sent. If the body was not in Google's error format,
    /// the beginning of the body, or nothing if the request carried in its body
    /// what is kept out of errors: a refund review, the report of an external
    /// transaction with its token, or an acknowledgement that names the user.
    /// Nothing also for the requests whose errors [have less](ApiError).
    pub message: String,
    /// Google's name for the status, such as `NOT_FOUND`, if the body had one.
    ///
    /// The Google Play Developer API does not name the status of every
    /// error. A token without its scope came as `403` named
    /// `PERMISSION_DENIED`, and one Google does not take as `401` named
    /// `UNAUTHENTICATED`, but an unknown package as `404` with the reason
    /// `applicationNotFound` and no name.
    pub status_name: Option<String>,
    /// What names what went wrong: the entries of the error list in the body,
    /// and after them each `ErrorInfo` among the details of the error.
    pub reasons: Vec<ErrorReason>,
    /// How long to wait before trying again, if the response said: in its
    /// `Retry-After` header, or in a `RetryInfo` among the details of the
    /// error. A time in the past counts as no wait, and one whose text spells a
    /// token of the request is left out.
    pub retry_after: Option<Duration>,
    /// Whether the error asked for a wait that `retry_after` leaves out.
    pub(super) hides_wait: bool,
    /// Whether Google refused the access token. It answers `401` too for an
    /// account it knows and that may not do what it asked, and another token
    /// does not help there. Told before the reasons were blotted.
    pub(super) refuses_access_token: bool,
    /// Behind a reference, which keeps the error small.
    operation: &'static Operation,
    /// Whether `reasons` holds every reason the error gave. It lacks those
    /// that were not searched for the tokens of the request, those among
    /// details this crate cannot read, and those that `keep_known_names` left
    /// out.
    has_every_reason: bool,
}

/// One of the [`reasons`](ApiError::reasons) of an [`ApiError`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ErrorReason {
    /// The part of Google that raised the error, such as `androidpublisher`.
    pub domain: Option<String>,
    /// A short identifier of what went wrong.
    pub reason: Option<String>,
    /// A description for humans.
    pub message: Option<String>,
}

impl ApiError {
    /// The method of the API that answered with this error.
    pub fn operation(&self) -> Operation {
        *self.operation
    }

    /// The identifier of the first of the [`reasons`](Self::reasons) that has
    /// one, if any.
    pub fn reason(&self) -> Option<&str> {
        self.reasons
            .iter()
            .find_map(|entry| entry.reason.as_deref())
    }

    /// Whether any of the reasons has this identifier.
    fn gives_reason(&self, reason: &str) -> bool {
        self.reasons
            .iter()
            .any(|entry| entry.reason.as_deref() == Some(reason))
    }

    /// Leaves out every text that the server chose. What stays is what this
    /// crate has a constant for: Google's names of the status, and the reasons
    /// that the methods here look for.
    pub(super) fn keep_known_names(&mut self) {
        self.message.clear();
        self.status_name = canonical(self.status_name.as_deref()).map(str::to_owned);
        let given = self.reasons.len();
        self.reasons.retain(|entry| {
            entry.reason.as_deref().is_some_and(|reason| {
                QUOTA_REASONS.contains(&reason)
                    || PERMISSION_REASONS.contains(&reason)
                    || reason == CONCURRENT_UPDATE
                    || NO_PURCHASE_REASONS
                        .iter()
                        .any(|&(_, known)| known == reason)
            })
        });
        self.has_every_reason &= self.reasons.len() == given;
        for entry in &mut self.reasons {
            (entry.domain, entry.message) = (None, None);
        }
    }

    /// Whether the status is 404 Not Found.
    ///
    /// That is not how Google Play answers for a purchase token it never gave
    /// out: see [`is_invalid_purchase_token`](Self::is_invalid_purchase_token).
    pub fn is_not_found(&self) -> bool {
        self.status == 404
    }

    /// Whether the status is 410 Gone.
    pub fn is_gone(&self) -> bool {
        self.status == 410
    }

    /// Whether Google Play has no purchase for the app under the purchase
    /// token that a request was to fetch one by. Another try would not help:
    /// an app that sent the token gets nothing for it, and a notification that
    /// names it can be dropped.
    ///
    /// ```no_run
    /// use google_play_billing::client::{Client, Error};
    /// use google_play_billing::purchases::SubscriptionPurchaseV2;
    ///
    /// /// The subscription under a token an app sent, if there is one.
    /// async fn find(
    ///     client: &Client,
    ///     purchase_token: &str,
    /// ) -> Result<Option<SubscriptionPurchaseV2>, Error> {
    ///     let subscriptions = client.app("com.example.app").subscriptions();
    ///     match subscriptions.get(purchase_token).await {
    ///         Ok(purchase) => Ok(Some(purchase)),
    ///         Err(Error::Api(error)) if error.is_invalid_purchase_token() => Ok(None),
    ///         // Says nothing about the purchase: ask again later.
    ///         Err(error) => Err(error),
    ///     }
    /// }
    /// ```
    ///
    /// Only the errors of [`Subscriptions::get`](super::Subscriptions::get)
    /// and [`Products::get`](super::Products::get) can say so. For any other
    /// request this is false, since the same reason means something else
    /// there: an order that does not exist is `404` with `notFound` too.
    ///
    /// Of those two requests, these errors count, by the
    /// [`reasons`](Self::reasons) they give:
    ///
    /// - `400` with `invalid`, which came for tokens that were made up.
    ///   Google's reference calls it `invalidValue`, and lists
    ///   `purchaseTokenMismatch` for the token of another app. Both count as
    ///   well.
    /// - `404` with `unsupportedDocType` or `notFound`, which came for the
    ///   token of a subscription where that of a one-time product belongs, and
    ///   the other way round.
    /// - `410` with `subscriptionPurchaseNoLongerAvailable`, which came for a
    ///   subscription that Google Play no longer had. The reference calls it
    ///   `subscriptionNoLongerAvailable`, for one that expired more than 60
    ///   days ago, and lists `purchaseTokenNoLongerValid`. Both count as well.
    ///
    /// Any other error may pass and does not count. Nor does one without a
    /// reason, one that gives another reason as well, or one with a reason
    /// that this crate cannot read. So `404` alone does not: with the reason
    /// `applicationNotFound` it says that the app is not found, which came for
    /// an app that was just published too, and without any it is the answer of
    /// a proxy, or of a wrong
    /// [`base_url`](crate::client::ClientBuilder::base_url).
    pub fn is_invalid_purchase_token(&self) -> bool {
        let is_known = |entry: &ErrorReason| {
            let reason = entry.reason.as_deref();
            reason.is_some_and(|reason| NO_PURCHASE_REASONS.contains(&(self.status, reason)))
        };
        self.operation.fetches_a_purchase()
            && self.has_every_reason
            && !self.reasons.is_empty()
            && self.reasons.iter().all(is_known)
    }

    /// Whether Google named the status `ALREADY_EXISTS`: what the request
    /// was to create exists already. For the report of an external
    /// transaction, that is a transaction under the ID of the report.
    ///
    /// Google answers other conflicts with `409 Conflict` as well, such as
    /// `ABORTED`, so the status code alone does not count.
    ///
    /// Like the other fields of the error, the name is the one the client
    /// keeps once it has blotted out of the answer what the request carried.
    /// A name that spells a token of the request, or an answer too long to
    /// search that far, can leave no name to match, and then this is false.
    /// So is an error the Google Play Developer API gives without a name
    /// (see [`status_name`](Self::status_name)): look at
    /// [`status`](Self::status) and [`reason`](Self::reason) as well.
    pub fn is_already_exists(&self) -> bool {
        self.status_name.as_deref() == Some("ALREADY_EXISTS")
    }

    /// Whether the caller may not do what it asked: Google named the status
    /// `PERMISSION_DENIED`, or gave the reason `permissionDenied` or
    /// `userInsufficientPermission`. With the Google Play Developer API, look
    /// at what the Play Console lets the service account do: its access to
    /// the app, and the permissions the method needs.
    ///
    /// `permissionDenied` is what came for an account that was not invited to
    /// the Play Console, and for one whose permissions did not count yet, both
    /// times as `401` and without a name. `userInsufficientPermission` is the
    /// reason Google's reference lists for subscriptions, with `403`.
    ///
    /// Credentials that Google cannot tie to a caller are `UNAUTHENTICATED`,
    /// which this does not count. Nor does it count a quota that ran out: that
    /// is `RESOURCE_EXHAUSTED`, or `403` named `PERMISSION_DENIED` too, with a
    /// reason such as `rateLimitExceeded`, and passes
    /// ([`is_retryable`](Self::is_retryable)).
    /// The name and the reason are the ones the client keeps, as
    /// for [`is_already_exists`](Self::is_already_exists), and an error the
    /// Google Play Developer API gives without a name and with another reason
    /// is not counted either: look at [`status`](Self::status) and
    /// [`reason`](Self::reason) as well.
    pub fn is_permission_denied(&self) -> bool {
        !self.is_forbidden_by_quota()
            && names_a_permission(self.status_name.as_deref(), &self.reasons)
    }

    /// Whether a quota ran out and Google answered `403` instead of `429`.
    fn is_forbidden_by_quota(&self) -> bool {
        self.status == 403 && QUOTA_REASONS.iter().any(|reason| self.gives_reason(reason))
    }

    /// Whether Google turned the request down with `409 Conflict` and the
    /// reason `concurrentUpdate`: something else was changing the purchase at
    /// the same time.
    ///
    /// Google's reference lists this error for subscriptions. It says to send
    /// the request again, waiting longer each time, and not to change one
    /// purchase from several places at once. The other change can give the
    /// purchase a new `etag`, so fetch the purchase again before you repeat a
    /// request that carries one.
    ///
    /// Other conflicts are not counted, such as `ABORTED` or
    /// [`ALREADY_EXISTS`](Self::is_already_exists). The reason is the one the
    /// client keeps, as for [`is_already_exists`](Self::is_already_exists).
    pub fn is_concurrent_update(&self) -> bool {
        self.status == 409 && self.gives_reason(CONCURRENT_UPDATE)
    }

    /// Whether the same request may succeed later: the status is 429 Too Many
    /// Requests or a server error (500, 502, 503 or 504), a quota ran out, or
    /// the request met [another change](Self::is_concurrent_update) of the same
    /// purchase.
    ///
    /// The Google Play Developer API has a quota for each minute. Google can
    /// answer `403` once it ran out, and then one of the
    /// [`reasons`](Self::reasons) says so: `rateLimitExceeded`,
    /// `userRateLimitExceeded`, `quotaExceeded`, `dailyLimitExceeded` or
    /// `RATE_LIMIT_EXCEEDED`.
    ///
    /// [Failures](crate::client#failures) shows how to try again, and which
    /// requests not to send a second time.
    pub fn is_retryable(&self) -> bool {
        matches!(self.status, 429 | 500 | 502 | 503 | 504)
            || self.is_forbidden_by_quota()
            || self.is_concurrent_update()
    }

    /// Reads the body of an error response, which may repeat what the request
    /// carried. `retry_after` is the value of the `Retry-After` header of the
    /// response, if it had one, and `now` the time the response arrived.
    pub(crate) fn from_response(
        operation: &'static Operation,
        status: u16,
        body: &[u8],
        retry_after: Option<&[u8]>,
        now: Timestamp,
        blotter: &mut Blotter<'_>,
    ) -> Self {
        // How much of a body that is not in Google's format ends up in the message.
        const EXCERPT_CHARS: usize = 200;

        // A wait is looked for before the texts are blotted, which can use
        // up the search. One whose text spells a token of the request is not
        // kept: its number would hand the token to whoever reads the field.
        // The `Debug` output does not show the number at all.
        let mut hides_wait = false;
        let mut may_keep = |text: &str| {
            let spells_a_token = blotter.spells_a_token(text);
            hides_wait |= spells_a_token;
            !spells_a_token
        };
        let retry_after = retry_after
            .and_then(|value| std::str::from_utf8(value).ok())
            .filter(|value| may_keep(value))
            .and_then(|value| retry_after_header(value, now))
            .or_else(|| retry_delay(body, may_keep));

        let Ok(Envelope { error }) = serde_json::from_slice::<Envelope>(body) else {
            let message = if blotter.quotes_other_formats {
                // Blotted out before the cut to the excerpt, which could
                // leave the head of a token behind.
                blotter
                    .blot(&String::from_utf8_lossy(body))
                    .trim()
                    .chars()
                    .take(EXCERPT_CHARS)
                    .collect()
            } else {
                String::new()
            };
            return Self {
                status,
                message,
                status_name: None,
                reasons: Vec::new(),
                retry_after,
                hides_wait,
                refuses_access_token: status == 401,
                operation,
                has_every_reason: false,
            };
        };
        let message = blotter.blot(&error.message.unwrap_or_default());
        // The error list goes first: its reasons are the ones Google's
        // reference of the API names.
        let infos = error_infos(body);
        let mut has_every_reason = infos.is_some();
        let mut entries = error.errors;
        entries.extend(infos.into_iter().flatten());
        let refuses_access_token =
            status == 401 && !names_a_permission(error.status.as_deref(), &entries);
        let status_name = blotter.blot_whole(error.status);
        let mut reasons = Vec::new();
        for entry in entries {
            let entry = ErrorReason {
                domain: blotter.blot_whole(entry.domain),
                reason: blotter.blot_whole(entry.reason),
                message: blotter.blot_whole(entry.message),
            };
            // An entry that was not searched to its end is left out, and so
            // are the entries after it.
            if blotter.gave_up() {
                has_every_reason = false;
                break;
            }
            reasons.push(entry);
        }
        Self {
            status,
            message,
            status_name,
            reasons,
            retry_after,
            hides_wait,
            refuses_access_token,
            operation,
            has_every_reason,
        }
    }
}

/// Whether the name of a status or one of the reasons says that the caller may
/// not do what it asked.
fn names_a_permission(status_name: Option<&str>, reasons: &[ErrorReason]) -> bool {
    status_name == Some("PERMISSION_DENIED")
        || reasons.iter().any(|entry| {
            let reason = entry.reason.as_deref();
            reason.is_some_and(|reason| PERMISSION_REASONS.contains(&reason))
        })
}

/// The canonical codes of `google.rpc.Code`, by the names Google's error
/// answers give them.
const CANONICAL_CODES: [&str; 17] = [
    "OK",
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "UNAUTHENTICATED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
];

/// Google's name for a status as this crate spells it, or nothing for a name
/// that is not one of the canonical codes.
pub(super) fn canonical(name: Option<&str>) -> Option<&'static str> {
    CANONICAL_CODES.into_iter().find(|&code| Some(code) == name)
}

/// Reads the value of a `Retry-After` header: a number of seconds, or the
/// time to try again at, written as HTTP writes a date
/// (`Sun, 06 Nov 1994 08:49:37 GMT`). The obsolete forms of an HTTP date
/// give no wait.
fn retry_after_header(value: &str, now: Timestamp) -> Option<Duration> {
    let value = value.trim();
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Some(Duration::from_secs(value.parse().unwrap_or(u64::MAX)));
    }
    static PARSER: jiff::fmt::rfc2822::DateTimeParser = jiff::fmt::rfc2822::DateTimeParser::new();
    let at = PARSER.parse_timestamp(value).ok()?;
    Some(Duration::try_from(at.duration_since(now)).unwrap_or(Duration::ZERO))
}

/// What [`details`] are read for: how long a `RetryInfo` says to wait.
const WAIT: u8 = 0;
/// What an `ErrorInfo` names, wherever its type stands.
const NAMES: u8 = 1;
/// What an `ErrorInfo` names after its type.
const NAMES_AFTER_TYPE: u8 = 2;

/// The details of an error in Google's format, read for what `READ_FOR` says.
/// An error can come without any. `None` stands for details that this crate
/// cannot read.
///
/// The details are read apart from the rest of the error, so that details
/// this crate cannot read leave the rest of the error as it would be
/// without them. An entry of another shape, or members of other types or
/// with values of any kind, do not keep the other entries from being read.
///
/// What `serde_json` cannot hold at all does: a number too large for an `f64`
/// as an entry, or as one of the members that are read. The names and the wait
/// are each read on their own, so that such a number in the one does not cost
/// the other. Getting past it would take the `raw_value` feature of
/// `serde_json`, which changes how every `serde_json::Value` in a program is
/// read, so the crate does without it.
fn details<const READ_FOR: u8>(body: &[u8]) -> Option<Vec<Detail<READ_FOR>>> {
    #[derive(Deserialize)]
    struct Envelope<const READ_FOR: u8> {
        error: Details<READ_FOR>,
    }

    #[derive(Deserialize)]
    struct Details<const READ_FOR: u8> {
        details: Option<Vec<Detail<READ_FOR>>>,
    }

    let Envelope { error } = serde_json::from_slice(body).ok()?;
    Some(error.details.unwrap_or_default())
}

/// What each `ErrorInfo` among the [`details`] of an error names. One whose
/// reason is not a string is there without it.
///
/// Before the type is known, a member of that name can be that of another
/// detail, and then hold a number `serde_json` cannot. The names are read once
/// more in that case, only where they stand after the type.
fn error_infos(body: &[u8]) -> Option<Vec<ErrorReason>> {
    fn infos<const READ_FOR: u8>(details: Vec<Detail<READ_FOR>>) -> Vec<ErrorReason> {
        details
            .into_iter()
            .filter(|detail| detail.kind.as_deref() == Some(ERROR_INFO))
            .map(|detail| ErrorReason {
                domain: detail.domain,
                reason: detail.reason,
                message: None,
            })
            .collect()
    }

    details::<NAMES>(body)
        .map(infos)
        .or_else(|| details::<NAMES_AFTER_TYPE>(body).map(infos))
}

/// The `retryDelay` of the first `RetryInfo` among the details of an error,
/// such as `"1.5s"`, if `may_keep` agrees to its text.
fn retry_delay(body: &[u8], may_keep: impl FnOnce(&str) -> bool) -> Option<Duration> {
    let delay = details::<WAIT>(body)?
        .into_iter()
        .find(|detail| detail.kind.as_deref() == Some(RETRY_INFO))?
        .retry_delay?;
    if !may_keep(&delay) {
        return None;
    }
    // The JSON form of a protobuf Duration: seconds, up to nine digits of
    // fraction, and an `s`.
    let number = delay.strip_suffix('s')?;
    let (seconds, fraction) = number.split_once('.').unwrap_or((number, ""));
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    if seconds.is_empty() || !digits(seconds) || fraction.len() > 9 || !digits(fraction) {
        return None;
    }
    let nanos = format!("{fraction:0<9}").parse().unwrap_or(0);
    Some(Duration::new(seconds.parse().ok()?, nanos))
}

/// The type of the detail that says when to try again.
const RETRY_INFO: &str = "type.googleapis.com/google.rpc.RetryInfo";
/// The type of the detail that names what went wrong.
const ERROR_INFO: &str = "type.googleapis.com/google.rpc.ErrorInfo";

/// One entry of the details of an error: its type and the members this crate
/// reads, where they are strings. An entry that is not an object has none.
///
/// The member is `retryDelay` for the [`WAIT`], and `domain` and `reason` for
/// the [`NAMES`], as long as the type does not say that they are not those of
/// an `ErrorInfo`.
#[derive(Default)]
struct Detail<const READ_FOR: u8> {
    kind: Option<String>,
    retry_delay: Option<String>,
    domain: Option<String>,
    reason: Option<String>,
}

impl<'de, const READ_FOR: u8> Deserialize<'de> for Detail<READ_FOR> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(DetailVisitor)
    }
}

struct DetailVisitor<const READ_FOR: u8>;

impl<'de, const READ_FOR: u8> serde::de::Visitor<'de> for DetailVisitor<READ_FOR> {
    type Value = Detail<READ_FOR>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an entry of the details of an error")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut detail = Detail::default();
        while let Some(key) = map.next_key::<String>()? {
            let names = match detail.kind.as_deref() {
                Some(kind) => READ_FOR != WAIT && kind == ERROR_INFO,
                None => READ_FOR == NAMES,
            };
            match key.as_str() {
                "@type" => detail.kind = map.next_value::<Text>()?.0,
                "retryDelay" if READ_FOR == WAIT => {
                    detail.retry_delay = map.next_value::<Text>()?.0
                }
                "domain" if names => detail.domain = map.next_value::<Text>()?.0,
                "reason" if names => detail.reason = map.next_value::<Text>()?.0,
                _ => {
                    map.next_value::<serde::de::IgnoredAny>()?;
                }
            }
        }
        Ok(detail)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
        Ok(Detail::default())
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(Detail::default())
    }

    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(Detail::default())
    }

    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(Detail::default())
    }

    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(Detail::default())
    }

    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(Detail::default())
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(Detail::default())
    }
}

/// A string, or nothing for a value of another type.
struct Text(Option<String>);

impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(TextVisitor)
    }
}

struct TextVisitor;

impl<'de> serde::de::Visitor<'de> for TextVisitor {
    type Value = Text;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any value")
    }

    fn visit_str<E>(self, text: &str) -> Result<Text, E> {
        Ok(Text(Some(text.to_owned())))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Text, A::Error> {
        while map
            .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
            .is_some()
        {}
        Ok(Text(None))
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Text, A::Error> {
        while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
        Ok(Text(None))
    }

    fn visit_bool<E>(self, _: bool) -> Result<Text, E> {
        Ok(Text(None))
    }

    fn visit_i64<E>(self, _: i64) -> Result<Text, E> {
        Ok(Text(None))
    }

    fn visit_u64<E>(self, _: u64) -> Result<Text, E> {
        Ok(Text(None))
    }

    fn visit_f64<E>(self, _: f64) -> Result<Text, E> {
        Ok(Text(None))
    }

    fn visit_unit<E>(self) -> Result<Text, E> {
        Ok(Text(None))
    }
}

/// What a request carries, besides the access token, that the texts of its
/// response must not repeat.
#[derive(Clone, Copy)]
pub(crate) enum Secret<'a> {
    /// Nothing.
    None,
    /// The purchase token in the path.
    PurchaseToken(&'a str),
    /// The refund token in the body of a refund review: as it is, as the
    /// JSON of the body spells it, and as JSON spells that once more. A
    /// server that quotes the body repeats the token in the second way, and
    /// one that quotes it inside a JSON text of its own in the third.
    RefundToken {
        token: &'a str,
        in_json: [&'a str; 2],
    },
    /// The external transaction token in the body of a report, in the same
    /// three spellings as a refund token.
    ExternalTransactionToken {
        token: &'a str,
        in_json: [&'a str; 2],
    },
    /// The purchase token in the path of an acknowledgement, and what its body
    /// says of the user.
    Acknowledgement {
        purchase_token: &'a str,
        of_the_user: &'a [BodyText<'a>],
    },
}

/// A text in the body of a request, in the same three spellings as a refund
/// token.
pub(crate) struct BodyText<'a> {
    pub(super) text: &'a str,
    pub(super) in_json: [String; 2],
    /// What is written in its place.
    pub(super) stand_in: &'static str,
}

/// Blots what a request carried out of the texts of its response: the
/// purchase token or the refund token, what the body of an acknowledgement says
/// of the user, and the access tokens. All of them are called tokens here.
///
/// A token is replaced wherever a text spells it: as it is, or with any of
/// its bytes percent-encoded, with hex digits in either case, also when the
/// encoding was applied twice. Only the bytes that spell a token are
/// replaced. The rest stays as the server wrote it, and nothing in it is
/// decoded.
///
/// Spellings can overlap: the end of one token may be the beginning of the
/// other, or of the same token once more. Then no byte of either spelling is
/// kept. The stretch they cover is replaced as one, under the name of the
/// token it begins with.
///
/// The work is bounded, because the tokens and the texts can both come from
/// someone who wants to keep the caller busy. A text is cut at
/// [`KEPT_BYTES`], and after [`MOST_COMPARISONS`] the search is given up.
/// What was not searched by then is left out rather than kept unsearched.
pub(crate) struct Blotter<'a> {
    tokens: Vec<Token<'a>>,
    comparisons_left: usize,
    gave_up: bool,
    /// Whether a body that is not in Google's error format is quoted. A
    /// token that went out in the path comes back as a URL spells it. One
    /// that went out in the body can come back in whatever way a server
    /// writes a body it repeats, and only Google's format is read back into
    /// the text the server meant.
    quotes_other_formats: bool,
}

/// A token of the request, and what is written in its place.
#[derive(Clone, Copy)]
struct Token<'a> {
    text: &'a [u8],
    stand_in: &'static str,
}

/// The search was given up.
struct GaveUp;

impl<'a> Blotter<'a> {
    #[cfg(test)]
    pub(crate) fn new(purchase_token: &'a str, access_token: &'a str) -> Self {
        Self::for_request(Secret::PurchaseToken(purchase_token), [access_token])
    }

    /// `access_tokens` are those that the call has sent so far.
    pub(crate) fn for_request(
        secret: Secret<'a>,
        access_tokens: impl IntoIterator<Item = &'a (impl AsRef<str> + ?Sized + 'a)>,
    ) -> Self {
        let mut tokens = Vec::new();
        let mut add = |text: &'a str, stand_in| {
            // An empty token is spelled nowhere.
            if !text.is_empty() {
                let text = text.as_bytes();
                tokens.push(Token { text, stand_in });
            }
        };
        let mut add_from_body = |token, in_json: [&'a str; 2], stand_in| {
            add(token, stand_in);
            // A token JSON leaves as it is has one spelling only.
            if in_json[0] != token {
                for spelling in in_json {
                    add(spelling, stand_in);
                }
            }
        };
        let mut quotes_other_formats = false;
        match secret {
            Secret::RefundToken { token, in_json } => add_from_body(token, in_json, REFUND_TOKEN),
            Secret::ExternalTransactionToken { token, in_json } => {
                add_from_body(token, in_json, EXTERNAL_TRANSACTION_TOKEN);
            }
            Secret::Acknowledgement {
                purchase_token,
                of_the_user,
            } => {
                for BodyText {
                    text,
                    in_json: [once, twice],
                    stand_in,
                } in of_the_user
                {
                    add_from_body(text, [once, twice], stand_in);
                }
                add(purchase_token, PURCHASE_TOKEN);
            }
            Secret::PurchaseToken(token) => {
                quotes_other_formats = true;
                add(token, PURCHASE_TOKEN);
            }
            Secret::None => quotes_other_formats = true,
        }
        for access_token in access_tokens {
            add(access_token.as_ref(), ACCESS_TOKEN);
        }
        Self {
            tokens,
            comparisons_left: MOST_COMPARISONS,
            gave_up: false,
            quotes_other_formats,
        }
    }

    /// Whether the search was given up, after which texts come back empty.
    fn gave_up(&self) -> bool {
        self.gave_up
    }

    /// Whether a text spells one of the tokens, or could not be searched to
    /// its end.
    fn spells_a_token(&mut self, text: &str) -> bool {
        let kept = self.blot(text);
        self.gave_up || kept != text
    }

    /// Blots the tokens out of a text that is of use only whole, such as an
    /// identifier. If the text could not be searched to its end, none of it
    /// is kept.
    fn blot_whole(&mut self, text: Option<String>) -> Option<String> {
        let kept = self.blot(&text?);
        (!self.gave_up).then_some(kept)
    }

    /// Blots the tokens out of a text. If the text could not be searched to
    /// its end, the part that was searched is kept.
    fn blot(&mut self, text: &str) -> String {
        let mut kept_bytes = text.len().min(KEPT_BYTES);
        while !text.is_char_boundary(kept_bytes) {
            kept_bytes -= 1;
        }
        let mut kept = String::with_capacity(kept_bytes);
        // Where the stretch that is blotted out ends: the furthest end of
        // the spellings found so far.
        let mut blotted_to = 0;
        // A spelling begins with the first byte of a token or with a `%`, so
        // it begins where a character does, and it ends where one ends. The
        // text is therefore gone through character by character.
        for (at, character) in text[..kept_bytes].char_indices() {
            // A place that is blotted out already is searched too: a
            // spelling that begins there may reach further. The search reads
            // on past the cut, which tells a spelling the cut falls in from
            // text that only begins like one.
            match self.token_at(text.as_bytes(), at) {
                Ok(Some((end, stand_in))) => {
                    if at >= blotted_to {
                        kept.push_str(stand_in);
                    }
                    blotted_to = blotted_to.max(end);
                }
                Ok(None) => {}
                // What was not searched is not kept.
                Err(GaveUp) => break,
            }
            if at >= blotted_to {
                kept.push(character);
            }
        }
        kept
    }

    /// Looks for a token spelled at `start`. Returns where its spelling ends
    /// and what stands in for it. If both tokens are spelled there, the
    /// longer spelling counts.
    fn token_at(
        &mut self,
        text: &[u8],
        start: usize,
    ) -> Result<Option<(usize, &'static str)>, GaveUp> {
        let mut found: Option<(usize, &'static str)> = None;
        for at in 0..self.tokens.len() {
            let token = self.tokens[at];
            if let Some(end) = self.spelling_end(token.text, text, start)? {
                if found.is_none_or(|(longest, _)| end > longest) {
                    found = Some((end, token.stand_in));
                }
            }
        }
        Ok(found)
    }

    /// Where the spelling of `token` that starts at `start` ends, if `text`
    /// has one there: the longest, if it has several.
    fn spelling_end(
        &mut self,
        token: &[u8],
        text: &[u8],
        start: usize,
    ) -> Result<Option<usize>, GaveUp> {
        // The places the next byte of the token may start at. There are
        // several where the text reads in more than one way, as `%2541` does:
        // a `%` that was encoded and then `41`, or an `A` encoded twice.
        let mut places = [start; MOST_READINGS];
        let mut count = 1;

        for &byte in token {
            let mut next = [0; MOST_READINGS];
            let mut next_count = 0;
            for &at in &places[..count] {
                let Some(left) = self.comparisons_left.checked_sub(1) else {
                    self.gave_up = true;
                    return Err(GaveUp);
                };
                self.comparisons_left = left;
                for layers in 0..=ENCODING_LAYERS {
                    let found = read(text, at, layers).filter(|&(read, _)| read == byte);
                    let Some((_, after)) = found else {
                        continue;
                    };
                    if next[..next_count].contains(&after) {
                        continue;
                    }
                    if next_count == MOST_READINGS {
                        // More readings than are followed.
                        self.comparisons_left = 0;
                        self.gave_up = true;
                        return Err(GaveUp);
                    }
                    next[next_count] = after;
                    next_count += 1;
                }
            }
            if next_count == 0 {
                return Ok(None);
            }
            (places, count) = (next, next_count);
        }
        Ok(places[..count].iter().copied().max())
    }
}

/// Reads the byte at `at` through `layers` layers of percent-encoding.
/// Returns it with the place the next byte starts at.
fn read(text: &[u8], at: usize, layers: usize) -> Option<(u8, usize)> {
    fn hex(digit: u8) -> Option<u8> {
        char::from(digit)
            .to_digit(16)
            .and_then(|value| u8::try_from(value).ok())
    }

    let Some(inner) = layers.checked_sub(1) else {
        return text.get(at).map(|&byte| (byte, at + 1));
    };
    let (first, after) = read(text, at, inner)?;
    if first == b'%' {
        let encoded = read(text, after, inner).and_then(|(high, between)| {
            let (low, end) = read(text, between, inner)?;
            Some((hex(high)?, hex(low)?, end))
        });
        if let Some((high, low, end)) = encoded {
            return Some((high << 4 | low, end));
        }
    }
    Some((first, after))
}

impl fmt::Debug for ApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        /// Stands for a wait whose length is not shown.
        struct Hidden;

        impl fmt::Debug for Hidden {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("Some(..)")
            }
        }

        let retry_after: &dyn fmt::Debug = match self.retry_after {
            Some(_) => &Hidden,
            None => &None::<()>,
        };
        formatter
            .debug_struct("ApiError")
            .field("operation", &self.operation.id())
            .field("status", &self.status)
            .field("message", &self.message)
            .field("status_name", &self.status_name)
            .field("reasons", &self.reasons)
            .field("retry_after", retry_after)
            .finish()
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "Google Play Developer API answered {}",
            self.status
        )?;
        if let Some(reason) = self.reason() {
            write!(formatter, " ({reason})")?;
        }
        if !self.message.is_empty() {
            write!(formatter, ": {}", self.message)?;
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Envelope {
    error: Body,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Body {
    message: Option<String>,
    status: Option<String>,
    errors: Vec<ErrorReason>,
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use jiff::Timestamp;

    use super::{
        ACCESS_TOKEN, ApiError, Blotter, KEPT_BYTES, PURCHASE_TOKEN as BLOTTED_OUT, REFUND_TOKEN,
        Secret, retry_after_header,
    };
    use crate::client::methods;

    /// The error a fetch of the purchase `purchase_token` gets from a
    /// response with `body` and the `Retry-After` header `retry_after`, with
    /// the access token `access_token`.
    fn error_of(body: &str, retry_after: Option<&str>, purchase_token: &str) -> ApiError {
        ApiError::from_response(
            &methods::SUBSCRIPTIONS_V2_GET,
            503,
            body.as_bytes(),
            retry_after.map(str::as_bytes),
            Timestamp::UNIX_EPOCH,
            &mut Blotter::new(purchase_token, "ya29.ACC3SS"),
        )
    }

    #[test]
    fn reads_the_ways_to_say_how_long_to_wait() {
        let now: Timestamp = "2026-12-18T00:00:00Z".parse().unwrap();

        for (value, expected) in [
            ("7", Some(Duration::from_secs(7))),
            (" 120 ", Some(Duration::from_secs(120))),
            (
                "99999999999999999999999",
                Some(Duration::from_secs(u64::MAX)),
            ),
            (
                "Fri, 18 Dec 2026 00:00:30 GMT",
                Some(Duration::from_secs(30)),
            ),
            ("Thu, 17 Dec 2026 23:00:00 GMT", Some(Duration::ZERO)),
            // The obsolete forms of an HTTP date.
            ("Friday, 18-Dec-26 00:00:30 GMT", None),
            ("Fri Dec 18 00:00:30 2026", None),
            ("-1", None),
            ("1.5", None),
            ("", None),
        ] {
            assert_eq!(retry_after_header(value, now), expected, "{value:?}");
        }
    }

    #[test]
    fn keeps_no_wait_that_spells_a_token_of_the_request() {
        let retry_info = |delay: &str| {
            format!(
                r#"{{"error":{{"code":503,"details":[
                    {{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"{delay}"}}
                ]}}}}"#
            )
        };

        let from_the_header = error_of("{}", Some("123456789"), "123456789");
        let from_the_details = error_of(&retry_info("123456789s"), None, "123456789s");
        // A header that spells the token leaves the details to say.
        let instead_of_the_header = error_of(&retry_info("2s"), Some("123456789"), "123456789");
        let otherwise = error_of(&retry_info("2s"), Some("1"), "PURCH4SE");

        assert_eq!(from_the_header.retry_after, None);
        assert_eq!(from_the_details.retry_after, None);
        assert_eq!(
            instead_of_the_header.retry_after,
            Some(Duration::from_secs(2))
        );
        assert_eq!(otherwise.retry_after, Some(Duration::from_secs(1)));
        for error in [&from_the_header, &from_the_details] {
            let shown = format!("{error:?}");
            assert!(!shown.contains("123456789"), "{shown}");
        }
    }

    #[test]
    fn debug_output_does_not_show_how_long_to_wait() {
        // The text is not the token, and yet `Debug` writes it as the token,
        // with a precision or without one.
        let body = r#"{"error":{"code":503,"details":[
            {"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"123456789.000000s"}
        ]}}"#;

        let error = error_of(body, None, "123456789.000s");

        assert_eq!(error.retry_after, Some(Duration::from_secs(123_456_789)));
        for shown in [
            format!("{error:?}"),
            format!("{error:.3?}"),
            format!("{error:#?}"),
        ] {
            assert!(!shown.contains("123456789"), "{shown}");
            assert!(shown.contains("retry_after: Some(..)"), "{shown}");
        }
        let without = error_of("{}", None, "PURCH4SE");
        assert!(format!("{without:?}").contains("retry_after: None"));
    }

    #[test]
    fn finds_a_retry_info_among_details_of_other_shapes() {
        let body = r#"{"error":{"code":429,"details":[
            "a text",
            7,
            ["a", "list"],
            {"@type":"type.googleapis.com/google.rpc.ErrorInfo","retryDelay":7,"metadata":{"n":1e400}},
            {"@type":"type.googleapis.com/google.rpc.Help","links":{"$serde_json::private::RawValue":"x"}},
            {"@type":["not", "a", "text"],"retryDelay":"9s"},
            {"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"3s"}
        ]}}"#;

        let error = error_of(body, None, "PURCH4SE");

        assert_eq!(error.retry_after, Some(Duration::from_secs(3)));
    }

    #[test]
    fn a_domain_or_reason_of_another_detail_costs_nothing() {
        for other in [
            r#"{"@type":"type.googleapis.com/google.rpc.Help","domain":1e400}"#,
            r#"{"@type":"type.googleapis.com/google.rpc.Help","reason":1e400}"#,
            r#"{"reason":1e400,"@type":"type.googleapis.com/google.rpc.Help"}"#,
            r#"{"domain":1e400,"reason":1e400}"#,
        ] {
            let body = format!(
                r#"{{"error":{{"code":429,"details":[
                    {other},
                    {{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"RATE_LIMIT_EXCEEDED"}},
                    {{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"3s"}}
                ]}}}}"#
            );

            let error = error_of(&body, None, "PURCH4SE");

            assert_eq!(error.retry_after, Some(Duration::from_secs(3)), "{other}");
            assert_eq!(error.reason(), Some("RATE_LIMIT_EXCEEDED"), "{other}");
        }
    }

    #[test]
    fn reads_what_an_error_info_names_wherever_its_type_stands() {
        for info in [
            r#"{"reason":"RATE_LIMIT_EXCEEDED","domain":"googleapis.com","@type":"type.googleapis.com/google.rpc.ErrorInfo"}"#,
            r#"{"domain":"googleapis.com","@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"RATE_LIMIT_EXCEEDED"}"#,
        ] {
            let body = format!(
                r#"{{"error":{{"code":403,"status":"PERMISSION_DENIED","details":[
                    {{"reason":"OF_ANOTHER_TYPE","@type":"type.googleapis.com/google.rpc.Help"}},
                    {info}
                ]}}}}"#
            );

            let mut error = error_of(&body, None, "PURCH4SE");
            error.status = 403;

            assert_eq!(error.reasons.len(), 1, "{info}");
            assert_eq!(error.reason(), Some("RATE_LIMIT_EXCEEDED"), "{info}");
            let domain = error.reasons[0].domain.as_deref();
            assert_eq!(domain, Some("googleapis.com"), "{info}");
            assert!(error.is_retryable(), "{info}");
            assert!(!error.is_permission_denied(), "{info}");
        }
    }

    #[test]
    fn a_number_serde_json_cannot_hold_in_the_names_or_the_wait_costs_only_those() {
        let error = |names: &str, delay: &str| {
            let body = format!(
                r#"{{"error":{{"code":429,"details":[
                    {{"@type":"type.googleapis.com/google.rpc.ErrorInfo",{names}}},
                    {{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":{delay}}}
                ]}}}}"#
            );
            error_of(&body, None, "PURCH4SE")
        };

        for names in [r#""domain":1e400"#, r#""reason":1e400"#] {
            let error = error(names, r#""3s""#);
            assert_eq!(error.retry_after, Some(Duration::from_secs(3)), "{names}");
            assert!(error.reasons.is_empty(), "{names}");
        }

        let error = error(r#""reason":"RATE_LIMIT_EXCEEDED""#, "1e400");
        assert_eq!(error.retry_after, None);
        assert_eq!(error.reason(), Some("RATE_LIMIT_EXCEEDED"));
    }

    #[test]
    fn a_number_serde_json_cannot_hold_where_a_type_or_delay_stands_costs_only_the_wait() {
        for entry in [
            "1e400",
            r#"{"@type":1e400}"#,
            r#"{"@type":"type.googleapis.com/google.rpc.Help","retryDelay":1e400}"#,
        ] {
            let body = format!(
                r#"{{"error":{{"code":429,"message":"slow down","status":"RESOURCE_EXHAUSTED","details":[
                    {entry},
                    {{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"3s"}}
                ]}}}}"#
            );

            let error = error_of(&body, None, "PURCH4SE");

            assert_eq!(error.retry_after, None, "{entry}");
            assert_eq!(error.message, "slow down", "{entry}");
            assert_eq!(error.status_name.as_deref(), Some("RESOURCE_EXHAUSTED"));
        }
    }

    #[test]
    fn details_it_cannot_read_leave_the_rest_of_the_error_as_it_was() {
        // A number serde_json cannot hold, and nesting deeper than it reads.
        let deep = format!("{}1{}", "[".repeat(200), "]".repeat(200));
        for details in [
            "[{\"n\":1e400}]".to_owned(),
            deep,
            "\"not a list\"".to_owned(),
        ] {
            let body = format!(
                r#"{{"error":{{"code":503,"message":"refused ya29.ACC3SS and PURCH4\/SE","status":"UNAVAILABLE","details":{details}}}}}"#
            );

            let error = error_of(&body, None, "PURCH4/SE");

            assert_eq!(
                error.message,
                format!("refused {ACCESS_TOKEN} and {BLOTTED_OUT}"),
                "{details}"
            );
            assert_eq!(error.status_name.as_deref(), Some("UNAVAILABLE"));
            assert_eq!(error.retry_after, None);
        }
    }

    /// What is left of one text when the purchase token `token` is blotted
    /// out of it.
    fn blot_out(text: &str, token: &str) -> String {
        Blotter::new(token, "").blot(text)
    }

    #[test]
    fn blots_out_both_tokens_of_a_request() {
        let mut blotter = Blotter::new("PURCH4SE", "ya29.ACC3SS");

        let kept = blotter.blot(
            "GET /tokens/PURCH4SE with Authorization: Bearer ya29.ACC3SS, \
             or ya29%2EACC3SS, was refused",
        );

        assert_eq!(
            kept,
            format!(
                "GET /tokens/{BLOTTED_OUT} with Authorization: Bearer {ACCESS_TOKEN}, \
                 or {ACCESS_TOKEN}, was refused"
            )
        );
    }

    #[test]
    fn blots_out_a_refund_token_as_it_is_and_as_json_spells_it_once_or_twice() {
        let secret = Secret::RefundToken {
            token: r#"R3F"UND\T0K3N"#,
            in_json: [r#"R3F\"UND\\T0K3N"#, r#"R3F\\\"UND\\\\T0K3N"#],
        };
        let mut blotter = Blotter::for_request(secret, ["ya29.ACC3SS"]);

        // The token as it is, as a quoted request body spells it, and as a
        // JSON text that quotes that body spells it.
        let kept = blotter
            .blot(r#"<R3F"UND\T0K3N> <R3F\"UND\\T0K3N> <R3F\\\"UND\\\\T0K3N> <ya29.ACC3SS>"#);

        assert_eq!(
            kept,
            format!("<{REFUND_TOKEN}> <{REFUND_TOKEN}> <{REFUND_TOKEN}> <{ACCESS_TOKEN}>")
        );
    }

    #[test]
    fn quotes_a_body_in_another_format_unless_a_token_went_out_in_the_body() {
        // However the server wrote the token it repeats.
        let body =
            br#"{"message":"cannot take {\u0022pendingRefundToken\u0022:\u0022R3F\/UND\u0022}"}"#;
        let refund_token = Secret::RefundToken {
            token: "R3F/UND",
            in_json: ["R3F/UND", "R3F/UND"],
        };

        let of_a_review = ApiError::from_response(
            &methods::ORDERS_REVIEW_REFUND,
            502,
            body,
            None,
            Timestamp::UNIX_EPOCH,
            &mut Blotter::for_request(refund_token, [""]),
        );
        let of_a_fetch = ApiError::from_response(
            &methods::SUBSCRIPTIONS_V2_GET,
            502,
            b"<html>Bad Gateway</html>",
            None,
            Timestamp::UNIX_EPOCH,
            &mut Blotter::for_request(Secret::PurchaseToken("PURCH4SE"), [""]),
        );
        let of_an_order = ApiError::from_response(
            &methods::ORDERS_GET,
            502,
            b"<html>Bad Gateway</html>",
            None,
            Timestamp::UNIX_EPOCH,
            &mut Blotter::for_request(Secret::None, [""]),
        );

        assert_eq!(
            (of_a_review.status, of_a_review.message.as_str()),
            (502, "")
        );
        assert_eq!(of_a_fetch.message, "<html>Bad Gateway</html>");
        assert_eq!(of_an_order.message, "<html>Bad Gateway</html>");
    }

    #[test]
    fn searches_for_one_spelling_of_a_refund_token_that_json_leaves_as_it_is() {
        let secret = Secret::RefundToken {
            token: "R3FUND-T0K3N",
            in_json: ["R3FUND-T0K3N", "R3FUND-T0K3N"],
        };
        let mut blotter = Blotter::for_request(secret, [""]);

        assert_eq!(
            blotter.blot("the review for R3FUND-T0K3N came too late"),
            format!("the review for {REFUND_TOKEN} came too late")
        );
        assert_eq!(
            blotter
                .tokens
                .iter()
                .filter(|token| !token.text.is_empty())
                .count(),
            1
        );
    }

    #[test]
    fn blots_out_the_longer_of_two_tokens_spelled_at_one_place() {
        // One token is the beginning of the other.
        let mut blotter = Blotter::new("T0K3N", "T0K3N-AND-MORE");

        assert_eq!(
            blotter.blot("<T0K3N-AND-MORE> <T0K3N>"),
            format!("<{ACCESS_TOKEN}> <{BLOTTED_OUT}>")
        );
    }

    #[test]
    fn blots_out_a_token_spelled_inside_the_other_under_the_name_of_the_outer_one() {
        let mut blotter = Blotter::new("XYZ", "abcXYZdef");

        assert_eq!(
            blotter.blot("<abcXYZdef> <XYZ>"),
            format!("<{ACCESS_TOKEN}> <{BLOTTED_OUT}>")
        );
    }

    #[test]
    fn blots_out_all_of_two_tokens_whose_spellings_overlap() {
        // The end of one token is the beginning of the other, and the text
        // spells them over each other. Whichever begins first, nothing of
        // the other is left behind it.
        let text = "<abcXYZdef> <abc%58%59Zdef>";

        assert_eq!(
            Blotter::new("XYZdef", "abcXYZ").blot(text),
            format!("<{ACCESS_TOKEN}> <{ACCESS_TOKEN}>")
        );
        assert_eq!(
            Blotter::new("abcXYZ", "XYZdef").blot(text),
            format!("<{BLOTTED_OUT}> <{BLOTTED_OUT}>")
        );
    }

    #[test]
    fn blots_out_all_of_a_token_whose_spellings_overlap() {
        assert_eq!(blot_out("<ABABAB> <AB>", "ABAB"), "<[purchase token]> <AB>");
        assert_eq!(blot_out("<AAAAAAA>", "AAA"), "<[purchase token]>");
    }

    #[test]
    fn blots_out_every_spelling_of_the_token_and_nothing_else() {
        let token = "53CR3T/T0K3N";
        let cases = [
            // As it is.
            ("at tokens/53CR3T/T0K3N.", "at tokens/[purchase token]."),
            // As it is written in a request path, in either case.
            ("at 53CR3T%2FT0K3N.", "at [purchase token]."),
            ("at 53CR3T%2fT0K3N.", "at [purchase token]."),
            // Between `%` signs, the first of which reads as `%53` together
            // with the first two characters of the token.
            ("%53CR3T%2FT0K3N%", "%[purchase token]%"),
            // More encoded than it has to be, and encoded twice.
            ("at %353CR3%54%2f%540K3N.", "at [purchase token]."),
            ("at 53CR3T%252FT0K3N.", "at [purchase token]."),
            ("at 53CR3T%25%32%46T0K3N.", "at [purchase token]."),
            // Twice in one text.
            (
                "53CR3T/T0K3N as 53CR3T%2FT0K3N",
                "[purchase token] as [purchase token]",
            ),
            // The rest of the text is not decoded.
            (
                "53CR3T%2FT0K3N line%0Abreak 100%25",
                "[purchase token] line%0Abreak 100%25",
            ),
            // No token.
            ("bad value %7B, 53CR3T only", "bad value %7B, 53CR3T only"),
        ];

        for (text, expected) in cases {
            assert_eq!(blot_out(text, token), expected, "{text}");
        }
    }

    #[test]
    fn blots_out_a_token_that_holds_a_percent_sign() {
        let token = "a%41b";

        // As it is, written in a request path, and encoded twice.
        for text in ["<a%41b>", "<a%2541b>", "<a%252541b>"] {
            assert_eq!(blot_out(text, token), "<[purchase token]>", "{text}");
        }
        assert_eq!(blot_out("<aAb>", token), "<aAb>");

        // A text with more than one reading. Read as it is, `%25` is the
        // whole token. Read as an encoded `%`, it is only the first byte of
        // one, and the longer spelling is the one to replace.
        assert_eq!(blot_out("<100%25>", "100%25"), "<[purchase token]>");
        assert_eq!(blot_out("<%25>", "%25"), "<[purchase token]>");
        assert_eq!(blot_out("<%2525>", "%25"), "<[purchase token]>");
        assert_eq!(blot_out("<%25252525>", "%2525"), "<[purchase token]>");
    }

    /// A small generator with a fixed seed, so that a failure can be
    /// reproduced.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 % sides as u64).unwrap()
        }

        fn text(&mut self, alphabet: &[u8], longest: usize) -> String {
            (0..self.roll(longest + 1))
                .map(|_| char::from(alphabet[self.roll(alphabet.len())]))
                .collect()
        }

        /// Percent-encodes some of the bytes of `text`, in either case.
        fn encoded(&mut self, text: &str) -> String {
            text.bytes()
                .map(|byte| match self.roll(3) {
                    0 => format!("%{byte:02x}"),
                    1 => format!("%{byte:02X}"),
                    _ => char::from(byte).to_string(),
                })
                .collect()
        }
    }

    #[test]
    fn finds_every_spelling_of_tokens_made_to_be_hard_to_read() {
        // Percent signs and hex digits, so that tokens, their spellings and
        // the text around them run into each other in every way.
        const ALPHABET: &[u8] = b"%25aAfF4/1";
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15);

        for _ in 0..50_000 {
            let token = format!("{}{}", dice.text(ALPHABET, 5), dice.text(ALPHABET, 1));
            if token.is_empty() {
                continue;
            }
            let once = dice.encoded(&token);
            let spelling = if dice.roll(2) == 0 {
                once
            } else {
                dice.encoded(&once)
            };
            let text = format!(
                "{}{spelling}{}",
                dice.text(ALPHABET, 4),
                dice.text(ALPHABET, 4)
            );

            let kept = blot_out(&text, &token).replace(BLOTTED_OUT, "\u{0}");

            assert!(
                !kept.contains(&spelling),
                "the token {token:?}, spelled {spelling:?} in {text:?}, is still in {kept:?}"
            );
        }
    }

    #[test]
    fn blots_out_two_tokens_that_overlap_however_they_are_spelled() {
        let mut dice = Dice(0x2545_F491_4F6C_DD1D);

        for _ in 0..20_000 {
            // Letters that are not hex digits, and other ones for each part,
            // so that the text spells the tokens where it is built to and
            // nowhere else.
            let head = format!("q{}", dice.text(b"qr", 2));
            let shared = format!("s{}", dice.text(b"st", 2));
            let tail = format!("u{}", dice.text(b"uv", 2));
            let first = format!("{head}{shared}");
            let second = format!("{shared}{tail}");
            let once = dice.encoded(&format!("{head}{shared}{tail}"));
            let spelling = if dice.roll(2) == 0 {
                once
            } else {
                dice.encoded(&once)
            };
            let text = format!("<{spelling}>");

            // The stretch goes by the name of the token that begins it,
            // whichever of the two that is.
            assert_eq!(
                Blotter::new(&first, &second).blot(&text),
                format!("<{BLOTTED_OUT}>"),
                "{first:?} and {second:?} in {text:?}"
            );
            assert_eq!(
                Blotter::new(&second, &first).blot(&text),
                format!("<{ACCESS_TOKEN}>"),
                "{second:?} and {first:?} in {text:?}"
            );
        }
    }

    #[test]
    fn leaves_the_text_alone_when_the_token_is_empty() {
        assert_eq!(blot_out("nothing to hide", ""), "nothing to hide");
    }

    #[test]
    fn blots_out_a_token_the_cut_of_a_long_text_falls_in() {
        for (token, kept_of_the_spelling, text) in [
            // The cut falls between two characters of the token.
            ("S3CR3T/T0K3N", 5, "S3CR3T/T0K3N and more"),
            // It falls inside the encoding of one.
            ("S3CR3T/T0K3N", 5, "S3C%523T%2FT0K3N and more"),
            // It falls inside the encoding of a `%` that the token holds.
            ("S3CR3T%Z", 8, "S3CR3T%25Z and more"),
        ] {
            let filler = "x".repeat(KEPT_BYTES - kept_of_the_spelling);

            let kept = blot_out(&format!("{filler}{text}"), token);

            assert_eq!(kept, format!("{filler}{BLOTTED_OUT}"), "{text}");
        }
    }

    #[test]
    fn keeps_text_that_only_begins_like_the_token() {
        // At the cut: `%Z` encodes nothing, so this is not the token.
        let filler = "x".repeat(KEPT_BYTES - 8);
        let kept = blot_out(&format!("{filler}S3CR3T%ZZZ"), "S3CR3T/Z");
        assert_eq!(kept, format!("{filler}S3CR3T%Z"));

        // At the end of a text that is not cut.
        assert_eq!(blot_out("costs S3", "S3CR3T/T0K3N"), "costs S3");
    }

    #[test]
    fn cuts_a_long_text_between_characters() {
        let text = "é".repeat(KEPT_BYTES);

        let kept = blot_out(&text, "TOKEN");

        assert!(kept.len() <= KEPT_BYTES);
        assert!(kept.chars().all(|character| character == 'é'));
    }

    #[test]
    fn gives_up_on_a_text_that_almost_spells_a_long_token() {
        let token = format!("{}b", "a".repeat(100_000));
        let text = "a".repeat(1_000_000);
        let mut blotter = Blotter::new(&token, "");

        // Nothing of the text was searched to the end, so nothing is kept.
        assert_eq!(blotter.blot(&text), "");
        assert!(blotter.gave_up());
    }

    #[test]
    fn gives_up_on_a_response_whose_texts_take_too_much_work() {
        // Every place in every text spells most of the token before it turns
        // out not to spell it.
        let token = format!("{}B", "A".repeat(KEPT_BYTES - 1));
        let text = "A".repeat(KEPT_BYTES);
        let mut blotter = Blotter::new(&token, "");

        let kept: Vec<String> = (0..1000).map(|_| blotter.blot(&text)).collect();

        assert!(blotter.gave_up());
        // The first text keeps what was searched before that. The rest of
        // it, and the texts after it, are left out.
        assert!(!kept[0].is_empty() && kept[0].len() < text.len());
        assert!(text.starts_with(&kept[0]));
        assert!(kept[1..].iter().all(String::is_empty));
    }

    #[test]
    fn gives_up_between_characters() {
        let token = format!("{}B", "A".repeat(KEPT_BYTES - 1));
        let mut gave_up_among_the_wide_characters = false;

        // The two runs of `A` use up nearly all the comparisons, the second
        // one a different share each time, so that the search is given up
        // at a different place among the characters that follow.
        for second_run in 0..=24 {
            let text = format!(
                "{}가{}{}",
                "A".repeat(445),
                "A".repeat(second_run),
                "가".repeat(150)
            );
            let mut blotter = Blotter::new(&token, "");

            let kept = blotter.blot(&text);

            // What is kept is the beginning of the text, up to the end of a
            // character.
            assert!(text.starts_with(&kept), "{second_run}: {kept:?}");
            gave_up_among_the_wide_characters |=
                blotter.gave_up() && kept.ends_with("가가") && kept.len() < text.len();
        }
        assert!(gave_up_among_the_wide_characters);
    }

    #[test]
    fn keeps_nothing_after_a_spelling_it_could_not_search_for_overlaps() {
        // Every place inside the spelling spells most of the token once more
        // before it turns out not to. That takes more comparisons than there
        // are, so the search for a spelling that reaches further is given up.
        let token = format!("{}B", "A".repeat(600));
        let mut blotter = Blotter::new(&token, "");

        let kept = blotter.blot(&format!("the token {token} is not valid"));

        assert_eq!(kept, format!("the token {BLOTTED_OUT}"));
        assert!(blotter.gave_up());
    }

    #[test]
    fn keeps_an_identifier_whole_or_not_at_all() {
        let token = format!("{}B", "A".repeat(KEPT_BYTES - 1));
        let mut blotter = Blotter::new(&token, "");

        let searched = blotter.blot_whole(Some("backendError".to_owned()));
        // The search is given up in this one.
        let half_searched = blotter.blot_whole(Some("A".repeat(KEPT_BYTES)));
        let not_searched = blotter.blot_whole(Some("backendError".to_owned()));

        assert_eq!(searched.as_deref(), Some("backendError"));
        assert_eq!(half_searched, None);
        assert_eq!(not_searched, None);
        assert_eq!(blotter.blot_whole(None), None);
    }

    #[test]
    fn does_not_give_up_on_a_response_of_ordinary_size() {
        let token = "S3CR3T-T0K3N.".repeat(15);
        let text = format!(
            "{}The purchase token {token} is no longer valid.",
            "Lorem ipsum dolor sit amet. ".repeat(25)
        );
        let mut blotter = Blotter::new(&token, "");

        for _ in 0..20 {
            let kept = blotter.blot(&text);

            assert!(
                kept.ends_with("The purchase token [purchase token] is no longer valid."),
                "{kept}"
            );
        }
        assert!(!blotter.gave_up());
    }

    #[test]
    fn does_not_give_up_on_a_response_of_ordinary_size_that_holds_both_tokens() {
        let purchase_token = "S3CR3T-T0K3N.".repeat(15);
        let access_token = format!("ya29.{}", "ACC3SS-T0K3N_".repeat(18));
        let text = format!(
            "{}The purchase token {purchase_token} is not for the holder of {access_token}.",
            "Lorem ipsum dolor sit amet. ".repeat(15)
        );
        assert!(text.len() < KEPT_BYTES, "{}", text.len());
        let mut blotter = Blotter::new(&purchase_token, &access_token);

        for _ in 0..20 {
            let kept = blotter.blot(&text);

            assert!(
                kept.ends_with(
                    "The purchase token [purchase token] is not for the holder of [access token]."
                ),
                "{kept}"
            );
        }
        assert!(!blotter.gave_up());
    }
}
