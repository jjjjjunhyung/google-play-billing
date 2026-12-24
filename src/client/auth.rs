use std::fmt;
use std::future::Future;
use std::pin::Pin;

use crate::BoxError;

/// The OAuth 2.0 scope the Google Play Developer API asks for.
pub const SCOPE: &str = "https://www.googleapis.com/auth/androidpublisher";

/// The future returned by [`TokenSource::access_token`].
pub type TokenFuture<'a> = Pin<Box<dyn Future<Output = Result<String, BoxError>> + Send + 'a>>;

/// Supplies the OAuth 2.0 access tokens the client sends with each request.
///
/// With the `gcp-auth` feature the client builder can make one from a service
/// account key or from Application Default Credentials. Implement the trait
/// to get tokens some other way.
///
/// The client asks for a token before every request, so an implementation
/// should cache the token until it is about to expire. The client gives up
/// on a token that takes longer than its
/// [`token_timeout`](super::ClientBuilder::token_timeout), 30 seconds unless
/// set, and drops the future. That ends a wait only where the future gives
/// control back: an implementation that blocks its thread is not cut short.
///
/// # Workload Identity Federation
///
/// A server outside Google Cloud, on AWS for example, can do without a
/// service account key: `GOOGLE_APPLICATION_CREDENTIALS` then names a file of
/// the type `external_account`, which Google's own `google-cloud-auth` crate
/// reads. It caches the token as well:
///
/// ```ignore
/// use google_cloud_auth::credentials::{AccessTokenCredentials, Builder};
/// use google_play_billing::client::{Client, SCOPE, TokenFuture, TokenSource};
///
/// struct Federated(AccessTokenCredentials);
///
/// impl TokenSource for Federated {
///     fn access_token(&self) -> TokenFuture<'_> {
///         Box::pin(async {
///             // Its errors quote what the servers it asks answer.
///             let token = self.0.access_token().await;
///             Ok(token.map_err(|_| "google-cloud-auth got no access token")?.token)
///         })
///     }
/// }
///
/// let credentials = Builder::default()
///     .with_scopes([SCOPE])
///     .build_access_token_credentials()?;
/// let client = Client::builder()
///     .token_source(Federated(credentials))
///     .build()?;
/// ```
pub trait TokenSource: Send + Sync {
    /// Returns an access token that carries the [`SCOPE`] scope.
    ///
    /// # Errors
    ///
    /// An error becomes the source of an
    /// [`Error::Auth`](super::Error::Auth) as it is, and ends up in a log with
    /// it. So leave out of it what must not be there, such as a token, a key,
    /// or an answer that can quote either.
    fn access_token(&self) -> TokenFuture<'_>;

    /// Drops an access token that Google refused, so that the next request
    /// gets another.
    ///
    /// The client calls this with the token of a request that Google answered
    /// with `401`, unless the answer says that the account lacks a permission
    /// ([`ApiError::is_permission_denied`](super::ApiError::is_permission_denied)):
    /// another token would not help there. Google refuses a token that was
    /// revoked, for one, or one that has expired while the clock of the server
    /// says it has not. A source that caches the token would hand it out until
    /// its own clock says so.
    ///
    /// The refused request fails. Only a fetch is sent again, once, if
    /// [`fetch_retries`](super::ClientBuilder::fetch_retries) allows it and
    /// [`access_token`](Self::access_token) then returns another token.
    ///
    /// Requests that ran at the same time carried the same token, and Google
    /// can refuse one of them after the source has got a new token. So drop
    /// only the token you were given:
    ///
    /// ```
    /// use std::sync::Mutex;
    ///
    /// /// The token a source keeps between requests.
    /// struct Cached(Mutex<Option<String>>);
    ///
    /// impl Cached {
    ///     /// What its `discard_access_token` does.
    ///     fn discard(&self, refused: &str) {
    ///         let mut cached = self.0.lock().unwrap();
    ///         if cached.as_deref() == Some(refused) {
    ///             *cached = None;
    ///         }
    ///     }
    /// }
    /// ```
    ///
    /// Unless you implement it, this does nothing.
    fn discard_access_token(&self, refused: &str) {
        let _ = refused;
    }
}

/// A [`TokenSource`] that always returns the same access token.
///
/// Useful for a token obtained elsewhere and for tests. An access token from
/// Google expires, typically after an hour.
#[derive(Clone)]
pub struct StaticToken(String);

impl StaticToken {
    /// Wraps an access token.
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }
}

impl fmt::Debug for StaticToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("StaticToken(..)")
    }
}

impl TokenSource for StaticToken {
    fn access_token(&self) -> TokenFuture<'_> {
        Box::pin(std::future::ready(Ok(self.0.clone())))
    }
}

#[cfg(feature = "gcp-auth")]
pub(crate) use gcp::GcpAuthSource;

#[cfg(feature = "gcp-auth")]
mod gcp {
    use std::error::Error as StdError;
    use std::fmt;
    use std::future::Future;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::Path;
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
    use std::task::Poll;

    use serde::Deserialize;
    use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

    use super::{SCOPE, TokenFuture, TokenSource};
    use crate::BoxError;

    /// The variable Application Default Credentials take a key file from.
    const KEY_FILE_VARIABLE: &str = "GOOGLE_APPLICATION_CREDENTIALS";

    /// How `gcp_auth` labels a request of its own that failed. The error
    /// under that label comes from the HTTP stack and holds nothing of a key.
    const HTTP_REQUEST_FAILED: &str = "HTTP request failed";

    /// Tokens from the `gcp_auth` crate, which caches them until they expire.
    pub(crate) struct GcpAuthSource {
        tokens: Arc<Tokens>,
    }

    struct Tokens {
        credentials: Credentials,
        /// Held while a token is got: of the requests that find the token
        /// refused, one replaces the provider and the others use the new one.
        provider: tokio::sync::Mutex<Arc<dyn gcp_auth::TokenProvider>>,
        last: Mutex<LastToken>,
    }

    /// The access token that was handed out last.
    #[derive(Default)]
    struct LastToken {
        token: String,
        /// Whether Google refused it.
        is_refused: bool,
    }

    /// What a provider is made from.
    enum Credentials {
        /// The JSON key of a service account.
        Key(String),
        /// The file `gcloud auth application-default login` writes.
        GcloudFile,
        /// The metadata server of Google Cloud.
        MetadataServer,
        /// The `gcloud` tool.
        GcloudTool,
    }

    impl Credentials {
        /// A provider that has cached no token yet, or one that it has just
        /// got.
        async fn provider(&self) -> Result<Arc<dyn gcp_auth::TokenProvider>, gcp_auth::Error> {
            Ok(match self {
                Self::Key(key) => Arc::new(gcp_auth::CustomServiceAccount::from_json(key)?),
                Self::GcloudFile => Arc::new(gcp_auth::ConfigDefaultCredentials::new().await?),
                Self::MetadataServer => Arc::new(gcp_auth::MetadataServiceAccount::new().await?),
                Self::GcloudTool => Arc::new(gcp_auth::GCloudAuthorizedUser::new().await?),
            })
        }
    }

    impl GcpAuthSource {
        fn new(credentials: Credentials, provider: Arc<dyn gcp_auth::TokenProvider>) -> Self {
            Self {
                tokens: Arc::new(Tokens {
                    credentials,
                    provider: tokio::sync::Mutex::new(provider),
                    last: Mutex::default(),
                }),
            }
        }

        /// A service account, from the text of its JSON key.
        pub(crate) fn from_key(key: &str) -> Result<Self, BoxError> {
            check_key(key)?;
            let provider = gcp_auth::CustomServiceAccount::from_json(key).map_err(sanitized)?;
            let credentials = Credentials::Key(key.to_owned());
            Ok(Self::new(credentials, Arc::new(provider)))
        }

        /// A service account, from its JSON key file.
        pub(crate) fn from_key_file(path: &Path) -> Result<Self, BoxError> {
            let key = std::fs::read_to_string(path)
                .map_err(|error| format!("failed to read the service account key file: {error}"))?;
            Self::from_key(&key)
        }

        /// Application Default Credentials.
        pub(crate) async fn from_environment() -> Result<Self, BoxError> {
            // `gcp_auth` would read the file the variable names by itself. It
            // is read here instead, once, so that the key that was checked
            // is the key that is used.
            if let Some(path) = std::env::var_os(KEY_FILE_VARIABLE) {
                return Self::from_key_file(Path::new(&path));
            }
            // The order of `gcp_auth::provider`, which does not tell where it
            // found an account. A token that takes the place of a refused one
            // has to come from there too, and not from the next in the order.
            let mut problems = Vec::new();
            for (place, credentials) in [
                ("gcloud configuration", Credentials::GcloudFile),
                ("metadata server", Credentials::MetadataServer),
                ("gcloud tool", Credentials::GcloudTool),
            ] {
                let Some(provider) = unless_it_panics(credentials.provider()).await else {
                    // As with TLS below: another account is no answer to that.
                    return Err(format!("{place}: getting an access token panicked").into());
                };
                match provider {
                    Ok(provider) => return Ok(Self::new(credentials, provider)),
                    // That says nothing about the credentials, so it is no
                    // reason to turn to the next ones.
                    Err(error) if is_about_tls(&error) => return Err(sanitized(error)),
                    Err(error) => problems.push(format!("{place}: {}", describe(&error))),
                }
            }
            let problems = problems.join("; ");
            Err(format!("no credentials were found ({problems})").into())
        }
    }

    impl Tokens {
        async fn get(&self) -> Result<String, BoxError> {
            let mut provider = self.provider.lock().await;
            let mut token = provider.token(&[SCOPE]).await.map_err(sanitized)?;
            if self.last().was_refused(token.as_str()) {
                // `gcp_auth` keeps a token until it expires and has no way to
                // drop one, so another provider takes over.
                *provider = self.credentials.provider().await.map_err(sanitized)?;
                token = provider.token(&[SCOPE]).await.map_err(sanitized)?;
            }
            self.last().replace_with(token.as_str());
            Ok(token.as_str().to_owned())
        }

        fn last(&self) -> MutexGuard<'_, LastToken> {
            self.last.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }

    impl LastToken {
        fn was_refused(&self, token: &str) -> bool {
            self.is_refused && self.token == token
        }

        /// Notes a refusal. It may come late, for a token that was replaced
        /// since, and then says nothing about this one.
        fn note_refusal(&mut self, refused: &str) {
            self.is_refused |= self.token == refused;
        }

        /// The metadata server and the `gcloud` tool have caches of their own
        /// and can give a refused token again. It stays refused.
        fn replace_with(&mut self, token: &str) {
            if self.token != token {
                self.token = token.to_owned();
                self.is_refused = false;
            }
        }
    }

    impl TokenSource for GcpAuthSource {
        fn access_token(&self) -> TokenFuture<'_> {
            let tokens = Arc::clone(&self.tokens);
            // `gcp_auth` runs the `gcloud` tool on the thread, and reads files
            // there for a new provider.
            on_a_task_of_its_own(async move { tokens.get().await })
        }

        fn discard_access_token(&self, refused: &str) {
            self.tokens.last().note_refusal(refused);
        }
    }

    /// Waits for `future`. Gives nothing if it panics, as `gcp_auth` does on a
    /// token that is to last longer than its clock can count.
    pub(super) async fn unless_it_panics<T>(future: impl Future<Output = T>) -> Option<T> {
        let mut future = std::pin::pin!(future);
        std::future::poll_fn(|context| {
            // A future that panicked is dropped and never polled again.
            let poll = AssertUnwindSafe(|| future.as_mut().poll(context));
            match catch_unwind(poll) {
                Ok(poll) => poll.map(Some),
                Err(_) => Poll::Ready(None),
            }
        })
        .await
    }

    /// Gets a token on a task of its own. A wait that blocks the thread then
    /// holds up that task alone, and the time limit of the client can end
    /// the request on another thread. The task is cancelled when the client
    /// stops waiting for it, so that it does not hold on to what `gcp_auth`
    /// locks while it renews a token. A panic ends the task, and is an error
    /// here.
    pub(super) fn on_a_task_of_its_own(
        fetch: impl Future<Output = Result<String, BoxError>> + Send + 'static,
    ) -> TokenFuture<'static> {
        // Caught inside the task: a runtime can be set to shut down when a task
        // panics.
        let mut task = CancelledWhenDropped(tokio::spawn(async {
            let fetched = unless_it_panics(fetch).await;
            fetched.unwrap_or_else(|| Err("getting the access token panicked".into()))
        }));
        Box::pin(async move {
            (&mut task.0)
                .await
                .unwrap_or_else(|_| Err("getting the access token was cancelled".into()))
        })
    }

    /// A task that is cancelled when nothing waits for it any longer.
    struct CancelledWhenDropped(tokio::task::JoinHandle<Result<String, BoxError>>);

    impl Drop for CancelledWhenDropped {
        fn drop(&mut self) {
            // Nothing happens to a task that has finished.
            self.0.abort();
        }
    }

    /// Checks a service account key for the mistakes `gcp_auth` handles badly.
    ///
    /// Its error for a key that is not a JSON object quotes the key, and it
    /// panics on the first token request if `token_uri` is not a URI. A key
    /// with any other flaw goes on to `gcp_auth`, which says what is wrong.
    fn check_key(key: &str) -> Result<(), BoxError> {
        let Ok(outline) = serde_json::from_str::<KeyOutline>(key) else {
            return Ok(());
        };
        let complaint = match outline {
            KeyOutline::Text => {
                "the service account key is a JSON string instead of a JSON object: \
                 it may have been encoded twice"
            }
            KeyOutline::NotAnObject => "the service account key is not a JSON object",
            KeyOutline::Object {
                token_uri: Some(token_uri),
            } if !is_http_url(&token_uri) => {
                "the token_uri of the service account key is not an http or https URL"
            }
            KeyOutline::Object { .. } => return Ok(()),
        };
        Err(complaint.into())
    }

    /// Whether `gcp_auth` can send a request to `text`. This is the parser it
    /// gives the value to.
    fn is_http_url(text: &str) -> bool {
        text.parse::<http::Uri>().is_ok_and(|uri| {
            matches!(uri.scheme_str(), Some("http" | "https")) && uri.host().is_some()
        })
    }

    /// What [`check_key`] looks at in a service account key.
    ///
    /// The members other than `token_uri` are skipped the way `gcp_auth`
    /// skips the ones it does not use, so a key it accepts is not refused
    /// here for what one of them holds.
    enum KeyOutline {
        /// A JSON string, as a key that was encoded twice is.
        Text,
        /// A JSON object, with `token_uri` if that member is a string.
        Object { token_uri: Option<String> },
        /// Any other JSON value.
        NotAnObject,
    }

    impl<'de> Deserialize<'de> for KeyOutline {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct OutlineVisitor;

            impl<'de> Visitor<'de> for OutlineVisitor {
                type Value = KeyOutline;

                fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    formatter.write_str("a JSON value")
                }

                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<KeyOutline, A::Error> {
                    let mut token_uri = None;
                    while let Some(name) = map.next_key::<String>()? {
                        if name == "token_uri" {
                            token_uri = match map.next_value()? {
                                TextOrOther::Text(text) => Some(text),
                                TextOrOther::Other(_) => None,
                            };
                        } else {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                    Ok(KeyOutline::Object { token_uri })
                }

                fn visit_str<E>(self, _: &str) -> Result<KeyOutline, E> {
                    Ok(KeyOutline::Text)
                }

                fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<KeyOutline, A::Error> {
                    while seq.next_element::<IgnoredAny>()?.is_some() {}
                    Ok(KeyOutline::NotAnObject)
                }

                fn visit_bool<E>(self, _: bool) -> Result<KeyOutline, E> {
                    Ok(KeyOutline::NotAnObject)
                }

                fn visit_i64<E>(self, _: i64) -> Result<KeyOutline, E> {
                    Ok(KeyOutline::NotAnObject)
                }

                fn visit_u64<E>(self, _: u64) -> Result<KeyOutline, E> {
                    Ok(KeyOutline::NotAnObject)
                }

                fn visit_f64<E>(self, _: f64) -> Result<KeyOutline, E> {
                    Ok(KeyOutline::NotAnObject)
                }

                fn visit_unit<E>(self) -> Result<KeyOutline, E> {
                    Ok(KeyOutline::NotAnObject)
                }
            }

            deserializer.deserialize_any(OutlineVisitor)
        }
    }

    /// A string, or any other value, which is skipped.
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum TextOrOther {
        Text(String),
        Other(IgnoredAny),
    }

    /// Turns an error of `gcp_auth` into one that cannot carry key material.
    ///
    /// Some of its errors quote what they failed to parse. A JSON error
    /// quotes a value of the wrong type, and a PEM error holds the line it
    /// stopped at, which is the whole private key when the key was written
    /// on one line. So only the parts known to be harmless are kept.
    fn sanitized(error: gcp_auth::Error) -> BoxError {
        describe(&error).into()
    }

    /// Whether `gcp_auth` could not set up its HTTPS client.
    fn is_about_tls(error: &gcp_auth::Error) -> bool {
        use gcp_auth::Error;

        matches!(error, Error::Io(context, _) | Error::Other(context, _) if context.contains("TLS"))
    }

    fn describe(error: &gcp_auth::Error) -> String {
        use gcp_auth::Error;

        match error {
            Error::Json(context, source) => {
                format!("{context}: the JSON {}", json_problem(source))
            }
            Error::Io(context, source) => format!("{context}: {source}"),
            Error::Http(context, source) => format!("{context}: {}", with_causes(source)),
            Error::Other(context, source) if *context == HTTP_REQUEST_FAILED => {
                format!("{context}: {}", with_causes(source.as_ref()))
            }
            Error::Other(context, _) => (*context).to_owned(),
            Error::Str(message) => (*message).to_owned(),
            // A kind of error this crate does not know yet is not quoted either.
            _ => "the credentials could not be used".to_owned(),
        }
    }

    /// Says what is wrong with a JSON document without quoting from it.
    fn json_problem(error: &serde_json::Error) -> String {
        use serde_json::error::Category;

        // The name of a missing member comes from the type being read, not
        // from the document, and it is the detail that helps most.
        let text = error.to_string();
        let missing = text
            .strip_prefix("missing field `")
            .and_then(|rest| rest.split('`').next())
            .filter(|name| {
                !name.is_empty()
                    && name
                        .chars()
                        .all(|character| character.is_ascii_alphanumeric() || character == '_')
            });
        if let Some(name) = missing {
            return format!("has no `{name}` member");
        }

        let problem = match error.classify() {
            Category::Io => "could not be read",
            Category::Syntax => "is not valid JSON",
            Category::Eof => "is cut short",
            Category::Data => "does not have the expected members",
        };
        format!(
            "{problem} (line {}, column {})",
            error.line(),
            error.column()
        )
    }

    /// The message of an error followed by those of its causes.
    fn with_causes(error: &(dyn StdError + 'static)) -> String {
        let mut text = error.to_string();
        let mut cause = error.source();
        while let Some(inner) = cause {
            text.push_str(": ");
            text.push_str(&inner.to_string());
            cause = inner.source();
        }
        text
    }

    #[cfg(test)]
    mod tests {
        use super::{GcpAuthSource, LastToken, check_key, describe, json_problem};

        const SECRET: &str = "SECRET_KEY_MATERIAL";
        const TOKEN_URI: &str = "https://oauth2.googleapis.com/token";

        fn key_with(token_uri: &str) -> String {
            serde_json::json!({
                "type": "service_account",
                "private_key": SECRET,
                "client_email": "someone@example.iam.gserviceaccount.com",
                "token_uri": token_uri,
            })
            .to_string()
        }

        /// Everything the error for a key that cannot be registered says.
        fn refusal(key: &str) -> String {
            let error = GcpAuthSource::from_key(key)
                .err()
                .expect("the key should be refused");
            format!("{error}\n{error:?}")
        }

        #[test]
        fn a_refusal_is_noted_for_the_token_it_is_about() {
            let mut last = LastToken::default();
            last.replace_with("first");
            last.note_refusal("first");
            assert!(last.was_refused("first"));

            // From a cache that `gcp_auth` does not know of.
            last.replace_with("first");
            assert!(last.was_refused("first"));

            last.replace_with("second");
            last.note_refusal("first");
            assert!(!last.was_refused("second"));

            last.note_refusal("second");
            last.note_refusal("first");
            assert!(last.was_refused("second"));
        }

        #[test]
        fn accepts_the_token_uri_google_issues() {
            for token_uri in [
                TOKEN_URI,
                "https://accounts.google.com/o/oauth2/token",
                "http://127.0.0.1:8080/token",
            ] {
                assert!(check_key(&key_with(token_uri)).is_ok(), "{token_uri}");
            }
        }

        #[test]
        fn leaves_a_key_without_token_uri_to_gcp_auth() {
            assert!(check_key(r#"{ "type": "authorized_user" }"#).is_ok());
            assert!(check_key(r#"{ "token_uri": 7 }"#).is_ok());
        }

        #[test]
        fn refuses_a_token_uri_that_is_not_an_http_url() {
            for token_uri in [
                "",
                "not a uri",
                "https://oauth2.googleapis.com/to ken",
                "oauth2.googleapis.com/token",
                "ftp://oauth2.googleapis.com/token",
                "/token",
            ] {
                let error = check_key(&key_with(token_uri)).expect_err(token_uri);
                assert!(error.to_string().contains("token_uri"), "{error}");
                assert!(!error.to_string().contains(SECRET), "{error}");
            }
        }

        #[test]
        fn skips_the_members_gcp_auth_does_not_use() {
            // `gcp_auth` reads past these numbers, which no JSON number type
            // of `serde_json` can hold.
            let key = format!(
                r#"{{ "metadata": 1e400, "more": {{ "numbers": [1e999, -1e999] }}, "token_uri": "{TOKEN_URI}" }}"#
            );

            assert!(check_key(&key).is_ok());
        }

        #[test]
        fn refuses_a_key_that_is_not_an_object_without_quoting_it() {
            let twice = serde_json::to_string(&key_with(TOKEN_URI)).expect("a string serializes");
            assert!(refusal(&twice).contains("encoded twice"));

            for key in [
                twice.as_str(),
                "[\"SECRET_KEY_MATERIAL\"]",
                "{ \"private_key\": \"SECRET_KEY_MATERIAL",
                "SECRET_KEY_MATERIAL",
                "7",
            ] {
                let text = refusal(key);
                assert!(!text.contains(SECRET), "{text}");
            }
        }

        #[test]
        fn json_problem_names_a_missing_member_and_nothing_from_the_document() {
            #[derive(Debug, serde::Deserialize)]
            struct Key {
                #[allow(dead_code)]
                private_key: String,
                #[allow(dead_code)]
                retries: u32,
            }

            let missing = serde_json::from_str::<Key>(r#"{ "retries": 1 }"#).unwrap_err();
            assert_eq!(json_problem(&missing), "has no `private_key` member");

            let wrong_type = serde_json::from_str::<Key>(
                r#"{ "private_key": "x", "retries": "SECRET_KEY_MATERIAL" }"#,
            )
            .unwrap_err();
            assert!(wrong_type.to_string().contains(SECRET));
            let problem = json_problem(&wrong_type);
            assert!(!problem.contains(SECRET), "{problem}");
            assert!(
                problem.starts_with("does not have the expected members"),
                "{problem}"
            );
        }

        #[test]
        fn describe_keeps_only_the_label_of_an_error_that_may_quote_the_key() {
            let quoting: Box<dyn std::error::Error + Send + Sync> = SECRET.into();
            let error = gcp_auth::Error::Other("failed to parse PKCS#8 RSA key pair", quoting);

            assert_eq!(describe(&error), "failed to parse PKCS#8 RSA key pair");
        }

        #[test]
        fn describe_keeps_the_causes_of_a_failed_request() {
            let cause: Box<dyn std::error::Error + Send + Sync> = "connection refused".into();
            let error = gcp_auth::Error::Other("HTTP request failed", cause);

            assert_eq!(describe(&error), "HTTP request failed: connection refused");
        }
    }
}

#[cfg(all(test, feature = "gcp-auth"))]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::gcp::{on_a_task_of_its_own, unless_it_panics};
    use super::{TokenFuture, TokenSource};
    use crate::client::http::Request;
    use crate::client::{Client, Error, Transport, TransportFuture};

    /// A token source that blocks its thread, as `gcp_auth` does while the
    /// `gcloud` tool runs.
    struct Blocking;

    impl TokenSource for Blocking {
        fn access_token(&self) -> TokenFuture<'_> {
            on_a_task_of_its_own(async {
                std::thread::sleep(Duration::from_millis(1500));
                Ok("test-token".to_owned())
            })
        }
    }

    /// A transport that is never reached.
    struct Unreached;

    impl Transport for Unreached {
        fn send(&self, _: Request<Vec<u8>>) -> TransportFuture<'_> {
            unreachable!("no token, so no request")
        }
    }

    /// Sets a flag when it is dropped.
    struct Flag(Arc<AtomicBool>);

    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// A token source whose renewal never ends, and that says when the
    /// renewal is dropped.
    struct Renewing(Arc<AtomicBool>);

    impl TokenSource for Renewing {
        fn access_token(&self) -> TokenFuture<'_> {
            let flag = Flag(Arc::clone(&self.0));
            on_a_task_of_its_own(async move {
                let _flag = flag;
                std::future::pending::<()>().await;
                Ok("test-token".to_owned())
            })
        }
    }

    #[tokio::test]
    async fn cancels_the_task_of_a_token_it_stops_waiting_for() {
        let dropped = Arc::new(AtomicBool::new(false));
        let client = Client::with_transport(Unreached)
            .token_source(Renewing(Arc::clone(&dropped)))
            .token_timeout(Duration::from_millis(50))
            .build()
            .unwrap();

        let error = client
            .app("com.some.thing")
            .orders()
            .get("GPA.1111")
            .await
            .unwrap_err();
        // The cancelled task is dropped the next time the runtime gets to it.
        for _ in 0..100 {
            if dropped.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        assert!(error.is_timeout(), "{error:?}");
        assert!(dropped.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn says_that_the_search_for_credentials_panicked() {
        let panicking = async {
            tokio::task::yield_now().await;
            panic!("on purpose")
        };
        assert_eq!(unless_it_panics::<()>(panicking).await, None);
        assert_eq!(unless_it_panics(async { 7 }).await, Some(7));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ends_a_request_whose_token_source_blocks_its_task() {
        let client = Client::with_transport(Unreached)
            .token_source(Blocking)
            .token_timeout(Duration::from_millis(100))
            .build()
            .unwrap();
        let started = Instant::now();

        let error = client
            .app("com.some.thing")
            .orders()
            .get("GPA.1111")
            .await
            .unwrap_err();

        assert!(matches!(error, Error::Auth(_)), "{error:?}");
        assert!(error.is_timeout(), "{error:?}");
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
