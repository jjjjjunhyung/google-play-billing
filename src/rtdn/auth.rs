//! The check of the token Pub/Sub sends with each push.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http::header::{AGE, CACHE_CONTROL, HeaderMap};
use http::{Method, Request, StatusCode};
use jiff::Timestamp;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Deserializer};
use tokio::time::Instant;

use crate::BoxError;
use crate::client::{
    Error, TimedOut, Transport, TransportError, USER_AGENT, deadline, default_transport, methods,
    trace, within,
};

/// Where Google publishes the keys it signs the tokens of pushes with: the
/// `jwks_uri` of its OpenID configuration.
const KEYS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";

/// The issuers Google's tokens name.
const ISSUERS: [&str; 2] = ["https://accounts.google.com", "accounts.google.com"];

/// How long fetching the keys may take unless the builder says otherwise.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// How far apart the clocks of Google and of this server may be, in seconds.
const LEEWAY: i64 = 60;

/// The longest token read. Google's are about a kilobyte.
const LONGEST_TOKEN: usize = 16 * 1024;

/// How soon the keys are fetched again for a token that names a key they do
/// not have. Such a token is most likely forged, and each could otherwise
/// cost a request to Google.
const REFETCH_AFTER: Duration = Duration::from_secs(60);

/// How long before they go out of date the keys are renewed, if they are kept
/// for more than twice as long.
const RENEW_AHEAD: Duration = Duration::from_secs(60 * 60);

/// How long a push waits for the keys it renews. Those it has are good for
/// longer than that.
const RENEWAL_TIMEOUT: Duration = Duration::from_secs(3);

/// How soon the keys are renewed after that failed.
const RENEW_AGAIN_AFTER: Duration = Duration::from_secs(60);

/// How long the pushes that need the keys fail at once, after a fetch ran into
/// the time limit or took this long to fail, or [`FAILURES_IN_A_ROW`] failed.
/// Each would otherwise wait as long as that fetch did, or send Google one more
/// request.
const HOLD_BACK: Duration = Duration::from_secs(10);

/// How many fetches fail before the pushes after them are held back. One that
/// failed at once may work the next moment.
const FAILURES_IN_A_ROW: u32 = 3;

/// How long the keys are kept: what is left of the `max-age` of Google's
/// answer once its `Age` is taken off, within these bounds. An answer with
/// `no-store` or `no-cache` has no time left, and one without `max-age` is
/// kept for an hour.
const KEEP_AT_LEAST: Duration = Duration::from_secs(60);
const KEEP_AT_MOST: Duration = Duration::from_secs(24 * 60 * 60);
const KEEP_BY_DEFAULT: Duration = Duration::from_secs(60 * 60);

/// Checks the token Pub/Sub sends with each push of a push subscription that
/// has authentication turned on.
///
/// Pub/Sub then puts a JSON Web Token into the `Authorization` header of
/// each push. [`verify`](Self::verify) checks that one of Google's public
/// keys signed it with RS256, that Google issued it, that its audience is
/// the one set on the subscription, that it was made for the service account
/// set there and the email of that account is verified, and that it is valid
/// now. The clocks of Google and of this server may be a minute apart.
///
/// The verifier fetches Google's public keys through its [`Transport`] and
/// keeps them for what is left of the `max-age` of Google's answer once its
/// `Age` is taken off, though for a minute at least and a day at most. An
/// answer with `no-store` or `no-cache` counts as having no time left, and
/// one without `max-age` is kept for an hour. A token that names a key it
/// does not have makes it fetch the keys again, at most once a minute.
///
/// Keys that are good for more than two hours, as Google's are, the verifier
/// renews in their last hour. When Google cannot be reached then, pushes still
/// check out until those keys run out. One push at a time renews the keys and
/// waits for three seconds at most, and after a failure another one tries a
/// minute later.
///
/// Once a fetch that a push needs has run into the time limit or taken ten
/// seconds to fail, or three in a row have failed, the pushes of the next ten
/// seconds that need one fail at once.
///
/// Cloning is cheap and the clones share the keys, so build one verifier and
/// reuse it.
///
/// Like the client, it needs a Tokio runtime with the time driver, which
/// `#[tokio::main]` turns on, for the time limit on fetching the keys. On a
/// runtime without the time driver, fetching the keys panics.
///
#[cfg_attr(feature = "reqwest", doc = "```no_run")]
#[cfg_attr(not(feature = "reqwest"), doc = "```ignore")]
/// use google_play_billing::rtdn::{PushEnvelope, PushVerifier};
///
/// # async fn example(authorization: Option<&str>, body: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
/// let verifier = PushVerifier::builder()
///     .audience("https://example.com/rtdn")
///     .service_account("rtdn-push@my-project.iam.gserviceaccount.com")
///     .build()?;
///
/// // Check the token before the body is read.
/// match verifier.verify(authorization.unwrap_or_default()).await {
///     Ok(_) => {}
///     // Not from the subscription: answer 401.
///     Err(error) if error.is_rejection() => return Ok(()),
///     // Google's keys could not be fetched: answer 503.
///     Err(error) => return Err(error.into()),
/// }
/// let notification = PushEnvelope::from_slice(body)?.notification()?;
/// # Ok(())
/// # }
/// ```
///
/// A verified token says only that Google made it for the audience and the
/// service account you set. It does not cover the body of the push, and
/// another push subscription with the same audience and service account gets
/// tokens that pass as well: give the endpoint an audience of its own if that
/// matters. Pub/Sub sends tokens up to an hour old and can deliver a message
/// more than once, so act on the purchase you fetch, and make handling the
/// same notification twice change nothing.
#[derive(Clone)]
pub struct PushVerifier {
    inner: Arc<Inner>,
}

struct Inner {
    transport: Box<dyn Transport>,
    /// A token has to be meant for one of them.
    audiences: Vec<String>,
    service_account: String,
    timeout: Duration,
    cache: Mutex<KeyCache>,
    /// Lets one push at a time fetch the keys, while the others that need them
    /// wait for what it gets.
    fetching: tokio::sync::Mutex<HoldBack>,
}

#[derive(Default)]
struct KeyCache {
    keys: Option<Arc<Keys>>,
    /// From when on they are renewed. `None` for keys that are not kept for
    /// long enough.
    renew_from: Option<Instant>,
    /// How many fetches have ended, whether they worked or not. A renewal
    /// counts only if it worked: a failed one changes nothing for the pushes
    /// that need the keys.
    fetches: u64,
    /// When the last fetch ended that was not a renewal, and whether it
    /// worked, or a renewal has since.
    last: Option<(Instant, bool)>,
}

/// Until when no push fetches the keys, because that has just failed.
#[derive(Default)]
struct HoldBack {
    until: Option<Instant>,
    /// How many fetches in a row have failed, renewals aside.
    failures: u32,
}

/// What to do for a token that names a key.
enum Plan {
    /// Check the token with these keys.
    Use(Arc<Keys>),
    /// Fetch the keys.
    Fetch,
    /// Give up, for this reason: the keys could not be fetched.
    Fail(&'static str),
}

/// Google's public keys, by their IDs.
struct Keys {
    by_id: HashMap<String, PublicKey>,
    fresh_until: Instant,
}

/// An RSA public key: its modulus and its exponent, big-endian.
struct PublicKey {
    n: Vec<u8>,
    e: Vec<u8>,
}

/// What a verified token says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PushToken {
    /// When Google issued the token.
    pub issued_at: Timestamp,
    /// When the token stops being valid.
    pub expires_at: Timestamp,
}

/// Why a push was turned away, or could not be checked.
///
/// [`is_rejection`](Self::is_rejection) tells the two apart. The messages
/// leave out the token and what it says.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PushAuthError {
    /// The push has no `Authorization` header with a `Bearer` token.
    #[error("the push has no bearer token")]
    MissingToken,
    /// The token is not a JSON Web Token signed with RS256 that names its
    /// key and says when it was issued and when it expires.
    #[error("the token of the push is malformed: {0}")]
    Malformed(&'static str),
    /// The token names a key Google does not publish.
    #[error("the token of the push names a key Google does not publish")]
    UnknownKey,
    /// The key the token names did not make its signature.
    #[error("the signature of the token of the push is not valid")]
    InvalidSignature,
    /// Google did not issue the token.
    #[error("the token of the push was not issued by Google")]
    WrongIssuer,
    /// The token is meant for another audience than the one of the
    /// subscription.
    #[error("the token of the push is meant for another audience")]
    WrongAudience,
    /// The token was made for another service account than the one of the
    /// subscription, or the email of the account is not verified.
    #[error("the token of the push is not for the service account of the subscription")]
    WrongServiceAccount,
    /// The token has expired.
    #[error("the token of the push has expired")]
    Expired,
    /// The token is not valid yet.
    #[error("the token of the push is not valid yet")]
    NotYetValid,
    /// Google's public keys could not be fetched, so the token could not be
    /// checked.
    #[error("failed to fetch Google's public keys")]
    Keys(#[source] BoxError),
}

impl PushAuthError {
    /// Whether the push was turned away: as far as the token tells, it did
    /// not come from your subscription. Answer `401 Unauthorized`.
    ///
    /// Otherwise the push could not be checked, because Google's public keys
    /// could not be fetched. Answer `503 Service Unavailable`. Pub/Sub sends a
    /// push again until an answer with a success status acknowledges it.
    pub fn is_rejection(&self) -> bool {
        !matches!(self, Self::Keys(_))
    }
}

impl PushVerifier {
    /// Starts building a verifier that fetches Google's public keys through
    /// the transport of the `reqwest` feature.
    #[cfg(feature = "reqwest")]
    pub fn builder() -> PushVerifierBuilder {
        PushVerifierBuilder::new(None)
    }

    /// Starts building a verifier that fetches Google's public keys through
    /// `transport`.
    ///
    /// In a test that can be the `test_util::PushSigner` of the `test-util`
    /// feature, which has a key of its own to sign pushes with.
    pub fn with_transport(transport: impl Transport + 'static) -> PushVerifierBuilder {
        PushVerifierBuilder::new(Some(Box::new(transport)))
    }

    /// Checks the token of a push, given the value of its `Authorization`
    /// header: `Bearer` and the token. Give an empty string when the push has
    /// no such header.
    ///
    /// Fetches Google's public keys first when it has none that are up to
    /// date, or when those it has soon will not be.
    ///
    /// # Errors
    ///
    /// A [`PushAuthError`] that [`is_rejection`](PushAuthError::is_rejection)
    /// for a push to turn away: no token, a malformed one, an unknown key, a
    /// signature that does not check out, another issuer, audience or service
    /// account, an email that is not verified, or a token outside its time.
    /// [`PushAuthError::Keys`] when Google's public keys could not be fetched,
    /// so the token could not be checked.
    ///
    /// # Panics
    ///
    /// Fetching the keys panics on a Tokio runtime without the time driver,
    /// as a request of the client does.
    pub async fn verify(&self, authorization: &str) -> Result<PushToken, PushAuthError> {
        let token = Token::parse(bearer(authorization)?)?;
        let keys = self.keys_for(&token.key_id).await?;
        let key = keys
            .by_id
            .get(&token.key_id)
            .ok_or(PushAuthError::UnknownKey)?;
        if !key.verify(token.signed, &token.signature) {
            return Err(PushAuthError::InvalidSignature);
        }
        let inner = &*self.inner;
        token.check(&inner.audiences, &inner.service_account, now_in_seconds()?)
    }

    /// Google's public keys, fetched again when they are out of date or soon
    /// will be, or when they lack the key named `key_id` and the last fetch
    /// ended more than a minute ago.
    async fn keys_for(&self, key_id: &str) -> Result<Arc<Keys>, PushAuthError> {
        let inner = &*self.inner;
        if lock(&inner.cache).renewal_is_due() {
            if let Some(keys) = self.renew_keys().await {
                return Ok(keys);
            }
        }
        let seen = {
            let cache = lock(&inner.cache);
            match cache.plan(key_id) {
                Plan::Use(keys) => return Ok(keys),
                Plan::Fail(why) => return Err(PushAuthError::Keys(why.into())),
                Plan::Fetch => cache.fetches,
            }
        };
        let mut hold_back = inner.fetching.lock().await;
        match lock(&inner.cache).plan_after_waiting(seen, key_id) {
            Plan::Use(keys) => return Ok(keys),
            Plan::Fail(why) => return Err(PushAuthError::Keys(why.into())),
            Plan::Fetch => {}
        }
        if hold_back.is_on() {
            return Err(PushAuthError::Keys(
                "fetching them failed seconds ago".into(),
            ));
        }
        let started = Instant::now();
        let fetched = self.fetch_keys(inner.timeout).await;
        hold_back.note(fetched.as_ref().err(), started.elapsed());
        let mut cache = lock(&inner.cache);
        cache.fetches += 1;
        cache.last = Some((Instant::now(), fetched.is_ok()));
        Ok(cache.keep(fetched.map_err(PushAuthError::Keys)?))
    }

    /// Fetches the keys while those there are still good, unless another push
    /// is fetching them. A failure changes nothing but when the keys are
    /// renewed next.
    async fn renew_keys(&self) -> Option<Arc<Keys>> {
        let inner = &*self.inner;
        let hold_back = inner.fetching.try_lock().ok()?;
        // Another push may have renewed them a moment ago.
        if hold_back.is_on() || !lock(&inner.cache).renewal_is_due() {
            return None;
        }
        let fetched = self.fetch_keys(RENEWAL_TIMEOUT.min(inner.timeout)).await;
        let mut cache = lock(&inner.cache);
        let Ok(keys) = fetched else {
            cache.renew_from = Some(Instant::now() + RENEW_AGAIN_AFTER);
            return None;
        };
        cache.fetches += 1;
        // What failed before does not stand any more. When it did stays, for
        // the minute between fetches for an unknown key.
        if let Some((_, worked)) = &mut cache.last {
            *worked = true;
        }
        Some(cache.keep(keys))
    }

    /// Fetches Google's keys. Gives up after `limit`.
    async fn fetch_keys(&self, limit: Duration) -> Result<Keys, BoxError> {
        let traced = trace::Request::new(methods::GOOGLE_PUBLIC_KEYS);
        trace::fetch(&traced, self.request_keys(limit, &traced)).await
    }

    /// Asks Google for its keys, noting the status of the answer for `traced`.
    async fn request_keys(
        &self,
        limit: Duration,
        traced: &trace::Request,
    ) -> Result<Keys, BoxError> {
        let request = Request::builder()
            .method(Method::GET)
            .uri(KEYS_URL)
            .header(http::header::USER_AGENT, USER_AGENT)
            .extension(methods::GOOGLE_PUBLIC_KEYS)
            .body(Vec::new())?;
        // One limit for the head and the body of the answer together.
        let ends = deadline(limit);
        let too_long = || {
            TransportError::timeout(TimedOut {
                what: "fetching Google's public keys",
                limit,
            })
        };
        let (head, body) = within(ends, self.inner.transport.send(request))
            .await
            .unwrap_or_else(|| Err(too_long()))?
            .into_parts();
        traced.note(head.status.as_u16());
        let body = within(ends, body.read())
            .await
            .unwrap_or_else(|| Err(too_long()))?;
        if head.status != StatusCode::OK {
            return Err(format!("Google answered with the status {}", head.status).into());
        }
        let by_id = parse_keys(&body).ok_or("Google's answer holds no key this crate can use")?;
        Ok(Keys {
            by_id,
            fresh_until: Instant::now() + keep_for(&head.headers),
        })
    }
}

impl fmt::Debug for PushVerifier {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Not the audience: the URL of an endpoint can hold a secret.
        formatter
            .debug_struct("PushVerifier")
            .field("service_account", &self.inner.service_account)
            .field("timeout", &self.inner.timeout)
            .finish_non_exhaustive()
    }
}

/// Configures and builds a [`PushVerifier`].
pub struct PushVerifierBuilder {
    transport: Option<Box<dyn Transport>>,
    audiences: Vec<String>,
    service_account: Option<String>,
    timeout: Duration,
}

impl PushVerifierBuilder {
    fn new(transport: Option<Box<dyn Transport>>) -> Self {
        Self {
            transport,
            audiences: Vec::new(),
            service_account: None,
            timeout: DEFAULT_TIMEOUT,
        }
    }

    /// The audience set on the push subscription. Where none is set,
    /// Pub/Sub uses the URL of the push endpoint.
    pub fn audience(self, audience: impl Into<String>) -> Self {
        self.audiences([audience])
    }

    /// The audiences of several push subscriptions that push to one endpoint,
    /// in place of a single [`audience`](Self::audience): of the two, the one
    /// set last counts. A token for any of them passes, if it was made for the
    /// [`service_account`](Self::service_account).
    pub fn audiences(mut self, audiences: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.audiences = audiences.into_iter().map(Into::into).collect();
        self
    }

    /// The email of the service account set on the push subscription, such
    /// as `rtdn-push@my-project.iam.gserviceaccount.com`.
    pub fn service_account(mut self, email: impl Into<String>) -> Self {
        self.service_account = Some(email.into());
        self
    }

    /// How long fetching Google's public keys may take, 30 seconds unless set
    /// here. A limit of more than thirty years is no limit. Renewing keys that
    /// are still good takes three seconds at most, whatever is set here.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Builds the verifier.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] if the audience or the service account is
    /// missing or empty. [`Error::Configuration`] if no transport was given
    /// and the one of the `reqwest` feature cannot be made.
    pub fn build(self) -> Result<PushVerifier, Error> {
        if self.audiences.is_empty() || self.audiences.iter().any(String::is_empty) {
            return Err(Error::InvalidArgument(
                "a push verifier needs the audience of the push subscription",
            ));
        }
        let service_account = self
            .service_account
            .filter(|email| !email.is_empty())
            .ok_or(Error::InvalidArgument(
                "a push verifier needs the service account of the push subscription",
            ))?;
        let transport = match self.transport {
            Some(transport) => transport,
            None => default_transport()?,
        };
        Ok(PushVerifier {
            inner: Arc::new(Inner {
                transport,
                audiences: self.audiences,
                service_account,
                timeout: self.timeout,
                cache: Mutex::default(),
                fetching: tokio::sync::Mutex::default(),
            }),
        })
    }
}

impl fmt::Debug for PushVerifierBuilder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PushVerifierBuilder")
            .field("audience_set", &!self.audiences.is_empty())
            .field("service_account", &self.service_account)
            .field("timeout", &self.timeout)
            .field("own_transport", &self.transport.is_some())
            .finish()
    }
}

impl KeyCache {
    /// Keeps keys that were just fetched.
    fn keep(&mut self, keys: Keys) -> Arc<Keys> {
        let keys = Arc::new(keys);
        let kept_for = keys.fresh_until.saturating_duration_since(Instant::now());
        self.renew_from = (kept_for > 2 * RENEW_AHEAD).then(|| keys.fresh_until - RENEW_AHEAD);
        self.keys = Some(Arc::clone(&keys));
        keys
    }

    /// Whether the keys are to be renewed: they are good for as long as that
    /// takes, but not for much longer.
    fn renewal_is_due(&self) -> bool {
        let now = Instant::now();
        let keys = self.keys.as_ref();
        self.renew_from.is_some_and(|from| now >= from)
            && keys.is_some_and(|keys| now + RENEWAL_TIMEOUT < keys.fresh_until)
    }

    /// What to do for a token that names `key_id`.
    fn plan(&self, key_id: &str) -> Plan {
        let now = Instant::now();
        let Some(keys) = self.keys.as_ref().filter(|keys| now < keys.fresh_until) else {
            return Plan::Fetch;
        };
        if keys.by_id.contains_key(key_id) {
            return Plan::Use(Arc::clone(keys));
        }
        // The key may be new. Fetch the keys again, but at most once a
        // minute.
        match self.last {
            Some((ended, worked)) if now < ended + REFETCH_AFTER => {
                if worked {
                    Plan::Use(Arc::clone(keys))
                } else {
                    Plan::Fail("fetching them again failed less than a minute ago")
                }
            }
            _ => Plan::Fetch,
        }
    }

    /// What to do for a token that names `key_id`, once its turn to fetch the
    /// keys has come, when it saw `seen` fetches end before it waited.
    fn plan_after_waiting(&self, seen: u64, key_id: &str) -> Plan {
        if self.fetches == seen {
            return Plan::Fetch;
        }
        // Another push fetched the keys while this one waited. Its failure
        // stands, and so do its keys while they are good.
        if matches!(self.last, Some((_, false))) {
            return Plan::Fail("fetching them failed for another push while this one waited");
        }
        self.plan(key_id)
    }
}

impl HoldBack {
    /// Whether no push is to fetch the keys now.
    fn is_on(&self) -> bool {
        self.until.is_some_and(|until| Instant::now() < until)
    }

    /// Notes how a fetch that took as long as `took` ended: with `error`, or
    /// well.
    fn note(&mut self, error: Option<&BoxError>, took: Duration) {
        let Some(error) = error else {
            *self = Self::default();
            return;
        };
        self.failures = self.failures.saturating_add(1);
        let timed_out = error
            .downcast_ref::<TransportError>()
            .is_some_and(TransportError::is_timeout);
        // A connection given up because it was silent does not always read as
        // a time that ran out.
        let was_slow = timed_out || took >= HOLD_BACK;
        self.until =
            (was_slow || self.failures >= FAILURES_IN_A_ROW).then(|| Instant::now() + HOLD_BACK);
    }
}

/// What the system clock shows, in seconds since the Unix epoch.
///
/// `Timestamp::now` panics on a clock set beyond the years a `Timestamp`
/// holds. No token is valid by such a clock: one past those years has every
/// token expired, and one before them has none valid yet.
fn now_in_seconds() -> Result<i64, PushAuthError> {
    seconds_of(SystemTime::now())
}

fn seconds_of(clock: SystemTime) -> Result<i64, PushAuthError> {
    match Timestamp::try_from(clock) {
        Ok(now) => Ok(now.as_second()),
        Err(_) if clock < SystemTime::UNIX_EPOCH => Err(PushAuthError::NotYetValid),
        Err(_) => Err(PushAuthError::Expired),
    }
}

impl PublicKey {
    /// Whether aws-lc checks RS256 signatures with this key: its modulus is
    /// odd and has 2048 to 8192 bits, and its exponent is odd and has 2 to
    /// 33 bits.
    fn usable(&self) -> bool {
        fn bits(integer: &[u8]) -> usize {
            match integer.first() {
                Some(first) => (integer.len() - 1) * 8 + (8 - first.leading_zeros() as usize),
                None => 0,
            }
        }
        fn odd(integer: &[u8]) -> bool {
            integer.last().is_some_and(|last| last & 1 == 1)
        }
        (2048..=8192).contains(&bits(&self.n))
            && odd(&self.n)
            && (2..=33).contains(&bits(&self.e))
            && odd(&self.e)
    }

    /// Whether this key made `signature` of `message`, with RS256.
    fn verify(&self, message: &[u8], signature: &[u8]) -> bool {
        RsaPublicKeyComponents {
            n: &self.n[..],
            e: &self.e[..],
        }
        .verify(&RSA_PKCS1_2048_8192_SHA256, message, signature)
        .is_ok()
    }
}

/// The token of an `Authorization` header that holds `Bearer` and a token.
fn bearer(authorization: &str) -> Result<&str, PushAuthError> {
    let (scheme, token) = authorization
        .trim()
        .split_once(' ')
        .ok_or(PushAuthError::MissingToken)?;
    let token = token.trim_start();
    if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
        return Err(PushAuthError::MissingToken);
    }
    Ok(token)
}

/// A JSON Web Token, read but not yet checked.
struct Token<'a> {
    key_id: String,
    /// The header and the payload, as the signature covers them.
    signed: &'a [u8],
    signature: Vec<u8>,
    claims: Claims,
    issued: i64,
    expires: i64,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: Option<String>,
    /// Whether the header has a `crit` member, whatever its value.
    #[serde(default, deserialize_with = "present")]
    crit: bool,
}

fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    IgnoredAny::deserialize(deserializer).map(|_| true)
}

#[derive(Deserialize)]
struct Claims {
    iss: Option<String>,
    aud: Option<Audience>,
    email: Option<String>,
    email_verified: Option<Verified>,
    exp: Option<i64>,
    iat: Option<i64>,
    nbf: Option<i64>,
}

/// A token can name one audience or several.
#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Several(Vec<String>),
}

/// Google writes `email_verified` as a boolean, and has written it as a
/// string.
#[derive(Deserialize)]
#[serde(untagged)]
enum Verified {
    Flag(bool),
    Text(String),
}

impl<'a> Token<'a> {
    fn parse(token: &'a str) -> Result<Self, PushAuthError> {
        use PushAuthError::Malformed;

        if token.len() > LONGEST_TOKEN {
            return Err(Malformed("it is too long"));
        }
        let mut parts = token.split('.');
        let (Some(header), Some(payload), Some(signature), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(Malformed("it is not three parts joined by dots"));
        };
        let signed = &token.as_bytes()[..header.len() + 1 + payload.len()];
        let header: Header =
            decode(header).ok_or(Malformed("its header is not base64url-encoded JSON"))?;
        if header.alg != "RS256" {
            return Err(Malformed("it is not signed with RS256"));
        }
        if header.crit {
            return Err(Malformed("it has header parameters it marks as critical"));
        }
        let key_id = header.kid.ok_or(Malformed("it names no key"))?;
        let claims: Claims = decode(payload).ok_or(Malformed(
            "its payload is not base64url-encoded JSON with claims of the expected types",
        ))?;
        let (Some(issued), Some(expires)) = (claims.iat, claims.exp) else {
            return Err(Malformed(
                "it does not say when it was issued and when it expires",
            ));
        };
        if expires <= issued || claims.nbf.is_some_and(|not_before| not_before >= expires) {
            return Err(Malformed("it expires before it is valid"));
        }
        let signature = URL_SAFE_NO_PAD
            .decode(signature)
            .map_err(|_| Malformed("its signature is not base64url-encoded"))?;
        if signature.is_empty() {
            return Err(Malformed("it has no signature"));
        }
        Ok(Self {
            key_id,
            signed,
            signature,
            claims,
            issued,
            expires,
        })
    }

    /// Checks what the token says, once its signature is known to be
    /// Google's.
    fn check(
        self,
        audiences: &[String],
        service_account: &str,
        now: i64,
    ) -> Result<PushToken, PushAuthError> {
        let claims = self.claims;
        if !claims
            .iss
            .as_deref()
            .is_some_and(|issuer| ISSUERS.contains(&issuer))
        {
            return Err(PushAuthError::WrongIssuer);
        }
        let for_audience = match &claims.aud {
            Some(Audience::One(one)) => audiences.contains(one),
            Some(Audience::Several(all)) => all.iter().any(|one| audiences.contains(one)),
            None => false,
        };
        if !for_audience {
            return Err(PushAuthError::WrongAudience);
        }
        let verified = match &claims.email_verified {
            Some(Verified::Flag(flag)) => *flag,
            Some(Verified::Text(text)) => text == "true",
            None => false,
        };
        if claims.email.as_deref() != Some(service_account) || !verified {
            return Err(PushAuthError::WrongServiceAccount);
        }
        if now >= self.expires.saturating_add(LEEWAY) {
            return Err(PushAuthError::Expired);
        }
        let soonest = now.saturating_add(LEEWAY);
        if self.issued > soonest || claims.nbf.is_some_and(|not_before| not_before > soonest) {
            return Err(PushAuthError::NotYetValid);
        }
        let time = |seconds| {
            Timestamp::from_second(seconds)
                .map_err(|_| PushAuthError::Malformed("one of its times is out of range"))
        };
        Ok(PushToken {
            issued_at: time(self.issued)?,
            expires_at: time(self.expires)?,
        })
    }
}

/// Decodes one part of a token: base64url without padding, then a JSON
/// object.
fn decode<T: DeserializeOwned>(part: &str) -> Option<T> {
    let json = URL_SAFE_NO_PAD.decode(part).ok()?;
    // serde fills a struct from a JSON array too, by the order of its
    // members, and a token holds objects only.
    if json.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
        return None;
    }
    serde_json::from_slice(&json).ok()
}

#[derive(Deserialize)]
struct KeySet {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kty: Option<String>,
    alg: Option<String>,
    #[serde(rename = "use")]
    usage: Option<String>,
    kid: Option<String>,
    n: Option<String>,
    e: Option<String>,
}

/// The RSA signing keys of a JSON Web Key Set, by their IDs. Gives nothing
/// if the set cannot be read or has no such key.
fn parse_keys(body: &[u8]) -> Option<HashMap<String, PublicKey>> {
    let set: KeySet = serde_json::from_slice(body).ok()?;
    let by_id: HashMap<String, PublicKey> = set
        .keys
        .into_iter()
        .filter_map(|jwk| {
            if jwk.kty.as_deref() != Some("RSA")
                || jwk.alg.as_deref().is_some_and(|alg| alg != "RS256")
                || jwk.usage.as_deref().is_some_and(|usage| usage != "sig")
            {
                return None;
            }
            let key = PublicKey {
                n: integer(&jwk.n?)?,
                e: integer(&jwk.e?)?,
            };
            if !key.usable() {
                return None;
            }
            Some((jwk.kid?, key))
        })
        .collect();
    (!by_id.is_empty()).then_some(by_id)
}

/// An unsigned big-endian integer of a JSON Web Key, without leading zeros.
fn integer(base64url: &str) -> Option<Vec<u8>> {
    let bytes = URL_SAFE_NO_PAD.decode(base64url).ok()?;
    let first = bytes.iter().position(|&byte| byte != 0)?;
    Some(bytes[first..].to_vec())
}

/// How long to keep the keys of an answer with these headers.
fn keep_for(headers: &HeaderMap) -> Duration {
    let mut max_age = None;
    let directives = headers
        .get_all(CACHE_CONTROL)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim);
    for directive in directives {
        if directive.eq_ignore_ascii_case("no-store") || directive.eq_ignore_ascii_case("no-cache")
        {
            return KEEP_AT_LEAST;
        }
        if let Some((name, value)) = directive.split_once('=') {
            if name.trim().eq_ignore_ascii_case("max-age") {
                max_age = value.trim().trim_matches('"').parse::<u64>().ok();
            }
        }
    }
    let Some(max_age) = max_age else {
        return KEEP_BY_DEFAULT;
    };
    let age = headers
        .get(AGE)
        .and_then(|value| value.to_str().ok()?.trim().parse::<u64>().ok())
        .unwrap_or(0);
    Duration::from_secs(max_age.saturating_sub(age)).clamp(KEEP_AT_LEAST, KEEP_AT_MOST)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::rsa::{KeyPair, KeySize};
    use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256};
    use http::Response;
    use serde_json::{Value, json};

    use super::*;
    use crate::client::{Operation, ResponseBody, TransportFuture};

    const AUDIENCE: &str = "https://example.com/rtdn";
    const SERVICE_ACCOUNT: &str = "rtdn-push@my-project.iam.gserviceaccount.com";

    /// Two keys: the one Google publishes as `google`, and another.
    fn keys() -> &'static (KeyPair, KeyPair) {
        static KEYS: OnceLock<(KeyPair, KeyPair)> = OnceLock::new();
        KEYS.get_or_init(|| {
            let generate = || KeyPair::generate(KeySize::Rsa2048).unwrap();
            (generate(), generate())
        })
    }

    fn google_key() -> &'static KeyPair {
        &keys().0
    }

    fn other_key() -> &'static KeyPair {
        &keys().1
    }

    fn base64url(bytes: impl AsRef<[u8]>) -> String {
        URL_SAFE_NO_PAD.encode(bytes)
    }

    /// The modulus and the exponent of an RSA public key in PKCS #1 DER.
    fn components(key: &KeyPair) -> (Vec<u8>, Vec<u8>) {
        fn element(der: &[u8], tag: u8) -> (&[u8], &[u8]) {
            assert_eq!(der[0], tag);
            let (length, start) = match der[1] {
                short @ 0..=0x7f => (usize::from(short), 2),
                long => {
                    let count = usize::from(long & 0x7f);
                    let length = der[2..2 + count]
                        .iter()
                        .fold(0, |length, &byte| length << 8 | usize::from(byte));
                    (length, 2 + count)
                }
            };
            (&der[start..start + length], &der[start + length..])
        }
        let (sequence, _) = element(key.public_key().as_ref(), 0x30);
        let (n, rest) = element(sequence, 0x02);
        let (e, _) = element(rest, 0x02);
        (n.to_vec(), e.to_vec())
    }

    fn jwk(key_id: &str, key: &KeyPair) -> Value {
        let (n, e) = components(key);
        let first = n.iter().position(|&byte| byte != 0).unwrap();
        json!({
            "kty": "RSA",
            "alg": "RS256",
            "use": "sig",
            "kid": key_id,
            "n": base64url(&n[first..]),
            "e": base64url(e),
        })
    }

    fn now() -> i64 {
        Timestamp::now().as_second()
    }

    /// The claims of a token Pub/Sub would send now.
    fn claims() -> Value {
        let now = now();
        json!({
            "iss": "https://accounts.google.com",
            "aud": AUDIENCE,
            "azp": "113774264463038321964",
            "email": SERVICE_ACCOUNT,
            "email_verified": true,
            "sub": "113774264463038321964",
            "iat": now,
            "exp": now + 3600,
        })
    }

    fn header(key_id: &str) -> Value {
        json!({ "alg": "RS256", "kid": key_id, "typ": "JWT" })
    }

    fn sign(key: &KeyPair, header: &Value, claims: &Value) -> String {
        sign_text(key, &header.to_string(), &claims.to_string())
    }

    /// Signs a header and a payload given as text, which need not be what a
    /// token holds.
    fn sign_text(key: &KeyPair, header: &str, payload: &str) -> String {
        let signed = format!("{}.{}", base64url(header), base64url(payload));
        let mut signature = vec![0; key.public_modulus_len()];
        key.sign(
            &RSA_PKCS1_SHA256,
            &SystemRandom::new(),
            signed.as_bytes(),
            &mut signature,
        )
        .unwrap();
        format!("{signed}.{}", base64url(signature))
    }

    /// The header of a push that carries a token Google's key signed.
    fn authorization(claims: &Value) -> String {
        format!("Bearer {}", sign(google_key(), &header("google"), claims))
    }

    /// A request Google's key server was sent.
    struct Seen {
        method: Method,
        url: String,
        operation: Option<Operation>,
        user_agent: Option<String>,
        authorization: bool,
        body: usize,
    }

    /// What Google's key server answers, and what it was asked.
    struct Google {
        status: u16,
        headers: Vec<(&'static str, String)>,
        body: Value,
        /// How long the head of the answer takes.
        delay: Duration,
        /// How long the body takes after the head.
        body_delay: Duration,
        requests: Vec<Seen>,
    }

    /// How long the keys of a new [`KeyServer`] are good for.
    const KEPT: Duration = Duration::from_secs(21_330);

    /// When they are renewed.
    const RENEWED_FROM: Duration = Duration::from_secs(21_330 - 3600);

    #[derive(Clone)]
    struct KeyServer(Arc<Mutex<Google>>);

    impl KeyServer {
        fn new() -> Self {
            Self(Arc::new(Mutex::new(Google {
                status: 200,
                headers: vec![("cache-control", "public, max-age=21330".to_owned())],
                body: json!({ "keys": [jwk("google", google_key())] }),
                delay: Duration::ZERO,
                body_delay: Duration::ZERO,
                requests: Vec::new(),
            })))
        }

        fn google(&self) -> MutexGuard<'_, Google> {
            lock(&self.0)
        }

        fn fetches(&self) -> usize {
            self.google().requests.len()
        }

        fn verifier(&self) -> PushVerifier {
            PushVerifier::with_transport(self.clone())
                .audience(AUDIENCE)
                .service_account(SERVICE_ACCOUNT)
                .build()
                .unwrap()
        }
    }

    impl Transport for KeyServer {
        fn send(&self, request: Request<Vec<u8>>) -> TransportFuture<'_> {
            Box::pin(async move {
                let delay = {
                    let mut google = self.google();
                    let headers = request.headers();
                    google.requests.push(Seen {
                        method: request.method().clone(),
                        url: request.uri().to_string(),
                        operation: request.extensions().get::<Operation>().copied(),
                        user_agent: headers
                            .get(http::header::USER_AGENT)
                            .and_then(|value| value.to_str().ok())
                            .map(str::to_owned),
                        authorization: headers.contains_key(http::header::AUTHORIZATION),
                        body: request.body().len(),
                    });
                    google.delay
                };
                tokio::time::sleep(delay).await;
                let google = self.google();
                if google.status == 0 {
                    return Err(TransportError::connect("no connection"));
                }
                let mut response = Response::builder().status(google.status);
                for (name, value) in &google.headers {
                    response = response.header(*name, value);
                }
                let body = google.body.to_string().into_bytes();
                let body_delay = google.body_delay;
                let body = ResponseBody::reading(async move {
                    tokio::time::sleep(body_delay).await;
                    Ok(body)
                });
                Ok(response.body(body).unwrap())
            })
        }
    }

    /// Checks a push in a task of its own, up to where it waits for Google or
    /// for another push.
    async fn start(
        verifier: &PushVerifier,
        authorization: &str,
    ) -> tokio::task::JoinHandle<Result<PushToken, PushAuthError>> {
        let (verifier, authorization) = (verifier.clone(), authorization.to_owned());
        let check = tokio::spawn(async move { verifier.verify(&authorization).await });
        tokio::task::yield_now().await;
        check
    }

    async fn verify(claims: &Value) -> Result<PushToken, PushAuthError> {
        KeyServer::new()
            .verifier()
            .verify(&authorization(claims))
            .await
    }

    fn with(mut claims: Value, name: &str, value: Value) -> Value {
        claims[name] = value;
        claims
    }

    fn without(mut claims: Value, name: &str) -> Value {
        claims.as_object_mut().unwrap().remove(name);
        claims
    }

    #[tokio::test]
    async fn accepts_a_token_google_signed_for_the_subscription() {
        let claims = claims();
        let token = verify(&claims).await.unwrap();
        assert_eq!(token.issued_at.as_second(), claims["iat"].as_i64().unwrap());
        assert_eq!(
            token.expires_at.as_second(),
            claims["exp"].as_i64().unwrap()
        );
    }

    #[tokio::test]
    async fn accepts_both_ways_google_names_itself_as_the_issuer() {
        for issuer in ISSUERS {
            assert!(verify(&with(claims(), "iss", json!(issuer))).await.is_ok());
        }
    }

    #[tokio::test]
    async fn accepts_a_token_for_several_audiences_among_them_the_subscription() {
        let claims = with(
            claims(),
            "aud",
            json!(["https://example.com/other", AUDIENCE]),
        );
        assert!(verify(&claims).await.is_ok());
    }

    #[tokio::test]
    async fn accepts_a_verified_email_written_as_a_string() {
        let claims = with(claims(), "email_verified", json!("true"));
        assert!(verify(&claims).await.is_ok());
    }

    #[tokio::test]
    async fn takes_the_scheme_in_any_case() {
        let server = KeyServer::new();
        let token = sign(google_key(), &header("google"), &claims());
        let verifier = server.verifier();
        assert!(verifier.verify(&format!("bearer {token}")).await.is_ok());
        assert!(
            verifier
                .verify(&format!("  BEARER   {token} "))
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn turns_away_a_push_without_a_bearer_token() {
        let server = KeyServer::new();
        let verifier = server.verifier();
        let token = sign(google_key(), &header("google"), &claims());
        for authorization in [
            String::new(),
            "Bearer".to_owned(),
            "Bearer   ".to_owned(),
            format!("Basic {token}"),
            token,
        ] {
            let error = verifier.verify(&authorization).await.unwrap_err();
            assert!(
                matches!(error, PushAuthError::MissingToken),
                "{authorization:?}: {error:?}"
            );
            assert!(error.is_rejection());
        }
        assert_eq!(server.fetches(), 0);
    }

    #[tokio::test]
    async fn turns_away_a_token_it_cannot_read_without_fetching_the_keys() {
        let server = KeyServer::new();
        let verifier = server.verifier();
        let signed = sign(google_key(), &header("google"), &claims());
        let (head, signature) = signed.rsplit_once('.').unwrap();
        let payload = head.split_once('.').unwrap().1;
        let signed_with = |header: Value| sign(google_key(), &header, &claims());
        let now = now();
        let tokens = [
            head.to_owned(),
            format!("{signed}.more"),
            format!("{head}.not*base64"),
            format!("{head}.{signature}="),
            format!("{head}."),
            format!("e30.{payload}.{signature}"),
            format!("bm90IGpzb24.{payload}.{signature}"),
            signed_with(json!({ "alg": "HS256", "kid": "google" })),
            signed_with(json!({ "alg": "none", "kid": "google" })),
            signed_with(json!({ "alg": "RS256" })),
            signed_with(json!({ "alg": "RS256", "kid": "google", "crit": ["exp"] })),
            signed_with(json!({ "alg": "RS256", "kid": "google", "crit": null })),
            // The members of a header and of claims in an array, by the
            // order of the fields of the structs that read them.
            sign_text(
                google_key(),
                r#"["RS256","google",null]"#,
                &claims().to_string(),
            ),
            sign_text(
                google_key(),
                &header("google").to_string(),
                &json!([
                    "https://accounts.google.com",
                    AUDIENCE,
                    SERVICE_ACCOUNT,
                    true,
                    now + 3600,
                    now,
                    null,
                ])
                .to_string(),
            ),
            sign(google_key(), &header("google"), &without(claims(), "exp")),
            sign(google_key(), &header("google"), &without(claims(), "iat")),
            sign(
                google_key(),
                &header("google"),
                &with(claims(), "exp", json!("soon")),
            ),
            sign(
                google_key(),
                &header("google"),
                &with(claims(), "aud", json!(7)),
            ),
            sign(
                google_key(),
                &header("google"),
                &with(claims(), "exp", json!(now)),
            ),
            {
                // Not valid before it expires.
                let claims = claims();
                let expires = claims["exp"].clone();
                sign(
                    google_key(),
                    &header("google"),
                    &with(claims, "nbf", expires),
                )
            },
            "a".repeat(LONGEST_TOKEN + 1),
        ];
        for token in tokens {
            let error = verifier
                .verify(&format!("Bearer {token}"))
                .await
                .unwrap_err();
            assert!(
                matches!(error, PushAuthError::Malformed(_)),
                "{token:.60}: {error:?}"
            );
        }
        assert_eq!(server.fetches(), 0);
    }

    #[tokio::test]
    async fn turns_away_a_token_signed_with_another_key() {
        let forged = sign(other_key(), &header("google"), &claims());
        let error = KeyServer::new()
            .verifier()
            .verify(&format!("Bearer {forged}"))
            .await
            .unwrap_err();
        assert!(
            matches!(error, PushAuthError::InvalidSignature),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn turns_away_a_token_whose_claims_were_changed_after_signing() {
        let signed = sign(google_key(), &header("google"), &claims());
        let mut parts: Vec<&str> = signed.split('.').collect();
        let changed = base64url(with(claims(), "aud", json!("https://evil.example")).to_string());
        parts[1] = &changed;
        let error = KeyServer::new()
            .verifier()
            .verify(&format!("Bearer {}", parts.join(".")))
            .await
            .unwrap_err();
        assert!(
            matches!(error, PushAuthError::InvalidSignature),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn turns_away_a_token_google_did_not_issue() {
        for issuer in [
            json!("https://accounts.google.com.evil.example"),
            json!("http://accounts.google.com"),
            json!(null),
        ] {
            let error = verify(&with(claims(), "iss", issuer)).await.unwrap_err();
            assert!(matches!(error, PushAuthError::WrongIssuer), "{error:?}");
        }
        let error = verify(&without(claims(), "iss")).await.unwrap_err();
        assert!(matches!(error, PushAuthError::WrongIssuer), "{error:?}");
    }

    #[tokio::test]
    async fn turns_away_a_token_for_another_audience() {
        for audience in [
            json!("https://example.com/other"),
            json!("HTTPS://EXAMPLE.COM/RTDN"),
            json!(["https://example.com/other"]),
            json!([]),
        ] {
            let error = verify(&with(claims(), "aud", audience)).await.unwrap_err();
            assert!(matches!(error, PushAuthError::WrongAudience), "{error:?}");
        }
        let error = verify(&without(claims(), "aud")).await.unwrap_err();
        assert!(matches!(error, PushAuthError::WrongAudience), "{error:?}");
    }

    #[tokio::test]
    async fn takes_the_tokens_of_several_subscriptions() {
        const TEST_AUDIENCE: &str = "https://example.com/rtdn-test";
        let verifier = PushVerifier::with_transport(KeyServer::new())
            .audience("https://example.com/other")
            .audiences([AUDIENCE, TEST_AUDIENCE])
            .service_account(SERVICE_ACCOUNT)
            .build()
            .unwrap();
        for (audience, passes) in [
            (json!(AUDIENCE), true),
            (json!(TEST_AUDIENCE), true),
            (json!(["https://example.com/other", TEST_AUDIENCE]), true),
            (json!("https://example.com/other"), false),
        ] {
            let push = authorization(&with(claims(), "aud", audience.clone()));
            let verified = verifier.verify(&push).await;
            assert_eq!(verified.is_ok(), passes, "{audience}");
        }
    }

    #[tokio::test]
    async fn turns_away_a_token_for_another_service_account_or_an_unverified_one() {
        let claims_list = [
            with(claims(), "email", json!("someone@evil.example")),
            without(claims(), "email"),
            with(claims(), "email_verified", json!(false)),
            with(claims(), "email_verified", json!("false")),
            without(claims(), "email_verified"),
        ];
        for claims in claims_list {
            let error = verify(&claims).await.unwrap_err();
            assert!(
                matches!(error, PushAuthError::WrongServiceAccount),
                "{claims}: {error:?}"
            );
        }
    }

    #[tokio::test]
    async fn allows_the_clocks_a_minute_apart() {
        let now = now();
        let late = with(
            with(claims(), "iat", json!(now - 3630)),
            "exp",
            json!(now - 30),
        );
        assert!(verify(&late).await.is_ok());
        let early = with(claims(), "iat", json!(now + 30));
        assert!(verify(&early).await.is_ok());
    }

    #[tokio::test]
    async fn turns_away_a_token_that_expired_more_than_a_minute_ago() {
        let now = now();
        let claims = with(
            with(claims(), "iat", json!(now - 3661)),
            "exp",
            json!(now - 61),
        );
        let error = verify(&claims).await.unwrap_err();
        assert!(matches!(error, PushAuthError::Expired), "{error:?}");
    }

    #[tokio::test]
    async fn turns_away_a_token_that_is_not_valid_yet() {
        let now = now();
        for claims in [
            with(claims(), "iat", json!(now + 120)),
            with(claims(), "nbf", json!(now + 120)),
        ] {
            let error = verify(&claims).await.unwrap_err();
            assert!(matches!(error, PushAuthError::NotYetValid), "{error:?}");
        }
    }

    #[test]
    fn reads_a_clock_set_beyond_the_years_a_timestamp_holds() {
        // About 12,000 years to either side of 1970.
        let far = Duration::from_secs(400_000_000_000);
        let near = SystemTime::UNIX_EPOCH + Duration::from_secs(1_500);
        assert_eq!(seconds_of(near).unwrap(), 1_500);
        if let Some(late) = SystemTime::UNIX_EPOCH.checked_add(far) {
            assert!(matches!(seconds_of(late), Err(PushAuthError::Expired)));
        }
        if let Some(early) = SystemTime::UNIX_EPOCH.checked_sub(far) {
            assert!(matches!(seconds_of(early), Err(PushAuthError::NotYetValid)));
        }
    }

    #[tokio::test]
    async fn fetches_the_keys_from_google_as_an_operation_of_its_own() {
        let server = KeyServer::new();
        server
            .verifier()
            .verify(&authorization(&claims()))
            .await
            .unwrap();
        let google = server.google();
        let seen = &google.requests[0];
        assert_eq!(seen.method, Method::GET);
        assert_eq!(seen.url, KEYS_URL);
        assert_eq!(seen.operation, Some(methods::GOOGLE_PUBLIC_KEYS));
        let operation = seen.operation.unwrap();
        assert_eq!(operation.id(), "oauth2.v3.certs");
        assert!(!operation.changes_state());
        assert_eq!(seen.user_agent.as_deref(), Some(USER_AGENT));
        // The token of the push stays with the verifier.
        assert!(!seen.authorization);
        assert_eq!(seen.body, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn keeps_the_keys_for_what_is_left_of_their_max_age() {
        let server = KeyServer::new();
        server.google().headers = vec![("cache-control", "public, max-age=600".to_owned())];
        let verifier = server.verifier();
        let push = authorization(&claims());
        verifier.verify(&push).await.unwrap();
        tokio::time::advance(Duration::from_secs(590)).await;
        verifier.verify(&push).await.unwrap();
        assert_eq!(server.fetches(), 1);
        tokio::time::advance(Duration::from_secs(20)).await;
        verifier.verify(&push).await.unwrap();
        assert_eq!(server.fetches(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn fails_pushes_at_once_after_a_fetch_that_ran_into_the_time_limit() {
        let server = KeyServer::new();
        server.google().delay = Duration::from_secs(3600);
        let verifier = server.verifier();
        let push = authorization(&claims());
        for (waits, fetches) in [(30, 1), (0, 1), (0, 1)] {
            let started = Instant::now();
            let error = verifier.verify(&push).await.unwrap_err();
            assert!(!error.is_rejection(), "{error:?}");
            assert_eq!(started.elapsed(), Duration::from_secs(waits));
            assert_eq!(server.fetches(), fetches);
        }
        server.google().delay = Duration::ZERO;
        tokio::time::advance(HOLD_BACK).await;
        verifier.verify(&push).await.unwrap();
        assert_eq!(server.fetches(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn fails_pushes_at_once_after_a_fetch_that_took_long_to_fail() {
        let server = KeyServer::new();
        server.google().status = 0;
        server.google().delay = HOLD_BACK;
        let verifier = server.verifier();
        let push = authorization(&claims());
        for _ in 0..2 {
            verifier.verify(&push).await.unwrap_err();
            assert_eq!(server.fetches(), 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn fetches_the_keys_again_at_once_after_a_fetch_that_failed_in_time() {
        let server = KeyServer::new();
        server.google().status = 503;
        let verifier = server.verifier();
        let push = authorization(&claims());
        verifier.verify(&push).await.unwrap_err();
        server.google().status = 200;
        verifier.verify(&push).await.unwrap();
        assert_eq!(server.fetches(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn fails_pushes_at_once_after_three_fetches_in_a_row_failed() {
        for status in [503, 0] {
            let server = KeyServer::new();
            server.google().status = status;
            let verifier = server.verifier();
            let push = authorization(&claims());
            // And after one more, once the ten seconds are over.
            for fetches in [3, 4] {
                for _ in 0..20 {
                    let error = verifier.verify(&push).await.unwrap_err();
                    assert!(matches!(error, PushAuthError::Keys(_)), "{error:?}");
                }
                assert_eq!(server.fetches(), fetches);
                tokio::time::advance(HOLD_BACK).await;
            }
            // Once one works, the count starts over.
            server.google().status = 200;
            verifier.verify(&push).await.unwrap();
            tokio::time::advance(KEPT).await;
            server.google().status = status;
            for _ in 0..2 {
                verifier.verify(&push).await.unwrap_err();
            }
            server.google().status = 200;
            verifier.verify(&push).await.unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn renews_the_keys_in_their_last_hour() {
        let server = KeyServer::new();
        let verifier = server.verifier();
        let push = authorization(&claims());
        verifier.verify(&push).await.unwrap();
        // The new ones in turn.
        for fetches in [2, 3] {
            tokio::time::advance(RENEWED_FROM - Duration::from_secs(1)).await;
            verifier.verify(&push).await.unwrap();
            assert_eq!(server.fetches(), fetches - 1);
            tokio::time::advance(Duration::from_secs(1)).await;
            for _ in 0..2 {
                verifier.verify(&push).await.unwrap();
                assert_eq!(server.fetches(), fetches);
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn checks_pushes_for_an_hour_while_google_cannot_be_reached() {
        for (status, delay, longest_wait) in [(503, 0, 0), (0, 0, 0), (200, 3600, 3)] {
            let server = KeyServer::new();
            let verifier = server.verifier();
            let push = authorization(&claims());
            verifier.verify(&push).await.unwrap();
            tokio::time::advance(RENEWED_FROM).await;
            server.google().status = status;
            server.google().delay = Duration::from_secs(delay);
            let since = Instant::now();
            let mut waited = Duration::ZERO;
            while since.elapsed() < RENEW_AHEAD - Duration::from_secs(10) {
                let started = Instant::now();
                verifier.verify(&push).await.unwrap();
                waited = waited.max(started.elapsed());
                tokio::time::advance(Duration::from_secs(5)).await;
            }
            assert_eq!(waited, Duration::from_secs(longest_wait));
            // One try a minute, not one for each push.
            let tries = server.fetches() - 1;
            assert!((50..=60).contains(&tries), "{tries}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn lets_no_push_wait_for_the_one_that_renews_the_keys() {
        let server = KeyServer::new();
        let verifier = server.verifier();
        let push = authorization(&claims());
        verifier.verify(&push).await.unwrap();
        tokio::time::advance(RENEWED_FROM).await;
        server.google().delay = Duration::from_secs(2);
        // The first is gone before Google answers, so the next takes over.
        for fetches in [2, 3] {
            let renewing = start(&verifier, &push).await;
            let started = Instant::now();
            for _ in 0..3 {
                verifier.verify(&push).await.unwrap();
            }
            assert_eq!(started.elapsed(), Duration::ZERO);
            assert_eq!(server.fetches(), fetches);
            renewing.abort();
            assert!(renewing.await.unwrap_err().is_cancelled());
        }
        verifier.verify(&push).await.unwrap();
        verifier.verify(&push).await.unwrap();
        assert_eq!(server.fetches(), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn renews_no_keys_that_could_run_out_meanwhile() {
        let server = KeyServer::new();
        let verifier = server.verifier();
        let push = authorization(&claims());
        verifier.verify(&push).await.unwrap();
        tokio::time::advance(KEPT - RENEWAL_TIMEOUT).await;
        server.google().delay = Duration::from_secs(3600);
        let started = Instant::now();
        verifier.verify(&push).await.unwrap();
        assert_eq!(started.elapsed(), Duration::ZERO);
        assert_eq!(server.fetches(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn takes_a_new_key_from_the_renewal_it_waited_for() {
        // After a renewal that failed, it fetches the keys itself.
        for (status, fetches) in [(200, 2), (503, 3)] {
            let server = KeyServer::new();
            let verifier = server.verifier();
            let known = authorization(&claims());
            let new = format!("Bearer {}", sign(other_key(), &header("new"), &claims()));
            verifier.verify(&known).await.unwrap();
            tokio::time::advance(RENEWED_FROM).await;
            {
                let mut google = server.google();
                google.body = json!({
                    "keys": [jwk("google", google_key()), jwk("new", other_key())],
                });
                google.status = status;
                google.delay = Duration::from_secs(2);
            }
            let renewing = start(&verifier, &known).await;
            let waiting = start(&verifier, &new).await;
            assert_eq!(server.fetches(), 2);
            renewing.await.unwrap().unwrap();
            server.google().status = 200;
            waiting.await.unwrap().unwrap();
            assert_eq!(server.fetches(), fetches);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn renewing_the_keys_changes_nothing_for_a_key_they_lack() {
        let server = KeyServer::new();
        let verifier = server.verifier();
        let known = authorization(&claims());
        let new = format!("Bearer {}", sign(other_key(), &header("new"), &claims()));
        verifier.verify(&known).await.unwrap();
        tokio::time::advance(RENEWED_FROM - Duration::from_secs(30)).await;
        // A fetch for a key the verifier does not have fails, half a minute
        // before the keys are renewed.
        server.google().status = 503;
        let error = verifier.verify(&new).await.unwrap_err();
        assert!(matches!(error, PushAuthError::Keys(_)), "{error:?}");
        assert_eq!(server.fetches(), 2);
        tokio::time::advance(Duration::from_secs(30)).await;
        server.google().status = 200;
        verifier.verify(&known).await.unwrap();
        assert_eq!(server.fetches(), 3);
        // The minute since that fetch goes on, but its failure is made good.
        let error = verifier.verify(&new).await.unwrap_err();
        assert!(matches!(error, PushAuthError::UnknownKey), "{error:?}");
        assert_eq!(server.fetches(), 3);
        // Once it is over, a key that Google has added since the renewal is
        // fetched, however short a while ago that was.
        server.google().body = json!({
            "keys": [jwk("google", google_key()), jwk("new", other_key())],
        });
        tokio::time::advance(Duration::from_secs(30)).await;
        verifier.verify(&new).await.unwrap();
        assert_eq!(server.fetches(), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn looks_for_the_key_of_a_push_in_what_that_push_renewed() {
        let server = KeyServer::new();
        let verifier = server.verifier();
        verifier.verify(&authorization(&claims())).await.unwrap();
        tokio::time::advance(RENEWED_FROM).await;
        let unknown = format!("Bearer {}", sign(other_key(), &header("new"), &claims()));
        let error = verifier.verify(&unknown).await.unwrap_err();
        assert!(matches!(error, PushAuthError::UnknownKey), "{error:?}");
        assert_eq!(server.fetches(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn renews_no_keys_seconds_after_a_fetch_ran_into_the_time_limit() {
        let server = KeyServer::new();
        let verifier = PushVerifier::with_transport(server.clone())
            .audience(AUDIENCE)
            .service_account(SERVICE_ACCOUNT)
            .timeout(Duration::from_secs(90))
            .build()
            .unwrap();
        let known = authorization(&claims());
        let unknown = format!("Bearer {}", sign(other_key(), &header("new"), &claims()));
        verifier.verify(&known).await.unwrap();
        tokio::time::advance(RENEWED_FROM).await;
        server.google().delay = Duration::from_secs(3600);
        // Three seconds for the keys that are still good, and then all the
        // time there is for the key they lack.
        for (push, works, waits, fetches) in [
            (&unknown, false, 3 + 90, 3),
            (&known, true, 0, 3),
            (&known, true, 0, 3),
        ] {
            let started = Instant::now();
            assert_eq!(verifier.verify(push).await.is_ok(), works);
            assert_eq!(started.elapsed(), Duration::from_secs(waits));
            assert_eq!(server.fetches(), fetches);
        }
        tokio::time::advance(HOLD_BACK).await;
        let started = Instant::now();
        verifier.verify(&known).await.unwrap();
        assert_eq!(started.elapsed(), RENEWAL_TIMEOUT);
    }

    #[tokio::test(start_paused = true)]
    async fn fetches_the_keys_again_for_a_new_key_at_most_once_a_minute() {
        let server = KeyServer::new();
        let verifier = server.verifier();
        verifier.verify(&authorization(&claims())).await.unwrap();
        // Google starts to sign with a key the verifier has not seen.
        server.google().body = json!({
            "keys": [jwk("google", google_key()), jwk("new", other_key())],
        });
        let push = format!("Bearer {}", sign(other_key(), &header("new"), &claims()));
        let error = verifier.verify(&push).await.unwrap_err();
        assert!(matches!(error, PushAuthError::UnknownKey), "{error:?}");
        assert_eq!(server.fetches(), 1);
        tokio::time::advance(REFETCH_AFTER).await;
        verifier.verify(&push).await.unwrap();
        assert_eq!(server.fetches(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn fetches_the_keys_again_at_most_once_a_minute_also_when_that_fails() {
        let server = KeyServer::new();
        let verifier = server.verifier();
        let known = authorization(&claims());
        verifier.verify(&known).await.unwrap();
        tokio::time::advance(REFETCH_AFTER).await;
        server.google().status = 503;
        let unknown = format!("Bearer {}", sign(other_key(), &header("new"), &claims()));
        for _ in 0..3 {
            let error = verifier.verify(&unknown).await.unwrap_err();
            assert!(matches!(error, PushAuthError::Keys(_)), "{error:?}");
        }
        assert_eq!(server.fetches(), 2);
        // The keys it has still do for the keys they have.
        verifier.verify(&known).await.unwrap();
        tokio::time::advance(REFETCH_AFTER).await;
        let error = verifier.verify(&unknown).await.unwrap_err();
        assert!(matches!(error, PushAuthError::Keys(_)), "{error:?}");
        assert_eq!(server.fetches(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn plans_by_the_age_of_the_keys_and_of_the_last_fetch() {
        let keys = |fresh_for: u64| {
            Some(Arc::new(Keys {
                by_id: parse_keys(
                    json!({ "keys": [jwk("google", google_key())] })
                        .to_string()
                        .as_bytes(),
                )
                .unwrap(),
                fresh_until: Instant::now() + Duration::from_secs(fresh_for),
            }))
        };
        let cache = |fresh_for, last| KeyCache {
            keys: keys(fresh_for),
            renew_from: None,
            fetches: 1,
            last,
        };
        let now = Instant::now();
        assert!(matches!(KeyCache::default().plan("google"), Plan::Fetch));
        assert!(matches!(
            cache(0, Some((now, true))).plan("google"),
            Plan::Fetch
        ));
        assert!(matches!(
            cache(60, Some((now, true))).plan("google"),
            Plan::Use(_)
        ));
        assert!(matches!(
            cache(60, Some((now, true))).plan("new"),
            Plan::Use(_)
        ));
        assert!(matches!(
            cache(60, Some((now, false))).plan("new"),
            Plan::Fail(_)
        ));
        assert!(matches!(
            cache(60, Some((now, false))).plan("google"),
            Plan::Use(_)
        ));
        tokio::time::advance(REFETCH_AFTER).await;
        assert!(matches!(
            cache(60, Some((now, true))).plan("new"),
            Plan::Fetch
        ));
        assert!(matches!(
            cache(60, Some((now, false))).plan("new"),
            Plan::Fetch
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn plans_after_waiting_by_what_the_fetch_it_waited_for_got() {
        let keys = |fresh_for: u64| {
            Some(Arc::new(Keys {
                by_id: parse_keys(
                    json!({ "keys": [jwk("google", google_key())] })
                        .to_string()
                        .as_bytes(),
                )
                .unwrap(),
                fresh_until: Instant::now() + Duration::from_secs(fresh_for),
            }))
        };
        let now = Instant::now();
        let fetched = |fresh_for, worked| KeyCache {
            keys: keys(fresh_for),
            renew_from: None,
            fetches: 2,
            last: Some((now, worked)),
        };
        // No fetch ended while it waited.
        assert!(matches!(
            fetched(60, true).plan_after_waiting(2, "google"),
            Plan::Fetch
        ));
        // One did.
        assert!(matches!(
            fetched(60, true).plan_after_waiting(1, "google"),
            Plan::Use(_)
        ));
        assert!(matches!(
            fetched(60, false).plan_after_waiting(1, "google"),
            Plan::Fail(_)
        ));
        // Its keys were out of date by the time this one went on.
        assert!(matches!(
            fetched(0, true).plan_after_waiting(1, "google"),
            Plan::Fetch
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn fetches_the_keys_once_for_pushes_that_arrive_together() {
        let server = KeyServer::new();
        server.google().delay = Duration::from_millis(500);
        let verifier = server.verifier();
        let push = authorization(&claims());
        let checks: Vec<_> = (0..8)
            .map(|_| {
                let verifier = verifier.clone();
                let push = push.clone();
                tokio::spawn(async move { verifier.verify(&push).await })
            })
            .collect();
        for check in checks {
            check.await.unwrap().unwrap();
        }
        assert_eq!(server.fetches(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn says_the_push_could_not_be_checked_when_the_keys_cannot_be_fetched() {
        let server = KeyServer::new();
        let verifier = server.verifier();
        let push = authorization(&claims());
        for status in [503, 0] {
            server.google().status = status;
            let error = verifier.verify(&push).await.unwrap_err();
            assert!(matches!(error, PushAuthError::Keys(_)), "{error:?}");
            assert!(!error.is_rejection());
        }
        // The next push tries again.
        server.google().status = 200;
        verifier.verify(&push).await.unwrap();
        assert_eq!(server.fetches(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn gives_up_on_google_after_the_time_limit() {
        // The head on time and the body on time, but not both together.
        for (head, body) in [(3600, 0), (3, 3)] {
            let server = KeyServer::new();
            {
                let mut google = server.google();
                google.delay = Duration::from_secs(head);
                google.body_delay = Duration::from_secs(body);
            }
            let verifier = PushVerifier::with_transport(server.clone())
                .audience(AUDIENCE)
                .service_account(SERVICE_ACCOUNT)
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap();
            let started = Instant::now();
            let error = verifier
                .verify(&authorization(&claims()))
                .await
                .unwrap_err();
            assert_eq!(started.elapsed(), Duration::from_secs(5));
            let PushAuthError::Keys(source) = &error else {
                panic!("{error:?}");
            };
            let transport = source.downcast_ref::<TransportError>().unwrap();
            assert!(transport.is_timeout());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn fails_the_pushes_that_waited_for_a_fetch_that_failed() {
        let server = KeyServer::new();
        {
            let mut google = server.google();
            google.status = 503;
            google.delay = Duration::from_millis(500);
        }
        let verifier = server.verifier();
        let push = authorization(&claims());
        let checks: Vec<_> = (0..4)
            .map(|_| {
                let verifier = verifier.clone();
                let push = push.clone();
                tokio::spawn(async move { verifier.verify(&push).await })
            })
            .collect();
        for check in checks {
            let error = check.await.unwrap().unwrap_err();
            assert!(matches!(error, PushAuthError::Keys(_)), "{error:?}");
        }
        assert_eq!(server.fetches(), 1);
    }

    #[tokio::test]
    async fn says_the_push_could_not_be_checked_when_google_publishes_no_usable_key() {
        let server = KeyServer::new();
        let (n, even) = moduli();
        server.google().body = json!({
            "keys": [
                { "kty": "EC", "kid": "google", "crv": "P-256", "x": "AA", "y": "AA" },
                { "kty": "RSA", "kid": "google", "n": "AQAB", "e": "AQAB" },
                { "kty": "RSA", "kid": "google", "n": even, "e": "AQAB" },
                { "kty": "RSA", "kid": "google", "n": n, "e": "AQ" },
                { "kty": "RSA", "kid": "google", "n": n, "e": "AQAA" },
                { "kty": "RSA", "kid": "google", "n": n, "e": "AgAAAAE" },
                { "kty": "RSA", "kid": "google", "use": "enc", "n": n, "e": "AQAB" },
                { "kty": "RSA", "kid": "google", "alg": "PS256", "n": n, "e": "AQAB" },
                { "kty": "RSA", "n": n, "e": "AQAB" },
                { "kty": "RSA", "kid": "google", "n": "not*base64", "e": "AQAB" },
            ],
        });
        let error = server
            .verifier()
            .verify(&authorization(&claims()))
            .await
            .unwrap_err();
        assert!(matches!(error, PushAuthError::Keys(_)), "{error:?}");
    }

    /// The modulus of Google's key in base64url, and the same made even.
    fn moduli() -> (String, String) {
        let (n, _) = components(google_key());
        let first = n.iter().position(|&byte| byte != 0).unwrap();
        let mut even = n[first..].to_vec();
        *even.last_mut().unwrap() &= 0xfe;
        (base64url(&n[first..]), base64url(even))
    }

    #[test]
    fn keeps_only_the_keys_aws_lc_checks_signatures_with() {
        let (n, even) = moduli();
        let kept = |n: &str, e: &str| {
            let set = json!({ "keys": [{ "kty": "RSA", "kid": "k", "n": n, "e": e }] });
            parse_keys(set.to_string().as_bytes()).is_some()
        };
        // 65537, and 2^32 + 1, an exponent of 33 bits.
        assert!(kept(&n, "AQAB"));
        assert!(kept(&n, "AQAAAAE"));
        // An even modulus, an exponent of 1, an even one, one of 34 bits, and
        // a modulus of 17 bits.
        assert!(!kept(&even, "AQAB"));
        assert!(!kept(&n, "AQ"));
        assert!(!kept(&n, "AQAA"));
        assert!(!kept(&n, "AgAAAAE"));
        assert!(!kept("AQAB", "AQAB"));
    }

    #[test]
    fn keeps_the_keys_for_what_is_left_of_the_max_age_within_bounds() {
        let headers = |pairs: &[(&'static str, &str)]| {
            let mut headers = HeaderMap::new();
            for (name, value) in pairs {
                headers.append(*name, value.parse().unwrap());
            }
            headers
        };
        let seconds = |pairs: &[(&'static str, &str)]| keep_for(&headers(pairs)).as_secs();
        assert_eq!(
            seconds(&[(
                "cache-control",
                "public, max-age=21330, must-revalidate, no-transform"
            )]),
            21330
        );
        assert_eq!(
            seconds(&[("cache-control", "max-age=600"), ("age", "100")]),
            500
        );
        assert_eq!(
            seconds(&[
                ("cache-control", "public"),
                ("cache-control", "MAX-AGE=\"900\"")
            ]),
            900
        );
        assert_eq!(seconds(&[("cache-control", "max-age=5")]), 60);
        assert_eq!(
            seconds(&[("cache-control", "max-age=600"), ("age", "900")]),
            60
        );
        assert_eq!(
            seconds(&[("cache-control", "max-age=9999999")]),
            24 * 60 * 60
        );
        assert_eq!(seconds(&[("cache-control", "no-cache, max-age=600")]), 60);
        assert_eq!(seconds(&[("cache-control", "no-store")]), 60);
        assert_eq!(seconds(&[("cache-control", "max-age=soon")]), 60 * 60);
        assert_eq!(seconds(&[]), 60 * 60);
    }

    #[test]
    fn needs_the_audience_and_the_service_account() {
        let server = KeyServer::new();
        let missing = [
            PushVerifier::with_transport(server.clone()).service_account(SERVICE_ACCOUNT),
            PushVerifier::with_transport(server.clone())
                .audience("")
                .service_account(SERVICE_ACCOUNT),
            PushVerifier::with_transport(server.clone())
                .audiences([AUDIENCE, ""])
                .service_account(SERVICE_ACCOUNT),
            PushVerifier::with_transport(server.clone())
                .audience(AUDIENCE)
                .audiences([""; 0])
                .service_account(SERVICE_ACCOUNT),
            PushVerifier::with_transport(server.clone()).audience(AUDIENCE),
            PushVerifier::with_transport(server.clone())
                .audience(AUDIENCE)
                .service_account(""),
        ];
        for builder in missing {
            let error = builder.build().unwrap_err();
            assert!(matches!(error, Error::InvalidArgument(_)), "{error:?}");
        }
    }

    #[tokio::test]
    async fn leaves_the_token_out_of_its_errors() {
        let push = authorization(&with(claims(), "aud", json!("https://example.com/other")));
        let token = push.strip_prefix("Bearer ").unwrap();
        let error = KeyServer::new().verifier().verify(&push).await.unwrap_err();
        for text in [error.to_string(), format!("{error:?}")] {
            assert!(!text.contains(token.split('.').nth(1).unwrap()), "{text}");
            assert!(!text.contains("example.com/other"), "{text}");
        }
    }

    #[test]
    fn leaves_the_audience_out_of_its_debug_output() {
        // The URL of an endpoint, which Pub/Sub uses as the audience unless
        // told otherwise, can hold a secret.
        let audience = "https://example.com/rtdn?token=SECRET";
        let builder = PushVerifier::with_transport(KeyServer::new())
            .audience(audience)
            .service_account(SERVICE_ACCOUNT);
        let shown = format!("{builder:?}");
        assert!(!shown.contains("SECRET"), "{shown}");
        let shown = format!("{:?}", builder.build().unwrap());
        assert!(!shown.contains("SECRET"), "{shown}");
        assert!(shown.contains(SERVICE_ACCOUNT), "{shown}");
    }
}
