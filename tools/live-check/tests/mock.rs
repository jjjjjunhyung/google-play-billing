//! Runs the checker against a mock of Google. Everything a purchase would
//! say has "secret" in it here, and no line of a report may repeat it.

use std::time::{Duration, Instant};

use base64::Engine as _;
use live_check::check::{fingerprint, run, run_until};
use live_check::config::{Action, Config, Credentials, Mode};
use live_check::report::Report;
use serde_json::{Value, json};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const APP: &str = "/androidpublisher/v3/applications/com.example.app";
const SUBSCRIPTION: &str = "projects/p/subscriptions/s";
const SUBSCRIPTION_TOKEN: &str = "subscription-token-secret";
const PRODUCT_TOKEN: &str = "product-token-secret";
const SUBSCRIPTION_ORDER: &str = "GPA.1111-secret";
const PRODUCT_ORDER: &str = "GPA.2222-secret";
const ACKNOWLEDGE: &str =
    "purchases/subscriptions/premium-secret/tokens/subscription-token-secret:acknowledge";
const NONE: [String; 0] = [];

fn config(server: &MockServer) -> Config {
    let mut config = Config::new(
        "com.example.app",
        Credentials::AccessToken("access-token-secret".to_owned()),
    );
    config.api_base_url = format!("{}/", server.uri());
    config.pubsub_base_url = format!("{}/", server.uri());
    config.pull_wait = Duration::from_millis(500);
    config.settle_wait = Duration::from_millis(10);
    config.settle_tries = 4;
    config
}

fn with_pubsub(mut config: Config) -> Config {
    config.pubsub_subscription = Some(SUBSCRIPTION.to_owned());
    config
}

fn subscription_path(token: &str) -> String {
    format!("purchases/subscriptionsv2/tokens/{token}")
}

fn product_path() -> String {
    format!("purchases/productsv2/tokens/{PRODUCT_TOKEN}")
}

async fn get(server: &MockServer, resource: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(format!("{APP}/{resource}")))
        .and(header("authorization", "Bearer access-token-secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

/// Answers the first `times` requests for a resource with `body`. A mock
/// mounted after it answers the later ones.
async fn get_at_first(server: &MockServer, resource: &str, body: Value, times: u64) {
    Mock::given(method("GET"))
        .and(path(format!("{APP}/{resource}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .up_to_n_times(times)
        .mount(server)
        .await;
}

async fn get_fails(server: &MockServer, resource: &str, status: u16) {
    Mock::given(method("GET"))
        .and(path(format!("{APP}/{resource}")))
        .respond_with(ResponseTemplate::new(status))
        .mount(server)
        .await;
}

/// Expects a resource to be left alone.
async fn untouched(server: &MockServer, resource: &str) {
    Mock::given(path(format!("{APP}/{resource}")))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(server)
        .await;
}

async fn post(server: &MockServer, resource: &str, body: Value, times: u64) {
    Mock::given(method("POST"))
        .and(path(format!("{APP}/{resource}")))
        .and(header("authorization", "Bearer access-token-secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .expect(times)
        .mount(server)
        .await;
}

fn received(notification: &Value, id: u32) -> Value {
    let data = base64::engine::general_purpose::STANDARD.encode(notification.to_string());
    json!({
        "ackId": format!("ack-{id}-secret"),
        "deliveryAttempt": 0,
        "message": {
            "data": data,
            "messageId": id.to_string(),
            "publishTime": "2026-12-13T12:00:00.123Z",
            "attributes": {"secret-key": "secret-value", "secretKey": "secret-value"},
        },
    })
}

/// Makes the subscription hand out `batches` of messages, one a pull, and
/// nothing after them.
async fn pubsub(server: &MockServer, batches: Vec<Vec<Value>>) {
    let mut id = 0;
    for notifications in batches {
        let messages: Vec<Value> = notifications
            .iter()
            .map(|notification| {
                id += 1;
                received(notification, id)
            })
            .collect();
        Mock::given(method("POST"))
            .and(path(format!("/v1/{SUBSCRIPTION}:pull")))
            .and(header("authorization", "Bearer access-token-secret"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"receivedMessages": messages})),
            )
            .up_to_n_times(1)
            .mount(server)
            .await;
    }
    Mock::given(method("POST"))
        .and(path(format!("/v1/{SUBSCRIPTION}:pull")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(server)
        .await;
    leases(server).await;
}

/// What the checker asks of Pub/Sub besides pulling: the settings of the
/// subscription, which has no dead-letter policy, and leases.
async fn leases(server: &MockServer) {
    settings(
        server,
        json!({"name": SUBSCRIPTION, "ackDeadlineSeconds": 10}),
    )
    .await;
    Mock::given(method("POST"))
        .and(path(format!("/v1/{SUBSCRIPTION}:modifyAckDeadline")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(server)
        .await;
}

async fn settings(server: &MockServer, settings: Value) {
    Mock::given(method("GET"))
        .and(path(format!("/v1/{SUBSCRIPTION}")))
        .and(header("authorization", "Bearer access-token-secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(settings))
        .mount(server)
        .await;
}

/// Runs `act` on the purchase with that purchase token.
async fn act(mut config: Config, action: Action, token: &str) -> Result<Report, String> {
    config.act_purchase = Some(fingerprint(token));
    run(config, Mode::Act(action)).await
}

fn subscription_notification(kind: i32, token: &str, millis: u64) -> Value {
    json!({
        "version": "1.0",
        "packageName": "com.example.app",
        "eventTimeMillis": millis.to_string(),
        "subscriptionNotification": {
            "version": "1.0",
            "notificationType": kind,
            "purchaseToken": token,
            "subscriptionId": "premium-secret",
        },
    })
}

fn product_notification() -> Value {
    json!({
        "version": "1.0",
        "packageName": "com.example.app",
        "eventTimeMillis": "1765627202000",
        "oneTimeProductNotification": {
            "version": "1.0",
            "notificationType": 1,
            "purchaseToken": PRODUCT_TOKEN,
            "sku": "coins-secret",
        },
    })
}

fn test_notification() -> Value {
    json!({
        "version": "1.0",
        "packageName": "com.example.app",
        "eventTimeMillis": "1765627203000",
        "testNotification": {"version": "1.0"},
    })
}

fn subscription_purchase(state: &str, acknowledgement: &str) -> Value {
    json!({
        "kind": "androidpublisher#subscriptionPurchaseV2",
        "startTime": "2026-12-13T12:00:00.123Z",
        "regionCode": "KR",
        "subscriptionState": state,
        "acknowledgementState": acknowledgement,
        "etag": "etag-secret",
        "lineItems": [{
            "productId": "premium-secret",
            "expiryTime": "2026-12-13T12:05:00.123Z",
            "autoRenewingPlan": {
                "autoRenewEnabled": true,
                "recurringPrice": {"currencyCode": "KRW", "units": "5500"},
            },
            "offerDetails": {"basePlanId": "monthly-secret"},
            "latestSuccessfulOrderId": SUBSCRIPTION_ORDER,
        }],
        "externalAccountIdentifiers": {"obfuscatedExternalAccountId": "account-secret"},
        "testPurchase": {},
    })
}

fn active() -> Value {
    subscription_purchase(
        "SUBSCRIPTION_STATE_ACTIVE",
        "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED",
    )
}

fn product_purchase(state: &str, acknowledgement: &str, consumption: &str) -> Value {
    json!({
        "kind": "androidpublisher#productPurchaseV2",
        "orderId": PRODUCT_ORDER,
        "purchaseCompletionTime": "2026-12-13T12:00:02Z",
        "purchaseStateContext": {"purchaseState": state},
        "acknowledgementState": acknowledgement,
        "regionCode": "KR",
        "productLineItem": [{
            "productId": "coins-secret",
            "productOfferDetails": {"quantity": 1, "refundableQuantity": 1, "consumptionState": consumption},
        }],
        "testPurchaseContext": {"fopType": "TEST"},
    })
}

fn bought() -> Value {
    product_purchase(
        "PURCHASED",
        "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED",
        "CONSUMPTION_STATE_YET_TO_BE_CONSUMED",
    )
}

/// An order with every member of the API revision set.
fn order(order_id: &str, state: &str, created: &str) -> Value {
    let batch: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/batch_get_orders_response.full.json"
    ))
    .unwrap();
    let mut order = batch["orders"][0].clone();
    order["orderId"] = json!(order_id);
    order["state"] = json!(state);
    order["createTime"] = json!(created);
    order["purchaseToken"] = json!("order-token-secret");
    order["lineItems"][0]["productId"] = json!("premium-secret");
    order
}

fn processed(order_id: &str) -> Value {
    order(order_id, "PROCESSED", "2026-12-13T12:00:01Z")
}

fn voided_purchases() -> Value {
    json!({
        "voidedPurchases": [{
            "kind": "androidpublisher#voidedPurchase",
            "purchaseToken": "voided-token-secret",
            "orderId": "GPA.3333-secret",
            "purchaseTimeMillis": "1765627200000",
            "voidedTimeMillis": "1765627300000",
            "voidedSource": 0,
            "voidedReason": 1,
        }],
    })
}

/// The order of the subscription, one by one and in a batch.
async fn subscription_order(server: &MockServer) {
    let order = processed(SUBSCRIPTION_ORDER);
    get(
        server,
        &format!("orders/{SUBSCRIPTION_ORDER}"),
        order.clone(),
    )
    .await;
    get(server, "orders:batchGet", json!({"orders": [order]})).await;
}

fn assert_nothing_secret(report: &Report) {
    for line in report.lines() {
        assert!(!line.to_lowercase().contains("secret"), "{line}");
    }
}

/// The JSON bodies of the requests to the paths that end in `ending`.
async fn bodies(server: &MockServer, ending: &str) -> Vec<Value> {
    let requests = server.received_requests().await.unwrap();
    requests
        .iter()
        .filter(|request| request.url.path().ends_with(ending))
        .map(|request| serde_json::from_slice(&request.body).unwrap_or(Value::Null))
        .collect()
}

fn has_line(report: &Report, line: &str) -> bool {
    report.lines().iter().any(|printed| printed == line)
}

#[tokio::test]
async fn inspect_finds_nothing_wrong_with_answers_the_crate_reads_in_full() {
    let server = MockServer::start().await;
    pubsub(
        &server,
        vec![vec![
            subscription_notification(4, SUBSCRIPTION_TOKEN, 1_765_627_200_000),
            product_notification(),
            test_notification(),
        ]],
    )
    .await;
    let subscription =
        subscription_purchase("SUBSCRIPTION_STATE_ACTIVE", "ACKNOWLEDGEMENT_STATE_PENDING");
    get(
        &server,
        &subscription_path(SUBSCRIPTION_TOKEN),
        subscription,
    )
    .await;
    get(&server, &product_path(), bought()).await;
    let orders = [processed(SUBSCRIPTION_ORDER), processed(PRODUCT_ORDER)];
    get(
        &server,
        &format!("orders/{SUBSCRIPTION_ORDER}"),
        orders[0].clone(),
    )
    .await;
    get(
        &server,
        &format!("orders/{PRODUCT_ORDER}"),
        orders[1].clone(),
    )
    .await;
    get(&server, "orders:batchGet", json!({"orders": orders})).await;
    get(&server, "purchases/voidedpurchases", voided_purchases()).await;

    let report = run(with_pubsub(config(&server)), Mode::Inspect)
        .await
        .unwrap();

    assert_eq!(report.findings(), NONE);
    assert_eq!(report.times_worked("purchases.subscriptionsv2.get"), 1);
    assert_eq!(
        report.times_worked("purchases.productsv2.getproductpurchasev2"),
        1
    );
    assert_eq!(report.times_worked("orders.get"), 2);
    assert_eq!(report.times_worked("orders.batchGet"), 1);
    assert_eq!(report.times_worked("purchases.voidedpurchases.list"), 1);
    assert_eq!(
        report.times_worked("purchases.subscriptions.acknowledge"),
        0
    );
    assert_eq!(
        report.times_notified("subscription SUBSCRIPTION_PURCHASED"),
        1
    );
    assert_eq!(
        report.times_notified("one-time product ONE_TIME_PRODUCT_PURCHASED"),
        1
    );
    assert_eq!(report.times_notified("test"), 1);
    let line = format!(
        "purchases.subscriptionsv2.get  purchase {}: SUBSCRIPTION_STATE_ACTIVE ACKNOWLEDGEMENT_STATE_PENDING, 1 line item(s)",
        fingerprint(SUBSCRIPTION_TOKEN)
    );
    assert!(has_line(&report, &line));
    assert!(has_line(
        &report,
        "members seen in notification: 15 of the 27 documented"
    ));
    assert_nothing_secret(&report);

    // The messages are leased while the run lasts and handed back after it,
    // and nothing is acknowledged: not a message and not a purchase.
    let leases = bodies(&server, ":modifyAckDeadline").await;
    assert_eq!(leases.len(), 2);
    assert_eq!(leases[0]["ackDeadlineSeconds"], 600);
    assert_eq!(leases[1]["ackDeadlineSeconds"], 0);
    assert_eq!(leases[1]["ackIds"].as_array().map(Vec::len), Some(3));
    assert!(bodies(&server, ":acknowledge").await.is_empty());
}

#[tokio::test]
async fn what_the_revision_does_not_have_is_counted_and_not_named() {
    let server = MockServer::start().await;
    let mut subscription = active();
    subscription["subscriptionState"] = json!("SECRET_STATE");
    subscription["secretMember"] = json!({"inner": "inner-secret"});
    subscription["SECRET_MEMBER"] = json!(null);
    subscription["lineItems"][0]["secretMember"] = json!("another-secret");
    get(
        &server,
        &subscription_path(SUBSCRIPTION_TOKEN),
        subscription,
    )
    .await;
    let mut voided = voided_purchases();
    voided["voidedPurchases"][0]["voidedReason"] = json!(99);
    get(&server, "purchases/voidedpurchases", voided).await;
    subscription_order(&server).await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    let report = run(config, Mode::Inspect).await.unwrap();

    assert_eq!(
        report.findings(),
        [
            "purchases.subscriptionsv2.get: the answer has 2 member(s) at the top that the API revision does not document",
            "purchases.subscriptionsv2.get: the answer has 1 member(s) under `lineItems[]` that the API revision does not document",
            "purchases.subscriptionsv2.get: `subscriptionState` holds a constant the API revision does not list",
            "purchases.voidedpurchases.list: a voided purchase has a source or a reason the crate does not know",
        ]
    );
    assert_nothing_secret(&report);
}

#[tokio::test]
async fn acknowledges_and_consumes_when_told_to() {
    let server = MockServer::start().await;
    let pending =
        subscription_purchase("SUBSCRIPTION_STATE_ACTIVE", "ACKNOWLEDGEMENT_STATE_PENDING");
    get_at_first(&server, &subscription_path(SUBSCRIPTION_TOKEN), pending, 2).await;
    get(&server, &subscription_path(SUBSCRIPTION_TOKEN), active()).await;
    post(&server, ACKNOWLEDGE, json!({}), 1).await;

    let fresh = product_purchase(
        "PURCHASED",
        "ACKNOWLEDGEMENT_STATE_PENDING",
        "CONSUMPTION_STATE_YET_TO_BE_CONSUMED",
    );
    let consumed = product_purchase(
        "PURCHASED",
        "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED",
        "CONSUMPTION_STATE_CONSUMED",
    );
    get_at_first(&server, &product_path(), fresh, 2).await;
    get(&server, &product_path(), consumed).await;
    let consume = format!("purchases/products/coins-secret/tokens/{PRODUCT_TOKEN}:consume");
    post(&server, &consume, json!({}), 1).await;
    let orders = [processed(SUBSCRIPTION_ORDER), processed(PRODUCT_ORDER)];
    get(
        &server,
        &format!("orders/{SUBSCRIPTION_ORDER}"),
        orders[0].clone(),
    )
    .await;
    get(
        &server,
        &format!("orders/{PRODUCT_ORDER}"),
        orders[1].clone(),
    )
    .await;
    get(&server, "orders:batchGet", json!({"orders": orders})).await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    config.product_tokens = vec![PRODUCT_TOKEN.to_owned()];
    config.acknowledge = true;
    config.consume = vec!["coins-secret".to_owned()];
    let report = run(config, Mode::Inspect).await.unwrap();

    assert_eq!(report.findings(), NONE);
    assert_eq!(
        report.times_worked("purchases.subscriptions.acknowledge"),
        1
    );
    assert_eq!(report.times_worked("purchases.products.consume"), 1);
    assert_eq!(report.times_worked("purchases.products.acknowledge"), 0);
    assert_eq!(report.times_worked("purchases.subscriptionsv2.get"), 2);
    assert_nothing_secret(&report);
}

#[tokio::test]
async fn consumes_a_purchase_of_several_products_only_if_all_are_named() {
    const FRESH: &str = "CONSUMPTION_STATE_YET_TO_BE_CONSUMED";
    const CONSUMED: &str = "CONSUMPTION_STATE_CONSUMED";
    const BOTH: &[&str] = &["coins-secret", "sword-secret"];
    const NOT_CONSUMED: &[&str] =
        &["purchases.products.consume: the purchase is not consumed afterwards"];
    for (consume, consumed, second_afterwards, findings) in [
        (&["coins-secret"][..], false, Some(FRESH), &[][..]),
        (BOTH, true, Some(CONSUMED), &[]),
        (BOTH, true, Some(FRESH), NOT_CONSUMED),
        (BOTH, true, None, NOT_CONSUMED),
    ] {
        let server = MockServer::start().await;
        let several = |first: &str, second: Option<&str>| {
            let mut purchase =
                product_purchase("PURCHASED", "ACKNOWLEDGEMENT_STATE_PENDING", first);
            let items = purchase["productLineItem"].as_array_mut().unwrap();
            if let Some(second) = second {
                let mut item = items[0].clone();
                item["productId"] = json!("sword-secret");
                item["productOfferDetails"]["consumptionState"] = json!(second);
                items.push(item);
            }
            purchase
        };
        get_at_first(&server, &product_path(), several(FRESH, Some(FRESH)), 2).await;
        get(
            &server,
            &product_path(),
            several(CONSUMED, second_afterwards),
        )
        .await;
        let path = format!("purchases/products/coins-secret/tokens/{PRODUCT_TOKEN}:consume");
        post(&server, &path, json!({}), u64::from(consumed)).await;
        let order = processed(PRODUCT_ORDER);
        get(&server, &format!("orders/{PRODUCT_ORDER}"), order.clone()).await;
        get(&server, "orders:batchGet", json!({"orders": [order]})).await;
        get(&server, "purchases/voidedpurchases", json!({})).await;

        let mut config = config(&server);
        config.product_tokens = vec![PRODUCT_TOKEN.to_owned()];
        config.consume = consume.iter().map(|id| (*id).to_owned()).collect();
        let report = run(config, Mode::Inspect).await.unwrap();

        assert_eq!(report.findings(), findings, "{consume:?}");
        assert_eq!(
            has_line(
                &report,
                "  not consumed: GPB_CONSUME does not name all of its products"
            ),
            !consumed,
            "{consume:?}"
        );
    }
}

/// A resubscription made in the Play Store, which names the expired purchase
/// until it is acknowledged.
fn resubscribed() -> Value {
    let mut purchase =
        subscription_purchase("SUBSCRIPTION_STATE_ACTIVE", "ACKNOWLEDGEMENT_STATE_PENDING");
    purchase
        .as_object_mut()
        .unwrap()
        .remove("externalAccountIdentifiers");
    purchase["outOfAppPurchaseContext"] = json!({
        "expiredPurchaseToken": "expired-token-secret",
        "expiredExternalAccountIdentifiers": {
            "obfuscatedExternalAccountId": "account-secret",
            "obfuscatedExternalProfileId": "profile-secret",
        },
    });
    purchase
}

#[tokio::test]
async fn acknowledges_a_resubscription_with_the_account_ids_of_the_expired_purchase() {
    let server = MockServer::start().await;
    get_at_first(
        &server,
        &subscription_path(SUBSCRIPTION_TOKEN),
        resubscribed(),
        2,
    )
    .await;
    let mut acknowledged = active();
    acknowledged["externalAccountIdentifiers"] = json!({
        "obfuscatedExternalAccountId": "account-secret",
        "obfuscatedExternalProfileId": "profile-secret",
    });
    get(
        &server,
        &subscription_path(SUBSCRIPTION_TOKEN),
        acknowledged,
    )
    .await;
    post(&server, ACKNOWLEDGE, json!({}), 1).await;
    subscription_order(&server).await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    config.acknowledge = true;
    let report = run(config, Mode::Inspect).await.unwrap();

    assert_eq!(report.findings(), NONE);
    assert_eq!(
        bodies(&server, ":acknowledge").await,
        [json!({"externalAccountIds": {
            "obfuscatedAccountId": "account-secret",
            "obfuscatedProfileId": "profile-secret",
        }})]
    );
    assert_nothing_secret(&report);
}

#[tokio::test]
async fn a_resubscription_that_does_not_get_the_account_ids_is_a_finding() {
    let server = MockServer::start().await;
    get_at_first(
        &server,
        &subscription_path(SUBSCRIPTION_TOKEN),
        resubscribed(),
        2,
    )
    .await;
    get(&server, &subscription_path(SUBSCRIPTION_TOKEN), active()).await;
    post(&server, ACKNOWLEDGE, json!({}), 1).await;
    subscription_order(&server).await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    config.acknowledge = true;
    let report = run(config, Mode::Inspect).await.unwrap();

    assert_eq!(
        report.findings(),
        [
            "purchases.subscriptions.acknowledge: the purchase does not have the account IDs it was acknowledged with"
        ]
    );
    assert_nothing_secret(&report);
}

#[tokio::test]
async fn a_purchase_that_stays_unacknowledged_is_a_finding() {
    let server = MockServer::start().await;
    let pending =
        subscription_purchase("SUBSCRIPTION_STATE_ACTIVE", "ACKNOWLEDGEMENT_STATE_PENDING");
    get(&server, &subscription_path(SUBSCRIPTION_TOKEN), pending).await;
    post(&server, ACKNOWLEDGE, json!({}), 1).await;
    subscription_order(&server).await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    config.acknowledge = true;
    let report = run(config, Mode::Inspect).await.unwrap();

    assert_eq!(
        report.findings(),
        [
            "purchases.subscriptions.acknowledge: the purchase is ACKNOWLEDGEMENT_STATE_PENDING afterwards"
        ]
    );
    assert_nothing_secret(&report);
}

#[tokio::test]
async fn a_purchase_that_is_gone_after_it_was_changed_is_a_finding() {
    let server = MockServer::start().await;
    let pending =
        subscription_purchase("SUBSCRIPTION_STATE_ACTIVE", "ACKNOWLEDGEMENT_STATE_PENDING");
    get_at_first(&server, &subscription_path(SUBSCRIPTION_TOKEN), pending, 2).await;
    get_fails(&server, &subscription_path(SUBSCRIPTION_TOKEN), 404).await;
    post(&server, ACKNOWLEDGE, json!({}), 1).await;
    subscription_order(&server).await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    config.acknowledge = true;
    let report = run(config, Mode::Inspect).await.unwrap();

    assert_eq!(
        report.findings(),
        ["purchases.subscriptionsv2.get: HTTP 404"]
    );
    assert_nothing_secret(&report);
}

#[tokio::test]
async fn a_purchase_that_is_gone_is_skipped_and_a_refused_call_is_a_finding() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{APP}/{}", subscription_path(SUBSCRIPTION_TOKEN))))
        .respond_with(ResponseTemplate::new(410).set_body_json(json!({
            "error": {"code": 410, "message": "The purchase token-secret is no longer available.", "status": "FAILED_PRECONDITION"},
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{APP}/{}", product_path())))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "error": {
                "code": 403,
                "message": "account-secret has insufficient permissions for token-secret.",
                "status": "PERMISSION_DENIED",
                "errors": [{"domain": "androidpublisher", "reason": "permissionDenied", "message": "secret"}],
            },
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{APP}/purchases/voidedpurchases")))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({
            "error": {"code": 500, "status": "SECRET_STATUS", "errors": [{"reason": "secretReason"}]},
        })))
        .mount(&server)
        .await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    config.product_tokens = vec![PRODUCT_TOKEN.to_owned()];
    let report = run(config, Mode::Inspect).await.unwrap();

    assert_eq!(
        report.findings(),
        [
            "purchases.productsv2.getproductpurchasev2: HTTP 403 PERMISSION_DENIED",
            "purchases.voidedpurchases.list: HTTP 500",
        ]
    );
    assert!(has_line(
        &report,
        "  skipped  purchases.subscriptionsv2.get: HTTP 410, the purchase is gone"
    ));
    assert_nothing_secret(&report);
}

#[tokio::test]
async fn a_purchase_that_goes_between_the_two_requests_is_asked_for_again() {
    let server = MockServer::start().await;
    // The plain request finds the purchase, the client does not any more,
    // and the next plain request does not either.
    get_at_first(&server, &subscription_path(SUBSCRIPTION_TOKEN), active(), 1).await;
    get_fails(&server, &subscription_path(SUBSCRIPTION_TOKEN), 410).await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    let report = run(config, Mode::Inspect).await.unwrap();

    assert_eq!(report.findings(), NONE);
    assert!(has_line(
        &report,
        "  skipped  purchases.subscriptionsv2.get: HTTP 410, the purchase is gone"
    ));
}

#[tokio::test]
async fn an_answer_that_differs_each_time_is_not_held_against_the_client() {
    let server = MockServer::start().await;
    // The second item comes while the subscription is renewed.
    let expiry_time = |second: u8| {
        let mut purchase = with_items(&["premium-secret", "addon-secret"]);
        let items = purchase["lineItems"].as_array_mut().unwrap();
        items.truncate(1 + usize::from(second));
        for item in items {
            item["expiryTime"] = json!(format!("2026-12-25T05:00:0{second}Z"));
        }
        purchase
    };
    // The plain request and the client's take turns.
    for second in 0..5 {
        let subscription = subscription_path(SUBSCRIPTION_TOKEN);
        get_at_first(&server, &subscription, expiry_time(second), 1).await;
    }
    subscription_order(&server).await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    let report = run(config, Mode::Inspect).await.unwrap();

    assert_eq!(report.findings(), NONE);
    assert!(has_line(
        &report,
        "  skipped  purchases.subscriptionsv2.get: each answer is another one, so what changes between them was not compared"
    ));
}

#[tokio::test]
async fn a_client_that_differs_where_the_answers_do_not_is_a_finding() {
    let region: fn(&mut Value) = |purchase| purchase["regionCode"] = json!("US");
    let first_product: fn(&mut Value) =
        |purchase| purchase["lineItems"][0]["productId"] = json!("another-secret");
    let second_product: fn(&mut Value) =
        |purchase| purchase["lineItems"][1]["productId"] = json!("another-secret");
    let second_time: fn(&mut Value) =
        |purchase| purchase["lineItems"][1]["expiryTime"] = json!("2026-12-25T06:00:00Z");
    for (renewing, items_at_first, wrong, change) in [
        (false, 2, &[1, 3][..], region),
        (true, 2, &[1, 3], region),
        (true, 2, &[1, 3], second_time),
        (true, 2, &[1], region),
        (true, 2, &[3], region),
        (true, 1, &[1], first_product),
        (true, 1, &[1], second_product),
    ] {
        let server = MockServer::start().await;
        // The plain request and the client's take turns.
        for turn in 0..5 {
            let mut purchase = with_items(&["premium-secret", "addon-secret"]);
            if renewing {
                purchase["lineItems"][0]["expiryTime"] =
                    json!(format!("2026-12-25T05:00:0{turn}Z"));
            }
            if turn == 0 {
                let items = purchase["lineItems"].as_array_mut().unwrap();
                items.truncate(items_at_first);
            }
            if wrong.contains(&turn) {
                change(&mut purchase);
            }
            let subscription = subscription_path(SUBSCRIPTION_TOKEN);
            get_at_first(&server, &subscription, purchase, 1).await;
        }
        get(&server, "purchases/voidedpurchases", json!({})).await;

        let mut config = config(&server);
        config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
        let report = run(config, Mode::Inspect).await.unwrap();

        assert_eq!(
            report.findings(),
            [
                "purchases.subscriptionsv2.get: the client returns something else than the answer parses to"
            ],
            "renewing: {renewing}, items at first: {items_at_first}, wrong: {wrong:?}"
        );
    }
}

#[tokio::test]
async fn a_refusal_of_the_client_alone_is_a_finding_with_the_reason_google_gave() {
    let server = MockServer::start().await;
    let refusal = json!({
        "error": {
            "code": 403,
            "message": "secret",
            "status": "PERMISSION_DENIED",
            "errors": [{"domain": "androidpublisher", "reason": "projectNotLinked", "message": "secret"}],
        },
    });
    // The plain request works every other time, and the client never.
    for _ in 0..2 {
        get_at_first(&server, &subscription_path(SUBSCRIPTION_TOKEN), active(), 1).await;
        Mock::given(method("GET"))
            .and(path(format!(
                "{APP}/{}",
                subscription_path(SUBSCRIPTION_TOKEN)
            )))
            .respond_with(ResponseTemplate::new(403).set_body_json(refusal.clone()))
            .up_to_n_times(1)
            .mount(&server)
            .await;
    }
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    let report = run(config, Mode::Inspect).await.unwrap();

    assert_eq!(
        report.findings(),
        [
            "purchases.subscriptionsv2.get: the client failed where the plain request worked: HTTP 403 PERMISSION_DENIED projectNotLinked"
        ]
    );
    assert_nothing_secret(&report);
}

#[tokio::test]
async fn orders_are_asked_for_in_batches_no_larger_than_google_takes() {
    let server = MockServer::start().await;
    get(&server, &subscription_path(SUBSCRIPTION_TOKEN), active()).await;
    get(&server, &product_path(), bought()).await;
    get(
        &server,
        &format!("orders/{SUBSCRIPTION_ORDER}"),
        processed(SUBSCRIPTION_ORDER),
    )
    .await;
    get(
        &server,
        &format!("orders/{PRODUCT_ORDER}"),
        processed(PRODUCT_ORDER),
    )
    .await;
    for order_id in [SUBSCRIPTION_ORDER, PRODUCT_ORDER] {
        let batch = json!({"orders": [processed(order_id)]});
        get_at_first(&server, "orders:batchGet", batch, 2).await;
    }
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    config.product_tokens = vec![PRODUCT_TOKEN.to_owned()];
    config.batch_size = 1;
    let report = run(config, Mode::Inspect).await.unwrap();

    assert_eq!(report.findings(), NONE);
    assert_eq!(report.times_worked("orders.batchGet"), 2);
    let requests = server.received_requests().await.unwrap();
    let batches: Vec<&str> = requests
        .iter()
        .filter(|request| request.url.path().ends_with("orders:batchGet"))
        .filter_map(|request| request.url.query())
        .collect();
    assert_eq!(
        batches,
        [
            "orderIds=GPA.1111-secret",
            "orderIds=GPA.1111-secret",
            "orderIds=GPA.2222-secret",
            "orderIds=GPA.2222-secret",
        ]
    );
}

#[tokio::test]
async fn a_subscription_with_a_dead_letter_policy_is_not_pulled_from() {
    let server = MockServer::start().await;
    let policy =
        json!({"deadLetterTopic": "projects/p/topics/dead-secret", "maxDeliveryAttempts": 5});
    settings(
        &server,
        json!({"name": SUBSCRIPTION, "deadLetterPolicy": policy}),
    )
    .await;
    untouched_pubsub(&server, "pull").await;
    untouched_pubsub(&server, "modifyAckDeadline").await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let report = run(with_pubsub(config(&server)), Mode::Inspect)
        .await
        .unwrap();

    assert_eq!(report.findings().len(), 1);
    assert!(report.findings()[0].starts_with("Pub/Sub: the subscription has a dead-letter policy"));
    assert_nothing_secret(&report);
}

#[tokio::test]
async fn a_subscription_whose_settings_cannot_be_seen_is_not_pulled_from() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/v1/{SUBSCRIPTION}")))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "error": {"code": 403, "message": "secret", "status": "PERMISSION_DENIED"},
        })))
        .mount(&server)
        .await;
    untouched_pubsub(&server, "pull").await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let report = run(with_pubsub(config(&server)), Mode::Inspect)
        .await
        .unwrap();

    assert_eq!(
        report.findings(),
        [
            "Pub/Sub subscriptions.get: HTTP 403 PERMISSION_DENIED, and the run does not pull before it has seen that the subscription has no dead-letter policy"
        ]
    );
}

#[tokio::test]
async fn a_message_whose_deliveries_are_counted_stops_the_reading() {
    let server = MockServer::start().await;
    settings(&server, json!({"name": SUBSCRIPTION})).await;
    let mut message = received(&test_notification(), 1);
    message["deliveryAttempt"] = json!(2);
    Mock::given(method("POST"))
        .and(path(format!("/v1/{SUBSCRIPTION}:pull")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"receivedMessages": [message]})),
        )
        .expect(1)
        .mount(&server)
        .await;
    untouched_pubsub(&server, "modifyAckDeadline").await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let report = run(with_pubsub(config(&server)), Mode::Inspect)
        .await
        .unwrap();

    assert_eq!(report.findings().len(), 1);
    assert!(report.findings()[0].starts_with("Pub/Sub: the subscription has a dead-letter policy"));
    assert_eq!(report.times_notified("test"), 0);
}

/// Expects a call of Pub/Sub not to be made.
async fn untouched_pubsub(server: &MockServer, verb: &str) {
    Mock::given(path(format!("/v1/{SUBSCRIPTION}:{verb}")))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(server)
        .await;
}

#[tokio::test]
async fn a_pull_that_answers_with_nothing_at_all_is_an_empty_one() {
    let server = MockServer::start().await;
    leases(&server).await;
    Mock::given(method("POST"))
        .and(path(format!("/v1/{SUBSCRIPTION}:pull")))
        .respond_with(ResponseTemplate::new(200))
        .expect(2)
        .mount(&server)
        .await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let report = run(with_pubsub(config(&server)), Mode::Inspect)
        .await
        .unwrap();

    assert_eq!(report.findings(), NONE);
}

#[tokio::test]
async fn a_run_holds_no_more_leases_than_it_can_renew_in_time() {
    let server = MockServer::start().await;
    leases(&server).await;
    let messages: Vec<Value> = (1..=3)
        .map(|id| received(&test_notification(), id))
        .collect();
    Mock::given(method("POST"))
        .and(path(format!("/v1/{SUBSCRIPTION}:pull")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"receivedMessages": messages})),
        )
        .expect(1)
        .mount(&server)
        .await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let mut config = with_pubsub(config(&server));
    config.lease_limit = 3;
    let report = run(config, Mode::Inspect).await.unwrap();

    assert_eq!(report.findings().len(), 1);
    assert!(report.findings()[0].starts_with("Pub/Sub: the run holds leases on as many messages"));
    assert_eq!(report.times_notified("test"), 3);
    // What it holds is handed back all the same.
    let leases = bodies(&server, ":modifyAckDeadline").await;
    assert_eq!(
        leases.last().map(|lease| &lease["ackDeadlineSeconds"]),
        Some(&json!(0))
    );
}

#[tokio::test]
async fn leases_are_renewed_while_the_purchases_are_looked_at() {
    let server = MockServer::start().await;
    pubsub(
        &server,
        vec![vec![subscription_notification(
            4,
            SUBSCRIPTION_TOKEN,
            1_765_627_200_000,
        )]],
    )
    .await;
    get(&server, &subscription_path(SUBSCRIPTION_TOKEN), active()).await;
    subscription_order(&server).await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let mut config = with_pubsub(config(&server));
    config.lease_renewal = Duration::ZERO;
    let report = run(config, Mode::Inspect).await.unwrap();

    assert_eq!(report.findings(), NONE);
    // On the pull that brought the message, before the two pulls that
    // brought nothing, and before each of the four lookups: the purchase,
    // its order, the batch and the voided purchases.
    let leases = bodies(&server, ":modifyAckDeadline").await;
    let renewals = leases
        .iter()
        .filter(|lease| lease["ackDeadlineSeconds"] == 600);
    assert_eq!(renewals.count(), 7);
    assert_eq!(
        leases.last().map(|lease| &lease["ackDeadlineSeconds"]),
        Some(&json!(0))
    );
}

#[tokio::test]
async fn cancels_the_subscription_that_is_named_and_no_other() {
    let server = MockServer::start().await;
    pubsub(
        &server,
        vec![vec![
            subscription_notification(4, "other-token-secret", 1_765_627_900_000),
            subscription_notification(4, SUBSCRIPTION_TOKEN, 1_765_627_200_000),
        ]],
    )
    .await;
    let named = subscription_path(SUBSCRIPTION_TOKEN);
    let mut canceled = active();
    canceled["subscriptionState"] = json!("SUBSCRIPTION_STATE_CANCELED");
    canceled["canceledStateContext"] =
        json!({"userInitiatedCancellation": {"cancelTime": "2026-12-13T12:01:00Z"}});
    get_at_first(&server, &named, active(), 2).await;
    get(&server, &named, canceled).await;
    post(&server, &format!("{named}:cancel"), json!({}), 1).await;
    untouched(&server, &subscription_path("other-token-secret")).await;
    untouched(
        &server,
        &format!("{}:cancel", subscription_path("other-token-secret")),
    )
    .await;

    let report = act(
        with_pubsub(config(&server)),
        Action::Cancel,
        SUBSCRIPTION_TOKEN,
    )
    .await
    .unwrap();

    assert_eq!(report.findings(), NONE);
    assert_eq!(report.times_worked("purchases.subscriptionsv2.cancel"), 1);
    assert!(has_line(
        &report,
        "purchases.subscriptionsv2.cancel  SUBSCRIPTION_STATE_ACTIVE -> SUBSCRIPTION_STATE_CANCELED"
    ));
    assert_eq!(
        bodies(&server, ":cancel").await,
        [json!({"cancellationContext": {"cancellationType": "USER_REQUESTED_STOP_RENEWALS"}})]
    );
    assert_nothing_secret(&report);
}

#[tokio::test]
async fn a_cancellation_that_waits_for_the_instalments_is_no_finding() {
    let server = MockServer::start().await;
    let mut pending = active();
    pending["lineItems"][0]["autoRenewingPlan"]["installmentDetails"] =
        json!({"remainingCommittedPaymentsCount": 3, "pendingCancellation": {}});
    get_at_first(&server, &subscription_path(SUBSCRIPTION_TOKEN), active(), 2).await;
    get(&server, &subscription_path(SUBSCRIPTION_TOKEN), pending).await;
    post(
        &server,
        &format!("{}:cancel", subscription_path(SUBSCRIPTION_TOKEN)),
        json!({}),
        1,
    )
    .await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    let report = act(config, Action::Cancel, SUBSCRIPTION_TOKEN)
        .await
        .unwrap();

    assert_eq!(report.findings(), NONE);
}

#[tokio::test]
async fn a_cancellation_that_leaves_the_subscription_as_it_was_is_a_finding() {
    let server = MockServer::start().await;
    get(&server, &subscription_path(SUBSCRIPTION_TOKEN), active()).await;
    post(
        &server,
        &format!("{}:cancel", subscription_path(SUBSCRIPTION_TOKEN)),
        json!({}),
        1,
    )
    .await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    let report = act(config, Action::Cancel, SUBSCRIPTION_TOKEN)
        .await
        .unwrap();

    assert_eq!(
        report.findings(),
        [
            "purchases.subscriptionsv2.cancel: the purchase is SUBSCRIPTION_STATE_ACTIVE afterwards, and no cancellation is pending"
        ]
    );
}

#[tokio::test]
async fn changes_nothing_when_the_run_does_not_know_the_purchase_that_is_named() {
    let server = MockServer::start().await;
    // The first pull names another purchase, and the second one fails: the
    // notification of the purchase that is meant may be among the unread.
    let other = subscription_notification(4, "other-token-secret", 1_765_627_200_000);
    Mock::given(method("POST"))
        .and(path(format!("/v1/{SUBSCRIPTION}:pull")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"receivedMessages": [received(&other, 1)]})),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/v1/{SUBSCRIPTION}:pull")))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    leases(&server).await;
    untouched(&server, &subscription_path("other-token-secret")).await;
    untouched(
        &server,
        &format!("{}:revoke", subscription_path("other-token-secret")),
    )
    .await;

    let report = act(
        with_pubsub(config(&server)),
        Action::Revoke,
        SUBSCRIPTION_TOKEN,
    )
    .await
    .unwrap();

    assert_eq!(
        report.findings(),
        [
            "Pub/Sub pull: HTTP 500",
            "act: the run knows no purchase with that fingerprint, so nothing was changed",
        ]
    );
    // The message that did come is handed back.
    let leases = bodies(&server, ":modifyAckDeadline").await;
    assert_eq!(
        leases.last().map(|lease| &lease["ackDeadlineSeconds"]),
        Some(&json!(0))
    );
}

#[tokio::test]
async fn changes_nothing_when_the_purchase_cannot_be_fetched_or_is_not_active() {
    let server = MockServer::start().await;
    get_fails(&server, &subscription_path("failing-token-secret"), 503).await;
    untouched(
        &server,
        &format!("{}:cancel", subscription_path("failing-token-secret")),
    )
    .await;
    let mut expired = active();
    expired["subscriptionState"] = json!("SUBSCRIPTION_STATE_EXPIRED");
    get(&server, &subscription_path("expired-token-secret"), expired).await;
    untouched(
        &server,
        &format!("{}:defer", subscription_path("expired-token-secret")),
    )
    .await;

    let mut failing = config(&server);
    failing.subscription_tokens = vec!["failing-token-secret".to_owned()];
    let report = act(failing, Action::Cancel, "failing-token-secret")
        .await
        .unwrap();
    assert_eq!(
        report.findings(),
        ["purchases.subscriptionsv2.get: HTTP 503"]
    );

    let mut over = config(&server);
    over.subscription_tokens = vec!["expired-token-secret".to_owned()];
    let report = act(over, Action::Defer, "expired-token-secret")
        .await
        .unwrap();
    assert_eq!(
        report.findings(),
        ["act: the subscription is not active, so nothing was changed"]
    );
}

#[tokio::test]
async fn revokes_a_subscription_given_by_its_purchase_token() {
    let server = MockServer::start().await;
    let mut expired = active();
    expired["subscriptionState"] = json!("SUBSCRIPTION_STATE_EXPIRED");
    get_at_first(&server, &subscription_path(SUBSCRIPTION_TOKEN), active(), 2).await;
    get(&server, &subscription_path(SUBSCRIPTION_TOKEN), expired).await;
    post(
        &server,
        &format!("{}:revoke", subscription_path(SUBSCRIPTION_TOKEN)),
        json!({}),
        1,
    )
    .await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    let report = act(config, Action::Revoke, SUBSCRIPTION_TOKEN)
        .await
        .unwrap();

    assert_eq!(report.findings(), NONE);
    assert!(has_line(
        &report,
        "purchases.subscriptionsv2.revoke  SUBSCRIPTION_STATE_ACTIVE -> SUBSCRIPTION_STATE_EXPIRED"
    ));
    assert_eq!(
        bodies(&server, ":revoke").await,
        [json!({"revocationContext": {"proratedRefund": {}}})]
    );
}

#[tokio::test]
async fn a_subscription_on_hold_ends_when_it_is_cancelled() {
    let server = MockServer::start().await;
    let mut on_hold = active();
    on_hold["subscriptionState"] = json!("SUBSCRIPTION_STATE_ON_HOLD");
    let mut expired = active();
    expired["subscriptionState"] = json!("SUBSCRIPTION_STATE_EXPIRED");
    let path = subscription_path(SUBSCRIPTION_TOKEN);
    get_at_first(&server, &path, on_hold, 2).await;
    get(&server, &path, expired).await;
    post(&server, &format!("{path}:cancel"), json!({}), 1).await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    let report = act(config, Action::Cancel, SUBSCRIPTION_TOKEN)
        .await
        .unwrap();

    assert_eq!(report.findings(), NONE);
    assert!(has_line(
        &report,
        "purchases.subscriptionsv2.cancel  SUBSCRIPTION_STATE_ON_HOLD -> SUBSCRIPTION_STATE_EXPIRED"
    ));
    let cancellation = &bodies(&server, ":cancel").await[0];
    assert_eq!(cancellation["cancellationContext"]["etag"], "etag-secret");
}

#[tokio::test]
async fn revokes_a_cancelled_subscription() {
    let server = MockServer::start().await;
    let mut cancelled = active();
    cancelled["subscriptionState"] = json!("SUBSCRIPTION_STATE_CANCELED");
    let mut expired = active();
    expired["subscriptionState"] = json!("SUBSCRIPTION_STATE_EXPIRED");
    let path = subscription_path(SUBSCRIPTION_TOKEN);
    get_at_first(&server, &path, cancelled, 2).await;
    get(&server, &path, expired).await;
    post(&server, &format!("{path}:revoke"), json!({}), 1).await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    let report = act(config, Action::Revoke, SUBSCRIPTION_TOKEN)
        .await
        .unwrap();

    assert_eq!(report.findings(), NONE);
    assert!(has_line(
        &report,
        "purchases.subscriptionsv2.revoke  SUBSCRIPTION_STATE_CANCELED -> SUBSCRIPTION_STATE_EXPIRED"
    ));
}

#[tokio::test]
async fn revokes_with_a_full_refund_what_is_paused_or_not_paid_for() {
    for state in ["IN_GRACE_PERIOD", "ON_HOLD", "PAUSED"] {
        let server = MockServer::start().await;
        let mut unpaid = active();
        unpaid["subscriptionState"] = json!(format!("SUBSCRIPTION_STATE_{state}"));
        let mut expired = active();
        expired["subscriptionState"] = json!("SUBSCRIPTION_STATE_EXPIRED");
        let path = subscription_path(SUBSCRIPTION_TOKEN);
        get_at_first(&server, &path, unpaid, 2).await;
        get(&server, &path, expired).await;
        post(&server, &format!("{path}:revoke"), json!({}), 1).await;

        let mut config = config(&server);
        config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
        let report = act(config, Action::Revoke, SUBSCRIPTION_TOKEN)
            .await
            .unwrap();

        assert_eq!(report.findings(), NONE, "{state}");
        assert_eq!(
            bodies(&server, ":revoke").await,
            [json!({"revocationContext": {"fullRefund": {}, "etag": "etag-secret"}})],
            "{state}"
        );
    }
}

#[tokio::test]
async fn revokes_a_prepaid_plan_with_a_full_refund() {
    let server = MockServer::start().await;
    let mut prepaid = active();
    let item = prepaid["lineItems"][0].as_object_mut().unwrap();
    item.remove("autoRenewingPlan");
    item.insert("prepaidPlan".to_owned(), json!({}));
    let mut expired = prepaid.clone();
    expired["subscriptionState"] = json!("SUBSCRIPTION_STATE_EXPIRED");
    get_at_first(&server, &subscription_path(SUBSCRIPTION_TOKEN), prepaid, 2).await;
    get(&server, &subscription_path(SUBSCRIPTION_TOKEN), expired).await;
    post(
        &server,
        &format!("{}:revoke", subscription_path(SUBSCRIPTION_TOKEN)),
        json!({}),
        1,
    )
    .await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    let report = act(config, Action::Revoke, SUBSCRIPTION_TOKEN)
        .await
        .unwrap();

    assert_eq!(report.findings(), NONE);
    assert_eq!(
        bodies(&server, ":revoke").await,
        [json!({"revocationContext": {"fullRefund": {}, "etag": "etag-secret"}})]
    );
}

#[tokio::test]
async fn act_does_not_take_the_settings_of_the_other_modes() {
    let server = MockServer::start().await;
    let mut acknowledge = config(&server);
    acknowledge.acknowledge = true;
    let mut consume = config(&server);
    consume.consume = vec!["coins-secret".to_owned()];
    for config in [acknowledge, consume] {
        let message = act(config, Action::Cancel, SUBSCRIPTION_TOKEN)
            .await
            .err()
            .expect("the settings do not go together");
        assert_eq!(
            message,
            "GPB_ACKNOWLEDGE and GPB_CONSUME apply to inspect and watch, not to act"
        );
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

/// A subscription of two items, and the same a day later.
fn two_items() -> (Value, Value) {
    let mut before = active();
    let mut second = before["lineItems"][0].clone();
    second["productId"] = json!("addon-secret");
    second["expiryTime"] = json!("2026-12-20T00:00:00Z");
    before["lineItems"].as_array_mut().unwrap().push(second);
    let mut after = before.clone();
    after["lineItems"][0]["expiryTime"] = json!("2026-12-14T12:05:00.123Z");
    after["lineItems"][1]["expiryTime"] = json!("2026-12-21T00:00:00Z");
    // The order of the items is not something to count on.
    after["lineItems"].as_array_mut().unwrap().reverse();
    (before, after)
}

fn deferred(items: &[(&str, &str)]) -> Value {
    let items: Vec<Value> = items
        .iter()
        .map(|(product, expiry)| json!({"productId": product, "expiryTime": expiry}))
        .collect();
    json!({"itemExpiryTimeDetails": items})
}

const BOTH_LATER: [(&str, &str); 2] = [
    ("addon-secret", "2026-12-21T00:00:00Z"),
    ("premium-secret", "2026-12-14T12:05:00.123Z"),
];

async fn defer(server: &MockServer, before: Value, after: Value) -> Report {
    get_at_first(server, &subscription_path(SUBSCRIPTION_TOKEN), before, 4).await;
    get(server, &subscription_path(SUBSCRIPTION_TOKEN), after).await;
    let mut config = config(server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    act(config, Action::Defer, SUBSCRIPTION_TOKEN)
        .await
        .unwrap()
}

#[tokio::test]
async fn defers_every_item_by_a_day() {
    let server = MockServer::start().await;
    let (before, after) = two_items();
    let resource = format!("{}:defer", subscription_path(SUBSCRIPTION_TOKEN));
    post(&server, &resource, deferred(&BOTH_LATER), 2).await;

    let report = defer(&server, before, after).await;

    assert_eq!(report.findings(), NONE);
    assert_eq!(report.times_worked("purchases.subscriptionsv2.defer"), 1);
    assert!(has_line(
        &report,
        "purchases.subscriptionsv2.defer  every item expires a day later, as the answer says"
    ));
    let sent = bodies(&server, ":defer").await;
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["deferralContext"]["validateOnly"], true);
    assert_eq!(sent[0]["deferralContext"]["deferDuration"], "86400s");
    assert_eq!(sent[1]["deferralContext"].get("validateOnly"), None);
    assert_nothing_secret(&report);
}

#[tokio::test]
async fn leaves_an_item_that_has_ended_out_of_a_deferral() {
    let server = MockServer::start().await;
    let (mut before, mut after) = two_items();
    // The first item has moved to a plan of the product of the second.
    let ended = &mut before["lineItems"][0];
    ended["autoRenewingPlan"]["autoRenewEnabled"] = json!(false);
    after["lineItems"][1] = ended.clone();
    let resource = format!("{}:defer", subscription_path(SUBSCRIPTION_TOKEN));
    post(&server, &resource, deferred(&BOTH_LATER[..1]), 2).await;

    let report = defer(&server, before, after).await;

    assert_eq!(report.findings(), NONE);
    assert_eq!(report.times_worked("purchases.subscriptionsv2.defer"), 1);
}

#[tokio::test]
async fn a_deferral_that_misses_an_item_is_a_finding() {
    let server = MockServer::start().await;
    let (before, mut after) = two_items();
    after["lineItems"][0]["expiryTime"] = json!("2026-12-20T00:00:00Z");
    let resource = format!("{}:defer", subscription_path(SUBSCRIPTION_TOKEN));
    post(&server, &resource, deferred(&BOTH_LATER), 2).await;

    let report = defer(&server, before, after).await;

    assert_eq!(
        report.findings(),
        [
            "purchases.subscriptionsv2.defer: not every item of the purchase expires a day later afterwards"
        ]
    );
    assert_nothing_secret(&report);
}

#[tokio::test]
async fn an_answer_to_a_deferral_that_leaves_an_item_out_is_a_finding() {
    let server = MockServer::start().await;
    let (before, after) = two_items();
    let resource = format!("{}:defer", subscription_path(SUBSCRIPTION_TOKEN));
    // The dry run answers in full, and the deferral itself does not.
    Mock::given(method("POST"))
        .and(path(format!("{APP}/{resource}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(deferred(&BOTH_LATER)))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    post(&server, &resource, deferred(&BOTH_LATER[1..]), 1).await;

    let report = defer(&server, before, after).await;

    assert_eq!(
        report.findings(),
        [
            "purchases.subscriptionsv2.defer: the answer names other items or expiry times than the purchase has"
        ]
    );
}

#[tokio::test]
async fn a_dry_run_that_does_not_foresee_every_item_stops_the_deferral() {
    let server = MockServer::start().await;
    let (before, _) = two_items();
    let resource = format!("{}:defer", subscription_path(SUBSCRIPTION_TOKEN));
    post(&server, &resource, deferred(&BOTH_LATER[..1]), 1).await;

    let report = defer(&server, before.clone(), before).await;

    assert_eq!(
        report.findings(),
        [
            "purchases.subscriptionsv2.defer: the dry run does not answer with every item a day later, so the purchase was not deferred"
        ]
    );
    assert_eq!(report.times_worked("purchases.subscriptionsv2.defer"), 0);
}

#[tokio::test]
async fn a_purchase_without_items_is_not_deferred() {
    let server = MockServer::start().await;
    let mut purchase = active();
    purchase["lineItems"] = json!([]);
    get(&server, &subscription_path(SUBSCRIPTION_TOKEN), purchase).await;
    untouched(
        &server,
        &format!("{}:defer", subscription_path(SUBSCRIPTION_TOKEN)),
    )
    .await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    let report = act(config, Action::Defer, SUBSCRIPTION_TOKEN)
        .await
        .unwrap();

    assert_eq!(
        report.findings(),
        ["purchases.subscriptionsv2.defer: the purchase has no item to defer"]
    );
}

/// Runs an action on the subscription, which is as `before` until the second
/// request for it and as `after` from then on.
async fn change(
    server: &MockServer,
    action: Action,
    before: Value,
    after: Value,
    verb: &str,
    answer: Value,
) -> Report {
    let purchase = subscription_path(SUBSCRIPTION_TOKEN);
    get_at_first(server, &purchase, before, 2).await;
    get(server, &purchase, after).await;
    post(server, &format!("{purchase}:{verb}"), answer, 1).await;
    let mut config = config(server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    if action.is_about_an_offer() {
        config.act_offer = Some("offer-secret".to_owned());
    }
    let report = act(config, action, SUBSCRIPTION_TOKEN).await.unwrap();
    assert_nothing_secret(&report);
    report
}

/// An active subscription with these items, all of them the user's.
fn with_items(products: &[&str]) -> Value {
    let mut purchase = active();
    let mut item = purchase["lineItems"][0].take();
    item["expiryTime"] = json!("2099-01-01T00:00:00Z");
    let items = products.iter().map(|product| {
        let mut item = item.clone();
        item["productId"] = json!(product);
        item
    });
    purchase["lineItems"] = items.collect();
    purchase
}

#[tokio::test]
async fn takes_back_the_last_item_and_leaves_the_others() {
    let items = ["premium-secret", "addon-secret", "extra-secret"];
    for (left, finding) in [
        (&items[..2], None),
        (&items[..], Some("the item still gives access afterwards")),
        (&items[..1], Some("another item gives no access afterwards")),
    ] {
        let server = MockServer::start().await;
        let report = change(
            &server,
            Action::RevokeItem,
            with_items(&items),
            with_items(left),
            "revoke",
            json!({}),
        )
        .await;

        let finding =
            finding.map(|text| format!("purchases.subscriptionsv2.revoke, for one item: {text}"));
        assert_eq!(report.findings(), finding.as_slice());
        assert_eq!(
            bodies(&server, ":revoke").await,
            [json!({"revocationContext": {"itemBasedRefund": {"productId": "extra-secret"}}})]
        );
    }
}

#[tokio::test]
async fn takes_no_item_back_unless_the_last_and_another_give_access() {
    // A deferred change of plan, as Google Play answers it.
    let mut deferred = with_items(&["next-secret", "premium-secret"]);
    let next = deferred["lineItems"][0].as_object_mut().unwrap();
    next.remove("expiryTime");
    next.remove("latestSuccessfulOrderId");
    deferred["lineItems"][1]["deferredItemReplacement"] = json!({"productId": "next-secret"});

    let mut last_expired = with_items(&["premium-secret", "addon-secret", "extra-secret"]);
    last_expired["lineItems"][2]["expiryTime"] = json!("2020-01-01T00:00:00Z");

    for purchase in [active(), deferred, last_expired] {
        let server = MockServer::start().await;
        get(&server, &subscription_path(SUBSCRIPTION_TOKEN), purchase).await;
        untouched(
            &server,
            &format!("{}:revoke", subscription_path(SUBSCRIPTION_TOKEN)),
        )
        .await;

        let mut config = config(&server);
        config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
        let report = act(config, Action::RevokeItem, SUBSCRIPTION_TOKEN)
            .await
            .unwrap();

        assert_eq!(
            report.findings(),
            [
                "purchases.subscriptionsv2.revoke, for one item: the last item and another one do not both give access, so nothing was changed"
            ]
        );
    }
}

/// A subscription on a plan with a transition target.
fn with_transition(info: Value) -> (Value, Value) {
    let mut details = json!({"productId": "premium-secret", "basePlanId": "regular-secret"});
    if !info.is_null() {
        details["transitionInfo"] = info;
    }
    let mut purchase = active();
    purchase["lineItems"][0]["autoRenewingPlan"]["planTransitionDetails"] = details.clone();
    (purchase, json!({"planTransitionDetails": details}))
}

#[tokio::test]
async fn schedules_a_transition() {
    let (unscheduled, no_answer) = with_transition(Value::Null);
    let (scheduled, answer) = with_transition(json!({
        "transitionState": "SCHEDULED",
        "expectedTransitionTime": "2026-12-13T12:15:00Z",
    }));
    let missing = Some("the transition is not scheduled afterwards");
    for (after, answer, finding) in [
        (&scheduled, &answer, None),
        (&unscheduled, &answer, missing),
        (&unscheduled, &no_answer, missing),
        (
            &scheduled,
            &no_answer,
            Some("the purchase tells of another transition than the answer"),
        ),
    ] {
        let server = MockServer::start().await;
        let report = change(
            &server,
            Action::ScheduleTransition,
            unscheduled.clone(),
            after.clone(),
            "schedulePlanTransition",
            answer.clone(),
        )
        .await;

        let finding =
            finding.map(|text| format!("purchases.subscriptionsv2.schedulePlanTransition: {text}"));
        assert_eq!(report.findings(), finding.as_slice());
        let sent = bodies(&server, ":schedulePlanTransition").await;
        assert_eq!(sent[0]["productId"], "premium-secret");
        assert_eq!(sent[0]["tentativeTransition"], json!({}));
    }
}

#[tokio::test]
async fn cancels_a_transition() {
    let (scheduled, _) = with_transition(json!({"transitionState": "SCHEDULED"}));
    for state in ["CANCELED", "SCHEDULED", "IN_PROGRESS"] {
        let (after, _) = with_transition(json!({"transitionState": state}));
        let server = MockServer::start().await;
        let report = change(
            &server,
            Action::CancelTransition,
            scheduled.clone(),
            after,
            "cancelPlanTransition",
            json!({}),
        )
        .await;

        let finding = format!(
            "purchases.subscriptionsv2.cancelPlanTransition: the transition is {state} afterwards"
        );
        let finding = (state != "CANCELED").then_some(finding);
        assert_eq!(report.findings(), finding.as_slice());
        assert_eq!(
            bodies(&server, ":cancelPlanTransition").await,
            [json!({"productId": "premium-secret"})]
        );
    }
}

#[tokio::test]
async fn targets_an_offer_and_withdraws_it() {
    let mut targeted = active();
    targeted["lineItems"][0]["developerTargetedOffers"] =
        json!([{"offerId": "offer-secret", "activateTime": "2026-12-13T12:01:00Z"}]);
    for (action, verb, before, after) in [
        (
            Action::TargetOffer,
            "activateOfferTargeting",
            active(),
            targeted.clone(),
        ),
        (
            Action::WithdrawOffer,
            "deactivateOfferTargeting",
            targeted,
            active(),
        ),
    ] {
        let server = MockServer::start().await;
        let report = change(&server, action, before.clone(), after, verb, json!({})).await;
        assert_eq!(report.findings(), NONE);
        assert_eq!(
            bodies(&server, &format!(":{verb}")).await,
            [json!({"offerId": "offer-secret"})]
        );

        let server = MockServer::start().await;
        let report = change(&server, action, before.clone(), before, verb, json!({})).await;
        assert_eq!(report.findings().len(), 1, "{:?}", report.findings());
    }
}

#[tokio::test]
async fn an_action_about_an_offer_wants_the_offer_named() {
    let server = MockServer::start().await;
    for action in [Action::TargetOffer, Action::WithdrawOffer] {
        let message = act(config(&server), action, SUBSCRIPTION_TOKEN)
            .await
            .err()
            .expect("no offer is named");
        assert_eq!(
            message,
            "GPB_ACT_OFFER is not set: it names the offer the action is about"
        );
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn act_wants_the_purchase_named() {
    let server = MockServer::start().await;
    let message = run(config(&server), Mode::Act(Action::Cancel))
        .await
        .err()
        .expect("no purchase is named");
    assert_eq!(
        message,
        "GPB_ACT_PURCHASE is not set: act changes the one purchase it names"
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_call_through_the_crate_that_takes_too_long_is_a_finding() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!(
            "{APP}/{}",
            subscription_path(SUBSCRIPTION_TOKEN)
        )))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(active())
                .set_delay(Duration::from_millis(400)),
        )
        .mount(&server)
        .await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    config.call_timeout = Duration::from_millis(100);
    let report = run(config, Mode::Inspect).await.unwrap();

    assert_eq!(
        report.findings(),
        [
            "purchases.subscriptionsv2.get: the client failed where the plain request worked: no answer within the time the run allows"
        ]
    );
}

#[tokio::test]
async fn refunds_an_order_and_waits_until_the_purchase_is_taken_back() {
    let server = MockServer::start().await;
    pubsub(&server, vec![vec![product_notification()]]).await;
    let cancelled = product_purchase(
        "CANCELLED",
        "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED",
        "CONSUMPTION_STATE_YET_TO_BE_CONSUMED",
    );
    // Purchased when the run looks it up and when it looks first after the
    // refund, and taken back when it looks again.
    get_at_first(&server, &product_path(), bought(), 4).await;
    get(&server, &product_path(), cancelled).await;
    // The order: before the refund, once after it, and then refunded.
    let resource = format!("orders/{PRODUCT_ORDER}");
    get_at_first(&server, &resource, processed(PRODUCT_ORDER), 4).await;
    let refunded = order(PRODUCT_ORDER, "REFUNDED", "2026-12-13T12:00:01Z");
    get(&server, &resource, refunded).await;
    post(&server, &format!("{resource}:refund"), json!({}), 1).await;

    let report = act(
        with_pubsub(config(&server)),
        Action::RefundAndRevoke,
        PRODUCT_TOKEN,
    )
    .await
    .unwrap();

    assert_eq!(report.findings(), NONE);
    assert_eq!(report.times_worked("orders.refund, with revoke"), 1);
    assert!(has_line(
        &report,
        "orders.refund, with revoke  PROCESSED -> REFUNDED"
    ));
    assert!(has_line(
        &report,
        "orders.refund, with revoke  the purchase no longer counts as bought"
    ));
    let requests = server.received_requests().await.unwrap();
    let refund = requests
        .iter()
        .find(|request| request.url.path().ends_with(":refund"))
        .unwrap();
    assert_eq!(refund.url.query(), Some("revoke=true"));
    assert_nothing_secret(&report);
}

#[tokio::test]
async fn a_refund_that_does_not_show_is_a_finding() {
    let server = MockServer::start().await;
    get(&server, &product_path(), bought()).await;
    let resource = format!("orders/{PRODUCT_ORDER}");
    get(&server, &resource, processed(PRODUCT_ORDER)).await;
    post(&server, &format!("{resource}:refund"), json!({}), 1).await;

    let mut config = config(&server);
    config.product_tokens = vec![PRODUCT_TOKEN.to_owned()];
    let report = act(config, Action::Refund, PRODUCT_TOKEN).await.unwrap();

    assert_eq!(
        report.findings(),
        ["orders.refund: the state and the refunds of the order are as they were before"]
    );
    // Before the refund, and as often after it as the run waits.
    assert_eq!(report.times_worked("orders.get"), 5);
}

#[tokio::test]
async fn a_refund_of_an_order_that_was_refunded_in_part_has_to_show_too() {
    let server = MockServer::start().await;
    get(&server, &product_path(), bought()).await;
    let resource = format!("orders/{PRODUCT_ORDER}");
    let created = "2026-12-13T12:00:01Z";
    get(
        &server,
        &resource,
        order(PRODUCT_ORDER, "PARTIALLY_REFUNDED", created),
    )
    .await;
    post(&server, &format!("{resource}:refund"), json!({}), 1).await;

    let mut config = config(&server);
    config.product_tokens = vec![PRODUCT_TOKEN.to_owned()];
    let report = act(config, Action::Refund, PRODUCT_TOKEN).await.unwrap();

    assert_eq!(
        report.findings(),
        ["orders.refund: the state and the refunds of the order are as they were before"]
    );
}

#[tokio::test]
async fn an_order_that_changed_in_something_else_than_its_refunds_is_not_refunded() {
    let server = MockServer::start().await;
    get(&server, &product_path(), bought()).await;
    let resource = format!("orders/{PRODUCT_ORDER}");
    let before = order(PRODUCT_ORDER, "PARTIALLY_REFUNDED", "2026-12-13T12:00:01Z");
    let mut after = before.clone();
    after["buyerAddress"]["buyerCountry"] = json!("another-secret");
    get_at_first(&server, &resource, before, 2).await;
    get(&server, &resource, after).await;
    post(&server, &format!("{resource}:refund"), json!({}), 1).await;

    let mut config = config(&server);
    config.product_tokens = vec![PRODUCT_TOKEN.to_owned()];
    let report = act(config, Action::Refund, PRODUCT_TOKEN).await.unwrap();

    assert_eq!(
        report.findings(),
        ["orders.refund: the state and the refunds of the order are as they were before"]
    );
}

#[tokio::test]
async fn a_history_that_appears_without_a_refund_in_it_is_no_refund() {
    let server = MockServer::start().await;
    get(&server, &product_path(), bought()).await;
    let resource = format!("orders/{PRODUCT_ORDER}");
    let mut before = order(PRODUCT_ORDER, "PARTIALLY_REFUNDED", "2026-12-13T12:00:01Z");
    before.as_object_mut().unwrap().remove("orderHistory");
    let mut after = before.clone();
    after["orderHistory"] = json!({"processedEvent": {"eventTime": "2026-12-13T12:00:05Z"}});
    get_at_first(&server, &resource, before, 2).await;
    get(&server, &resource, after).await;
    post(&server, &format!("{resource}:refund"), json!({}), 1).await;

    let mut config = config(&server);
    config.product_tokens = vec![PRODUCT_TOKEN.to_owned()];
    let report = act(config, Action::Refund, PRODUCT_TOKEN).await.unwrap();

    assert_eq!(
        report.findings(),
        ["orders.refund: the state and the refunds of the order are as they were before"]
    );
}

#[tokio::test]
async fn a_revocation_that_leaves_the_purchase_bought_is_a_finding() {
    let server = MockServer::start().await;
    get(&server, &product_path(), bought()).await;
    let resource = format!("orders/{PRODUCT_ORDER}");
    get_at_first(&server, &resource, processed(PRODUCT_ORDER), 2).await;
    get(
        &server,
        &resource,
        order(PRODUCT_ORDER, "PENDING_REFUND", "2026-12-13T12:00:01Z"),
    )
    .await;
    post(&server, &format!("{resource}:refund"), json!({}), 1).await;

    let mut config = config(&server);
    config.product_tokens = vec![PRODUCT_TOKEN.to_owned()];
    let report = act(config, Action::RefundAndRevoke, PRODUCT_TOKEN)
        .await
        .unwrap();

    assert_eq!(
        report.findings(),
        ["orders.refund, with revoke: the purchase still counts as bought afterwards"]
    );
}

#[tokio::test]
async fn refunds_the_order_of_a_subscription_that_was_created_last() {
    let server = MockServer::start().await;
    let mut purchase = active();
    let mut second = purchase["lineItems"][0].clone();
    second["productId"] = json!("addon-secret");
    second["latestSuccessfulOrderId"] = json!("GPA.9999-secret");
    purchase["lineItems"].as_array_mut().unwrap().push(second);
    get(&server, &subscription_path(SUBSCRIPTION_TOKEN), purchase).await;
    // The first item names the older order.
    let older = format!("orders/{SUBSCRIPTION_ORDER}");
    get(
        &server,
        &older,
        order(SUBSCRIPTION_ORDER, "PROCESSED", "2026-12-01T00:00:00Z"),
    )
    .await;
    untouched(&server, &format!("{older}:refund")).await;
    let newer = "orders/GPA.9999-secret";
    let created = "2026-12-13T00:00:00Z";
    get_at_first(
        &server,
        newer,
        order("GPA.9999-secret", "PROCESSED", created),
        4,
    )
    .await;
    get(
        &server,
        newer,
        order("GPA.9999-secret", "PENDING_REFUND", created),
    )
    .await;
    post(&server, &format!("{newer}:refund"), json!({}), 1).await;

    let mut config = config(&server);
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    let report = act(config, Action::Refund, SUBSCRIPTION_TOKEN)
        .await
        .unwrap();

    assert_eq!(report.findings(), NONE);
    assert!(has_line(
        &report,
        "orders.refund  PROCESSED -> PENDING_REFUND"
    ));
    assert_nothing_secret(&report);
}

#[tokio::test]
async fn watch_checks_a_purchase_each_time_a_notification_names_it() {
    let server = MockServer::start().await;
    pubsub(
        &server,
        vec![
            vec![subscription_notification(
                4,
                SUBSCRIPTION_TOKEN,
                1_765_627_200_000,
            )],
            vec![subscription_notification(
                2,
                SUBSCRIPTION_TOKEN,
                1_765_627_500_000,
            )],
        ],
    )
    .await;
    let pending =
        subscription_purchase("SUBSCRIPTION_STATE_ACTIVE", "ACKNOWLEDGEMENT_STATE_PENDING");
    get_at_first(&server, &subscription_path(SUBSCRIPTION_TOKEN), pending, 2).await;
    get(&server, &subscription_path(SUBSCRIPTION_TOKEN), active()).await;
    post(&server, ACKNOWLEDGE, json!({}), 1).await;
    subscription_order(&server).await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let mut config = with_pubsub(config(&server));
    config.acknowledge = true;
    config.lease_renewal = Duration::from_secs(1);
    let report = run(config, Mode::Watch(Duration::from_secs(3)))
        .await
        .unwrap();

    assert_eq!(report.findings(), NONE);
    assert_eq!(
        report.times_notified("subscription SUBSCRIPTION_PURCHASED"),
        1
    );
    assert_eq!(
        report.times_notified("subscription SUBSCRIPTION_RENEWED"),
        1
    );
    assert_eq!(
        report.times_worked("purchases.subscriptions.acknowledge"),
        1
    );
    // Fetched for the first notification, after the acknowledgement, and
    // for the second notification.
    assert_eq!(report.times_worked("purchases.subscriptionsv2.get"), 3);
    assert_eq!(report.times_worked("orders.get"), 1);
    assert_eq!(report.times_worked("purchases.voidedpurchases.list"), 1);
    assert_nothing_secret(&report);

    // Each message is leased as it comes, the leases on both are renewed
    // while the run lasts, and both are handed back at the end.
    let leases = bodies(&server, ":modifyAckDeadline").await;
    let both = |lease: &&Value| lease["ackIds"].as_array().map(Vec::len) == Some(2);
    assert!(
        leases
            .iter()
            .filter(both)
            .any(|lease| lease["ackDeadlineSeconds"] == 600)
    );
    let last = leases.last().unwrap();
    assert!(both(&last) && last["ackDeadlineSeconds"] == 0);
}

/// Done once the run asks for messages a second time, for then it is through
/// with those it got the first time. After half a minute it is done anyway.
async fn pulled_twice(server: &MockServer) {
    let second_pull = async {
        while server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path().ends_with(":pull"))
            .count()
            < 2
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(30), second_pull).await;
}

#[tokio::test]
async fn a_watch_that_is_told_to_stop_hands_its_messages_back() {
    let server = MockServer::start().await;
    pubsub(&server, vec![vec![test_notification()]]).await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let started = Instant::now();
    let report = run_until(
        with_pubsub(config(&server)),
        Mode::Watch(Duration::from_secs(600)),
        pulled_twice(&server),
    )
    .await
    .unwrap();

    assert!(started.elapsed() < Duration::from_secs(60));
    assert_eq!(report.findings(), NONE);
    assert!(has_line(&report, "stopped before its time"));
    assert!(has_line(&report, "findings: 0"));
    assert_eq!(report.times_notified("test"), 1);
    let leases = bodies(&server, ":modifyAckDeadline").await;
    assert_eq!(leases.last().unwrap()["ackDeadlineSeconds"], 0);
}

#[tokio::test]
async fn a_watch_that_is_told_to_stop_looks_at_no_further_purchase() {
    let server = MockServer::start().await;
    pubsub(&server, vec![]).await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let mut config = with_pubsub(config(&server));
    config.subscription_tokens = vec![SUBSCRIPTION_TOKEN.to_owned()];
    let report = run_until(
        config,
        Mode::Watch(Duration::from_secs(600)),
        std::future::ready(()),
    )
    .await
    .unwrap();

    assert_eq!(report.findings(), NONE);
    assert!(has_line(&report, "stopped before its time"));
    assert_eq!(report.times_worked("purchases.subscriptionsv2.get"), 0);
    assert_eq!(report.times_worked("purchases.voidedpurchases.list"), 1);
}

fn refund_review() -> Value {
    json!({
        "version": "1.0",
        "packageName": "com.example.app",
        "eventTimeMillis": "1765627200000",
        "pendingRefundReviewNotification": {
            "version": "1.0",
            "pendingRefundToken": "refund-token-secret",
            "orderId": PRODUCT_ORDER,
            "refundReason": 7,
        },
    })
}

#[tokio::test]
async fn watch_renews_its_leases_before_each_answer_to_a_refund_review() {
    let server = MockServer::start().await;
    pubsub(&server, vec![vec![refund_review(), refund_review()]]).await;
    let order = processed(PRODUCT_ORDER);
    get(&server, &format!("orders/{PRODUCT_ORDER}"), order.clone()).await;
    get(&server, "orders:batchGet", json!({"orders": [order]})).await;
    get(&server, "purchases/voidedpurchases", json!({})).await;
    let answer = format!("orders/{PRODUCT_ORDER}:reviewrefund");
    post(&server, &answer, json!({}), 2).await;

    let mut config = with_pubsub(config(&server));
    config.decline_refunds = true;
    config.lease_renewal = Duration::ZERO;
    let report = run_until(
        config,
        Mode::Watch(Duration::from_secs(600)),
        pulled_twice(&server),
    )
    .await
    .unwrap();

    assert_eq!(report.findings(), NONE);
    let requests = server.received_requests().await.unwrap();
    let steps: Vec<&str> = requests
        .iter()
        .filter_map(|request| match request.url.path().rsplit_once(':')?.1 {
            step @ ("modifyAckDeadline" | "reviewrefund") => Some(step),
            _ => None,
        })
        .collect();
    // The leases as the messages come, and again before each answer.
    let expected = [
        "modifyAckDeadline",
        "modifyAckDeadline",
        "reviewrefund",
        "modifyAckDeadline",
        "reviewrefund",
    ];
    assert!(steps.starts_with(&expected), "{steps:?}");
}

#[tokio::test]
async fn watch_declines_a_refund_only_when_told_to() {
    for told in [true, false] {
        let server = MockServer::start().await;
        pubsub(&server, vec![vec![refund_review()]]).await;
        let order = processed(PRODUCT_ORDER);
        get(&server, &format!("orders/{PRODUCT_ORDER}"), order.clone()).await;
        get(&server, "orders:batchGet", json!({"orders": [order]})).await;
        get(&server, "purchases/voidedpurchases", json!({})).await;
        let answer = format!("orders/{PRODUCT_ORDER}:reviewrefund");
        post(&server, &answer, json!({}), u64::from(told)).await;

        let mut config = with_pubsub(config(&server));
        config.decline_refunds = told;
        let report = run_until(
            config,
            Mode::Watch(Duration::from_secs(600)),
            pulled_twice(&server),
        )
        .await
        .unwrap();

        assert_eq!(report.findings(), NONE);
        let answers = u32::from(told);
        assert_eq!(report.times_worked("orders.reviewrefund"), answers);
        assert_eq!(report.times_worked("orders.get"), answers);
        if told {
            assert_eq!(
                bodies(&server, ":reviewrefund").await,
                [json!({
                    "pendingRefundToken": "refund-token-secret",
                    "refundPreference": "DECLINE",
                    "sampleContentProvided": false,
                })]
            );
        }
        assert_nothing_secret(&report);
    }
}

#[tokio::test]
async fn only_a_watch_declines_refunds() {
    let server = MockServer::start().await;
    for mode in [Mode::Inspect, Mode::Act(Action::Cancel)] {
        let mut config = config(&server);
        config.decline_refunds = true;
        config.act_purchase = Some(fingerprint(SUBSCRIPTION_TOKEN));
        let message = run(config, mode).await.err().expect("a wrong setting");
        assert_eq!(message, "GPB_DECLINE_REFUNDS applies to watch alone");
    }
}

#[tokio::test]
async fn a_notification_the_crate_does_not_know_is_a_finding() {
    let server = MockServer::start().await;
    let mut unknown_kind = test_notification();
    unknown_kind["secretNotification"] = unknown_kind["testNotification"].take();
    unknown_kind
        .as_object_mut()
        .unwrap()
        .remove("testNotification");
    pubsub(
        &server,
        vec![vec![
            subscription_notification(99, SUBSCRIPTION_TOKEN, 1_765_627_200_000),
            unknown_kind,
        ]],
    )
    .await;
    get(&server, &subscription_path(SUBSCRIPTION_TOKEN), active()).await;
    subscription_order(&server).await;
    get(&server, "purchases/voidedpurchases", json!({})).await;

    let report = run(with_pubsub(config(&server)), Mode::Inspect)
        .await
        .unwrap();

    assert_eq!(
        report.findings(),
        [
            "notification: subscription UNKNOWN(99)",
            "notification: the answer has 1 member(s) at the top that the API revision does not document",
            "notification: of a kind the crate does not know",
        ]
    );
    assert_nothing_secret(&report);
}
