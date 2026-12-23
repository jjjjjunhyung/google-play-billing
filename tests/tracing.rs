//! The spans and events of the `tracing` feature.
//!
//! While a single subscriber is set, `tracing` decides once for each callsite
//! whether to record it, by the subscriber of the thread that reaches it
//! first. A test in the same binary that reached a callsite of the crate
//! without a subscriber would switch it off on every thread. So everything
//! here runs in one test, in a binary of its own.
#![cfg(all(feature = "tracing", feature = "push-auth", feature = "reqwest"))]

use std::future::IntoFuture as _;
use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use google_play_billing::client::http::{Request, Response, StatusCode};
use google_play_billing::client::{
    Client, ResponseBody, StaticToken, Transport, TransportError, TransportFuture,
};
use google_play_billing::rtdn::PushVerifier;
use serde_json::{Value, json};
use tracing::Instrument as _;
use tracing::Level;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::fmt::format::FmtSpan;
use tracing_subscriber::layer::SubscriberExt as _;
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, ResponseTemplate};

const PACKAGE: &str = "com.some.thing";
const PURCHASE_TOKEN: &str = "SECRET-PURCHASE-TOKEN";
const ACCESS_TOKEN: &str = "SECRET-ACCESS-TOKEN";

#[tokio::test]
async fn traces_each_request_without_its_url_or_its_tokens() {
    let answered = server_answering(200, "{}").await;
    // An error answer with a canonical name for its status, a reason, and a
    // message that quotes the purchase token.
    let refused = server_answering(
        404,
        &json!({
            "error": {
                "code": 404,
                "message": format!("No purchase {PURCHASE_TOKEN}."),
                "status": "NOT_FOUND",
                "errors": [{ "reason": "REASON-MARKER", "message": "Not found." }],
            }
        })
        .to_string(),
    )
    .await;
    // One whose name for the status is not one of Google's codes.
    let odd = server_answering(
        409,
        &json!({ "error": { "code": 409, "message": "Odd.", "status": "NAME-MARKER" } })
            .to_string(),
    )
    .await;
    let push = push_token();

    let captured = Captured::default();
    {
        let _debug = tracing::subscriber::set_default(captured.subscriber(Level::DEBUG));

        client_for(answered.uri())
            .app(PACKAGE)
            .products()
            .get(PURCHASE_TOKEN)
            .await
            .unwrap();
        client_for(refused.uri())
            .app(PACKAGE)
            .subscriptions()
            .get(PURCHASE_TOKEN)
            .await
            .unwrap_err();
        client_for(odd.uri())
            .app(PACKAGE)
            .products()
            .get(PURCHASE_TOKEN)
            .await
            .unwrap_err();
        Client::with_transport(Unreachable)
            .token_source(StaticToken::new(ACCESS_TOKEN))
            .build()
            .unwrap()
            .app(PACKAGE)
            .products()
            .get(PURCHASE_TOKEN)
            .await
            .unwrap_err();

        // A push whose key the verifier fetches, from a server that fails.
        let verifier = PushVerifier::with_transport(KeysUnavailable)
            .audience("https://example.com/rtdn")
            .service_account("rtdn-push@my-project.iam.gserviceaccount.com")
            .build()
            .unwrap();
        verifier
            .verify(&format!("Bearer {push}"))
            .await
            .unwrap_err();
    }

    let text = captured.text();
    // Each event ends the span of its own request.
    let event = |span: &str, event: &str| {
        let line = text
            .lines()
            .find(|line| line.contains(span) && line.contains(event))
            .unwrap_or_else(|| panic!("{span} … {event} in {text}"));
        line.to_owned()
    };
    let products =
        "request{operation=\"androidpublisher.purchases.productsv2.getproductpurchasev2\"";
    let subscriptions = "request{operation=\"androidpublisher.purchases.subscriptionsv2.get\"";
    event(&format!("{products} status=200}}"), ": done");
    let not_found = event(&format!("{subscriptions} status=404}}"), ": refused");
    assert!(
        not_found.contains("status_name=\"NOT_FOUND\""),
        "{not_found}"
    );
    let odd = event(&format!("{products} status=409}}"), ": refused");
    assert!(odd.contains("status_name=\"\""), "{odd}");
    let unreachable = event(&format!("{products}}}"), ": failed");
    assert!(unreachable.contains("error=\"connect\""), "{unreachable}");
    let keys = event(
        "request{operation=\"oauth2.v3.certs\" status=500}",
        ": failed",
    );
    assert!(keys.contains("error=\"answer\""), "{keys}");
    for secret in [
        PURCHASE_TOKEN,
        ACCESS_TOKEN,
        push.as_str(),
        "/androidpublisher/v3/",
        "oauth2/v3/certs",
        "No purchase",
        "REASON-MARKER",
        "NAME-MARKER",
    ] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }

    // A detail that was skipped is told of also with DEBUG left out.
    let skipping = Captured::default();
    {
        let _info = tracing::subscriber::set_default(skipping.subscriber(Level::INFO));
        let odd_time = server_answering(200, r#"{ "startTime": "TIME-MARKER" }"#).await;
        Client::builder()
            .token_source(StaticToken::new(ACCESS_TOKEN))
            .base_url(odd_time.uri())
            .skip_unreadable_details()
            .build()
            .unwrap()
            .app(PACKAGE)
            .subscriptions()
            .get(PURCHASE_TOKEN)
            .await
            .unwrap();
    }
    let text = skipping.text();
    assert!(text.contains("WARN"), "{text}");
    assert!(text.contains("skipped detail=\"startTime\""), "{text}");
    assert!(!text.contains("TIME-MARKER"), "{text}");

    // With DEBUG left out, the request has no span of its own, and the span
    // of the caller keeps its own status.
    let outer = Captured::default();
    {
        let _info = tracing::subscriber::set_default(outer.subscriber(Level::INFO));
        let caller = tracing::info_span!(
            target: "google_play_billing::caller",
            "caller",
            status = 7_u16
        );
        async {
            let client = client_for(refused.uri());
            let fetched = client
                .app(PACKAGE)
                .subscriptions()
                .get(PURCHASE_TOKEN)
                .await;
            assert!(fetched.is_err());
            tracing::info!(target: "google_play_billing::caller", "after");
        }
        .instrument(caller)
        .await;
    }
    let text = outer.text();
    assert!(text.contains("caller{status=7}"), "{text}");
    assert!(!text.contains("status=404"), "{text}");
    assert!(!text.contains("request{"), "{text}");

    // A request the caller drops once the head of the answer has come keeps
    // the status in its span, which closes without an event of its own.
    let dropped = Captured::default();
    {
        let _debug = tracing::subscriber::set_default(dropped.subscriber_with_closes(Level::DEBUG));
        let client = Client::with_transport(BodyNeverArrives)
            .token_source(StaticToken::new(ACCESS_TOKEN))
            .build()
            .unwrap();
        let fetch = client
            .app(PACKAGE)
            .products()
            .get(PURCHASE_TOKEN)
            .into_future();
        let gave_up = tokio::time::timeout(Duration::from_millis(50), fetch).await;
        assert!(gave_up.is_err());
    }
    let text = dropped.text();
    assert!(text.contains("status=200"), "{text}");
    assert!(text.contains("close"), "{text}");
    assert!(!text.contains("done"), "{text}");
}

fn client_for(base_url: String) -> Client {
    Client::builder()
        .token_source(StaticToken::new(ACCESS_TOKEN))
        .base_url(base_url)
        .build()
        .expect("the client should build")
}

async fn server_answering(status: u16, body: &str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(status).set_body_string(body))
        .mount(&server)
        .await;
    server
}

/// A token in the shape of those Pub/Sub sends, which names a key and so
/// makes the verifier fetch Google's keys.
fn push_token() -> String {
    let part = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let header = part(json!({ "alg": "RS256", "kid": "key-1", "typ": "JWT" }));
    let claims = part(json!({ "iat": 1_700_000_000, "exp": 1_700_003_600 }));
    format!("{header}.{claims}.AQ")
}

/// A server that no connection reaches.
struct Unreachable;

impl Transport for Unreachable {
    fn send(&self, _request: Request<Vec<u8>>) -> TransportFuture<'_> {
        Box::pin(async { Err(TransportError::connect("no route to the server")) })
    }
}

/// A server whose answer has a head but never a body.
struct BodyNeverArrives;

impl Transport for BodyNeverArrives {
    fn send(&self, _request: Request<Vec<u8>>) -> TransportFuture<'_> {
        Box::pin(async { Ok(Response::new(ResponseBody::reading(std::future::pending()))) })
    }
}

/// Google's key server, failing.
struct KeysUnavailable;

impl Transport for KeysUnavailable {
    fn send(&self, _request: Request<Vec<u8>>) -> TransportFuture<'_> {
        Box::pin(async {
            let mut response = Response::new(ResponseBody::from(Vec::new()));
            *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            Ok(response)
        })
    }
}

/// The text the subscriber of [`subscriber`](Self::subscriber) writes.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Captured {
    /// A subscriber that writes here the events the crate traces at `level`
    /// and above.
    fn subscriber(&self, level: Level) -> impl tracing::Subscriber + Send + Sync + 'static {
        self.subscriber_with(level, FmtSpan::NONE)
    }

    /// The same, writing each span as well when it closes.
    fn subscriber_with_closes(
        &self,
        level: Level,
    ) -> impl tracing::Subscriber + Send + Sync + 'static {
        self.subscriber_with(level, FmtSpan::CLOSE)
    }

    fn subscriber_with(
        &self,
        level: Level,
        spans: FmtSpan,
    ) -> impl tracing::Subscriber + Send + Sync + 'static {
        tracing_subscriber::registry()
            .with(
                tracing_subscriber::fmt::layer()
                    .with_writer(self.clone())
                    .with_ansi(false)
                    .without_time()
                    .with_span_events(spans),
            )
            .with(Targets::new().with_target("google_play_billing", level))
    }

    fn text(&self) -> String {
        let bytes = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

impl io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut written = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        written.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl tracing_subscriber::fmt::MakeWriter<'_> for Captured {
    type Writer = Self;

    fn make_writer(&self) -> Self {
        self.clone()
    }
}
