//! Access tokens from a service account key, against a local mock of Google's
//! token server and of the Google Play Developer API, and the credentials of
//! the environment.
//!
//! The key is made here, with the crypto of the `push-auth` feature.

#![cfg(all(feature = "gcp-auth", feature = "push-auth", feature = "reqwest"))]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use aws_lc_rs::encoding::{AsDer as _, Pkcs8V1Der};
use aws_lc_rs::rsa::{KeyPair, KeySize};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use google_play_billing::client::{Client, Error};
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const PACKAGE: &str = "com.some.thing";

/// The key of a service account whose tokens come from `token_uri`.
fn key(token_uri: &str) -> String {
    let pair = KeyPair::generate(KeySize::Rsa2048).unwrap();
    let der: Pkcs8V1Der<'_> = pair.as_der().unwrap();
    let body = STANDARD.encode(der.as_ref());
    json!({
        "type": "service_account",
        "client_email": "someone@example.iam.gserviceaccount.com",
        "private_key": format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n"),
        "token_uri": token_uri,
    })
    .to_string()
}

/// A server that gives out `token-1`, then `token-2` and so on, each good for
/// an hour, and takes only the token `accepted` for a fetch of an order. It
/// refuses any other with `refusal`.
async fn google(accepted: &str, refusal: serde_json::Value) -> MockServer {
    let server = MockServer::start().await;
    let given = AtomicUsize::new(0);
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(move |_: &Request| {
            let number = given.fetch_add(1, Ordering::SeqCst) + 1;
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(50))
                .set_body_json(json!({
                    "access_token": format!("token-{number}"),
                    "expires_in": 3600,
                    "token_type": "Bearer",
                }))
        })
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(header("authorization", format!("Bearer {accepted}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "state": "PROCESSED" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(401).set_body_json(refusal))
        .mount(&server)
        .await;
    server
}

fn client(server: &MockServer) -> Client {
    Client::builder()
        .service_account_json(&key(&format!("{}/token", server.uri())))
        .unwrap()
        .base_url(server.uri())
        .build()
        .unwrap()
}

async fn fetch(client: &Client) -> Result<(), Error> {
    client.app(PACKAGE).orders().get("GPA.1111").await.map(drop)
}

/// How many access tokens `server` was asked for.
async fn tokens_got(server: &MockServer) -> usize {
    let requests = server.received_requests().await.unwrap();
    requests
        .iter()
        .filter(|request| request.url.path() == "/token")
        .count()
}

/// How Google refuses a token it does not take.
fn not_a_token() -> serde_json::Value {
    json!({
        "error": {
            "code": 401,
            "message": "Request had invalid authentication credentials.",
            "status": "UNAUTHENTICATED",
        }
    })
}

#[tokio::test]
async fn gets_another_token_once_google_refused_the_one_it_kept() {
    let server = google("token-2", not_a_token()).await;
    let client = client(&server);

    let refused = fetch(&client).await.unwrap_err();
    let fetched = fetch(&client).await;
    let fetched_again = fetch(&client).await;

    assert_eq!(refused.as_api_error().unwrap().status, 401);
    fetched.unwrap();
    fetched_again.unwrap();
    assert_eq!(tokens_got(&server).await, 2);
}

#[tokio::test]
async fn keeps_its_token_when_the_account_lacks_a_permission() {
    // The status and the reason Google Play gives for an account that was not
    // invited.
    let refusal = json!({
        "error": { "code": 401, "errors": [{ "reason": "permissionDenied" }] }
    });
    let server = google("no-token", refusal).await;
    let client = client(&server);

    for _ in 0..3 {
        let error = fetch(&client).await.unwrap_err();
        assert!(error.as_api_error().unwrap().is_permission_denied());
    }

    assert_eq!(tokens_got(&server).await, 1);
}

#[tokio::test]
async fn a_token_that_lasts_longer_than_the_clock_counts_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "token-1",
            "expires_in": u64::MAX,
            "token_type": "Bearer",
        })))
        .mount(&server)
        .await;
    let client = client(&server);

    // `gcp_auth` panics, and keeps nothing that stops the next request.
    for _ in 0..2 {
        let error = fetch(&client).await.unwrap_err();
        let Error::Auth(cause) = error else {
            panic!("{error:?}");
        };
        assert_eq!(cause.to_string(), "getting the access token panicked");
    }
    assert_eq!(tokens_got(&server).await, 2);
}

#[tokio::test]
async fn says_why_the_token_server_could_not_be_reached() {
    // Nothing can listen on the port 0.
    let client = Client::builder()
        .service_account_json(&key("http://127.0.0.1:0/token"))
        .unwrap()
        .base_url("http://127.0.0.1:0")
        .build()
        .unwrap();

    let error = fetch(&client).await.unwrap_err();

    let Error::Auth(cause) = error else {
        panic!("{error:?}");
    };
    // The causes, down to that of the system, are there only for as long as
    // `gcp_auth` words it this way.
    let cause = cause.to_string();
    assert!(cause.starts_with("HTTP request failed: "), "{cause}");
    assert!(cause.contains("(os error "), "{cause}");
}

#[tokio::test]
async fn requests_at_the_same_time_share_one_new_token() {
    let server = google("token-2", not_a_token()).await;
    let client = client(&server);

    // The first five all carry `token-1`, and are all refused.
    for expected in [Err(401), Ok(())] {
        let (a, b, c, d, e) = tokio::join!(
            fetch(&client),
            fetch(&client),
            fetch(&client),
            fetch(&client),
            fetch(&client),
        );
        for answer in [a, b, c, d, e] {
            let answer = answer.map_err(|error| error.as_api_error().unwrap().status);
            assert_eq!(answer, expected);
        }
    }

    assert_eq!(tokens_got(&server).await, 2);
}

/// Runs the test below in a process of its own, for it needs another
/// environment.
#[cfg(unix)]
#[test]
fn does_not_turn_to_the_gcloud_tool_without_root_certificates() {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt as _;

    let home = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("credentials");
    let gcloud = home.join("gcloud");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(&gcloud, "#!/bin/sh\necho token\n").unwrap();
    std::fs::set_permissions(&gcloud, Permissions::from_mode(0o755)).unwrap();

    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "finds_no_root_certificates", "--ignored"])
        .env_clear()
        .env("HOME", &home)
        .env("PATH", &home)
        .env("SSL_CERT_FILE", home.join("missing.pem"))
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
}

#[ignore = "needs an environment without root certificates"]
#[tokio::test]
async fn finds_no_root_certificates() {
    let found = Client::builder().application_default_credentials().await;

    let error = std::error::Error::source(&found.err().unwrap())
        .unwrap()
        .to_string();
    assert!(error.contains("TLS root certificates"), "{error}");
}
