//! The client, with the transport of the `reqwest` feature, against a local
//! mock of the Google Play Developer API.

#![cfg(feature = "reqwest")]

use std::error::Error as _;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use google_play_billing::client::{
    Client, ClientBuilder, Error, ReqwestTransport, StaticToken, TokenFuture, TokenSource,
    VoidedPurchasesQuery,
};
use google_play_billing::external_transactions::{
    ExternalSubscriptionType, ExternalTransaction, ExternalTransactionAddress, Price,
    RecurringExternalTransaction,
};
use google_play_billing::orders::{
    ConsumptionUsageEvent, OrderState, OrdersReviewRefundRequest, RefundPreference,
};
use google_play_billing::purchases::{
    CancelPlanTransitionRequest, CancellationContext, CancellationType, DeferralContext,
    ExternalAccountIds, PurchaseState, RevocationContext, SchedulePlanTransitionRequest,
    SubscriptionPurchasesAcknowledgeRequest, SubscriptionState, TransitionState, VoidedReason,
};
use serde_json::{Value, json};
use wiremock::matchers::{any, body_json, header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const PACKAGE: &str = "com.some.thing";
const PURCHASES: &str = "/androidpublisher/v3/applications/com.some.thing/purchases";
const ORDERS: &str = "/androidpublisher/v3/applications/com.some.thing/orders";

fn client_for(base_url: String) -> Client {
    client_with_access_token(base_url, "test-token")
}

fn client_with_access_token(base_url: String, access_token: &str) -> Client {
    Client::builder()
        .token_source(StaticToken::new(access_token))
        .base_url(base_url)
        .build()
        .expect("the client should build")
}

/// Everything an error says: its message and its `Debug` output, and those
/// of its causes.
fn all_text(error: &Error) -> String {
    let mut text = format!("{error}\n{error:?}");
    let mut cause = error.source();
    while let Some(inner) = cause {
        text.push_str(&format!("\n{inner}\n{inner:?}"));
        cause = inner.source();
    }
    text
}

/// A mock server that expects one acknowledgement, a POST at `route` whose
/// body is an empty JSON object.
async fn server_expecting_acknowledgement(route: &str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("{PURCHASES}{route}")))
        .and(header("authorization", "Bearer test-token"))
        .and(header("content-type", "application/json"))
        .and(body_json(json!({})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    server
}

async fn server_answering(status: u16, body: &str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(status).set_body_string(body))
        .mount(&server)
        .await;
    server
}

/// The same for a request of any method.
async fn server_answering_any(status: u16, body: &str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(status).set_body_string(body))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn fetches_subscription_purchase() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!(
            "{PURCHASES}/subscriptionsv2/tokens/PURCHASE_TOKEN"
        )))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "kind": "androidpublisher#subscriptionPurchaseV2",
            "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
            "acknowledgementState": "ACKNOWLEDGEMENT_STATE_PENDING",
            "lineItems": [{ "productId": "monthly001", "expiryTime": "2026-07-01T00:00:00Z" }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_for(server.uri());

    let purchase = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap();

    assert_eq!(purchase.subscription_state, SubscriptionState::Active);
    assert_eq!(
        purchase.line_items[0].product_id.as_deref(),
        Some("monthly001")
    );
    assert!(purchase.needs_acknowledgement());
}

#[tokio::test]
async fn fetches_product_purchase() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!(
            "{PURCHASES}/productsv2/tokens/PURCHASE_TOKEN"
        )))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "kind": "androidpublisher#productPurchaseV2",
            "purchaseStateContext": { "purchaseState": "PURCHASED" },
            "acknowledgementState": "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED"
        })))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_for(server.uri());

    let purchase = client
        .app(PACKAGE)
        .products()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap();

    assert_eq!(purchase.purchase_state(), PurchaseState::Purchased);
    assert!(!purchase.needs_acknowledgement());
}

#[tokio::test]
async fn acknowledges_subscription() {
    let server = server_expecting_acknowledgement(
        "/subscriptions/monthly001/tokens/PURCHASE_TOKEN:acknowledge",
    )
    .await;
    let client = client_for(server.uri());

    client
        .app(PACKAGE)
        .subscriptions()
        .acknowledge("monthly001", "PURCHASE_TOKEN")
        .await
        .unwrap();
}

#[tokio::test]
async fn acknowledges_a_resubscription_with_the_ids_of_its_user() {
    let ids = ExternalAccountIds::new("account-1").with_obfuscated_profile_id("profile-1");
    let ids_alone = json!({
        "externalAccountIds": {
            "obfuscatedAccountId": "account-1",
            "obfuscatedProfileId": "profile-1"
        }
    });
    // The fixture holds every member of the body.
    let everything = body_fixture(include_str!(
        "fixtures/subscription_purchases_acknowledge_request.full.json"
    ));
    let cases = [
        (SubscriptionPurchasesAcknowledgeRequest::new(ids), ids_alone),
        (
            serde_json::from_value(everything.clone()).unwrap(),
            everything,
        ),
    ];

    for (request, body) in cases {
        let route = "/subscriptions/monthly001/tokens/PURCHASE_TOKEN:acknowledge";
        let server = server_expecting_post(route, body).await;
        let client = client_for(server.uri());

        client
            .app(PACKAGE)
            .subscriptions()
            .acknowledge_with("monthly001", "PURCHASE_TOKEN", &request)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn acknowledges_product() {
    let server =
        server_expecting_acknowledgement("/products/sword_001/tokens/PURCHASE_TOKEN:acknowledge")
            .await;
    let client = client_for(server.uri());

    client
        .app(PACKAGE)
        .products()
        .acknowledge("sword_001", "PURCHASE_TOKEN")
        .await
        .unwrap();
}

#[tokio::test]
async fn consumes_product_without_a_request_body() {
    // `purchases.products.consume` has no request body in the discovery
    // document, and a POST over HTTP/1.1 has to state its length.
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!(
            "{PURCHASES}/products/sword_001/tokens/PURCHASE_TOKEN:consume"
        )))
        .and(header("authorization", "Bearer test-token"))
        .and(header("content-length", "0"))
        .and(|request: &Request| {
            request.body.is_empty() && !request.headers.contains_key("content-type")
        })
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_for(server.uri());

    client
        .app(PACKAGE)
        .products()
        .consume("sword_001", "PURCHASE_TOKEN")
        .await
        .unwrap();
}

/// A mock server that expects one POST at `route` under the purchases of the
/// app, with the JSON `body`.
async fn server_expecting_post(route: &str, body: Value) -> MockServer {
    server_expecting_post_at(format!("{PURCHASES}{route}"), body, json!({})).await
}

/// A mock server that expects one POST at `route` with the JSON `body`, and
/// answers it with `answer`.
async fn server_expecting_post_at(route: String, body: Value, answer: Value) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(route))
        .and(header("authorization", "Bearer test-token"))
        .and(header("content-type", "application/json"))
        .and(body_json(body))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer))
        .expect(1)
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn cancels_subscription() {
    let server = server_expecting_post(
        "/subscriptionsv2/tokens/PURCHASE_TOKEN:cancel",
        json!({ "cancellationContext": { "cancellationType": "USER_REQUESTED_STOP_RENEWALS" } }),
    )
    .await;
    let client = client_for(server.uri());

    client
        .app(PACKAGE)
        .subscriptions()
        .cancel(
            "PURCHASE_TOKEN",
            &CancellationContext::new(CancellationType::UserRequestedStopRenewals),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn revokes_subscription() {
    let cases = [
        (
            RevocationContext::full_refund(),
            json!({ "revocationContext": { "fullRefund": {} } }),
        ),
        (
            RevocationContext::prorated_refund().with_etag("etag-1"),
            json!({ "revocationContext": { "proratedRefund": {}, "etag": "etag-1" } }),
        ),
        (
            RevocationContext::item_based_refund("addon_01"),
            json!({ "revocationContext": { "itemBasedRefund": { "productId": "addon_01" } } }),
        ),
    ];

    for (context, body) in cases {
        let server =
            server_expecting_post("/subscriptionsv2/tokens/PURCHASE_TOKEN:revoke", body).await;
        let client = client_for(server.uri());

        client
            .app(PACKAGE)
            .subscriptions()
            .revoke("PURCHASE_TOKEN", &context)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn sends_the_request_bodies_the_discovery_document_describes() {
    // The fixtures hold every member of the two bodies.
    let cancel: Value = serde_json::from_str(include_str!(
        "fixtures/cancel_subscription_purchase_request.full.json"
    ))
    .unwrap();
    let revoke: Value = serde_json::from_str(include_str!(
        "fixtures/revoke_subscription_purchase_request.full.json"
    ))
    .unwrap();
    let cancellation: CancellationContext =
        serde_json::from_value(cancel["cancellationContext"].clone()).unwrap();
    let revocation: RevocationContext =
        serde_json::from_value(revoke["revocationContext"].clone()).unwrap();

    let server =
        server_expecting_post("/subscriptionsv2/tokens/PURCHASE_TOKEN:cancel", cancel).await;
    client_for(server.uri())
        .app(PACKAGE)
        .subscriptions()
        .cancel("PURCHASE_TOKEN", &cancellation)
        .await
        .unwrap();

    let server =
        server_expecting_post("/subscriptionsv2/tokens/PURCHASE_TOKEN:revoke", revoke).await;
    client_for(server.uri())
        .app(PACKAGE)
        .subscriptions()
        .revoke("PURCHASE_TOKEN", &revocation)
        .await
        .unwrap();
}

/// A fixture that holds every member of a request body.
fn body_fixture(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[tokio::test]
async fn sends_the_bodies_the_discovery_document_describes_for_the_later_methods() {
    let defer = body_fixture(include_str!(
        "fixtures/defer_subscription_purchase_request.full.json"
    ));
    let schedule = body_fixture(include_str!(
        "fixtures/schedule_plan_transition_request.full.json"
    ));
    let cancel = body_fixture(include_str!(
        "fixtures/cancel_plan_transition_request.full.json"
    ));
    let activate = body_fixture(include_str!(
        "fixtures/activate_offer_targeting_request.full.json"
    ));
    let deactivate = body_fixture(include_str!(
        "fixtures/deactivate_offer_targeting_request.full.json"
    ));
    let review = body_fixture(include_str!(
        "fixtures/orders_review_refund_request.full.json"
    ));
    let deferral: DeferralContext =
        serde_json::from_value(defer["deferralContext"].clone()).unwrap();
    let scheduling: SchedulePlanTransitionRequest =
        serde_json::from_value(schedule.clone()).unwrap();
    let cancelling: CancelPlanTransitionRequest = serde_json::from_value(cancel.clone()).unwrap();
    let reviewing: OrdersReviewRefundRequest = serde_json::from_value(review.clone()).unwrap();
    let tokens = "/subscriptionsv2/tokens/PURCHASE_TOKEN";

    let server = server_expecting_post(&format!("{tokens}:defer"), defer).await;
    let client = client_for(server.uri());
    let subscriptions = client.app(PACKAGE).subscriptions();
    subscriptions
        .defer("PURCHASE_TOKEN", &deferral)
        .await
        .unwrap();

    let server = server_expecting_post(&format!("{tokens}:schedulePlanTransition"), schedule).await;
    let client = client_for(server.uri());
    let subscriptions = client.app(PACKAGE).subscriptions();
    subscriptions
        .schedule_plan_transition("PURCHASE_TOKEN", &scheduling)
        .await
        .unwrap();

    let server = server_expecting_post(&format!("{tokens}:cancelPlanTransition"), cancel).await;
    let client = client_for(server.uri());
    let subscriptions = client.app(PACKAGE).subscriptions();
    subscriptions
        .cancel_plan_transition("PURCHASE_TOKEN", &cancelling)
        .await
        .unwrap();

    let server = server_expecting_post(&format!("{tokens}:activateOfferTargeting"), activate).await;
    let client = client_for(server.uri());
    let subscriptions = client.app(PACKAGE).subscriptions();
    subscriptions
        .activate_offer_targeting("PURCHASE_TOKEN", "offerId-value")
        .await
        .unwrap();

    let server =
        server_expecting_post(&format!("{tokens}:deactivateOfferTargeting"), deactivate).await;
    let client = client_for(server.uri());
    let subscriptions = client.app(PACKAGE).subscriptions();
    subscriptions
        .deactivate_offer_targeting("PURCHASE_TOKEN", "offerId-value")
        .await
        .unwrap();

    let server =
        server_expecting_post_at(format!("{ORDERS}/GPA.1111:reviewrefund"), review, json!({}))
            .await;
    let client = client_for(server.uri());
    client
        .app(PACKAGE)
        .orders()
        .review_refund("GPA.1111", &reviewing)
        .await
        .unwrap();
}

#[tokio::test]
async fn defers_subscription() {
    let a_week = Duration::from_secs(7 * 24 * 60 * 60);
    let server = server_expecting_post_at(
        format!("{PURCHASES}/subscriptionsv2/tokens/PURCHASE_TOKEN:defer"),
        json!({ "deferralContext": { "deferDuration": "604800s", "etag": "etag-1" } }),
        json!({
            "itemExpiryTimeDetails": [
                { "productId": "monthly001", "expiryTime": "2026-07-08T00:00:00Z" }
            ]
        }),
    )
    .await;
    let client = client_for(server.uri());

    let answer = client
        .app(PACKAGE)
        .subscriptions()
        .defer("PURCHASE_TOKEN", &DeferralContext::new(a_week, "etag-1"))
        .await
        .unwrap();

    let item = &answer.item_expiry_time_details[0];
    assert_eq!(item.product_id.as_deref(), Some("monthly001"));
    assert_eq!(
        item.expiry_time,
        Some("2026-07-08T00:00:00Z".parse().unwrap())
    );
}

#[tokio::test]
async fn schedules_and_cancels_a_plan_transition() {
    let earliest = "2027-03-01T00:00:00Z".parse().unwrap();
    let server = server_expecting_post_at(
        format!("{PURCHASES}/subscriptionsv2/tokens/PURCHASE_TOKEN:schedulePlanTransition"),
        json!({
            "productId": "student_plan",
            "earliestTransitionEffectiveTime": "2027-03-01T00:00:00Z",
            "tentativeTransition": {}
        }),
        json!({
            "planTransitionDetails": {
                "productId": "regular_plan",
                "basePlanId": "monthly",
                "transitionInfo": {
                    "transitionState": "SCHEDULED",
                    "expectedTransitionTime": "2027-03-15T00:00:00Z"
                }
            }
        }),
    )
    .await;
    let client = client_for(server.uri());

    let answer = client
        .app(PACKAGE)
        .subscriptions()
        .schedule_plan_transition(
            "PURCHASE_TOKEN",
            &SchedulePlanTransitionRequest::tentative("student_plan", earliest),
        )
        .await
        .unwrap();

    let transition = answer.plan_transition_details.as_ref().unwrap();
    assert_eq!(transition.product_id.as_deref(), Some("regular_plan"));
    assert_eq!(
        transition
            .transition_info
            .as_ref()
            .unwrap()
            .transition_state,
        TransitionState::Scheduled
    );

    let server = server_expecting_post(
        "/subscriptionsv2/tokens/PURCHASE_TOKEN:cancelPlanTransition",
        json!({ "productId": "student_plan" }),
    )
    .await;
    let client = client_for(server.uri());

    client
        .app(PACKAGE)
        .subscriptions()
        .cancel_plan_transition(
            "PURCHASE_TOKEN",
            &CancelPlanTransitionRequest::new("student_plan"),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn activates_and_deactivates_offer_targeting() {
    // Google's guide says a success is a 204 without a body.
    for action in ["activateOfferTargeting", "deactivateOfferTargeting"] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(format!(
                "{PURCHASES}/subscriptionsv2/tokens/PURCHASE_TOKEN:{action}"
            )))
            .and(header("authorization", "Bearer test-token"))
            .and(header("content-type", "application/json"))
            .and(body_json(json!({ "offerId": "winback_01" })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let client = client_for(server.uri());
        let subscriptions = client.app(PACKAGE).subscriptions();

        if action == "activateOfferTargeting" {
            subscriptions
                .activate_offer_targeting("PURCHASE_TOKEN", "winback_01")
                .await
                .unwrap();
        } else {
            subscriptions
                .deactivate_offer_targeting("PURCHASE_TOKEN", "winback_01")
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
async fn reviews_a_refund() {
    let server = server_expecting_post_at(
        format!("{ORDERS}/GPA.1111:reviewrefund"),
        json!({
            "pendingRefundToken": "REFUND_TOKEN",
            "refundPreference": "DECLINE",
            "sampleContentProvided": true,
            "consumptionPercentageMilliunits": 100000
        }),
        json!({}),
    )
    .await;
    let client = client_for(server.uri());
    let request = OrdersReviewRefundRequest::new("REFUND_TOKEN", RefundPreference::Decline)
        .with_sample_content_provided()
        .with_consumption_percentage_milliunits(100_000);

    client
        .app(PACKAGE)
        .orders()
        .review_refund("GPA.1111", &request)
        .await
        .unwrap();
}

#[tokio::test]
async fn lists_voided_purchases() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{PURCHASES}/voidedpurchases")))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tokenPagination": { "nextPageToken": "page/2+more" },
            "voidedPurchases": [{
                "kind": "androidpublisher#voidedPurchase",
                "purchaseToken": "VOIDED_TOKEN",
                "orderId": "GPA.1234-5678-9012-34567",
                "voidedTimeMillis": "1469430000000",
                "voidedSource": 0,
                "voidedReason": 7
            }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_for(server.uri());

    let page = client
        .app(PACKAGE)
        .voided_purchases()
        .list(&VoidedPurchasesQuery::new())
        .await
        .unwrap();

    assert_eq!(
        page.voided_purchases[0].voided_reason,
        VoidedReason::Chargeback
    );
    assert_eq!(page.next_page_token(), Some("page/2+more"));
    // A query that sets nothing sends no parameter.
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests[0].url.query(), None);
}

#[tokio::test]
async fn names_the_parameters_of_a_voided_purchases_query_as_the_api_does() {
    let server = server_answering(200, "{}").await;
    let client = client_for(server.uri());
    let query = VoidedPurchasesQuery::new()
        .start_time("2026-06-01T00:00:00.5Z".parse().unwrap())
        .end_time("2026-06-02T00:00:00Z".parse().unwrap())
        .max_results(50)
        .start_index(10)
        .page_token("page/2+more")
        .with_subscriptions()
        .with_quantity_based_partial_refunds();

    client
        .app(PACKAGE)
        .voided_purchases()
        .list(&query)
        .await
        .unwrap();

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests[0].url.path(),
        format!("{PURCHASES}/voidedpurchases")
    );
    assert_eq!(
        requests[0].url.query(),
        Some(
            "startTime=1780272000500&endTime=1780358400000&maxResults=50&startIndex=10\
             &token=page%2F2%2Bmore&type=1&includeQuantityBasedPartialRefund=true"
        )
    );
}

#[tokio::test]
async fn fetches_order() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{ORDERS}/GPA.1234-5678-9012-34567..0")))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "orderId": "GPA.1234-5678-9012-34567..0",
            "purchaseToken": "PURCHASE_TOKEN",
            "state": "PROCESSED"
        })))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_for(server.uri());

    let order = client
        .app(PACKAGE)
        .orders()
        .get("GPA.1234-5678-9012-34567..0")
        .await
        .unwrap();

    assert_eq!(order.state, OrderState::Processed);
    assert_eq!(
        order.order_id.as_deref(),
        Some("GPA.1234-5678-9012-34567..0")
    );
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests[0].url.query(), None);
}

#[tokio::test]
async fn fetches_orders_in_a_batch() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{ORDERS}:batchGet")))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "orders": [
                { "orderId": "GPA.1111", "state": "PROCESSED" },
                { "orderId": "GPA.2222..0", "state": "REFUNDED" }
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_for(server.uri());

    let orders = client
        .app(PACKAGE)
        .orders()
        .batch_get(&["GPA.1111", "GPA.2222..0"])
        .await
        .unwrap();

    assert_eq!(orders.len(), 2);
    assert_eq!(orders[0].order_id.as_deref(), Some("GPA.1111"));
    assert_eq!(orders[1].state, OrderState::Refunded);
    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests[0].url.query(),
        Some("orderIds=GPA.1111&orderIds=GPA.2222..0")
    );
}

#[tokio::test]
async fn percent_encodes_the_order_ids_of_a_batch() {
    let server = server_answering(200, "{}").await;
    let client = client_for(server.uri());
    let order_ids = vec!["A&B=C".to_owned(), "D E#F".to_owned()];

    let orders = client
        .app(PACKAGE)
        .orders()
        .batch_get(&order_ids)
        .await
        .unwrap();

    assert!(orders.is_empty());
    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests[0].url.query(),
        Some("orderIds=A%26B%3DC&orderIds=D+E%23F")
    );
}

/// A mock server that expects one refund of the order `GPA.1111`: a POST
/// without a body, whose query is `query`.
async fn server_expecting_refund(query: Option<&'static str>) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("{ORDERS}/GPA.1111:refund")))
        .and(header("authorization", "Bearer test-token"))
        .and(header("content-length", "0"))
        .and(move |request: &Request| {
            request.body.is_empty()
                && !request.headers.contains_key("content-type")
                && request.url.query() == query
        })
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn refunds_order() {
    let server = server_expecting_refund(None).await;
    let client = client_for(server.uri());

    client
        .app(PACKAGE)
        .orders()
        .refund("GPA.1111")
        .await
        .unwrap();
}

#[tokio::test]
async fn refunds_and_revokes_order() {
    let server = server_expecting_refund(Some("revoke=true")).await;
    let client = client_for(server.uri());

    client
        .app(PACKAGE)
        .orders()
        .refund_and_revoke("GPA.1111")
        .await
        .unwrap();
}

#[tokio::test]
async fn percent_encodes_what_it_puts_in_the_path() {
    let server = server_answering(200, "{}").await;
    let client = client_for(server.uri());

    client
        .app(PACKAGE)
        .subscriptions()
        .get("to/ken with%odd?chars#x")
        .await
        .unwrap();

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].url.path(),
        format!("{PURCHASES}/subscriptionsv2/tokens/to%2Fken%20with%25odd%3Fchars%23x")
    );
    assert_eq!(requests[0].url.query(), None);
}

#[tokio::test]
async fn keeps_a_base_url_path_prefix() {
    let server = server_answering(200, "{}").await;
    let client = client_for(format!("{}/proxy/", server.uri()));

    client.app(PACKAGE).products().get("TOKEN").await.unwrap();

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests[0].url.path(),
        format!("/proxy{PURCHASES}/productsv2/tokens/TOKEN")
    );
}

#[tokio::test]
async fn reports_an_error_in_googles_format() {
    let body = json!({
        "error": {
            "code": 410,
            "message": "The purchase token is no longer valid.",
            "errors": [{
                "message": "The purchase token is no longer valid.",
                "domain": "androidpublisher",
                "reason": "purchaseTokenNoLongerValid"
            }]
        }
    });
    let server = server_answering(410, &body.to_string()).await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    let api = error.as_api_error().expect("an API error");
    assert_eq!(api.status, 410);
    assert_eq!(api.message, "The purchase token is no longer valid.");
    assert_eq!(api.reason(), Some("purchaseTokenNoLongerValid"));
    assert_eq!(api.reasons[0].domain.as_deref(), Some("androidpublisher"));
    assert!(api.is_gone());
    assert!(!api.is_not_found());
    assert!(!api.is_retryable());
    assert_eq!(
        error.to_string(),
        "Google Play Developer API answered 410 (purchaseTokenNoLongerValid): \
         The purchase token is no longer valid."
    );
}

#[tokio::test]
async fn reports_an_error_that_is_not_in_googles_format() {
    let server = server_answering(502, "<html>Bad Gateway</html>\n").await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .products()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    let api = error.as_api_error().expect("an API error");
    assert_eq!(api.status, 502);
    assert_eq!(api.message, "<html>Bad Gateway</html>");
    assert_eq!(api.status_name, None);
    assert_eq!(api.reason(), None);
    assert!(api.is_retryable());
}

#[tokio::test]
async fn tells_which_statuses_are_worth_retrying() {
    for (status, retryable) in [
        (400, false),
        (401, false),
        (403, false),
        (404, false),
        (429, true),
        (500, true),
        (503, true),
    ] {
        let server = server_answering(status, "{}").await;
        let client = client_for(server.uri());

        let error = client
            .app(PACKAGE)
            .products()
            .get("PURCHASE_TOKEN")
            .await
            .unwrap_err();

        let api = error.as_api_error().expect("an API error");
        assert_eq!(api.is_retryable(), retryable, "{status}");
        assert_eq!(api.is_not_found(), status == 404, "{status}");
    }
}

#[tokio::test]
async fn tells_an_error_for_what_exists_already_by_its_name() {
    for (status, name, exists) in [
        (409, Some("ALREADY_EXISTS"), true),
        // Google answers other conflicts with 409 as well.
        (409, Some("ABORTED"), false),
        (409, None, false),
        (404, Some("NOT_FOUND"), false),
    ] {
        let mut error = json!({ "code": status, "message": "Refused." });
        if let Some(name) = name {
            error["status"] = json!(name);
        }
        let body = json!({ "error": error });
        let server = server_answering(status, &body.to_string()).await;
        let client = client_for(server.uri());

        let error = client
            .app(PACKAGE)
            .products()
            .get("PURCHASE_TOKEN")
            .await
            .unwrap_err();

        let api = error.as_api_error().expect("an API error");
        assert_eq!(api.status_name.as_deref(), name, "{status} {name:?}");
        assert_eq!(api.is_already_exists(), exists, "{status} {name:?}");
        assert!(!api.is_retryable(), "{status} {name:?}");
    }
}

#[tokio::test]
async fn tells_an_error_for_what_the_caller_may_not_do_by_its_name() {
    for (status, name, denied) in [
        (403, Some("PERMISSION_DENIED"), true),
        // A quota that ran out, and credentials Google cannot tie to a caller.
        (429, Some("RESOURCE_EXHAUSTED"), false),
        (401, Some("UNAUTHENTICATED"), false),
        (403, None, false),
    ] {
        let mut error = json!({ "code": status, "message": "Refused." });
        if let Some(name) = name {
            error["status"] = json!(name);
        }
        let body = json!({ "error": error });
        let server = server_answering(status, &body.to_string()).await;
        let client = client_for(server.uri());

        let error = client
            .app(PACKAGE)
            .products()
            .get("PURCHASE_TOKEN")
            .await
            .unwrap_err();

        let api = error.as_api_error().expect("an API error");
        assert_eq!(api.status_name.as_deref(), name, "{status} {name:?}");
        assert_eq!(api.is_permission_denied(), denied, "{status} {name:?}");
        assert!(!api.is_already_exists(), "{status} {name:?}");
    }
}

#[tokio::test]
async fn tells_errors_without_a_name_by_the_reasons_of_googles_reference() {
    for (status, reason, denied, concurrent) in [
        (403, "userInsufficientPermission", true, false),
        // How Google Play answers an account the Play Console does not let do
        // what it asked.
        (401, "permissionDenied", true, false),
        (409, "concurrentUpdate", false, true),
        // The status alone does not count, nor a concurrent update without
        // the status that says the request was turned down.
        (403, "forbidden", false, false),
        (409, "conflict", false, false),
        (400, "concurrentUpdate", false, false),
    ] {
        let entry = json!({ "domain": "androidpublisher", "reason": reason });
        let body = json!({ "error": { "code": status, "message": "Refused.", "errors": [entry] } });
        let server = server_answering(status, &body.to_string()).await;
        let client = client_for(server.uri());

        let error = client
            .app(PACKAGE)
            .subscriptions()
            .get("PURCHASE_TOKEN")
            .await
            .unwrap_err();

        let api = error.as_api_error().expect("an API error");
        assert_eq!(api.status_name, None, "{status} {reason}");
        assert_eq!(api.is_permission_denied(), denied, "{status} {reason}");
        assert_eq!(api.is_concurrent_update(), concurrent, "{status} {reason}");
        assert_eq!(api.is_retryable(), concurrent, "{status} {reason}");
    }
}

#[tokio::test]
async fn tells_a_quota_that_ran_out_from_what_the_caller_may_not_do() {
    let listed =
        |reason: &str| json!({ "errors": [{ "domain": "usageLimits", "reason": reason }] });
    let info = json!({ "details": [{
        "@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "RATE_LIMIT_EXCEEDED",
    }] });
    for (status, named_by, ran_out) in [
        // How the API answered an upload once its quota had run out.
        (403, listed("rateLimitExceeded"), true),
        (403, listed("userRateLimitExceeded"), true),
        (403, listed("quotaExceeded"), true),
        (403, listed("dailyLimitExceeded"), true),
        (403, info, true),
        // The API is not turned on for the project.
        (403, listed("accessNotConfigured"), false),
        (400, listed("rateLimitExceeded"), false),
    ] {
        let mut error = named_by;
        error["code"] = json!(status);
        error["message"] = json!("Refused.");
        error["status"] = json!("PERMISSION_DENIED");
        let body = json!({ "error": error });
        let server = server_answering(status, &body.to_string()).await;
        let client = client_for(server.uri());

        let error = client
            .app(PACKAGE)
            .subscriptions()
            .get("PURCHASE_TOKEN")
            .await
            .unwrap_err();

        let api = error.as_api_error().expect("an API error");
        assert_eq!(api.is_retryable(), ran_out, "{body}");
        assert_eq!(api.is_permission_denied(), !ran_out, "{body}");
    }
}

#[tokio::test]
async fn tells_an_error_for_a_token_google_play_has_no_purchase_for() {
    for (status, reason, invalid) in [
        // How Google Play answers a made-up token, and the names its reference
        // has for a token that is not one of the app's.
        (400, Some("invalid"), true),
        (400, Some("invalidValue"), true),
        (400, Some("purchaseTokenMismatch"), true),
        // The token of a purchase of the other kind.
        (404, Some("notFound"), true),
        (404, Some("unsupportedDocType"), true),
        // A purchase that is no longer kept.
        (410, Some("purchaseTokenNoLongerValid"), true),
        (410, Some("subscriptionNoLongerAvailable"), true),
        (410, Some("subscriptionPurchaseNoLongerAvailable"), true),
        (410, Some("subscriptionExpired"), false),
        // Nothing that Google Play says.
        (404, None, false),
        (410, None, false),
        // The app is what was not found, or the request was wrong in some
        // other way.
        (404, Some("applicationNotFound"), false),
        (400, Some("productNotOwnedByUser"), false),
        (400, Some("required"), false),
        (400, None, false),
        // These say nothing of the token, whatever reason comes with them.
        (401, Some("permissionDenied"), false),
        (403, Some("invalid"), false),
        (409, Some("concurrentUpdate"), false),
        (500, None, false),
    ] {
        let mut error = json!({ "code": status, "message": "Refused." });
        if let Some(reason) = reason {
            error["errors"] = json!([{ "domain": "androidpublisher", "reason": reason }]);
        }
        let body = json!({ "error": error });
        let server = server_answering(status, &body.to_string()).await;
        let client = client_for(server.uri());

        let error = client
            .app(PACKAGE)
            .subscriptions()
            .get("PURCHASE_TOKEN")
            .await
            .unwrap_err();

        let api = error.as_api_error().expect("an API error");
        assert_eq!(
            api.is_invalid_purchase_token(),
            invalid,
            "{status} {reason:?}"
        );
    }

    for (token, body) in [
        // A wrong path at Google.
        (
            "PURCHASE_TOKEN",
            "<!DOCTYPE html><title>Error 404 (Not Found)!!1</title>",
        ),
        // A name and no reason.
        (
            "PURCHASE_TOKEN",
            r#"{"error":{"code":404,"message":"Refused.","status":"NOT_FOUND"}}"#,
        ),
        // The app as well.
        (
            "PURCHASE_TOKEN",
            r#"{"error":{"code":404,"message":"Refused.","errors":[{"reason":"notFound"},{"reason":"applicationNotFound"}]}}"#,
        ),
        // An `ErrorInfo` as well, with another reason, or with one that the
        // client does not read: next to a number `serde_json` cannot hold.
        (
            "PURCHASE_TOKEN",
            r#"{"error":{"code":404,"message":"Refused.","errors":[{"reason":"notFound"}],"details":[{"reason":"APPLICATION_NOT_FOUND","@type":"type.googleapis.com/google.rpc.ErrorInfo"}]}}"#,
        ),
        (
            "PURCHASE_TOKEN",
            r#"{"error":{"code":404,"message":"Refused.","errors":[{"reason":"notFound"}],"details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"applicationNotFound","domain":1e400}]}}"#,
        ),
        // A reason that the client blots, because it spells the token.
        (
            "app",
            r#"{"error":{"code":404,"message":"Refused.","status":"NOT_FOUND","errors":[{"reason":"applicationNotFound"},{"reason":"notFound"}]}}"#,
        ),
    ] {
        let server = server_answering(404, body).await;
        let client = client_for(server.uri());

        let error = client.app(PACKAGE).products().get(token).await.unwrap_err();

        let api = error.as_api_error().expect("an API error");
        assert!(api.is_not_found(), "{body}");
        assert!(!api.is_invalid_purchase_token(), "{body}");
    }

    // Details that name nothing else take nothing from what the reason says.
    for details in [
        "null",
        "[]",
        r#"["a text", 1e40, {"@type":"type.googleapis.com/google.rpc.Help","links":[1e400]}]"#,
    ] {
        let body = format!(
            r#"{{"error":{{"code":404,"message":"Refused.","errors":[{{"reason":"notFound"}}],"details":{details}}}}}"#
        );
        let server = server_answering(404, &body).await;
        let client = client_for(server.uri());

        let error = client
            .app(PACKAGE)
            .products()
            .get("PURCHASE_TOKEN")
            .await
            .unwrap_err();

        let api = error.as_api_error().expect("an API error");
        assert!(api.is_invalid_purchase_token(), "{body}");
    }
}

#[tokio::test]
async fn passes_on_how_long_google_says_to_wait() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "7")
                .set_body_string(r#"{"error":{"code":429,"message":"slow down"}}"#),
        )
        .mount(&server)
        .await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .products()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    let api = error.as_api_error().expect("an API error");
    assert_eq!(api.retry_after, Some(Duration::from_secs(7)));
}

#[tokio::test]
async fn tells_a_request_that_found_no_connection() {
    // A port that was free a moment ago, with nothing listening on it now.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let client = client_for(format!("http://127.0.0.1:{port}"));

    let error = client
        .app(PACKAGE)
        .orders()
        .refund("GPA.1111")
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Transport(_)), "{error:?}");
    assert!(error.is_connect(), "{error:?}");
    assert!(!error.is_timeout(), "{error:?}");
}

#[tokio::test]
async fn gives_up_on_a_server_that_takes_too_long() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(5))
                .set_body_string("{}"),
        )
        .mount(&server)
        .await;
    let client = Client::builder()
        .token_source(StaticToken::new("test-token"))
        .base_url(server.uri())
        .timeout(Duration::from_millis(100))
        .build()
        .unwrap();

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("SECRET_PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Transport(_)), "{error:?}");
    assert!(error.is_timeout(), "{error:?}");
    assert!(!all_text(&error).contains("SECRET_PURCHASE_TOKEN"));
}

#[tokio::test]
async fn reports_a_success_body_it_cannot_decode() {
    let server = server_answering(200, "not json").await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Decode(_)), "{error:?}");
    assert!(error.as_api_error().is_none());
}

#[tokio::test]
async fn decode_error_names_the_member_it_stopped_at() {
    let server = server_answering(
        200,
        r#"{ "lineItems": [{ "productId": "monthly001" }, { "expiryTime": "soon" }] }"#,
    )
    .await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Decode(_)), "{error:?}");
    assert_eq!(
        error.source().unwrap().to_string(),
        "the response is not what this crate expects at `lineItems[1].expiryTime` \
         (line 1, column 69)"
    );
}

#[tokio::test]
async fn decode_error_names_the_members_of_orders_and_voided_purchases() {
    let server = server_answering(
        200,
        r#"{ "orders": [{ "orderId": "GPA.1111" }, { "createTime": "soon" }] }"#,
    )
    .await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .orders()
        .batch_get(&["GPA.1111", "GPA.2222"])
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Decode(_)), "{error:?}");
    assert_eq!(
        error.source().unwrap().to_string(),
        "the response is not what this crate expects at `orders[1].createTime` \
         (line 1, column 62)"
    );

    let server = server_answering(
        200,
        r#"{ "voidedPurchases": [{ "voidedReason": "soon" }] }"#,
    )
    .await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .voided_purchases()
        .list(&VoidedPurchasesQuery::new())
        .await
        .unwrap_err();

    assert_eq!(
        error.source().unwrap().to_string(),
        "the response is not what this crate expects at `voidedPurchases[0].voidedReason` \
         (line 1, column 46)"
    );

    let server = server_answering_any(
        200,
        r#"{ "itemExpiryTimeDetails": [{ "expiryTime": "soon" }] }"#,
    )
    .await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .defer(
            "PURCHASE_TOKEN",
            &DeferralContext::new(Duration::from_secs(86_400), "etag-1"),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Decode(_)), "{error:?}");
    assert_eq!(
        error.source().unwrap().to_string(),
        "the response is not what this crate expects at `itemExpiryTimeDetails[0].expiryTime` \
         (line 1, column 50)"
    );
}

#[tokio::test]
async fn decode_error_does_not_quote_the_body() {
    // The quote in the token shows that the token is kept out whatever a
    // parser would do to it when quoting.
    let token = "S3CR3T\"T0K3N";
    let in_json = "S3CR3T\\\"T0K3N";
    let bodies = [
        // A value the time parser quotes in its own error.
        format!(r#"{{ "startTime": "2026-03-04T05:06:07Z{in_json}" }}"#),
        // A value of the wrong type, which the JSON parser quotes.
        format!(r#"{{ "lineItems": "{in_json}" }}"#),
        format!(r#"{{ "lineItems": [{{ "autoRenewingPlan": "{in_json}" }}] }}"#),
        // A key on the way to the place the parser stopped at: the purchase
        // token, and the access token of the request.
        format!(r#"{{ "{in_json}": [1, 2, }}"#),
        r#"{ "Bearer test-token": [1, 2, }"#.to_owned(),
        r#"{ "lineItems": [{ "test-token": { "S3CR3T": } }] }"#.to_owned(),
        // Something after the value.
        format!(r#"{{}} "{in_json}""#),
    ];

    for body in bodies {
        let server = server_answering(200, &body).await;
        let client = client_for(server.uri());

        let error = client
            .app(PACKAGE)
            .subscriptions()
            .get(token)
            .await
            .unwrap_err();

        assert!(matches!(error, Error::Decode(_)), "{body}: {error:?}");
        let text = all_text(&error);
        for secret in ["S3CR3T", "T0K3N", "test-token"] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
    }
}

#[tokio::test]
async fn decode_error_does_not_reveal_a_token_that_reads_like_a_member_name() {
    // A server that repeats a token of the request as a key of its answer.
    // Nothing keeps a token from reading like a member name, and a member
    // name is what the error shows.
    let mut said = Vec::new();
    for token in ["lineItems", "startTime"] {
        let server = server_answering(200, &format!(r#"{{ "{token}": false }}"#)).await;

        let as_purchase_token = client_for(server.uri())
            .app(PACKAGE)
            .subscriptions()
            .get(token)
            .await
            .unwrap_err();
        let as_access_token = client_with_access_token(server.uri(), token)
            .app(PACKAGE)
            .subscriptions()
            .get("PURCHASE_TOKEN")
            .await
            .unwrap_err();

        for (error, stand_in) in [
            (as_purchase_token, "[purchase token]"),
            (as_access_token, "[access token]"),
        ] {
            assert!(matches!(error, Error::Decode(_)), "{error:?}");
            assert_eq!(
                error.source().unwrap().to_string(),
                format!(
                    "the response is not what this crate expects at `{stand_in}` \
                     (line 1, column 20)"
                )
            );
            let text = all_text(&error);
            assert!(!text.contains(token), "{token} in {text}");
            said.push(text);
        }
    }

    // The error does not tell one token from the other.
    assert_eq!(said[0], said[2]);
    assert_eq!(said[1], said[3]);
}

#[tokio::test]
async fn decode_error_shows_a_key_it_does_not_know_as_a_question_mark() {
    let server = server_answering(200, r#"{ "lineItems": [{ "notAMember": { "x": } }] }"#).await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert_eq!(
        error.source().unwrap().to_string(),
        "the response is not valid JSON at `lineItems[0].?` (line 1, column 40)"
    );
}

struct NoCredentials;

impl TokenSource for NoCredentials {
    fn access_token(&self) -> TokenFuture<'_> {
        Box::pin(std::future::ready(Err("no credentials".into())))
    }
}

#[tokio::test]
async fn sends_nothing_when_no_token_is_available() {
    let server = server_answering(200, "{}").await;
    let client = Client::builder()
        .token_source(NoCredentials)
        .base_url(server.uri())
        .build()
        .unwrap();

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Auth(_)), "{error:?}");
    assert_eq!(error.source().unwrap().to_string(), "no credentials");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn sends_nothing_for_an_empty_argument() {
    let server = server_answering(200, "{}").await;
    let client = client_for(server.uri());
    let app = client.app(PACKAGE);
    let cancellation = CancellationContext::new(CancellationType::UserRequestedStopRenewals);
    let revocation = RevocationContext::full_refund();
    let no_order_ids: [&str; 0] = [];
    let (deferral, scheduling, cancelling, review) = later_requests();

    let errors = [
        app.subscriptions().get("").await.unwrap_err(),
        app.subscriptions()
            .acknowledge("", "TOKEN")
            .await
            .unwrap_err(),
        app.subscriptions()
            .acknowledge("monthly001", "")
            .await
            .unwrap_err(),
        app.subscriptions()
            .cancel("", &cancellation)
            .await
            .unwrap_err(),
        app.subscriptions()
            .revoke("", &revocation)
            .await
            .unwrap_err(),
        app.products().get("").await.unwrap_err(),
        app.products().acknowledge("", "TOKEN").await.unwrap_err(),
        app.products().consume("sword_001", "").await.unwrap_err(),
        app.orders().get("").await.unwrap_err(),
        app.orders().batch_get(&no_order_ids).await.unwrap_err(),
        app.orders().batch_get(&["GPA.1111", ""]).await.unwrap_err(),
        app.orders().refund("").await.unwrap_err(),
        app.orders().refund_and_revoke("").await.unwrap_err(),
        app.orders().review_refund("", &review).await.unwrap_err(),
        app.subscriptions().defer("", &deferral).await.unwrap_err(),
        app.subscriptions()
            .schedule_plan_transition("", &scheduling)
            .await
            .unwrap_err(),
        app.subscriptions()
            .cancel_plan_transition("", &cancelling)
            .await
            .unwrap_err(),
        app.subscriptions()
            .activate_offer_targeting("", "winback_01")
            .await
            .unwrap_err(),
        app.subscriptions()
            .deactivate_offer_targeting("", "winback_01")
            .await
            .unwrap_err(),
        client.app("").products().get("TOKEN").await.unwrap_err(),
        client.app("").orders().get("GPA.1111").await.unwrap_err(),
        client
            .app("")
            .voided_purchases()
            .list(&VoidedPurchasesQuery::new())
            .await
            .unwrap_err(),
    ];

    for error in errors {
        assert!(matches!(error, Error::InvalidArgument(_)), "{error:?}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn transport_error_does_not_reveal_the_purchase_token() {
    // Nothing listens on the port once the listener is dropped.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let client = client_for(format!("http://127.0.0.1:{port}"));

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("SECRET_PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Transport(_)), "{error:?}");
    let text = all_text(&error);
    assert!(!text.contains("SECRET_PURCHASE_TOKEN"), "{text}");
}

#[tokio::test]
async fn error_does_not_reveal_a_purchase_token_the_server_echoes() {
    let token = "S3CR3T/T0K3N VALUE";
    let in_the_path = "S3CR3T%2FT0K3N%20VALUE";
    let every_byte_encoded: String = token.bytes().map(|byte| format!("%{byte:02x}")).collect();
    let bodies = [
        // A proxy that quotes the request path in its own error page.
        format!("<html>502 for {PURCHASES}/subscriptionsv2/tokens/{in_the_path}</html>"),
        // The token as the caller gave it.
        format!("no purchase has the token {token}"),
        // Other ways to percent-encode the same token: lower-case digits,
        // every byte encoded, encoded twice.
        "no purchase at tokens/S3CR3T%2fT0K3N%20VALUE".to_owned(),
        format!("no purchase at tokens/{every_byte_encoded}"),
        "no purchase at tokens/S3CR3T%252FT0K3N%2520VALUE".to_owned(),
        // Two spellings in one body.
        format!("{token} was requested as {in_the_path}"),
        // Google's format, with the token in every member.
        json!({
            "error": {
                "code": 502,
                "message": format!("bad token {token}"),
                "status": format!("STATUS {in_the_path}"),
                "errors": [{
                    "message": format!("bad token {every_byte_encoded}"),
                    "domain": format!("domain {token}"),
                    "reason": "reason S3CR3T%2fT0K3N%20VALUE"
                }],
                "details": [{
                    "@type": "type.googleapis.com/google.rpc.ErrorInfo",
                    "domain": format!("domain {every_byte_encoded}"),
                    "reason": format!("reason {token}")
                }]
            }
        })
        .to_string(),
        // Far enough into the body for the excerpt to cut the token in two.
        format!("{}{token}", "x".repeat(190)),
    ];

    for body in bodies {
        let server = server_answering(502, &body).await;
        let client = client_for(server.uri());

        let error = client
            .app(PACKAGE)
            .subscriptions()
            .get(token)
            .await
            .unwrap_err();

        assert_eq!(error.as_api_error().map(|api| api.status), Some(502));
        let text = all_text(&error);
        assert!(text.contains("[purchase"), "{body}\n{text}");
        for spelling in ["S3CR3T", "T0K3N", "%53%33", "%2fT0", "%2FT0", "%252F"] {
            assert!(!text.contains(spelling), "{spelling} in {text}");
        }
    }
}

#[tokio::test]
async fn error_does_not_reveal_an_access_token_the_server_echoes() {
    let access_token = "ya29.S3CR3T/ACC3SS";
    let bodies = [
        // A proxy that quotes the request headers in its own error page.
        format!("<html>401 for a request with Authorization: Bearer {access_token}</html>"),
        // Percent-encoded.
        "no access for ya29.S3CR3T%2FACC3SS".to_owned(),
        // Google's format, with the token in every member.
        json!({
            "error": {
                "code": 401,
                "message": format!("bad credentials {access_token}"),
                "status": format!("STATUS {access_token}"),
                "errors": [{
                    "message": format!("bad credentials {access_token}"),
                    "domain": format!("domain {access_token}"),
                    "reason": "reason ya29.S3CR3T%2fACC3SS"
                }],
                "details": [{
                    "@type": "type.googleapis.com/google.rpc.ErrorInfo",
                    "domain": "domain ya29.S3CR3T%2FACC3SS",
                    "reason": format!("reason {access_token}")
                }]
            }
        })
        .to_string(),
        // Both tokens of the request in one body.
        format!("{access_token} may not read PURCH4SE_T0K3N"),
    ];

    for body in bodies {
        let server = server_answering(401, &body).await;
        let client = client_with_access_token(server.uri(), access_token);

        let error = client
            .app(PACKAGE)
            .subscriptions()
            .get("PURCH4SE_T0K3N")
            .await
            .unwrap_err();

        assert_eq!(error.as_api_error().map(|api| api.status), Some(401));
        let text = all_text(&error);
        assert!(text.contains("[access token]"), "{body}\n{text}");
        for spelling in ["S3CR3T", "ACC3SS", "PURCH4SE"] {
            assert!(!text.contains(spelling), "{spelling} in {text}");
        }
    }
}

#[tokio::test]
async fn error_does_not_reveal_a_token_spelled_over_the_other_one() {
    // The end of the access token is the beginning of the purchase token, and
    // the answer holds the two as one run of text.
    let server = server_answering(401, "refused: ya29.ACC3SS-SH4R3D-PURCH4SE").await;
    let client = client_with_access_token(server.uri(), "ya29.ACC3SS-SH4R3D");

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("SH4R3D-PURCH4SE")
        .await
        .unwrap_err();

    assert_eq!(
        error.as_api_error().expect("an API error").message,
        "refused: [access token]"
    );
    let text = all_text(&error);
    for part in ["ACC3SS", "SH4R3D", "PURCH4SE"] {
        assert!(!text.contains(part), "{part} in {text}");
    }
}

#[tokio::test]
async fn error_shows_where_each_token_of_the_request_stood() {
    let server = server_answering(
        401,
        "GET /tokens/PURCH4SE_T0K3N with Authorization: Bearer ya29.ACC3SS was refused",
    )
    .await;
    let client = client_with_access_token(server.uri(), "ya29.ACC3SS");

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCH4SE_T0K3N")
        .await
        .unwrap_err();

    assert_eq!(
        error.as_api_error().expect("an API error").message,
        "GET /tokens/[purchase token] with Authorization: Bearer [access token] was refused"
    );
}

#[tokio::test]
async fn error_keeps_the_rest_of_what_the_server_said() {
    // Only the token is replaced. What stands around it is not decoded, so an
    // encoded line break does not become a real one in the message.
    let server = server_answering(
        502,
        "no purchase at tokens/S3CR3T%2fT0K3N%20VALUE line%0Abreak 100%25",
    )
    .await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("S3CR3T/T0K3N VALUE")
        .await
        .unwrap_err();

    assert_eq!(
        error.as_api_error().expect("an API error").message,
        "no purchase at tokens/[purchase token] line%0Abreak 100%25"
    );
}

#[tokio::test]
async fn error_of_a_response_that_takes_too_much_work_to_search_keeps_its_status() {
    // The token and the answer are made so that every place of every text
    // spells most of the token before it turns out not to spell it.
    let token = format!("{}B", "A".repeat(1023));
    let entry = json!({
        "message": "A".repeat(1024),
        "domain": "global",
        "reason": "backendError"
    });
    let body = json!({
        "error": {
            "code": 503,
            "message": "A".repeat(1024),
            "errors": vec![entry; 1000]
        }
    })
    .to_string();
    let server = server_answering(503, &body).await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get(&token)
        .await
        .unwrap_err();

    let api = error.as_api_error().expect("an API error");
    assert_eq!(api.status, 503);
    assert!(api.is_retryable());
    // The texts that were not searched for the token are left out.
    assert!(api.message.len() < 1024, "{}", api.message.len());
    assert!(api.reasons.len() < 1000, "{}", api.reasons.len());
}

#[tokio::test]
async fn error_leaves_out_a_reason_that_was_not_searched() {
    // The search for the token is given up in the `domain` of the entry, so
    // the entry is left out rather than reported with an empty reason.
    let token = format!("{}B", "A".repeat(1023));
    let body = json!({
        "error": {
            "code": 503,
            "message": "The service is currently unavailable.",
            "status": "UNAVAILABLE",
            "errors": [{
                "domain": "A".repeat(1024),
                "reason": "backendError",
                "message": "The service is currently unavailable."
            }]
        }
    })
    .to_string();
    let server = server_answering(503, &body).await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get(&token)
        .await
        .unwrap_err();

    let api = error.as_api_error().expect("an API error");
    assert_eq!(api.status_name.as_deref(), Some("UNAVAILABLE"));
    assert_eq!(api.reason(), None);
    assert!(api.reasons.is_empty());
    assert_eq!(
        error.to_string(),
        "Google Play Developer API answered 503: The service is currently unavailable."
    );
}

#[tokio::test]
async fn error_with_a_reason_that_was_not_searched_says_nothing_of_the_token() {
    // The search is given up in the second entry. The first one alone would
    // say that there is no such purchase.
    let token = format!("{}B", "A".repeat(1023));
    let body = json!({
        "error": {
            "code": 404,
            "message": "Refused.",
            "errors": [
                { "reason": "notFound" },
                { "domain": "A".repeat(1024), "reason": "applicationNotFound" }
            ]
        }
    })
    .to_string();
    let server = server_answering(404, &body).await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get(&token)
        .await
        .unwrap_err();

    let api = error.as_api_error().expect("an API error");
    assert_eq!(api.reason(), Some("notFound"));
    assert_eq!(api.reasons.len(), 1);
    assert!(!api.is_invalid_purchase_token());
}

#[tokio::test]
async fn error_keeps_what_the_server_said_when_it_holds_no_token() {
    // Percent signs in a message that does not hold the token stay as they are.
    let server = server_answering(400, "bad value %7B for 100%25 of requests").await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert_eq!(
        error.as_api_error().expect("an API error").message,
        "bad value %7B for 100%25 of requests"
    );
}

#[tokio::test]
async fn error_of_an_acknowledgement_does_not_reveal_the_purchase_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_string(format!(
            "cannot POST {PURCHASES}/products/sword_001/tokens/S3CR3T_T0K3N:acknowledge"
        )))
        .mount(&server)
        .await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .products()
        .acknowledge("sword_001", "S3CR3T_T0K3N")
        .await
        .unwrap_err();

    let api = error.as_api_error().expect("an API error");
    assert_eq!(
        api.message,
        format!("cannot POST {PURCHASES}/products/sword_001/tokens/[purchase token]:acknowledge")
    );
    assert!(!all_text(&error).contains("S3CR3T_T0K3N"));
}

#[tokio::test]
async fn error_of_a_cancellation_or_a_revocation_does_not_reveal_the_purchase_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": { "code": 400, "message": "The subscription S3CR3T_T0K3N cannot be changed." }
        })))
        .mount(&server)
        .await;
    let client = client_for(server.uri());
    let subscriptions = client.app(PACKAGE).subscriptions();

    let errors = [
        subscriptions
            .cancel(
                "S3CR3T_T0K3N",
                &CancellationContext::new(CancellationType::DeveloperRequestedStopPayments),
            )
            .await
            .unwrap_err(),
        subscriptions
            .revoke("S3CR3T_T0K3N", &RevocationContext::prorated_refund())
            .await
            .unwrap_err(),
    ];

    for error in errors {
        let api = error.as_api_error().expect("an API error");
        assert_eq!(
            api.message,
            "The subscription [purchase token] cannot be changed."
        );
        assert!(!all_text(&error).contains("S3CR3T_T0K3N"));
    }
}

#[tokio::test]
async fn error_of_a_refund_review_does_not_reveal_the_refund_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": {
                "code": 400,
                "message": "The review for R3FUND_T0K3N of order GPA.1111 came too late."
            }
        })))
        .mount(&server)
        .await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .orders()
        .review_refund(
            "GPA.1111",
            &OrdersReviewRefundRequest::new("R3FUND_T0K3N", RefundPreference::Decline),
        )
        .await
        .unwrap_err();

    let api = error.as_api_error().expect("an API error");
    assert_eq!(
        api.message,
        "The review for [refund token] of order GPA.1111 came too late."
    );
    assert!(!all_text(&error).contains("R3FUND_T0K3N"));
}

/// A mock server that answers a POST with the status 400 and whatever
/// `answer` makes of the body of the request.
async fn server_quoting_the_request(answer: fn(&str) -> String) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(move |request: &Request| {
            let body = String::from_utf8_lossy(&request.body);
            ResponseTemplate::new(400).set_body_string(answer(&body))
        })
        .mount(&server)
        .await;
    server
}

/// The error of a refund review whose token holds a quote and a backslash,
/// which JSON escapes.
async fn refund_review_error(server: &MockServer) -> Error {
    client_for(server.uri())
        .app(PACKAGE)
        .orders()
        .review_refund(
            "GPA.1111",
            &OrdersReviewRefundRequest::new(r#"R3F"UND\T0K3N"#, RefundPreference::Decline),
        )
        .await
        .unwrap_err()
}

/// The errors of the reports of a one-time transaction and of the first
/// payment of a subscription, whose external transaction token holds a quote
/// and a backslash, which JSON escapes.
async fn external_transaction_report_errors(server: &MockServer) -> [Error; 2] {
    const TOKEN: &str = r#"3XT"ERN\T0K3N"#;
    let paid = "2026-02-22T12:45:00Z".parse().unwrap();
    let report = |one_time: bool| {
        let (pre_tax, tax, address) = (
            Price::new(1_990_000, "USD"),
            Price::new(199_000, "USD"),
            ExternalTransactionAddress::new("US"),
        );
        if one_time {
            ExternalTransaction::one_time(TOKEN, paid, pre_tax, tax, address)
        } else {
            let first =
                RecurringExternalTransaction::first(TOKEN, ExternalSubscriptionType::Recurring);
            ExternalTransaction::recurring(first, paid, pre_tax, tax, address)
        }
    };
    let client = client_for(server.uri());
    let external = client.app(PACKAGE).external_transactions();
    [
        external.create("ext-1", &report(true)).await.unwrap_err(),
        external.create("ext-2", &report(false)).await.unwrap_err(),
    ]
}

#[tokio::test]
async fn error_of_an_external_transaction_report_does_not_reveal_its_token() {
    // The message repeats the body as it is, and as a JSON string.
    let answers: [fn(&str) -> String; 2] = [
        |body| {
            json!({ "error": { "code": 400, "message": format!("cannot take {body}") } })
                .to_string()
        },
        |body| {
            let quoted = serde_json::to_string(body).unwrap();
            json!({ "error": { "code": 400, "message": format!("cannot take {quoted}") } })
                .to_string()
        },
    ];

    for answer in answers {
        let server = server_quoting_the_request(answer).await;

        for error in external_transaction_report_errors(&server).await {
            let api = error.as_api_error().expect("an API error");
            assert!(
                api.message.contains("[external transaction token]"),
                "{}",
                api.message
            );
            assert!(!all_text(&error).contains("ERN"), "{}", all_text(&error));
        }
    }
}

#[tokio::test]
async fn error_of_an_external_transaction_report_does_not_quote_an_answer_in_another_format() {
    let server = server_quoting_the_request(|body| format!("cannot take {body}")).await;

    for error in external_transaction_report_errors(&server).await {
        let api = error.as_api_error().expect("an API error");
        assert_eq!((api.status, api.message.as_str()), (400, ""));
        assert!(!all_text(&error).contains("ERN"));
    }
}

#[tokio::test]
async fn error_of_an_acknowledgement_does_not_reveal_who_the_user_is() {
    // The message repeats the body as it is, and as a JSON string.
    let answers: [fn(&str) -> String; 2] = [
        |body| {
            json!({ "error": { "code": 400, "message": format!("cannot take {body}") } })
                .to_string()
        },
        |body| {
            let quoted = serde_json::to_string(body).unwrap();
            json!({ "error": { "code": 400, "message": format!("cannot take {quoted}") } })
                .to_string()
        },
    ];
    let ids = ExternalAccountIds::new(r#"4CC"OUNT"#).with_obfuscated_profile_id("PR0FILE");
    let mut request = SubscriptionPurchasesAcknowledgeRequest::new(ids);
    request.developer_payload = Some("P4YL0AD".to_owned());
    let acknowledge = async |server: &MockServer| {
        let client = client_for(server.uri());
        let subscriptions = client.app(PACKAGE).subscriptions();
        let acknowledged = subscriptions.acknowledge_with("premium", "PURCH4SE", &request);
        acknowledged.await.unwrap_err()
    };

    for answer in answers {
        let error = acknowledge(&server_quoting_the_request(answer).await).await;

        let message = &error.as_api_error().expect("an API error").message;
        for stand_in in ["[account ID]", "[profile ID]", "[developer payload]"] {
            assert!(message.contains(stand_in), "{message}");
        }
        let text = all_text(&error);
        for value in ["OUNT", "PR0FILE", "P4YL0AD"] {
            assert!(!text.contains(value), "{text}");
        }
    }

    let server = server_quoting_the_request(|body| format!("cannot take {body}")).await;
    let error = acknowledge(&server).await;
    assert_eq!(error.as_api_error().expect("an API error").message, "");
}

#[tokio::test]
async fn error_of_a_refund_review_does_not_reveal_how_the_user_used_the_purchase() {
    let mut event = ConsumptionUsageEvent::default();
    event.ip_address = Some("203.0.113.7".to_owned());
    event.obfuscated_account_id = Some("X7Q".to_owned());
    let review = OrdersReviewRefundRequest::new("R3FUND", RefundPreference::Decline)
        .with_consumption_usage_events(vec![event]);
    for (status_name, kept) in [
        ("PERMISSION_DENIED", Some("PERMISSION_DENIED")),
        ("NO_X7Q", None),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "error": {
                    "code": 403,
                    "status": status_name,
                    "message": "203.0.113.7 of X7Q cannot be placed",
                    "errors": [
                        { "reason": "invalid_X7Q" },
                        { "reason": "rateLimitExceeded", "domain": "X7Q", "message": "for X7Q" },
                    ],
                }
            })))
            .mount(&server)
            .await;

        let error = client_for(server.uri())
            .app(PACKAGE)
            .orders()
            .review_refund("GPA.1111", &review)
            .await
            .unwrap_err();

        let api = error.as_api_error().expect("an API error");
        assert_eq!((api.status, api.message.as_str()), (403, ""));
        assert_eq!(api.status_name.as_deref(), kept);
        assert_eq!(api.reasons.len(), 1, "{api:?}");
        assert_eq!(api.reason(), Some("rateLimitExceeded"));
        assert!(api.is_retryable());
        let text = all_text(&error);
        assert!(!text.contains("X7Q") && !text.contains("203.0"), "{text}");
    }
}

#[tokio::test]
async fn error_of_a_refund_review_does_not_reveal_a_refund_token_google_quotes_with_the_body() {
    // The message repeats the body, which spells the token as JSON does.
    let server = server_quoting_the_request(|body| {
        json!({ "error": { "code": 400, "message": format!("cannot take {body}") } }).to_string()
    })
    .await;

    let error = refund_review_error(&server).await;

    let api = error.as_api_error().expect("an API error");
    assert_eq!(
        api.message,
        r#"cannot take {"pendingRefundToken":"[refund token]","refundPreference":"DECLINE","sampleContentProvided":false}"#
    );
    assert!(!all_text(&error).contains("UND"));
}

#[tokio::test]
async fn error_of_a_refund_review_does_not_reveal_a_refund_token_quoted_as_a_json_string() {
    // The message repeats the body as a JSON string, which escapes the
    // body, and the token in it, once more.
    let server = server_quoting_the_request(|body| {
        let quoted = serde_json::to_string(body).unwrap();
        json!({ "error": { "code": 400, "message": format!("cannot take {quoted}") } }).to_string()
    })
    .await;

    let error = refund_review_error(&server).await;

    let api = error.as_api_error().expect("an API error");
    assert!(
        api.message
            .starts_with(r#"cannot take "{\"pendingRefundToken\":\"[refund token]\","#),
        "{}",
        api.message
    );
    assert!(!all_text(&error).contains("UND"));
}

#[tokio::test]
async fn error_of_a_refund_review_does_not_quote_an_answer_in_another_format() {
    // A server that repeats the body can write it in ways of its own, in
    // which the token is not found. Such an answer is not quoted at all.
    let answers: [fn(&str) -> String; 3] = [
        |body| format!("cannot take {body}"),
        |body| json!({ "message": format!("cannot take {body}") }).to_string(),
        |body| {
            format!(
                r#"{{"message":"cannot take {}"}}"#,
                body.replace('\\', r"\u005c").replace('"', r"\u0022")
            )
        },
    ];

    for answer in answers {
        let server = server_quoting_the_request(answer).await;

        let error = refund_review_error(&server).await;

        let api = error.as_api_error().expect("an API error");
        assert_eq!((api.status, api.message.as_str()), (400, ""));
        assert_eq!(error.to_string(), "Google Play Developer API answered 400");
        assert!(!all_text(&error).contains("UND"));
    }
}

#[tokio::test]
async fn error_of_the_later_subscription_methods_does_not_reveal_the_purchase_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(409).set_body_json(json!({
            "error": { "code": 409, "message": "The subscription S3CR3T_T0K3N has changed." }
        })))
        .mount(&server)
        .await;
    let client = client_for(server.uri());
    let subscriptions = client.app(PACKAGE).subscriptions();
    let (deferral, scheduling, cancelling, _) = later_requests();

    let errors = [
        subscriptions
            .defer("S3CR3T_T0K3N", &deferral)
            .await
            .unwrap_err(),
        subscriptions
            .schedule_plan_transition("S3CR3T_T0K3N", &scheduling)
            .await
            .unwrap_err(),
        subscriptions
            .cancel_plan_transition("S3CR3T_T0K3N", &cancelling)
            .await
            .unwrap_err(),
        subscriptions
            .activate_offer_targeting("S3CR3T_T0K3N", "winback_01")
            .await
            .unwrap_err(),
        subscriptions
            .deactivate_offer_targeting("S3CR3T_T0K3N", "winback_01")
            .await
            .unwrap_err(),
    ];

    for error in errors {
        let api = error.as_api_error().expect("an API error");
        assert_eq!(
            api.message,
            "The subscription [purchase token] has changed."
        );
        assert!(!all_text(&error).contains("S3CR3T_T0K3N"));
    }
}

#[tokio::test]
async fn error_of_an_order_request_keeps_what_the_server_said() {
    // No purchase token goes out with the request, so there is none to blot
    // out. The access token still is.
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "error": {
                "code": 404,
                "message": "Order GPA.1111 was not found for the holder of ya29.ACC3SS."
            }
        })))
        .mount(&server)
        .await;
    let client = client_with_access_token(server.uri(), "ya29.ACC3SS");
    let orders = client.app(PACKAGE).orders();

    let errors = [
        orders.get("GPA.1111").await.unwrap_err(),
        orders.batch_get(&["GPA.1111"]).await.unwrap_err(),
        orders.refund("GPA.1111").await.unwrap_err(),
    ];

    for error in errors {
        let api = error.as_api_error().expect("an API error");
        assert!(api.is_not_found());
        assert_eq!(
            api.message,
            "Order GPA.1111 was not found for the holder of [access token]."
        );
        assert!(!all_text(&error).contains("ya29.ACC3SS"));
    }
}

#[tokio::test]
async fn does_not_follow_a_redirect() {
    let elsewhere = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_body_string("{}"))
        .mount(&elsewhere)
        .await;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(307)
                .insert_header("location", format!("{}/moved", elsewhere.uri())),
        )
        .mount(&server)
        .await;
    let client = client_for(server.uri());

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("SECRET_PURCHASE_TOKEN")
        .await
        .unwrap_err();

    // Following it would hand the request path to the other server as the
    // Referer.
    assert_eq!(error.as_api_error().map(|api| api.status), Some(307));
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
}

/// What `reqwest` logs, for the tests that look for secrets in it.
static LOGGED: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

struct Logger;

impl log::Log for Logger {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        let mut logged = LOGGED.lock().unwrap();
        logged.push_str(&record.args().to_string());
        logged.push('\n');
    }

    fn flush(&self) {}
}

fn start_logging() {
    static LOGGER: Logger = Logger;
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Trace);
}

/// Everything logged so far. A copy, so that a failed assertion does not
/// poison the lock the logger still takes while the server shuts down.
fn logged() -> String {
    LOGGED.lock().unwrap().clone()
}

#[tokio::test]
async fn logs_no_bytes_of_its_connections() {
    start_logging();
    let server = server_answering_any(200, "{}").await;

    // A client of `reqwest` can be told to write the requests to the log.
    reqwest::Client::builder()
        .connection_verbose(true)
        .build()
        .unwrap()
        .get(format!("{}/tokens/CONTROL_PURCHASE_TOKEN", server.uri()))
        .send()
        .await
        .unwrap();
    client_with_access_token(server.uri(), "VERBOSE_ACCESS_TOKEN")
        .app(PACKAGE)
        .subscriptions()
        .get("VERBOSE_PURCHASE_TOKEN")
        .await
        .unwrap();

    let logged = logged();
    assert!(logged.contains("CONTROL_PURCHASE_TOKEN"), "{logged}");
    assert!(!logged.contains("VERBOSE_PURCHASE_TOKEN"), "{logged}");
    assert!(!logged.contains("VERBOSE_ACCESS_TOKEN"), "{logged}");
}

#[tokio::test]
async fn sends_a_request_once_whose_answer_is_lost() {
    // Takes each request and drops the connection without an answer, as a
    // server that refunded and then lost the connection would.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let taken = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&taken);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().map_while(Result::ok) {
            read_request(&mut stream);
            counter.fetch_add(1, Ordering::SeqCst);
        }
    });
    let client = client_for(format!("http://{address}"));

    let error = client
        .app(PACKAGE)
        .orders()
        .refund("GPA.1111")
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Transport(_)), "{error:?}");
    assert!(!error.is_connect(), "{error:?}");
    assert_eq!(taken.load(Ordering::SeqCst), 1);
}

/// `someone:hunter$2`, as a proxy is told who asks.
const PROXY_CREDENTIALS: &str = "c29tZW9uZTpodW50ZXIkMg==";

#[tokio::test]
async fn asks_the_proxy_it_was_given_for_a_connection() {
    start_logging();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (asked, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        asked.send(read_request(&mut stream)).unwrap();
        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
    });
    let transport = ReqwestTransport::builder()
        .proxy(format!("http://someone:hunter%242@{address}"))
        .build()
        .unwrap();
    let client = Client::with_transport(transport)
        .token_source(StaticToken::new("ACCESS_TOKEN"))
        .base_url("https://play.invalid/")
        .build()
        .unwrap();

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert!(error.is_connect(), "{error:?}");
    let asked = String::from_utf8(heard.try_recv().unwrap()).unwrap();
    assert!(asked.starts_with("CONNECT play.invalid:443 "), "{asked}");
    assert!(
        asked.contains(&format!("Basic {PROXY_CREDENTIALS}")),
        "{asked}"
    );
    assert!(!asked.contains("_TOKEN"), "{asked}");
    let logged = logged();
    assert!(logged.contains(&address.to_string()), "{logged}");
    for text in [all_text(&error), logged] {
        assert!(!text.contains("hunter"), "{text}");
        assert!(!text.contains(PROXY_CREDENTIALS), "{text}");
    }
}

/// Starts an HTTP proxy that turns every request down and repeats what it was
/// told, also in words of its own: for the token `PAGE` in a page, for any other
/// in Google's error format.
fn proxy_repeating_requests() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let request = String::from_utf8(read_request(&mut stream)).unwrap();
            let said = format!("someone:hunter$2 asked {request}");
            let body = if request.contains("PAGE") {
                format!("<pre>{said}</pre>")
            } else {
                let reason = json!({
                    "domain": "hunter$2",
                    "reason": "purchaseTokenNoLongerValid",
                    "message": said,
                });
                json!({ "error": { "status": "hunter$2", "message": said, "errors": [reason] } })
                    .to_string()
            };
            let head = format!(
                "HTTP/1.1 410 Gone\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all((head + &body).as_bytes());
        }
    });
    format!("http://someone:hunter%242@{address}")
}

/// Sends requests through the proxy above, and looks for its password in the
/// errors and in the log.
async fn check_errors_of_the_proxy(client: ClientBuilder) {
    start_logging();
    let client = client
        .token_source(StaticToken::new("ACCESS_TOKEN"))
        .base_url("http://play.invalid/")
        .build()
        .unwrap();
    for (purchase_token, is_invalid) in [("PAGE", false), ("TOKEN", true)] {
        let error = client
            .app(PACKAGE)
            .subscriptions()
            .get(purchase_token)
            .await
            .unwrap_err();

        let text = all_text(&error) + &logged();
        assert!(!text.contains("hunter"), "{text}");
        assert!(!text.contains(PROXY_CREDENTIALS), "{text}");
        let error = error.as_api_error().unwrap();
        assert_eq!((error.status, error.message.as_str()), (410, ""));
        assert_eq!(error.is_invalid_purchase_token(), is_invalid, "{text}");
    }
}

#[tokio::test]
async fn error_does_not_reveal_the_password_of_a_proxy_that_repeats_it() {
    let transport = ReqwestTransport::builder()
        .proxy(proxy_repeating_requests())
        .build()
        .unwrap();

    check_errors_of_the_proxy(Client::with_transport(transport)).await;
}

/// Runs the test below in a process of its own, for it needs another
/// environment.
#[test]
fn error_does_not_reveal_the_password_of_a_proxy_of_the_environment() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "goes_through_the_proxy_of_the_environment"])
        .arg("--ignored")
        .env("HTTP_PROXY", proxy_repeating_requests())
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        // Set for a CGI program, which takes no proxy from its environment.
        .env_remove("REQUEST_METHOD")
        .output()
        .unwrap();

    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.contains("1 passed"), "{output:?}");
}

#[ignore = "needs a proxy in the environment"]
#[tokio::test]
async fn goes_through_the_proxy_of_the_environment() {
    check_errors_of_the_proxy(Client::builder()).await;
}

#[test]
fn refuses_a_proxy_it_cannot_use() {
    for url in [
        "",
        "proxy.example.com:3128",
        "socks5://someone:hunter2@proxy.example.com/",
        "http://someone:hunter2@",
        "http://someone:hunter2@proxy.example.com:99999",
        // A template nobody filled in.
        "http://someone:hunter2@{proxy}:3128",
        "http://someone:hunter2@proxy.example.com/path",
        "http://someone:hunter2@proxy.example.com?query",
        "http://someone:hunter2@proxy.example.com#fragment",
    ] {
        let builder = ReqwestTransport::builder().proxy(url);
        let shown = format!("{builder:?}");
        assert!(!shown.contains("hunter2"), "{shown}");

        let error = builder.build().unwrap_err();

        assert!(matches!(error, Error::Configuration(_)), "{url}: {error:?}");
        let text = all_text(&error);
        assert!(!text.contains("hunter2"), "{text}");
    }
}

#[test]
fn refuses_root_certificates_it_cannot_read() {
    const ONE: &str = include_str!("certificates/root.pem");
    // As copied from a web page, with a space that is not one of ASCII.
    let indented = format!("\u{a0}{}", ONE.replace('\n', "\n\u{a0}"));
    for pem in [
        "",
        "no certificate",
        "-----BEGIN CERTIFICATE-----\n*\n-----END CERTIFICATE-----\n",
        "-----BEGIN CERTIFICATE-----\nbm8gY2VydGlmaWNhdGU=\n-----END CERTIFICATE-----\n",
        // Two files, joined without a line break.
        &ONE.trim_end().repeat(2),
        &[ONE, &indented].concat(),
    ] {
        let error = ReqwestTransport::builder()
            .root_certificates_pem(ONE)
            .root_certificates_pem(pem)
            .build()
            .unwrap_err();

        assert!(matches!(error, Error::Configuration(_)), "{pem}: {error:?}");
    }
}

#[test]
fn refuses_a_time_of_zero() {
    for builder in [
        ReqwestTransport::builder().connect_timeout(Duration::ZERO),
        ReqwestTransport::builder().http2_keep_alive_interval(Duration::ZERO),
        ReqwestTransport::builder().http2_keep_alive_timeout(Duration::ZERO),
    ] {
        let error = builder.build().unwrap_err();

        assert!(matches!(error, Error::Configuration(_)), "{error:?}");
    }
}

/// A server that answers its one request with `response`, byte for byte, and
/// then closes the connection.
fn server_answering_raw(response: &'static str) -> String {
    server_answering_raw_then(response, Duration::ZERO)
}

/// The same, keeping the connection open for `hold` after the answer.
fn server_answering_raw_then(response: &'static str, hold: Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        // The body of the request is read as well: closing a connection
        // that holds unread bytes resets it, and the response can be lost
        // with it.
        read_request(&mut stream);
        let _ = stream.write_all(response.as_bytes());
        std::thread::sleep(hold);
    });
    format!("http://{address}")
}

/// Reads one HTTP/1.1 request, with its body.
fn read_request(stream: &mut TcpStream) -> Vec<u8> {
    let mut request = Vec::new();
    let mut chunk = [0; 1024];
    while !is_whole_request(&request) {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => request.extend_from_slice(&chunk[..read]),
        }
    }
    request
}

/// Whether `request` holds a whole HTTP/1.1 request: its head, and as many
/// bytes after it as its `Content-Length` says.
fn is_whole_request(request: &[u8]) -> bool {
    let Some(head_end) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&request[..head_end]).to_ascii_lowercase();
    let body_length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    request.len() >= head_end + 4 + body_length
}

#[tokio::test]
async fn keeps_the_status_of_an_error_whose_body_breaks_off() {
    // The body is shorter than its Content-Length says.
    let base_url = server_answering_raw(
        "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://127.0.0.1:9/moved\r\n\
         Content-Length: 100\r\n\r\nshort",
    );
    let client = client_for(base_url);

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert_eq!(
        error.as_api_error().map(|api| api.status),
        Some(307),
        "{error:?}"
    );
}

#[tokio::test]
async fn reports_a_success_whose_body_breaks_off_as_a_transport_error() {
    let base_url =
        server_answering_raw("HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{ \"kind\":");
    let client = client_for(base_url);

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Transport(_)), "{error:?}");
}

#[tokio::test]
async fn reports_an_answer_it_needs_that_breaks_off_as_a_transport_error() {
    // A deferral answers with the new expiry times. Without them there is
    // nothing to hand back, though the deferral may have taken place.
    let base_url = server_answering_raw(
        "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{ \"itemExpiryTimeDetails\":",
    );
    let client = client_for(base_url);
    let (deferral, _, _, _) = later_requests();

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .defer("PURCHASE_TOKEN", &deferral)
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Transport(_)), "{error:?}");
}

#[tokio::test]
async fn takes_a_success_status_for_done_when_the_time_runs_out_on_a_body_it_does_not_need() {
    // The status line and the head arrive, and then the body stops coming.
    const STALLED: &str = "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{";
    let client_for_stalled = || {
        Client::builder()
            .token_source(StaticToken::new("test-token"))
            .base_url(server_answering_raw_then(STALLED, Duration::from_secs(5)))
            .timeout(Duration::from_millis(300))
            .build()
            .unwrap()
    };

    client_for_stalled()
        .app(PACKAGE)
        .orders()
        .refund("GPA.1111")
        .await
        .unwrap();
    let error = client_for_stalled()
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Transport(_)), "{error:?}");
    assert!(error.is_timeout(), "{error:?}");
}

#[tokio::test]
async fn takes_a_success_status_for_done_when_a_body_it_does_not_need_breaks_off() {
    // These methods answer with nothing the caller needs. Once the status
    // says that Google Play did what was asked, a body that breaks off must
    // not come back as a failure, which a caller would take for "not done".
    const BROKEN_OFF: &str = "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{";
    let cancellation = CancellationContext::new(CancellationType::UserRequestedStopRenewals);
    let revocation = RevocationContext::full_refund();

    let client = client_for(server_answering_raw(BROKEN_OFF));
    client
        .app(PACKAGE)
        .subscriptions()
        .cancel("PURCHASE_TOKEN", &cancellation)
        .await
        .unwrap();

    let client = client_for(server_answering_raw(BROKEN_OFF));
    client
        .app(PACKAGE)
        .subscriptions()
        .revoke("PURCHASE_TOKEN", &revocation)
        .await
        .unwrap();

    let client = client_for(server_answering_raw(BROKEN_OFF));
    client
        .app(PACKAGE)
        .subscriptions()
        .acknowledge("monthly001", "PURCHASE_TOKEN")
        .await
        .unwrap();

    let client = client_for(server_answering_raw(BROKEN_OFF));
    client
        .app(PACKAGE)
        .orders()
        .refund("GPA.1111")
        .await
        .unwrap();
}

#[tokio::test]
async fn sends_nothing_for_an_argument_that_would_change_the_path() {
    let server = server_answering(200, "{}").await;
    let client = client_for(server.uri());
    let app = client.app(PACKAGE);
    let cancellation = CancellationContext::new(CancellationType::UserRequestedStopRenewals);
    let revocation = RevocationContext::full_refund();
    let (deferral, scheduling, cancelling, review) = later_requests();

    // `Url` drops a `.` or `..` segment and strips tabs and newlines.
    for value in [
        ".",
        "..",
        ".\t.",
        ".\n.",
        "TOKEN\n",
        "TO\rKEN",
        "TO\u{0}KEN",
        "\u{7f}",
    ] {
        let errors = [
            app.subscriptions().get(value).await.unwrap_err(),
            app.subscriptions()
                .acknowledge(value, "TOKEN")
                .await
                .unwrap_err(),
            app.subscriptions()
                .acknowledge("monthly001", value)
                .await
                .unwrap_err(),
            app.products().get(value).await.unwrap_err(),
            app.products()
                .acknowledge(value, "TOKEN")
                .await
                .unwrap_err(),
            app.products()
                .acknowledge("sword_001", value)
                .await
                .unwrap_err(),
            app.products().consume(value, "TOKEN").await.unwrap_err(),
            app.products()
                .consume("sword_001", value)
                .await
                .unwrap_err(),
            app.subscriptions()
                .cancel(value, &cancellation)
                .await
                .unwrap_err(),
            app.subscriptions()
                .revoke(value, &revocation)
                .await
                .unwrap_err(),
            app.orders().get(value).await.unwrap_err(),
            app.orders().refund(value).await.unwrap_err(),
            app.orders().refund_and_revoke(value).await.unwrap_err(),
            app.orders()
                .review_refund(value, &review)
                .await
                .unwrap_err(),
            app.subscriptions()
                .defer(value, &deferral)
                .await
                .unwrap_err(),
            app.subscriptions()
                .schedule_plan_transition(value, &scheduling)
                .await
                .unwrap_err(),
            app.subscriptions()
                .cancel_plan_transition(value, &cancelling)
                .await
                .unwrap_err(),
            app.subscriptions()
                .activate_offer_targeting(value, "winback_01")
                .await
                .unwrap_err(),
            app.subscriptions()
                .deactivate_offer_targeting(value, "winback_01")
                .await
                .unwrap_err(),
            client.app(value).products().get("TOKEN").await.unwrap_err(),
            client
                .app(value)
                .orders()
                .get("GPA.1111")
                .await
                .unwrap_err(),
            client
                .app(value)
                .voided_purchases()
                .list(&VoidedPurchasesQuery::new())
                .await
                .unwrap_err(),
        ];

        for error in errors {
            assert!(
                matches!(error, Error::InvalidArgument(_)),
                "{value:?}: {error:?}"
            );
        }
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[test]
fn client_and_its_requests_can_move_between_threads() {
    fn assert_send_sync<T: Send + Sync>() {}
    fn assert_send<T: Send>(_: T) {}

    assert_send_sync::<Client>();
    let client = client_for("http://127.0.0.1:9".to_owned());
    let app = client.app(PACKAGE);
    let fetch = app.subscriptions().get("TOKEN");
    let consume = app.products().consume("sword_001", "TOKEN");
    assert_send(fetch);
    assert_send(consume);

    let cancellation = CancellationContext::new(CancellationType::UserRequestedStopRenewals);
    let revocation = RevocationContext::full_refund();
    let query = VoidedPurchasesQuery::new();
    let borrowed = ["GPA.1111"];
    let owned = vec!["GPA.1111".to_owned()];
    assert_send(app.subscriptions().cancel("TOKEN", &cancellation));
    assert_send(app.subscriptions().revoke("TOKEN", &revocation));
    assert_send(app.voided_purchases().list(&query));
    assert_send(app.orders().get("GPA.1111"));
    assert_send(app.orders().batch_get(&borrowed));
    assert_send(app.orders().batch_get(&owned));
    assert_send(app.orders().refund("GPA.1111"));
    assert_send(app.orders().refund_and_revoke("GPA.1111"));

    let (deferral, scheduling, cancelling, review) = later_requests();
    let subscriptions = app.subscriptions();
    assert_send(subscriptions.defer("TOKEN", &deferral));
    assert_send(subscriptions.schedule_plan_transition("TOKEN", &scheduling));
    assert_send(subscriptions.cancel_plan_transition("TOKEN", &cancelling));
    assert_send(subscriptions.activate_offer_targeting("TOKEN", "winback_01"));
    assert_send(subscriptions.deactivate_offer_targeting("TOKEN", "winback_01"));
    assert_send(app.orders().review_refund("GPA.1111", &review));
}

/// One request of each of the methods that take a body of their own.
fn later_requests() -> (
    DeferralContext,
    SchedulePlanTransitionRequest,
    CancelPlanTransitionRequest,
    OrdersReviewRefundRequest,
) {
    (
        DeferralContext::new(Duration::from_secs(86_400), "etag-1"),
        SchedulePlanTransitionRequest::tentative(
            "student_plan",
            "2027-03-01T00:00:00Z".parse().unwrap(),
        ),
        CancelPlanTransitionRequest::new("student_plan"),
        OrdersReviewRefundRequest::new("REFUND_TOKEN", RefundPreference::Neutral),
    )
}

#[test]
fn build_needs_a_token_source() {
    let error = Client::builder().build().unwrap_err();

    assert!(matches!(error, Error::Configuration(_)), "{error:?}");
    assert_eq!(
        error.source().unwrap().to_string(),
        "no token source was set"
    );
}

#[test]
fn build_needs_an_http_base_url() {
    for base_url in [
        "not a url",
        "ftp://example.com/",
        "mailto:someone@example.com",
    ] {
        let error = Client::builder()
            .token_source(StaticToken::new("test-token"))
            .base_url(base_url)
            .build()
            .unwrap_err();

        assert!(
            matches!(error, Error::Configuration(_)),
            "{base_url}: {error:?}"
        );
    }
}

#[test]
fn build_refuses_a_base_url_with_credentials_or_a_query() {
    for base_url in [
        "https://someone:hunter2@example.com/",
        "https://hunter2@example.com/",
        "https://example.com/?key=hunter2",
        "https://example.com/#hunter2",
    ] {
        let builder = Client::builder()
            .token_source(StaticToken::new("test-token"))
            .base_url(base_url);
        let shown = format!("{builder:?}");
        assert!(!shown.contains("hunter2"), "{shown}");

        let error = builder.build().unwrap_err();

        assert!(
            matches!(error, Error::Configuration(_)),
            "{base_url}: {error:?}"
        );
        let text = all_text(&error);
        assert!(!text.contains("hunter2"), "{text}");
    }
}

#[test]
fn debug_output_hides_the_token() {
    let token = StaticToken::new("SECRET_ACCESS_TOKEN");
    let client = Client::builder()
        .token_source(token.clone())
        .build()
        .unwrap();

    for text in [format!("{token:?}"), format!("{client:?}")] {
        assert!(!text.contains("SECRET_ACCESS_TOKEN"), "{text}");
    }
}

#[cfg(feature = "gcp-auth")]
mod service_account_key {
    use super::*;

    const SECRET: &str = "S3CR3TK3YMAT3R1AL";
    const TOKEN_URI: &str = "https://oauth2.googleapis.com/token";

    fn key(private_key: &str, token_uri: &str) -> String {
        json!({
            "type": "service_account",
            "private_key": private_key,
            "client_email": "someone@example.iam.gserviceaccount.com",
            "token_uri": token_uri
        })
        .to_string()
    }

    /// Everything the error for an unusable key says.
    fn refusal(key: &str) -> String {
        let error = Client::builder().service_account_json(key).unwrap_err();
        assert!(matches!(error, Error::Configuration(_)), "{error:?}");
        all_text(&error)
    }

    #[test]
    fn that_is_not_one_is_refused() {
        let text = refusal("{ \"type\": \"service_account\" }");

        assert!(text.contains("has no `private_key` member"), "{text}");
    }

    #[test]
    fn encoded_twice_is_refused_without_quoting_it() {
        let twice = serde_json::to_string(&key(SECRET, TOKEN_URI)).unwrap();

        let text = refusal(&twice);

        assert!(text.contains("encoded twice"), "{text}");
        assert!(!text.contains(SECRET), "{text}");
    }

    #[test]
    fn with_its_private_key_on_one_line_is_refused_without_quoting_it() {
        // The newlines of the PEM arrived as a backslash and an `n`, so the
        // PEM parser stops at a line that holds the whole key. Its error
        // prints that line as a list of bytes.
        let pem = format!("-----BEGIN PRIVATE KEY-----\\n{SECRET}\\n-----END PRIVATE KEY-----\\n");
        let as_bytes = format!("{:?}", SECRET.as_bytes());
        let as_bytes = as_bytes.trim_matches(['[', ']']);

        let text = refusal(&key(&pem, TOKEN_URI));

        assert!(!text.contains(SECRET), "{text}");
        assert!(!text.contains(as_bytes), "{text}");
    }

    #[test]
    fn with_a_member_of_the_wrong_type_is_refused_without_quoting_it() {
        let key = json!({
            "private_key": SECRET,
            "client_email": [SECRET],
            "token_uri": TOKEN_URI
        })
        .to_string();

        let text = refusal(&key);

        assert!(!text.contains(SECRET), "{text}");
    }

    #[test]
    fn with_a_token_uri_that_is_no_url_is_refused() {
        // `gcp_auth` accepts such a key and panics when it first asks for a
        // token.
        for token_uri in ["", "not a uri", "oauth2.googleapis.com/token"] {
            let text = refusal(&key(SECRET, token_uri));

            assert!(text.contains("token_uri"), "{token_uri}: {text}");
            assert!(!text.contains(SECRET), "{text}");
        }
    }

    #[test]
    fn file_that_is_missing_is_refused() {
        let error = Client::builder()
            .service_account_file("no/such/service-account.json")
            .unwrap_err();

        assert!(matches!(error, Error::Configuration(_)), "{error:?}");
        assert!(
            all_text(&error).contains("failed to read the service account key file"),
            "{error:?}"
        );
    }
}

#[tokio::test]
async fn refuses_what_google_play_documents_it_does_not_take() {
    let server = MockServer::start().await;
    let client = client_for(server.uri());
    let app = client.app(PACKAGE);

    let ids: Vec<String> = (0..1001).map(|n| format!("GPA.{n}")).collect();
    for (ids, complaint) in [
        (&ids[..], "more than 1000 order IDs were given"),
        (
            &["GPA.1".to_owned(), "GPA.1".to_owned()][..],
            "an order ID was given twice",
        ),
    ] {
        let error = app.orders().batch_get(ids).await.unwrap_err();
        assert!(
            matches!(error, Error::InvalidArgument(text) if text == complaint),
            "{error:?}"
        );
    }
    for error in [
        app.subscriptions()
            .activate_offer_targeting("PURCHASE_TOKEN", "")
            .await,
        app.subscriptions()
            .deactivate_offer_targeting("PURCHASE_TOKEN", "")
            .await,
    ] {
        let error = error.unwrap_err();
        assert!(
            matches!(error, Error::InvalidArgument("the offer ID is empty")),
            "{error:?}"
        );
    }
    let too_long = "x".repeat(65);
    let mut profile = ExternalAccountIds::new("user-1");
    profile.obfuscated_profile_id = Some(too_long.clone());
    for ids in [ExternalAccountIds::new(too_long), profile] {
        let request = SubscriptionPurchasesAcknowledgeRequest::new(ids);
        let error = app
            .subscriptions()
            .acknowledge_with("premium", "PURCHASE_TOKEN", &request)
            .await
            .unwrap_err();
        assert!(matches!(error, Error::InvalidArgument(_)), "{error:?}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn takes_as_much_as_google_play_documents() {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_body_string("{}"))
        .mount(&server)
        .await;
    let client = client_for(server.uri());
    let app = client.app(PACKAGE);
    let ids: Vec<String> = (0..1000).map(|n| format!("GPA.{n}")).collect();
    app.orders().batch_get(&ids).await.unwrap();
    let request =
        SubscriptionPurchasesAcknowledgeRequest::new(ExternalAccountIds::new("ü".repeat(64)));
    app.subscriptions()
        .acknowledge_with("premium", "PURCHASE_TOKEN", &request)
        .await
        .unwrap();
}

#[tokio::test]
async fn reads_every_reason_google_gives() {
    let info = json!({
        "@type": "type.googleapis.com/google.rpc.ErrorInfo",
        "reason": "SERVICE_DISABLED",
        "domain": "googleapis.com",
        "metadata": { "service": "androidpublisher.googleapis.com" },
    });
    let help = json!({ "@type": "type.googleapis.com/google.rpc.Help", "links": [] });
    let named = |reason: &str| json!({ "domain": "androidpublisher", "reason": reason });
    for (status, errors, details, first, reasons, concurrent, denied) in [
        (
            403,
            vec![],
            vec![info.clone()],
            "SERVICE_DISABLED",
            1,
            false,
            false,
        ),
        (
            403,
            vec![named("forbidden")],
            vec![help, info.clone()],
            "forbidden",
            2,
            false,
            false,
        ),
        (
            409,
            vec![named("conflict"), named("concurrentUpdate")],
            vec![],
            "conflict",
            2,
            true,
            false,
        ),
        (
            403,
            vec![named("forbidden"), named("userInsufficientPermission")],
            vec![],
            "forbidden",
            2,
            false,
            true,
        ),
    ] {
        let body = json!({ "error": { "code": status, "message": "Refused.", "errors": errors, "details": details } });
        let server = server_answering(status, &body.to_string()).await;
        let error = client_for(server.uri())
            .app(PACKAGE)
            .subscriptions()
            .get("PURCHASE_TOKEN")
            .await
            .unwrap_err();
        let api = error.as_api_error().expect("an API error");
        assert_eq!(api.reason(), Some(first));
        assert_eq!(api.reasons.len(), reasons, "{api:?}");
        assert_eq!(api.is_concurrent_update(), concurrent, "{api:?}");
        assert_eq!(api.is_retryable(), concurrent, "{api:?}");
        assert_eq!(api.is_permission_denied(), denied, "{api:?}");
    }
}
