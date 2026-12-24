//! The stand-in for Google Play that the `test-util` feature gives to tests.

#![cfg(feature = "test-util")]

use std::time::Duration;

use google_play_billing::Timestamp;
use google_play_billing::client::{ApiError, Client, Error, StaticToken, TransportError};
use google_play_billing::orders::Order;
use google_play_billing::rtdn::{
    DeveloperNotification, OneTimeProductNotificationType, PushEnvelope,
    SubscriptionNotificationType, VoidedProductType,
};
use google_play_billing::test_util::{self, Answer, FakeGooglePlay};
use serde_json::json;

const PACKAGE: &str = "com.some.thing";

/// Fetches a subscription from a Google Play that gives `answer`.
async fn fetch(answer: Answer) -> Result<(), Error> {
    let play = FakeGooglePlay::new();
    play.will_answer(answer);
    let client = play.client();
    let fetched = client.app(PACKAGE).subscriptions().get("TOKEN").await;
    fetched.map(drop)
}

async fn api_error(answer: Answer) -> ApiError {
    match fetch(answer).await {
        Err(Error::Api(error)) => error,
        other => panic!("an error of Google Play was expected: {other:?}"),
    }
}

#[tokio::test]
async fn gives_the_answers_in_order_and_keeps_the_requests() {
    let play = FakeGooglePlay::new();
    let expiry: Timestamp = "2027-03-01T00:00:00Z".parse().unwrap();
    let subscription = test_util::active_subscription("premium", expiry);
    let product = test_util::purchased_product("coins");
    let mut order = Order::default();
    order.order_id = Some("GPA.1".to_owned());
    play.will_answer(Answer::json(&subscription));
    play.will_answer(Answer::json(&product));
    play.will_answer(Answer::empty());
    play.will_answer(Answer::json(&json!({ "orders": [order] })));

    let client = play.client();
    let app = client.app(PACKAGE);

    let fetched = app.subscriptions().get("TOKEN-1").await.unwrap();
    assert_eq!(fetched, subscription);
    let fetched = app.products().get("TOKEN-2").await.unwrap();
    assert_eq!(fetched, product);
    app.products().consume("coins", "TOKEN-2").await.unwrap();
    let orders = app.orders().batch_get(&["GPA.1"]).await.unwrap();
    assert_eq!(orders, [order]);
    assert_eq!(
        play.called(),
        [
            "androidpublisher.purchases.subscriptionsv2.get",
            "androidpublisher.purchases.productsv2.getproductpurchasev2",
            "androidpublisher.purchases.products.consume",
            "androidpublisher.orders.batchget",
        ]
    );
    let requests = play.requests();
    assert!(requests[0].uri().path().ends_with("/tokens/TOKEN-1"));
    assert!(
        requests[2]
            .uri()
            .path()
            .ends_with("/coins/tokens/TOKEN-2:consume")
    );
}

#[tokio::test]
#[should_panic = "no answer is left for androidpublisher.purchases.subscriptionsv2.get"]
async fn panics_when_no_answer_is_left() {
    let client = FakeGooglePlay::new().client();

    let _ = client.app(PACKAGE).subscriptions().get("TOKEN").await;
}

#[tokio::test]
async fn debug_output_leaves_out_the_requests_and_the_bodies() {
    let play = FakeGooglePlay::new();
    play.will_answer(Answer::new(404, "SECRET in a body"));
    play.will_answer(Answer::new(404, "SECRET in a body"));
    let _ = play.client().app(PACKAGE).products().get("SECRET").await;

    assert_eq!(
        format!("{play:?}"),
        "FakeGooglePlay { called: [\"androidpublisher.purchases.productsv2.getproductpurchasev2\"], \
         answers_left: 1 }"
    );
    assert_eq!(
        format!("{:?}", play.requests()),
        "[SentRequest { called: \"androidpublisher.purchases.productsv2.getproductpurchasev2\", .. }]"
    );
    assert_eq!(
        format!("{:?}", Answer::new(404, "SECRET in a body")),
        "Answer { status: 404, body: 16 bytes }"
    );
}

#[test]
fn makes_purchases_that_were_just_bought() {
    let expiry: Timestamp = "2027-03-01T00:00:00Z".parse().unwrap();
    let before = "2027-02-28T00:00:00Z".parse().unwrap();

    let subscription = test_util::active_subscription("premium", expiry);
    assert!(subscription.grants_access_to_at("premium", before));
    assert!(!subscription.grants_access_to_at("premium", expiry));
    assert!(subscription.needs_acknowledgement());
    assert!(subscription.test_purchase.is_none());

    let product = test_util::purchased_product("coins");
    assert!(product.is_purchased());
    assert!(product.needs_acknowledgement());
    assert_eq!(
        product.product_line_item[0].product_id.as_deref(),
        Some("coins")
    );
    assert!(product.test_purchase_context.is_none());
}

#[tokio::test]
async fn gives_errors_the_client_tells_apart() {
    let error = api_error(Answer::error(400, "invalid")).await;
    assert_eq!((error.status, error.reason()), (400, Some("invalid")));
    assert!(error.is_invalid_purchase_token());
    let error = api_error(Answer::error(401, "permissionDenied")).await;
    assert!(error.is_permission_denied());
    let error = api_error(Answer::error(409, "concurrentUpdate")).await;
    assert!(error.is_concurrent_update());

    let busy = Answer::error(503, "backendError").retry_after(Duration::from_secs(7));
    let error = api_error(busy).await;
    assert!(error.is_retryable());
    assert_eq!(error.retry_after, Some(Duration::from_secs(7)));

    let error = api_error(Answer::new(502, "<html>")).await;
    assert_eq!(error.message, "<html>");
    let error = fetch(Answer::new(200, "<html>")).await.unwrap_err();
    assert!(matches!(error, Error::Decode(_)), "{error:?}");
    let error = fetch(Answer::failed(TransportError::connect("refused"))).await;
    assert!(error.unwrap_err().is_connect());
    let error = fetch(Answer::failed(TransportError::timeout("too slow"))).await;
    assert!(error.unwrap_err().is_timeout());
}

#[test]
fn makes_pushes_that_parse_to_the_notification() {
    let renewed = SubscriptionNotificationType::Renewed;
    let bought = OneTimeProductNotificationType::Purchased;
    let voided = VoidedProductType::OneTime;
    let notifications: [DeveloperNotification; 3] = [
        test_util::subscription_notification(PACKAGE, renewed, "TOKEN"),
        test_util::one_time_product_notification(PACKAGE, bought, "TOKEN", "coins"),
        test_util::voided_purchase_notification(PACKAGE, voided, "TOKEN", "GPA.1"),
    ];
    for notification in notifications {
        let body = test_util::push_body("message-1", &notification);

        let envelope = PushEnvelope::from_slice(&body).unwrap();
        assert_eq!(envelope.message.message_id, "message-1");
        assert_eq!(envelope.message.publish_time, Some(notification.event_time));
        let parsed = envelope.notification().unwrap();
        assert_eq!(parsed.purchase_token(), Some("TOKEN"));
        assert_eq!(parsed, notification);
    }
}

#[tokio::test(start_paused = true)]
async fn a_client_of_your_own_settings_takes_an_answer_for_each_try() {
    let play = FakeGooglePlay::new();
    let client = Client::with_transport(play.clone())
        .token_source(StaticToken::new("access-token"))
        .fetch_retries(2)
        .build()
        .unwrap();
    play.will_answer(Answer::failed(TransportError::timeout("too slow")));
    play.will_answer(Answer::error(503, "backendError"));
    play.will_answer(Answer::json(&test_util::purchased_product("coins")));

    let purchase = client.app(PACKAGE).products().get("TOKEN").await.unwrap();

    assert!(purchase.is_purchased());
    assert_eq!(play.called().len(), 3);
}

#[cfg(feature = "push-auth")]
#[tokio::test]
async fn signs_pushes_for_a_verifier_that_has_its_key() {
    use google_play_billing::rtdn::{PushAuthError, PushVerifier};
    use google_play_billing::test_util::PushSigner;

    const AUDIENCE: &str = "https://example.com/rtdn";
    const SERVICE_ACCOUNT: &str = "rtdn-push@my-project.iam.gserviceaccount.com";

    let signer = PushSigner::new();
    let authorization = signer.authorization(AUDIENCE, SERVICE_ACCOUNT);
    let verifier = PushVerifier::with_transport(signer.clone())
        .audience(AUDIENCE)
        .service_account(SERVICE_ACCOUNT)
        .build()
        .unwrap();
    let token = verifier.verify(&authorization).await.unwrap();
    let valid_for = token.expires_at.duration_since(token.issued_at);
    assert_eq!(valid_for.as_secs(), 3600);

    let another = signer.authorization("https://example.com/other", SERVICE_ACCOUNT);
    let checked = verifier.verify(&another).await;
    assert!(matches!(checked, Err(PushAuthError::WrongAudience)));
    let another = signer.authorization(AUDIENCE, "other@example.com");
    let checked = verifier.verify(&another).await;
    assert!(matches!(checked, Err(PushAuthError::WrongServiceAccount)));
    let another = PushSigner::new().authorization(AUDIENCE, SERVICE_ACCOUNT);
    let checked = verifier.verify(&another).await;
    assert!(matches!(checked, Err(PushAuthError::InvalidSignature)));

    // Google's keys cannot be fetched.
    let play = FakeGooglePlay::new();
    play.will_answer(Answer::error(503, "backendError"));
    let verifier = PushVerifier::with_transport(play)
        .audience(AUDIENCE)
        .service_account(SERVICE_ACCOUNT)
        .build()
        .unwrap();
    let error = verifier.verify(&authorization).await.unwrap_err();
    assert!(!error.is_rejection());
}
