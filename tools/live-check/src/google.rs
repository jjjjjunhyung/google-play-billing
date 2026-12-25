//! The checker's own requests to Google: the same resources the crate
//! fetches, as the bytes Google sent, and the notifications a Pub/Sub
//! subscription holds.

use std::fmt;
use std::time::Duration;

use gcp_auth::TokenProvider;
use reqwest::{Method, Url};
use serde_json::{Value, json};

use crate::config::{Config, Credentials};

const PUBSUB_SCOPE: &str = "https://www.googleapis.com/auth/pubsub";
const TIMEOUT: Duration = Duration::from_secs(30);
/// The longest lease Pub/Sub gives on a message.
pub const LONGEST_LEASE: u32 = 600;

/// Google's names for the status of an error response. A name that is not
/// one of these is not printed.
const STATUS_NAMES: &[&str] = &[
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

/// The reasons Google gives for an error that say something about a run. A
/// reason that is not one of these is not printed.
const REASONS: &[&str] = &[
    // Those of an `ErrorInfo`, as `google.api.ErrorReason` lists them.
    "ACCESS_TOKEN_EXPIRED",
    "ACCESS_TOKEN_SCOPE_INSUFFICIENT",
    "ACCOUNT_STATE_INVALID",
    "CREDENTIALS_MISSING",
    "IAM_PERMISSION_DENIED",
    "RATE_LIMIT_EXCEEDED",
    "RESOURCE_QUOTA_EXCEEDED",
    "SERVICE_DISABLED",
    // Those of the error list.
    "accessNotConfigured",
    "applicationNotFound",
    "authError",
    "backendError",
    "badRequest",
    "concurrentUpdate",
    "developerDoesNotOwnApplication",
    "failedPrecondition",
    "forbidden",
    "insufficientPermissions",
    "internalError",
    "invalid",
    "invalidPurchaseState",
    "invalidValue",
    "notFound",
    "permissionDenied",
    "prepaidSubscriptionNotSupported",
    "productNotOwnedByUser",
    "projectNotLinked",
    "purchaseTokenDoesNotMatchPackageName",
    "purchaseTokenDoesNotMatchProductId",
    "purchaseTokenDoesNotMatchSubscriptionId",
    "purchaseTokenMismatch",
    "purchaseTokenNoLongerValid",
    "purchaseTokenNotFound",
    "quotaExceeded",
    "rateLimitExceeded",
    "required",
    "subscriptionExpired",
    "subscriptionInvalidArgument",
    "subscriptionNoLongerAvailable",
    "subscriptionPurchaseNoLongerAvailable",
    "unauthorized",
    "unsupportedIabType",
    "userInsufficientPermission",
    "userRateLimitExceeded",
];

/// Google's name for an error status, if `name` is one.
pub fn status_name(name: &str) -> Option<&'static str> {
    STATUS_NAMES.iter().copied().find(|known| *known == name)
}

/// A reason Google gives for an error, if `reason` is one that is printed.
pub fn reason_name(reason: &str) -> Option<&'static str> {
    REASONS.iter().copied().find(|known| *known == reason)
}

/// Why a request of the checker's own gave no body.
///
/// It leaves out the URL, the body and the text of the error underneath:
/// each can hold a purchase token or a piece of the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// No access token could be obtained.
    Token,
    /// The request could not be sent, or the answer could not be read.
    Transport,
    /// The request took too long.
    TimedOut,
    /// Google answered with an error status, and maybe its name for it or,
    /// without a name, the reason.
    Status(u16, Option<&'static str>),
    /// The answer was not JSON.
    NotJson,
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Token => formatter.write_str("no access token"),
            Self::Transport => formatter.write_str("the request failed"),
            Self::TimedOut => formatter.write_str("the request timed out"),
            Self::Status(code, Some(name)) => write!(formatter, "HTTP {code} {name}"),
            Self::Status(code, None) => write!(formatter, "HTTP {code}"),
            Self::NotJson => formatter.write_str("the answer is not JSON"),
        }
    }
}

enum Tokens {
    Fixed(String),
    Account(Box<gcp_auth::CustomServiceAccount>),
}

/// A message a pull handed out.
#[derive(Debug, Clone)]
pub struct Received {
    /// Names this delivery of the message to Pub/Sub: it renews the lease
    /// on the message, or ends it.
    pub ack_id: String,
    /// The message as Pub/Sub wrote it.
    pub message: Value,
    /// Whether Pub/Sub counts the deliveries of the message, which it does
    /// for a subscription with a dead-letter policy.
    pub counted: bool,
}

/// Sends the checker's own requests.
pub struct Raw {
    http: reqwest::Client,
    tokens: Tokens,
    api: Url,
    pubsub: Url,
    package_name: String,
}

impl Raw {
    /// Sets up the requests for the app and the credentials of `config`.
    pub fn new(config: &Config) -> Result<Self, String> {
        let tokens = match &config.credentials {
            Credentials::AccessToken(token) => Tokens::Fixed(token.clone()),
            // The error of `gcp_auth` can quote the key, so it is not passed on.
            Credentials::ServiceAccountKey(key) => Tokens::Account(Box::new(
                gcp_auth::CustomServiceAccount::from_json(key)
                    .map_err(|_| "the service account key cannot be read".to_owned())?,
            )),
        };
        let http = reqwest::Client::builder()
            .build()
            .map_err(|_| "the HTTP client cannot be built".to_owned())?;
        Ok(Self {
            http,
            tokens,
            api: base(&config.api_base_url, "GPB_API_BASE_URL")?,
            pubsub: base(&config.pubsub_base_url, "GPB_PUBSUB_BASE_URL")?,
            package_name: config.package_name.clone(),
        })
    }

    /// The URL of a resource of the app, whose path under the app is
    /// `segments`.
    pub fn app_url(&self, segments: &[&str]) -> Url {
        let mut url = self.api.clone();
        url.path_segments_mut()
            .expect("the base URL was checked to take a path")
            .pop_if_empty()
            .extend([
                "androidpublisher",
                "v3",
                "applications",
                self.package_name.as_str(),
            ])
            .extend(segments);
        url
    }

    /// Fetches a resource and returns the bytes of it.
    pub async fn get(&self, url: Url) -> Result<Vec<u8>, Failure> {
        self.send(Method::GET, url, None, TIMEOUT).await
    }

    /// Fetches the settings of a subscription.
    pub async fn subscription(&self, subscription: &str) -> Result<Value, Failure> {
        let mut url = self.pubsub.clone();
        url.path_segments_mut()
            .expect("the base URL was checked to take a path")
            .pop_if_empty()
            .push("v1")
            .extend(subscription.split('/'));
        let settings = self.send(Method::GET, url, None, TIMEOUT).await?;
        serde_json::from_slice(&settings).map_err(|_| Failure::NotJson)
    }

    /// Asks a subscription for messages, and waits up to `wait` for the
    /// first one. No message within that time is an empty answer.
    pub async fn pull(&self, subscription: &str, wait: Duration) -> Result<Vec<Received>, Failure> {
        let url = self.pubsub_url(subscription, "pull");
        let body = json!({"maxMessages": 100});
        let answer = match self.send(Method::POST, url, Some(body), wait).await {
            Ok(answer) => answer,
            Err(Failure::TimedOut) => return Ok(Vec::new()),
            Err(failure) => return Err(failure),
        };
        // An answer without messages may be an empty object or nothing.
        if answer.iter().all(u8::is_ascii_whitespace) {
            return Ok(Vec::new());
        }
        let answer: Value = serde_json::from_slice(&answer).map_err(|_| Failure::NotJson)?;
        let received = answer
            .get("receivedMessages")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        Ok(received
            .iter()
            .filter_map(|entry| {
                Some(Received {
                    ack_id: entry.get("ackId")?.as_str()?.to_owned(),
                    message: entry.get("message")?.clone(),
                    // Zero is what a subscription that does not count writes.
                    counted: entry
                        .get("deliveryAttempt")
                        .and_then(Value::as_u64)
                        .is_some_and(|count| count > 0),
                })
            })
            .collect())
    }

    /// Sets how long Pub/Sub keeps the messages of `ack_ids` from other
    /// pulls. Zero hands them out again at once.
    pub async fn lease(
        &self,
        subscription: &str,
        ack_ids: &[String],
        seconds: u32,
    ) -> Result<(), Failure> {
        for ack_ids in ack_ids.chunks(500) {
            let url = self.pubsub_url(subscription, "modifyAckDeadline");
            let body = json!({"ackIds": ack_ids, "ackDeadlineSeconds": seconds});
            self.send(Method::POST, url, Some(body), TIMEOUT).await?;
        }
        Ok(())
    }

    fn pubsub_url(&self, subscription: &str, verb: &str) -> Url {
        let mut url = self.pubsub.clone();
        // The name was checked to be `projects/…/subscriptions/…`.
        let mut names: Vec<&str> = subscription.split('/').collect();
        let last = format!("{}:{verb}", names.pop().unwrap_or_default());
        url.path_segments_mut()
            .expect("the base URL was checked to take a path")
            .pop_if_empty()
            .push("v1")
            .extend(names)
            .push(&last);
        url
    }

    async fn send(
        &self,
        method: Method,
        url: Url,
        body: Option<Value>,
        timeout: Duration,
    ) -> Result<Vec<u8>, Failure> {
        let token = match &self.tokens {
            Tokens::Fixed(token) => token.clone(),
            // `gcp_auth` sets no limit on its request for a token.
            Tokens::Account(account) => {
                let scopes = [google_play_billing::client::SCOPE, PUBSUB_SCOPE];
                tokio::time::timeout(TIMEOUT, account.token(&scopes))
                    .await
                    .map_err(|_| Failure::Token)?
                    .map_err(|_| Failure::Token)?
                    .as_str()
                    .to_owned()
            }
        };
        let mut request = self
            .http
            .request(method, url)
            .bearer_auth(token)
            .timeout(timeout);
        if let Some(body) = body {
            request = request
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.to_string());
        }
        let response = request.send().await.map_err(failure)?;
        let status = response.status();
        let body = response.bytes().await.map_err(failure)?;
        if status.is_success() {
            Ok(body.to_vec())
        } else {
            Err(Failure::Status(status.as_u16(), status_of(&body)))
        }
    }
}

fn failure(error: reqwest::Error) -> Failure {
    if error.is_timeout() {
        Failure::TimedOut
    } else {
        Failure::Transport
    }
}

/// Google's name for the status of an error response, such as `NOT_FOUND`. The
/// Google Play Developer API gives some errors no name. What it says of those
/// is the reason, such as `userInsufficientPermission`.
fn status_of(body: &[u8]) -> Option<&'static str> {
    let body: Value = serde_json::from_slice(body).ok()?;
    let error = body.get("error")?;
    let name = error.get("status").and_then(Value::as_str);
    name.and_then(status_name)
        .or_else(|| reason_name(error.pointer("/errors/0/reason")?.as_str()?))
}

fn base(text: &str, setting: &str) -> Result<Url, String> {
    let url = Url::parse(text).map_err(|_| format!("{setting} is not a URL"))?;
    if url.cannot_be_a_base() || !matches!(url.scheme(), "http" | "https") {
        return Err(format!("{setting} is not an HTTP URL"));
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(api: &str, pubsub: &str) -> Raw {
        let credentials = Credentials::AccessToken("token".to_owned());
        Raw::new(&Config {
            api_base_url: api.to_owned(),
            pubsub_base_url: pubsub.to_owned(),
            ..Config::new("com.example.app", credentials)
        })
        .unwrap_or_else(|message| panic!("{message}"))
    }

    #[test]
    fn builds_the_url_of_a_resource_of_the_app() {
        let raw = raw(
            "https://androidpublisher.googleapis.com/",
            "https://pubsub.googleapis.com/",
        );
        assert_eq!(
            raw.app_url(&["purchases", "subscriptionsv2", "tokens", "a/b c"])
                .as_str(),
            "https://androidpublisher.googleapis.com/androidpublisher/v3/applications/com.example.app/purchases/subscriptionsv2/tokens/a%2Fb%20c"
        );
        assert_eq!(
            raw.app_url(&["orders:batchGet"]).as_str(),
            "https://androidpublisher.googleapis.com/androidpublisher/v3/applications/com.example.app/orders:batchGet"
        );
    }

    #[test]
    fn builds_the_url_of_a_pubsub_call_under_a_base_with_a_path() {
        let raw = raw("http://127.0.0.1:9/", "http://127.0.0.1:9/pubsub/");
        assert_eq!(
            raw.pubsub_url("projects/p/subscriptions/s", "pull")
                .as_str(),
            "http://127.0.0.1:9/pubsub/v1/projects/p/subscriptions/s:pull"
        );
    }

    #[test]
    fn reads_the_name_of_an_error_status_only_if_it_is_one_of_googles() {
        let body =
            br#"{"error": {"code": 404, "message": "token abc not found", "status": "NOT_FOUND"}}"#;
        assert_eq!(status_of(body), Some("NOT_FOUND"));
        assert_eq!(
            status_of(br#"{"error": {"status": "ACCOUNT_SECRET_1"}}"#),
            None
        );
        assert_eq!(
            status_of(br#"{"error": {"status": "see token abc"}}"#),
            None
        );
        assert_eq!(status_of(b"<html>"), None);
        assert_eq!(
            Failure::Status(404, Some("NOT_FOUND")).to_string(),
            "HTTP 404 NOT_FOUND"
        );
        assert_eq!(Failure::Status(500, None).to_string(), "HTTP 500");
    }

    #[test]
    fn reads_the_reason_of_an_error_without_a_name_only_if_it_is_one_of_googles() {
        let refused = |reason: &str| {
            let entry = json!({"domain": "androidpublisher", "reason": reason});
            json!({"error": {"code": 403, "message": "token abc", "errors": [entry]}}).to_string()
        };

        let known = refused("userInsufficientPermission");
        let other = refused("see token abc");

        assert_eq!(
            status_of(known.as_bytes()),
            Some("userInsufficientPermission")
        );
        assert_eq!(status_of(other.as_bytes()), None);
    }
}
