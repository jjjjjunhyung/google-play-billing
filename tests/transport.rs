//! The client with a transport of the caller's own, which needs no network.

#![cfg(feature = "client")]

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::error::Error as _;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use google_play_billing::client::http::{self, Request, Response, StatusCode};
use google_play_billing::client::{
    App, Call, Client, Error, Operation, ResponseBody, StaticToken, TokenFuture, TokenSource,
    Transport, TransportError, TransportFuture, VoidedPurchasesQuery,
};
use google_play_billing::external_transactions::{
    ExternalSubscriptionType, ExternalTransaction, ExternalTransactionAddress,
    ExternalTransactionState, ExternalTransactionTestPurchase, Price, RecurringExternalTransaction,
    RefundExternalTransactionRequest,
};
use google_play_billing::orders::{OrdersReviewRefundRequest, RefundPreference};
use google_play_billing::purchases::{
    CancelPlanTransitionRequest, CancellationContext, CancellationType, DeferralContext,
    RevocationContext, SchedulePlanTransitionRequest, SubscriptionState,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const PACKAGE: &str = "com.some.thing";
const BASE_URL: &str = "https://play.test/";

/// What a [`Fake`] answers each request with.
type Answer = dyn Fn() -> Result<Response<ResponseBody<'static>>, TransportError> + Send + Sync;

/// Makes an answer that is a failure.
type Failure = fn() -> Result<Response<ResponseBody<'static>>, TransportError>;

/// A transport that keeps the requests it is given and answers each the same
/// way.
struct Fake {
    requests: Mutex<Vec<Request<Vec<u8>>>>,
    answer: Box<Answer>,
}

impl Fake {
    fn answering(
        answer: impl Fn() -> Result<Response<ResponseBody<'static>>, TransportError>
        + Send
        + Sync
        + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            answer: Box::new(answer),
        })
    }

    fn with_status(status: u16, body: &'static str) -> Arc<Self> {
        Self::answering(move || Ok(response(status, body)))
    }

    fn requests(&self) -> std::sync::MutexGuard<'_, Vec<Request<Vec<u8>>>> {
        self.requests.lock().unwrap()
    }
}

/// The client holds its transport, so the test shares the fake with it.
struct Shared(Arc<Fake>);

impl Transport for Shared {
    fn send(&self, request: Request<Vec<u8>>) -> TransportFuture<'_> {
        self.0.requests.lock().unwrap().push(request);
        Box::pin(std::future::ready((self.0.answer)()))
    }
}

/// A transport that never answers.
struct Silent;

impl Transport for Silent {
    fn send(&self, _: Request<Vec<u8>>) -> TransportFuture<'_> {
        Box::pin(std::future::pending())
    }
}

/// A token source that never answers.
struct Stuck;

impl TokenSource for Stuck {
    fn access_token(&self) -> TokenFuture<'_> {
        Box::pin(std::future::pending())
    }
}

fn response(status: u16, body: &str) -> Response<ResponseBody<'static>> {
    head(status, body.as_bytes().to_vec().into())
}

/// A response with `status` whose body is `body`, there or on its way.
fn head(status: u16, body: ResponseBody<'static>) -> Response<ResponseBody<'static>> {
    let mut response = Response::new(body);
    *response.status_mut() = StatusCode::from_u16(status).unwrap();
    response
}

/// A body that breaks off.
fn broken_off() -> ResponseBody<'static> {
    ResponseBody::reading(async { Err(TransportError::new("connection reset")) })
}

/// A body that never arrives.
fn never_arriving() -> ResponseBody<'static> {
    ResponseBody::reading(std::future::pending())
}

fn client_with(fake: &Arc<Fake>) -> Client {
    Client::with_transport(Shared(Arc::clone(fake)))
        .token_source(StaticToken::new("SECRET_ACCESS_TOKEN"))
        .base_url(BASE_URL)
        .build()
        .expect("the client should build")
}

const PURCHASE: &str = r#"{
  "kind": "androidpublisher#subscriptionPurchaseV2",
  "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
  "lineItems": [{ "productId": "monthly001", "expiryTime": "2026-07-01T00:00:00Z" }],
  "someMemberGoogleAddsLater": { "value": 7 }
}"#;

#[tokio::test]
async fn hands_the_transport_the_whole_request() {
    let fake = Fake::with_status(200, PURCHASE);
    let client = client_with(&fake);

    let purchase = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap();

    assert_eq!(purchase.subscription_state, SubscriptionState::Active);
    let requests = fake.requests();
    let [request] = requests.as_slice() else {
        panic!("one request was expected: {requests:?}");
    };
    assert_eq!(request.method(), http::Method::GET);
    assert_eq!(
        request.uri(),
        "https://play.test/androidpublisher/v3/applications/com.some.thing/purchases/subscriptionsv2/tokens/PURCHASE_TOKEN"
    );
    let headers = request.headers();
    assert_eq!(headers["authorization"], "Bearer SECRET_ACCESS_TOKEN");
    assert!(
        headers["user-agent"]
            .to_str()
            .unwrap()
            .starts_with("google-play-billing-rs/")
    );
    assert!(!headers.contains_key("content-type"));
    assert!(request.body().is_empty());
}

#[tokio::test]
async fn hands_the_transport_the_body_of_a_request_that_has_one() {
    let fake = Fake::with_status(204, "");
    let client = client_with(&fake);
    let subscriptions = client.app(PACKAGE).subscriptions();

    subscriptions
        .acknowledge("monthly001", "PURCHASE_TOKEN")
        .await
        .unwrap();
    client
        .app(PACKAGE)
        .products()
        .consume("sword_001", "PURCHASE_TOKEN")
        .await
        .unwrap();

    let requests = fake.requests();
    let [acknowledgement, consumption] = requests.as_slice() else {
        panic!("two requests were expected: {requests:?}");
    };
    assert_eq!(acknowledgement.method(), http::Method::POST);
    assert_eq!(
        acknowledgement.headers()["content-type"],
        "application/json"
    );
    assert_eq!(acknowledgement.body(), b"{}");
    // Over HTTP/1.1 Google answers 411 to a POST that states no length.
    assert_eq!(consumption.headers()["content-length"], "0");
    assert!(!consumption.headers().contains_key("content-type"));
    assert!(consumption.body().is_empty());
}

/// The purchase token [`call_each_method`] gives.
const TOKEN: &str = "SECRET_PURCHASE_TOKEN";

/// Calls each method of the API once, and collects the errors.
async fn call_each_method(client: &Client) -> Vec<Error> {
    let app = client.app(PACKAGE);
    let subscriptions = app.subscriptions();
    let mut errors = Vec::new();

    errors.extend(subscriptions.get(TOKEN).raw().await.err());
    errors.extend(subscriptions.acknowledge("monthly001", TOKEN).await.err());
    let cancellation = CancellationContext::new(CancellationType::UserRequestedStopRenewals);
    errors.extend(subscriptions.cancel(TOKEN, &cancellation).await.err());
    let revocation = RevocationContext::full_refund();
    errors.extend(subscriptions.revoke(TOKEN, &revocation).await.err());
    let deferral = DeferralContext::new(Duration::from_secs(86_400), "etag-1");
    errors.extend(subscriptions.defer(TOKEN, &deferral).raw().await.err());
    let scheduling = SchedulePlanTransitionRequest::tentative(
        "student_plan",
        "2027-03-01T00:00:00Z".parse().unwrap(),
    );
    let scheduled = subscriptions.schedule_plan_transition(TOKEN, &scheduling);
    errors.extend(scheduled.raw().await.err());
    let cancelling = CancelPlanTransitionRequest::new("student_plan");
    let cancelled = subscriptions.cancel_plan_transition(TOKEN, &cancelling);
    errors.extend(cancelled.await.err());
    let activated = subscriptions.activate_offer_targeting(TOKEN, "winback");
    errors.extend(activated.await.err());
    let deactivated = subscriptions.deactivate_offer_targeting(TOKEN, "winback");
    errors.extend(deactivated.await.err());

    errors.extend(app.products().get(TOKEN).raw().await.err());
    let acknowledged = app.products().acknowledge("sword_001", TOKEN);
    errors.extend(acknowledged.await.err());
    errors.extend(app.products().consume("sword_001", TOKEN).await.err());

    let query = VoidedPurchasesQuery::new();
    errors.extend(app.voided_purchases().list(&query).raw().await.err());

    errors.extend(app.orders().get("GPA.1111").raw().await.err());
    errors.extend(app.orders().batch_get(&["GPA.1111"]).raw().await.err());
    errors.extend(app.orders().refund("GPA.1111").await.err());
    let review = OrdersReviewRefundRequest::new("REFUND_TOKEN", RefundPreference::Neutral);
    errors.extend(app.orders().review_refund("GPA.1111", &review).await.err());

    let external = app.external_transactions();
    errors.extend(external.create("ext-1", &one_time_report()).await.err());
    errors.extend(external.get("ext-1").raw().await.err());
    let refund = RefundExternalTransactionRequest::full("2026-03-01T00:00:00Z".parse().unwrap());
    errors.extend(external.refund("ext-1", &refund).await.err());
    errors
}

#[tokio::test]
async fn tells_a_token_without_a_purchase_only_for_a_request_that_fetches_one() {
    for (status, body) in [
        (400, r#"{"error":{"errors":[{"reason":"invalid"}]}}"#),
        (404, r#"{"error":{"errors":[{"reason":"notFound"}]}}"#),
        (
            410,
            r#"{"error":{"errors":[{"reason":"purchaseTokenNoLongerValid"}]}}"#,
        ),
    ] {
        let fake = Fake::with_status(status, body);

        let errors = call_each_method(&client_with(&fake)).await;

        let told: Vec<&str> = errors
            .iter()
            .filter_map(Error::as_api_error)
            .filter(|error| error.is_invalid_purchase_token())
            .map(|error| error.operation().id())
            .collect();
        assert_eq!(
            told,
            [
                "androidpublisher.purchases.subscriptionsv2.get",
                "androidpublisher.purchases.productsv2.getproductpurchasev2",
            ],
            "{status}"
        );
    }
}

#[tokio::test]
async fn an_api_error_names_the_method_that_answered_with_it() {
    let fake = Fake::with_status(503, "");

    let errors = call_each_method(&client_with(&fake)).await;

    let named: Vec<Operation> = errors
        .iter()
        .filter_map(Error::as_api_error)
        .map(|error| error.operation())
        .collect();
    let called: Vec<Operation> = fake
        .requests()
        .iter()
        .filter_map(|request| request.extensions().get().copied())
        .collect();
    assert_eq!(named, called);
    assert_eq!(called.len(), 20);
    let printed = format!("{:?}", errors[0]);
    assert!(printed.contains(called[0].id()), "{printed}");
}

#[tokio::test]
async fn sends_the_query_of_a_fetch_in_the_body_when_the_url_would_be_too_long() {
    let fake = Fake::with_status(200, r#"{"orders":[{"orderId":"GPA.1"}]}"#);
    let client = client_with(&fake);
    let orders = client.app(PACKAGE).orders();
    let url = format!("{BASE_URL}androidpublisher/v3/applications/{PACKAGE}/orders:batchGet");
    // Each ID adds as much to the query as an order ID of Google's does. The
    // first pads the URL to 8000 bytes.
    let ids: Vec<String> = (0..1000)
        .map(|n| format!("GPA.3300-0000-0000-{n:05}"))
        .collect();
    let query = |ids: &[String]| {
        let pairs: Vec<String> = ids.iter().map(|id| format!("orderIds={id}")).collect();
        pairs.join("&")
    };
    let mut fitting = ids[..230].to_vec();
    let short_by = 8000 - (url.len() + 1 + query(&fitting).len());
    fitting[0].push_str(&"0".repeat(short_by));
    let mut too_long = fitting.clone();
    too_long[0].push('0');

    for ids in [&fitting, &too_long, &ids] {
        let fetched = orders.batch_get(ids).await.unwrap();
        assert_eq!(fetched.len(), 1);
    }

    let requests = fake.requests();
    assert_eq!(requests[0].method(), http::Method::GET);
    assert_eq!(requests[0].uri().to_string().len(), 8000);
    assert!(requests[0].body().is_empty());
    for (request, ids) in requests[1..].iter().zip([&too_long, &ids]) {
        assert_eq!(request.method(), http::Method::POST);
        assert_eq!(request.uri().to_string(), url);
        let headers = request.headers();
        assert_eq!(headers["x-http-method-override"], "GET");
        assert_eq!(headers["content-type"], "application/x-www-form-urlencoded");
        assert_eq!(request.body(), query(ids).as_bytes());
        // It is still a fetch, which a transport may send again.
        let operation = request.extensions().get::<Operation>().unwrap();
        assert_eq!(operation.id(), "androidpublisher.orders.batchget");
        assert!(!operation.changes_state());
    }
}

#[tokio::test]
async fn names_each_request_by_the_method_it_calls() {
    let fake = Fake::with_status(200, "{}");

    // What they answer does not matter here.
    call_each_method(&client_with(&fake)).await;

    let requests = fake.requests();
    let named: Vec<(&str, bool)> = requests
        .iter()
        .map(|request| {
            let operation = request
                .extensions()
                .get::<Operation>()
                .expect("every request names its operation");
            // The template holds no value of the request, and filling it in
            // gives the path the request went to.
            let template = operation.path_template();
            assert!(!template.contains(TOKEN), "{template}");
            let filled = template
                .replace("{packageName}", PACKAGE)
                .replace("{token}", TOKEN)
                .replace("{purchaseToken}", TOKEN)
                .replace("{subscriptionId}", "monthly001")
                .replace("{productId}", "sword_001")
                .replace("{orderId}", "GPA.1111")
                .replace("{externalTransactionId}", "ext-1");
            assert_eq!(request.uri().path(), format!("/{filled}"));
            assert_eq!(
                operation.changes_state(),
                request.method() == http::Method::POST,
                "{}",
                operation.id()
            );
            (operation.id(), operation.changes_state())
        })
        .collect();
    assert_eq!(
        named,
        [
            ("androidpublisher.purchases.subscriptionsv2.get", false),
            ("androidpublisher.purchases.subscriptions.acknowledge", true),
            ("androidpublisher.purchases.subscriptionsv2.cancel", true),
            ("androidpublisher.purchases.subscriptionsv2.revoke", true),
            ("androidpublisher.purchases.subscriptionsv2.defer", true),
            (
                "androidpublisher.purchases.subscriptionsv2.scheduleplantransition",
                true
            ),
            (
                "androidpublisher.purchases.subscriptionsv2.cancelplantransition",
                true
            ),
            (
                "androidpublisher.purchases.subscriptionsv2.activateoffertargeting",
                true
            ),
            (
                "androidpublisher.purchases.subscriptionsv2.deactivateoffertargeting",
                true
            ),
            (
                "androidpublisher.purchases.productsv2.getproductpurchasev2",
                false
            ),
            ("androidpublisher.purchases.products.acknowledge", true),
            ("androidpublisher.purchases.products.consume", true),
            ("androidpublisher.purchases.voidedpurchases.list", false),
            ("androidpublisher.orders.get", false),
            ("androidpublisher.orders.batchget", false),
            ("androidpublisher.orders.refund", true),
            ("androidpublisher.orders.reviewrefund", true),
            (
                "androidpublisher.externaltransactions.createexternaltransaction",
                true
            ),
            (
                "androidpublisher.externaltransactions.getexternaltransaction",
                false
            ),
            (
                "androidpublisher.externaltransactions.refundexternaltransaction",
                true
            ),
        ]
    );
}

/// A path without the names in its braces: Google's discovery document and
/// its reference give the same placeholder different ones.
fn without_names(path: &str) -> String {
    path.split('{')
        .map(|part| part.split_once('}').map_or(part, |(_, rest)| rest))
        .collect::<Vec<_>>()
        .join("{}")
}

/// The calls are held against the discovery document: the crate has every
/// method for purchases, orders and external transactions, sends it where the
/// document says, and knows its query parameters and the types it takes and
/// gives.
#[tokio::test]
async fn calls_the_methods_google_documents() {
    let mut documented: BTreeMap<String, Value> =
        serde_json::from_str(include_str!("fixtures/methods.json")).unwrap();
    // The crate has the version 2 of these.
    for id in [
        "androidpublisher.purchases.products.get",
        "androidpublisher.purchases.subscriptions.cancel",
        "androidpublisher.purchases.subscriptions.defer",
    ] {
        assert!(documented.remove(id).is_some(), "{id}");
    }

    let fake = Fake::with_status(200, "{}");
    let client = client_with(&fake);
    call_each_method(&client).await;
    // And with the query parameters those calls leave out.
    let app = client.app(PACKAGE);
    let query = VoidedPurchasesQuery::new()
        .start_time("2026-06-01T00:00:00Z".parse().unwrap())
        .end_time("2026-06-02T00:00:00Z".parse().unwrap())
        .max_results(50)
        .start_index(10)
        .page_token("page-2")
        .with_subscriptions()
        .with_quantity_based_partial_refunds();
    app.voided_purchases().list(&query).await.unwrap();
    app.orders().refund_and_revoke("GPA.1111").await.unwrap();

    let mut called: BTreeMap<String, (String, String, BTreeSet<String>)> = BTreeMap::new();
    for request in fake.requests().iter() {
        let operation = request.extensions().get::<Operation>().unwrap();
        let (_, _, parameters) = called.entry(operation.id().to_owned()).or_insert((
            request.method().to_string(),
            without_names(operation.path_template()),
            BTreeSet::new(),
        ));
        let query = request.uri().query().unwrap_or_default();
        let names = query.split('&').filter_map(|pair| pair.split_once('='));
        parameters.extend(names.map(|(name, _)| name.to_owned()));
    }
    let expected = documented.iter().map(|(id, method)| {
        let text = |member: &str| method[member].as_str().unwrap().to_owned();
        let query = method["query"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        let call = (text("httpMethod"), without_names(&text("path")), query);
        (id.clone(), call)
    });
    assert_eq!(called, expected.collect());

    // The request, the answer and the query parameters the crate has for each.
    let known = json!({
        "externaltransactions.createexternaltransaction":
            ["ExternalTransaction", "ExternalTransaction", {
                "externalTransactionId": {"type": "string"},
            }],
        "externaltransactions.getexternaltransaction": [null, "ExternalTransaction", {}],
        "externaltransactions.refundexternaltransaction":
            ["RefundExternalTransactionRequest", "ExternalTransaction", {}],
        "orders.batchget":
            [null, "BatchGetOrdersResponse", {"orderIds": {"type": "string", "repeated": true}}],
        "orders.get": [null, "Order", {}],
        "orders.refund": [null, null, {"revoke": {"type": "boolean"}}],
        "orders.reviewrefund": ["OrdersReviewRefundRequest", null, {}],
        "purchases.products.acknowledge": ["ProductPurchasesAcknowledgeRequest", null, {}],
        "purchases.products.consume": [null, null, {}],
        "purchases.productsv2.getproductpurchasev2": [null, "ProductPurchaseV2", {}],
        "purchases.subscriptions.acknowledge":
            ["SubscriptionPurchasesAcknowledgeRequest", null, {}],
        "purchases.subscriptionsv2.activateoffertargeting":
            ["ActivateOfferTargetingRequest", null, {}],
        "purchases.subscriptionsv2.cancel": ["CancelSubscriptionPurchaseRequest", null, {}],
        "purchases.subscriptionsv2.cancelplantransition": ["CancelPlanTransitionRequest", null, {}],
        "purchases.subscriptionsv2.deactivateoffertargeting":
            ["DeactivateOfferTargetingRequest", null, {}],
        "purchases.subscriptionsv2.defer":
            ["DeferSubscriptionPurchaseRequest", "DeferSubscriptionPurchaseResponse", {}],
        "purchases.subscriptionsv2.get": [null, "SubscriptionPurchaseV2", {}],
        "purchases.subscriptionsv2.revoke": ["RevokeSubscriptionPurchaseRequest", null, {}],
        "purchases.subscriptionsv2.scheduleplantransition":
            ["SchedulePlanTransitionRequest", "SchedulePlanTransitionResponse", {}],
        "purchases.voidedpurchases.list": [null, "VoidedPurchasesListResponse", {
            "endTime": {"type": "string", "format": "int64"},
            "includeQuantityBasedPartialRefund": {"type": "boolean"},
            "maxResults": {"type": "integer", "format": "uint32"},
            "startIndex": {"type": "integer", "format": "uint32"},
            "startTime": {"type": "string", "format": "int64"},
            "token": {"type": "string"},
            "type": {"type": "integer", "format": "int32"},
        }],
    });
    for (id, method) in &documented {
        let types = json!([method["request"], method["response"], method["query"]]);
        assert_eq!(types, known[&id["androidpublisher.".len()..]], "{id}");
    }
}

/// The report of a one-time transaction made with the token `EXT_TOKEN`.
fn one_time_report() -> ExternalTransaction {
    ExternalTransaction::one_time(
        "EXT_TOKEN",
        "2026-02-22T12:45:00Z".parse().unwrap(),
        Price::new(1_990_000, "USD"),
        Price::new(199_000, "USD"),
        ExternalTransactionAddress::new("US"),
    )
}

#[tokio::test]
async fn reports_an_external_transaction_under_the_id_given() {
    let fake = Fake::with_status(200, "{}");
    let client = client_with(&fake);
    // What Google Play sets, as on a transaction that was fetched, stays out
    // of the report.
    let mut report = one_time_report();
    report.package_name = Some(PACKAGE.to_owned());
    report.external_transaction_id = Some("ext-0".to_owned());
    report.create_time = Some("2026-02-22T13:00:00Z".parse().unwrap());
    report.current_pre_tax_amount = Some(Price::new(0, "USD"));
    report.current_tax_amount = Some(Price::new(0, "USD"));
    report.transaction_state = ExternalTransactionState::Reported;
    report.test_purchase = Some(ExternalTransactionTestPurchase::default());

    client
        .app(PACKAGE)
        .external_transactions()
        .create("ext-1", &report)
        .await
        .unwrap();

    let requests = fake.requests();
    let request = &requests[0];
    assert_eq!(request.method(), http::Method::POST);
    assert_eq!(
        request.uri().path(),
        format!("/androidpublisher/v3/applications/{PACKAGE}/externalTransactions")
    );
    assert_eq!(request.uri().query(), Some("externalTransactionId=ext-1"));
    assert_eq!(request.headers()["content-type"], "application/json");
    let body: serde_json::Value = serde_json::from_slice(request.body()).unwrap();
    assert_eq!(
        body,
        json!({
            "transactionTime": "2026-02-22T12:45:00Z",
            "originalPreTaxAmount": { "priceMicros": "1990000", "currency": "USD" },
            "originalTaxAmount": { "priceMicros": "199000", "currency": "USD" },
            "oneTimeTransaction": { "externalTransactionToken": "EXT_TOKEN" },
            "userTaxAddress": { "regionCode": "US" },
        })
    );
}

#[tokio::test]
async fn takes_a_report_or_a_refund_for_done_on_a_success_status_whose_body_broke_off() {
    let fake = Fake::answering(|| Ok(head(200, broken_off())));
    let client = client_with(&fake);
    let external = client.app(PACKAGE).external_transactions();
    let refund = RefundExternalTransactionRequest::full("2026-03-01T00:00:00Z".parse().unwrap());

    external.create("ext-1", &one_time_report()).await.unwrap();
    external.refund("ext-1", &refund).await.unwrap();
}

#[tokio::test]
async fn fetches_and_refunds_an_external_transaction_by_its_id() {
    let fake = Fake::with_status(200, "{}");
    let client = client_with(&fake);
    let external = client.app(PACKAGE).external_transactions();

    external.get("ABC.1234..0").await.unwrap();
    let refund = RefundExternalTransactionRequest::partial(
        "2026-03-01T00:00:00Z".parse().unwrap(),
        "refund-1",
        Price::new(500_000, "USD"),
    );
    external.refund("ABC.1234..0", &refund).await.unwrap();

    let requests = fake.requests();
    let prefix = format!("/androidpublisher/v3/applications/{PACKAGE}/externalTransactions");
    assert_eq!(requests[0].method(), http::Method::GET);
    assert_eq!(requests[0].uri().path(), format!("{prefix}/ABC.1234..0"));
    assert!(requests[0].body().is_empty());
    assert_eq!(requests[1].method(), http::Method::POST);
    assert_eq!(
        requests[1].uri().path(),
        format!("{prefix}/ABC.1234..0:refund")
    );
    let body: serde_json::Value = serde_json::from_slice(requests[1].body()).unwrap();
    assert_eq!(
        body,
        json!({
            "refundTime": "2026-03-01T00:00:00Z",
            "partialRefund": {
                "refundId": "refund-1",
                "refundPreTaxAmount": { "priceMicros": "500000", "currency": "USD" },
            },
        })
    );
}

#[tokio::test]
async fn refuses_an_external_transaction_it_cannot_send_without_sending_it() {
    let fake = Fake::with_status(200, "{}");
    let client = client_with(&fake);
    let external = client.app(PACKAGE).external_transactions();
    let mut both = one_time_report();
    both.recurring_transaction = Some(RecurringExternalTransaction::later(
        "ext-0",
        ExternalSubscriptionType::Recurring,
    ));
    let mut neither = one_time_report();
    neither.one_time_transaction = None;

    let refund = RefundExternalTransactionRequest::full("2026-03-01T00:00:00Z".parse().unwrap());

    let offered = one_time_report()
        .with_external_offer_details(Default::default())
        .with_transaction_program_code(7);

    let errors = [
        external.create("ext-1", &both).await.unwrap_err(),
        external.create("ext-1", &neither).await.unwrap_err(),
        external.create("ext-1", &offered).await.unwrap_err(),
        // IDs Google Play does not take for a new transaction.
        external.create("", &one_time_report()).await.unwrap_err(),
        external
            .create("ext/1", &one_time_report())
            .await
            .unwrap_err(),
        external
            .create("ext.1", &one_time_report())
            .await
            .unwrap_err(),
        external
            .create("someone@example.com", &one_time_report())
            .await
            .unwrap_err(),
        external
            .create(&"a".repeat(64), &one_time_report())
            .await
            .unwrap_err(),
        external.get("ext\n1").await.unwrap_err(),
        external.refund("", &refund).await.unwrap_err(),
    ];

    for error in errors {
        assert!(matches!(error, Error::InvalidArgument(_)), "{error:?}");
    }
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn marks_the_access_token_as_sensitive() {
    let fake = Fake::with_status(200, PURCHASE);
    let client = client_with(&fake);

    client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap();

    let requests = fake.requests();
    let authorization = &requests[0].headers()["authorization"];
    assert!(authorization.is_sensitive());
    let shown = format!("{:?}", requests[0].headers());
    assert!(!shown.contains("SECRET_ACCESS_TOKEN"), "{shown}");
}

#[tokio::test]
async fn hands_back_the_body_as_google_sent_it() {
    let fake = Fake::with_status(200, PURCHASE);
    let client = client_with(&fake);

    let answer = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .raw()
        .await
        .unwrap();

    assert_eq!(answer.body(), PURCHASE.as_bytes());
    let purchase = answer.decoded().unwrap();
    assert_eq!(purchase.subscription_state, SubscriptionState::Active);
    // A member this crate does not know is there to read.
    let body: serde_json::Value = serde_json::from_slice(answer.body()).unwrap();
    assert_eq!(body["someMemberGoogleAddsLater"], json!({ "value": 7 }));
}

#[tokio::test]
async fn hands_back_a_body_it_cannot_decode_with_the_error() {
    const CHANGED: &str = r#"{ "regionCode": { "country": "KR" } }"#;
    let fake = Fake::with_status(200, CHANGED);
    let client = client_with(&fake);
    let subscriptions = client.app(PACKAGE).subscriptions();

    let error = subscriptions.get("PURCHASE_TOKEN").await.unwrap_err();
    let answer = subscriptions.get("PURCHASE_TOKEN").raw().await.unwrap();

    assert!(matches!(error, Error::Decode(_)), "{error:?}");
    let (body, decoded) = answer.into_parts();
    assert_eq!(body, CHANGED.as_bytes());
    let error = decoded.unwrap_err();
    assert!(matches!(error, Error::Decode(_)), "{error:?}");
    assert!(
        error.source().unwrap().to_string().contains("regionCode"),
        "{error:?}"
    );
}

#[tokio::test]
async fn reports_an_error_status_also_when_asked_for_the_body() {
    let fake = Fake::with_status(404, r#"{"error":{"code":404,"message":"gone"}}"#);
    let client = client_with(&fake);

    let error = client
        .app(PACKAGE)
        .orders()
        .get("GPA.1111")
        .raw()
        .await
        .unwrap_err();

    assert!(error.as_api_error().is_some_and(|api| api.is_not_found()));
}

#[tokio::test]
async fn debug_output_of_a_call_and_its_answer_leaves_out_the_purchase() {
    let fake = Fake::with_status(200, PURCHASE);
    let client = client_with(&fake);

    let call = client
        .app(PACKAGE)
        .subscriptions()
        .get("SECRET_PURCHASE_TOKEN");
    let shown_call = format!("{call:?}");
    let answer = call.raw().await.unwrap();
    let shown_answer = format!("{answer:?}");

    assert!(
        !shown_call.contains("SECRET_PURCHASE_TOKEN"),
        "{shown_call}"
    );
    assert!(!shown_answer.contains("monthly001"), "{shown_answer}");
    assert!(shown_answer.contains("bytes"), "{shown_answer}");
}

#[tokio::test]
async fn sends_nothing_for_a_call_it_refuses() {
    let fake = Fake::with_status(200, PURCHASE);
    let client = client_with(&fake);
    let app = client.app(PACKAGE);

    let fetch = app.subscriptions().get("").await.unwrap_err();
    let raw = app.products().get("..").raw().await.unwrap_err();
    let batch = app.orders().batch_get(&[] as &[&str]).await.unwrap_err();

    for error in [fetch, raw, batch] {
        assert!(matches!(error, Error::InvalidArgument(_)), "{error:?}");
    }
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn reads_how_long_to_wait_from_the_retry_after_header() {
    let fake = Fake::answering(|| {
        let mut answer = response(429, r#"{"error":{"code":429,"message":"slow down"}}"#);
        answer
            .headers_mut()
            .insert("retry-after", http::HeaderValue::from_static("7"));
        Ok(answer)
    });
    let client = client_with(&fake);

    let error = client
        .app(PACKAGE)
        .products()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    let api = error.as_api_error().expect("an API error");
    assert_eq!(api.retry_after, Some(Duration::from_secs(7)));
    assert!(api.is_retryable());
}

#[tokio::test]
async fn reads_a_retry_after_header_that_names_a_time() {
    for (header, expected) in [
        // In the past: no need to wait.
        ("Wed, 21 Oct 2015 07:28:00 GMT", Some(Duration::ZERO)),
        ("in a while", None),
        ("", None),
    ] {
        let fake = Fake::answering(move || {
            let mut answer = response(503, "{}");
            answer
                .headers_mut()
                .insert("retry-after", http::HeaderValue::from_static(header));
            Ok(answer)
        });
        let client = client_with(&fake);

        let error = client
            .app(PACKAGE)
            .products()
            .get("PURCHASE_TOKEN")
            .await
            .unwrap_err();

        assert_eq!(
            error.as_api_error().unwrap().retry_after,
            expected,
            "{header}"
        );
    }
}

#[tokio::test]
async fn reads_how_long_to_wait_from_the_details_of_an_error() {
    let body = json!({
        "error": {
            "code": 429,
            "message": "Quota exceeded",
            "status": "RESOURCE_EXHAUSTED",
            "details": [
                { "@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "RATE_LIMIT_EXCEEDED" },
                { "@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "1.5s" }
            ]
        }
    })
    .to_string();
    let fake = Fake::answering(move || Ok(response(429, &body)));
    let client = client_with(&fake);

    let error = client
        .app(PACKAGE)
        .products()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    let api = error.as_api_error().expect("an API error");
    assert_eq!(api.retry_after, Some(Duration::from_millis(1500)));
    assert_eq!(api.status_name.as_deref(), Some("RESOURCE_EXHAUSTED"));
}

#[tokio::test]
async fn takes_the_retry_after_header_over_the_details_and_ignores_a_bad_delay() {
    let details = |delay: &str| {
        json!({ "error": { "code": 503, "details": [
            { "@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": delay }
        ] } })
        .to_string()
    };
    let both = details("30s");
    let with_header = Fake::answering(move || {
        let mut answer = response(503, &both);
        answer
            .headers_mut()
            .insert("retry-after", http::HeaderValue::from_static("2"));
        Ok(answer)
    });
    let client = client_with(&with_header);
    let error = client
        .app(PACKAGE)
        .products()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();
    assert_eq!(
        error.as_api_error().unwrap().retry_after,
        Some(Duration::from_secs(2))
    );

    for delay in ["soon", "1.5", "-1s", "1.0000000001s", "s"] {
        let body = details(delay);
        let fake = Fake::answering(move || Ok(response(503, &body)));
        let client = client_with(&fake);
        let error = client
            .app(PACKAGE)
            .products()
            .get("PURCHASE_TOKEN")
            .await
            .unwrap_err();
        let api = error.as_api_error().unwrap();
        assert_eq!(api.retry_after, None, "{delay}");
        assert_eq!(api.status, 503, "{delay}");
    }
}

#[tokio::test]
async fn tells_a_request_that_was_not_sent_from_one_that_timed_out() {
    let refused = Fake::answering(|| Err(TransportError::connect("connection refused")));
    let unanswered = Fake::answering(|| Err(TransportError::connect_timeout("no SYN-ACK")));
    let slow = Fake::answering(|| Err(TransportError::timeout("too slow")));
    let other = Fake::answering(|| Err(TransportError::new("reset")));

    let mut errors = Vec::new();
    for fake in [&refused, &unanswered, &slow, &other] {
        let client = client_with(fake);
        errors.push(
            client
                .app(PACKAGE)
                .orders()
                .refund("GPA.1111")
                .await
                .unwrap_err(),
        );
    }

    let kinds: Vec<_> = errors
        .iter()
        .map(|error| {
            assert!(matches!(error, Error::Transport(_)), "{error:?}");
            (error.is_connect(), error.is_timeout())
        })
        .collect();
    assert_eq!(
        kinds,
        [(true, false), (true, true), (false, true), (false, false)]
    );
    assert_eq!(
        errors[0].source().unwrap().to_string(),
        "no connection to the server could be made"
    );
    assert_eq!(
        errors[1].source().unwrap().to_string(),
        "no connection to the server could be made in time"
    );
}

/// A transport whose head and body each take a while.
struct Slow {
    head: Duration,
    body: Duration,
}

impl Transport for Slow {
    fn send(&self, _: Request<Vec<u8>>) -> TransportFuture<'_> {
        let (head, body) = (self.head, self.body);
        Box::pin(async move {
            tokio::time::sleep(head).await;
            Ok(Response::new(ResponseBody::reading(async move {
                tokio::time::sleep(body).await;
                Ok(PURCHASE.as_bytes().to_vec())
            })))
        })
    }
}

#[tokio::test]
async fn gives_the_head_and_the_body_of_a_response_one_time_limit() {
    let client_with_slow = |head, body| {
        Client::with_transport(Slow {
            head: Duration::from_millis(head),
            body: Duration::from_millis(body),
        })
        .token_source(StaticToken::new("test-token"))
        .timeout(Duration::from_millis(300))
        .build()
        .unwrap()
    };

    // Each part is within the limit, and the two together are not.
    let error = client_with_slow(200, 200)
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();
    let purchase = client_with_slow(20, 20)
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap();

    assert!(error.is_timeout(), "{error:?}");
    assert_eq!(purchase.subscription_state, SubscriptionState::Active);
}

#[tokio::test]
async fn takes_a_time_limit_of_more_than_thirty_years_for_none() {
    // The answer takes a moment, so the timer would be set.
    let a_thousand_years = Duration::from_secs(1000 * 365 * 24 * 60 * 60);
    let client = Client::with_transport(Slow {
        head: Duration::from_millis(10),
        body: Duration::from_millis(10),
    })
    .token_source(StaticToken::new("test-token"))
    .timeout(a_thousand_years)
    .token_timeout(a_thousand_years)
    .build()
    .unwrap();

    let purchase = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap();

    assert_eq!(purchase.subscription_state, SubscriptionState::Active);
}

#[tokio::test]
async fn takes_a_time_limit_too_long_to_add_to_the_time_now_for_none() {
    let fake = Fake::with_status(200, PURCHASE);
    let client = Client::with_transport(Shared(Arc::clone(&fake)))
        .token_source(StaticToken::new("test-token"))
        .timeout(Duration::MAX)
        .token_timeout(Duration::MAX)
        .build()
        .unwrap();

    let purchase = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap();

    assert_eq!(purchase.subscription_state, SubscriptionState::Active);
}

#[tokio::test]
async fn takes_a_success_status_whose_body_broke_off_for_done_only_where_the_body_is_not_needed() {
    let fake = Fake::answering(|| Ok(head(200, broken_off())));
    let client = client_with(&fake);

    client
        .app(PACKAGE)
        .orders()
        .refund("GPA.1111")
        .await
        .unwrap();
    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Transport(_)), "{error:?}");
    assert!(!error.is_timeout() && !error.is_connect(), "{error:?}");
}

#[tokio::test]
async fn takes_a_success_status_for_done_also_when_the_time_runs_out_on_the_body() {
    // Google Play refunded the order and said so. The rest of the answer is
    // still on its way when the time limit runs out.
    let fake = Fake::answering(|| Ok(head(200, never_arriving())));
    let client = Client::with_transport(Shared(Arc::clone(&fake)))
        .token_source(StaticToken::new("test-token"))
        .timeout(Duration::from_millis(50))
        .build()
        .unwrap();

    client
        .app(PACKAGE)
        .orders()
        .refund("GPA.1111")
        .await
        .unwrap();
    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Transport(_)), "{error:?}");
    assert!(error.is_timeout(), "{error:?}");
}

#[tokio::test]
async fn keeps_the_status_and_the_wait_of_an_error_whose_body_broke_off() {
    let fake = Fake::answering(|| {
        let mut answer = head(503, broken_off());
        answer
            .headers_mut()
            .insert("retry-after", http::HeaderValue::from_static("7"));
        Ok(answer)
    });
    let client = client_with(&fake);

    let error = client
        .app(PACKAGE)
        .orders()
        .refund("GPA.1111")
        .await
        .unwrap_err();

    let api = error.as_api_error().expect("an API error");
    assert_eq!(api.status, 503);
    assert_eq!(api.retry_after, Some(Duration::from_secs(7)));
}

#[tokio::test]
async fn gives_up_on_a_transport_that_takes_too_long() {
    let client = Client::with_transport(Silent)
        .token_source(StaticToken::new("test-token"))
        .timeout(Duration::from_millis(50))
        .build()
        .unwrap();

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Transport(_)), "{error:?}");
    assert!(error.is_timeout());
    assert!(!error.is_connect());
}

#[tokio::test]
async fn gives_up_on_an_access_token_that_takes_too_long() {
    let fake = Fake::with_status(200, PURCHASE);
    let client = Client::with_transport(Shared(Arc::clone(&fake)))
        .token_source(Stuck)
        .token_timeout(Duration::from_millis(50))
        .build()
        .unwrap();

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Auth(_)), "{error:?}");
    assert!(error.is_timeout());
    assert_eq!(
        error.source().unwrap().to_string(),
        "getting the access token took longer than 50ms"
    );
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn refuses_an_access_token_a_header_cannot_hold() {
    let fake = Fake::with_status(200, PURCHASE);
    let client = Client::with_transport(Shared(Arc::clone(&fake)))
        .token_source(StaticToken::new("SECRET\nTOKEN"))
        .build()
        .unwrap();

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("PURCHASE_TOKEN")
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Auth(_)), "{error:?}");
    assert!(!format!("{error:?}").contains("SECRET"), "{error:?}");
    assert!(fake.requests().is_empty());
}

/// The members a client that skips unreadable details can read a purchase
/// without.
const DETAILS: [&str; 26] = [
    "allowExtendAfterTime",
    "autoResumeTime",
    "cancelSurveyResult",
    "cancelTime",
    "canceledStateContext",
    "deferredItemRemoval",
    "deferredItemReplacement",
    "developerTargetedOffers",
    "inGracePeriodStateContext",
    "installmentDetails",
    "itemReplacement",
    "kind",
    "offerPhase",
    "offerToken",
    "onHoldStateContext",
    "pausedStateContext",
    "planTransitionDetails",
    "preorderReleaseTime",
    "priceChangeDetails",
    "priceStepUpConsentDetails",
    "purchaseCompletionTime",
    "recurringPrice",
    "regionCode",
    "signupPromotion",
    "startTime",
    "subscribeWithGoogleInfo",
];

fn client_skipping_details(body: &str) -> Client {
    client_with_token_skipping_details("test-token", body)
}

fn client_with_token_skipping_details(access_token: &str, body: &str) -> Client {
    let body = body.to_owned();
    let fake = Fake::answering(move || Ok(response(200, &body)));
    Client::with_transport(Shared(fake))
        .token_source(StaticToken::new(access_token))
        .skip_unreadable_details()
        .build()
        .unwrap()
}

/// The JSON pointers to everything inside `value`.
fn pointers(value: &Value) -> Vec<String> {
    let inside: Vec<(String, &Value)> = match value {
        Value::Object(members) => members
            .iter()
            .map(|(name, value)| (name.clone(), value))
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(index, value)| (index.to_string(), value))
            .collect(),
        _ => Vec::new(),
    };
    let mut all = Vec::new();
    for (name, value) in inside {
        all.push(format!("/{name}"));
        all.extend(pointers(value).iter().map(|rest| format!("/{name}{rest}")));
    }
    all
}

/// `/lineItems/0/offerPhase` the way the crate writes it.
fn way(pointer: &str) -> String {
    let mut way = String::new();
    for name in pointer.split('/').skip(1) {
        if name.parse::<usize>().is_ok() {
            way.push_str(&format!("[{name}]"));
        } else if way.is_empty() {
            way.push_str(name);
        } else {
            way.push_str(&format!(".{name}"));
        }
    }
    way
}

/// Makes each part of `fixture` unreadable in turn, and checks what a client
/// that skips unreadable details makes of it.
async fn check_each_part<T>(fixture: &str, fetch: fn(App<'_>) -> Call<'_, T>)
where
    T: DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let whole: Value = serde_json::from_str(fixture).unwrap();
    for part in pointers(&whole) {
        let mut broken = whole.clone();
        let value = broken.pointer_mut(&part).unwrap();
        // Nothing but a boolean can be read from one.
        *value = if value.is_boolean() {
            json!("no boolean")
        } else {
            json!(true)
        };

        let body = serde_json::to_string_pretty(&broken).unwrap();
        let client = client_skipping_details(&body);
        let answer = fetch(client.app(PACKAGE)).raw().await.unwrap();

        assert_eq!(answer.body(), body.as_bytes());
        let detail =
            std::iter::successors(Some(part.as_str()), |inner| Some(inner.rsplit_once('/')?.0))
                .find(|outer| DETAILS.contains(&outer.rsplit('/').next().unwrap()));
        let Some(detail) = detail else {
            let error = answer.decoded().unwrap_err();
            let reason = error.source().unwrap().to_string();
            assert!(reason.contains(&format!("`{}`", way(&part))), "{reason}");
            assert!(answer.skipped_details().is_empty(), "{part}");
            continue;
        };
        assert_eq!(answer.skipped_details(), [way(detail)], "{part}");
        let (holder, name) = detail.rsplit_once('/').unwrap();
        let mut rest = whole.clone();
        let holder = rest.pointer_mut(holder).unwrap();
        holder.as_object_mut().unwrap().remove(name);
        let expected: T = serde_json::from_value(rest).unwrap();
        assert_eq!(answer.decoded().unwrap(), &expected, "{part}");
    }
}

#[tokio::test]
async fn skips_a_detail_it_cannot_read_and_nothing_else() {
    // The fixtures hold every member of the two answers.
    check_each_part(
        include_str!("fixtures/subscription_purchase_v2.full.json"),
        |app| app.subscriptions().get("TOKEN"),
    )
    .await;
    check_each_part(
        include_str!("fixtures/product_purchase_v2.full.json"),
        |app| app.products().get("TOKEN"),
    )
    .await;
}

#[tokio::test]
async fn skips_every_detail_it_cannot_read() {
    let body = json!({
        "startTime": "yesterday",
        "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
        "lineItems": [
            { "productId": "basic", "expiryTime": "2027-03-01T00:00:00Z" },
            {
                "productId": "extra",
                "offerPhase": 7,
                "autoRenewingPlan": {
                    "autoRenewEnabled": true,
                    "recurringPrice": { "units": "a lot" },
                },
            },
        ],
    })
    .to_string();
    let client = client_skipping_details(&body);
    let subscriptions = client.app(PACKAGE).subscriptions();

    let purchase = subscriptions.get("TOKEN").await.unwrap();
    let answer = subscriptions.get("TOKEN").raw().await.unwrap();

    assert_eq!(answer.decoded().unwrap(), &purchase);
    assert_eq!(purchase.start_time, None);
    let [_, extra] = purchase.line_items.as_slice() else {
        panic!("two items were expected: {purchase:?}");
    };
    assert_eq!(extra.product_id.as_deref(), Some("extra"));
    assert!(
        extra
            .auto_renewing_plan
            .as_ref()
            .unwrap()
            .auto_renew_enabled
    );
    let mut skipped = answer.skipped_details().to_vec();
    skipped.sort();
    assert_eq!(
        skipped,
        [
            "lineItems[1].autoRenewingPlan.recurringPrice",
            "lineItems[1].offerPhase",
            "startTime",
        ]
    );
}

#[tokio::test]
async fn an_unreadable_detail_does_not_hide_what_has_to_be_readable() {
    for (body, expected) in [
        (
            r#"{ "startTime": 7, "lineItems": [{ "expiryTime": "soon" }] }"#,
            "the response is not what this crate expects at `lineItems[0].expiryTime` \
             (line 1, column 54)",
        ),
        (
            r#"{ "startTime": 7, "lineItems": [{ "expir"#,
            "the response is cut short at `lineItems[0].?` (line 1, column 40)",
        ),
        // One of the two says something else than the other.
        (
            r#"{ "startTime": 7, "acknowledgementState": "A", "acknowledgementState": "B" }"#,
            "the response is not what this crate expects (line 1, column 69)",
        ),
        (
            r#"{ "pausedStateContext": { "autoResumeTime": "2027-"#,
            "the response is cut short at `pausedStateContext.autoResumeTime` (line 1, column 50)",
        ),
    ] {
        let client = client_skipping_details(body);

        let answer = client.app(PACKAGE).subscriptions().get("TOKEN").raw();
        let answer = answer.await.unwrap();

        let error = answer.decoded().unwrap_err();
        assert_eq!(error.source().unwrap().to_string(), expected);
        assert!(answer.skipped_details().is_empty(), "{answer:?}");
    }
}

#[tokio::test]
async fn does_not_take_a_paid_change_for_an_unpaid_one() {
    for (body, expected) in [
        (
            r#"{ "linkedPurchaseToken": "OLD", "regionCode": 7, "startTime": 7 }"#,
            Err("`startTime`"),
        ),
        (
            r#"{ "linkedPurchaseToken": "OLD", "lineItems": [{ "deferredItemReplacement": 7 }] }"#,
            Err("`lineItems[0].deferredItemReplacement`"),
        ),
        // Neither of them is there, so it was not paid for.
        (
            r#"{ "linkedPurchaseToken": "OLD", "regionCode": 7 }"#,
            Ok("regionCode"),
        ),
    ] {
        let client = client_skipping_details(body);

        let answer = client.app(PACKAGE).subscriptions().get("TOKEN").raw();
        let answer = answer.await.unwrap();

        match (answer.decoded(), expected) {
            (Ok(_), Ok(detail)) => assert_eq!(answer.skipped_details(), [detail]),
            (Err(error), Err(member)) => {
                let reason = error.source().unwrap().to_string();
                assert!(reason.contains(member), "{reason}");
                assert!(answer.skipped_details().is_empty(), "{answer:?}");
            }
            (decoded, _) => panic!("{body}: {decoded:?}"),
        }
    }
}

#[tokio::test]
async fn finds_a_detail_however_the_answer_is_written() {
    for body in [
        // An escape in its name.
        r#"{ "start\u0054ime": 7, "regionCode": "KR" }"#,
        // Its name in a member this crate does not know, and brackets and a
        // quote in a text.
        r#"{"new":{"startTime":[1,{"a":"]}\""}]},"startTime":7,"regionCode":"KR"}"#,
        "\n{\n\t\"startTime\"\r\n:\t7\n,\n\"regionCode\" : \"KR\"\n}\n",
        // A number no type can hold.
        r#"{ "startTime": 1e400, "regionCode": "KR" }"#,
    ] {
        let client = client_skipping_details(body);

        let answer = client.app(PACKAGE).subscriptions().get("TOKEN").raw();
        let answer = answer.await.unwrap();

        assert_eq!(answer.skipped_details(), ["startTime"], "{body}");
        let purchase = answer.decoded().unwrap();
        assert_eq!(purchase.region_code.as_deref(), Some("KR"), "{body}");
    }
}

#[tokio::test]
async fn skips_a_hundred_details_and_no_more() {
    for (items, expected) in [(100, Ok(100)), (101, Err("`lineItems[100].offerPhase`"))] {
        let body = json!({ "lineItems": vec![json!({ "offerPhase": 7 }); items] });
        let client = client_skipping_details(&body.to_string());

        let answer = client.app(PACKAGE).subscriptions().get("TOKEN").raw();
        let answer = answer.await.unwrap();

        match (answer.decoded(), expected) {
            (Ok(purchase), Ok(skipped)) => {
                assert_eq!(purchase.line_items.len(), items);
                assert_eq!(answer.skipped_details().len(), skipped);
            }
            (Err(error), Err(member)) => {
                let reason = error.source().unwrap().to_string();
                assert!(reason.contains(member), "{reason}");
            }
            (decoded, _) => panic!("{items}: {decoded:?}"),
        }
    }
}

#[tokio::test]
async fn does_not_name_a_skipped_detail_that_reads_like_a_token() {
    for (purchase_token, access_token, stand_in) in [
        ("startTime", "test-token", "[purchase token]"),
        ("TOKEN", "startTime", "[access token]"),
    ] {
        let client = client_with_token_skipping_details(access_token, r#"{ "startTime": 7 }"#);
        let subscriptions = client.app(PACKAGE).subscriptions();

        let answer = subscriptions.get(purchase_token).raw().await.unwrap();

        assert_eq!(answer.skipped_details(), [stand_in]);
        assert!(!format!("{answer:?}").contains("startTime"), "{answer:?}");
    }
}

#[tokio::test]
async fn skips_details_only_of_a_purchase_and_only_if_told_to() {
    let fake = Fake::with_status(200, r#"{ "startTime": "yesterday" }"#);
    let error = client_with(&fake)
        .app(PACKAGE)
        .subscriptions()
        .get("TOKEN")
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Decode(_)), "{error:?}");

    // A voided purchase has a `kind` too.
    let error = client_skipping_details(r#"{ "voidedPurchases": [{ "kind": 7 }] }"#)
        .app(PACKAGE)
        .voided_purchases()
        .list(&VoidedPurchasesQuery::new())
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Decode(_)), "{error:?}");
}

#[tokio::test]
async fn goes_through_the_pages_of_the_voided_purchases() {
    /// What each request is answered with: the second fails at first.
    const ANSWERS: [(u16, &str); 4] = [
        (
            200,
            r#"{ "voidedPurchases": [{ "orderId": "GPA.1" }, { "orderId": "GPA.2" }],
                 "tokenPagination": { "nextPageToken": "page/2" } }"#,
        ),
        (503, ""),
        (
            200,
            r#"{ "tokenPagination": { "nextPageToken": "page/3" } }"#,
        ),
        (200, r#"{ "voidedPurchases": [{ "orderId": "GPA.3" }] }"#),
    ];
    let answered = AtomicUsize::new(0);
    let fake = Fake::answering(move || {
        let (status, body) = ANSWERS[answered.fetch_add(1, Ordering::SeqCst)];
        Ok(response(status, body))
    });
    let client = client_with(&fake);
    let query = VoidedPurchasesQuery::new().with_subscriptions();
    let mut pages = client.app(PACKAGE).voided_purchases().pages(&query);

    let mut orders = Vec::new();
    let mut failures = 0;
    loop {
        match pages.next_page().await {
            Ok(Some(page)) => orders.extend(
                page.voided_purchases
                    .into_iter()
                    .filter_map(|voided| voided.order_id),
            ),
            Ok(None) => break,
            Err(_) => failures += 1,
        }
    }

    assert!(pages.next_page().await.unwrap().is_none());
    assert_eq!(orders, ["GPA.1", "GPA.2", "GPA.3"]);
    assert_eq!(failures, 1);
    let requests = fake.requests();
    let queries: Vec<_> = requests
        .iter()
        .map(|request| request.uri().query().unwrap())
        .collect();
    assert_eq!(
        queries,
        [
            "type=1",
            "token=page%2F2&type=1",
            "token=page%2F2&type=1",
            "token=page%2F3&type=1",
        ]
    );
}

/// A client that may send a fetch again up to `times` times.
fn client_retrying(fake: &Arc<Fake>, times: u32) -> Client {
    Client::with_transport(Shared(Arc::clone(fake)))
        .token_source(StaticToken::new("test-token"))
        .fetch_retries(times)
        .build()
        .unwrap()
}

#[tokio::test(start_paused = true)]
async fn sends_a_fetch_again_as_often_as_it_was_told() {
    for (times, expected) in [(0, 1), (1, 2), (3, 4)] {
        let fake = Fake::with_status(503, "");

        let error = client_retrying(&fake, times)
            .app(PACKAGE)
            .subscriptions()
            .get("TOKEN")
            .await
            .unwrap_err();

        assert_eq!(error.as_api_error().unwrap().status, 503);
        assert_eq!(fake.requests().len(), expected);
    }

    // Without being told.
    let fake = Fake::with_status(503, "");
    let _ = client_with(&fake).app(PACKAGE).orders().get("GPA.1").await;
    assert_eq!(fake.requests().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn sends_a_fetch_again_after_a_failure_that_may_pass() {
    let failures: [Failure; 11] = [
        || Err(TransportError::new("connection reset")),
        || Err(TransportError::connect("connection refused")),
        || Err(TransportError::timeout("too slow")),
        || Ok(head(200, broken_off())),
        || Ok(response(429, "")),
        || {
            let error = r#"{ "error": { "errors": [{ "reason": "rateLimitExceeded" }] } }"#;
            Ok(response(403, error))
        },
        || Ok(response(500, "")),
        || Ok(response(502, "")),
        || Ok(response(503, "")),
        || Ok(response(504, "")),
        || {
            let error = r#"{ "error": { "errors": [{ "reason": "concurrentUpdate" }] } }"#;
            Ok(response(409, error))
        },
    ];
    for (index, failure) in failures.into_iter().enumerate() {
        let has_failed = AtomicBool::new(false);
        let fake = Fake::answering(move || {
            if has_failed.swap(true, Ordering::SeqCst) {
                Ok(response(200, "{}"))
            } else {
                failure()
            }
        });

        // The IDs make the query too long for the URL, so the fetch is a POST.
        let ids: Vec<String> = (0..500).map(|number| format!("GPA.{number:020}")).collect();
        let client = client_retrying(&fake, 1);
        let answer = client.app(PACKAGE).orders().batch_get(&ids).raw().await;

        assert!(answer.is_ok(), "{index}: {answer:?}");
        let requests = fake.requests();
        let [first, second] = requests.as_slice() else {
            panic!("{index}: two requests were expected: {requests:?}");
        };
        assert_eq!(first.method(), http::Method::POST);
        assert_eq!(first.method(), second.method());
        assert_eq!(first.uri(), second.uri());
        assert_eq!(first.headers(), second.headers());
        assert_eq!(first.body(), second.body());
    }
}

#[tokio::test(start_paused = true)]
async fn sends_a_fetch_once_that_would_fail_again() {
    for (status, body) in [
        (302, ""),
        (400, ""),
        (401, ""),
        (403, ""),
        (404, ""),
        (200, r#"{ "lineItems": 7 }"#),
    ] {
        let fake = Fake::with_status(status, body);

        let fetched = client_retrying(&fake, 3)
            .app(PACKAGE)
            .subscriptions()
            .get("TOKEN")
            .await;

        assert!(fetched.is_err(), "{status}");
        assert_eq!(fake.requests().len(), 1, "{status}");
    }
}

#[tokio::test(start_paused = true)]
async fn never_sends_a_change_again() {
    let failures: [Failure; 3] = [
        || Ok(response(503, "")),
        || Err(TransportError::connect("connection refused")),
        || Err(TransportError::timeout("too slow")),
    ];
    for failure in failures {
        let fake = Fake::answering(failure);

        call_each_method(&client_retrying(&fake, 2)).await;

        let mut sent = HashMap::new();
        for request in fake.requests().iter() {
            let operation = *request.extensions().get::<Operation>().unwrap();
            *sent.entry(operation).or_insert(0) += 1;
        }
        assert_eq!(sent.len(), 20);
        for (operation, times) in sent {
            let expected = if operation.changes_state() { 1 } else { 3 };
            assert_eq!(times, expected, "{}", operation.id());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn waits_as_long_as_google_asks_before_it_sends_a_fetch_again() {
    for (asked_for, sent, least, most) in [
        ("0", 2, 100, 201),
        ("7", 2, 7_000, 7_001),
        ("30", 2, 30_000, 30_001),
        // Left to whoever made the call.
        ("31", 1, 0, 0),
    ] {
        let fake = Fake::answering(move || {
            let mut answer = response(503, "");
            let wait = http::HeaderValue::from_static(asked_for);
            answer.headers_mut().insert("retry-after", wait);
            Ok(answer)
        });
        let started = tokio::time::Instant::now();

        let error = client_retrying(&fake, 1)
            .app(PACKAGE)
            .subscriptions()
            .get("TOKEN")
            .await
            .unwrap_err();

        let took = started.elapsed().as_millis();
        assert_eq!(fake.requests().len(), sent, "{asked_for}");
        assert!((least..=most).contains(&took), "{asked_for}: {took}");
        let wait = error.as_api_error().unwrap().retry_after;
        assert_eq!(wait, Some(Duration::from_secs(asked_for.parse().unwrap())));
    }
}

#[tokio::test(start_paused = true)]
async fn sends_a_fetch_once_if_the_wait_was_left_out() {
    let fake = Fake::answering(|| {
        let mut answer = response(503, "");
        let wait = http::HeaderValue::from_static("120");
        answer.headers_mut().insert("retry-after", wait);
        Ok(answer)
    });
    let client = client_retrying(&fake, 1);

    // The wait spells the purchase token.
    let fetched = client.app(PACKAGE).subscriptions().get("2").await;

    let error = fetched.unwrap_err();
    assert_eq!(error.as_api_error().unwrap().retry_after, None);
    assert_eq!(fake.requests().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn keeps_the_wait_of_a_quota_that_ran_out_for_another_token() {
    /// Gives the first token once, and `token-2` from then on.
    struct Two(&'static str, AtomicUsize);

    impl TokenSource for Two {
        fn access_token(&self) -> TokenFuture<'_> {
            let is_first = self.1.fetch_add(1, Ordering::SeqCst) == 0;
            let token = if is_first { self.0 } else { "token-2" };
            Box::pin(std::future::ready(Ok(token.to_owned())))
        }
    }

    for (first, asked_for, sent, waited, failed) in [
        ("token-1", "7", 3, 7, None),
        // Left to whoever made the call.
        ("token-1", "31", 2, 0, Some(Some(31))),
        // The wait spells the token Google refused, and is left out.
        ("7", "7", 2, 0, Some(None)),
    ] {
        let answered = AtomicUsize::new(0);
        let fake = Fake::answering(move || {
            Ok(match answered.fetch_add(1, Ordering::SeqCst) {
                0 => response(401, ""),
                1 => {
                    let quota = r#"{ "error": { "errors": [{ "reason": "quotaExceeded" }] } }"#;
                    let mut answer = response(403, quota);
                    let wait = http::HeaderValue::from_static(asked_for);
                    answer.headers_mut().insert("retry-after", wait);
                    answer
                }
                _ => response(200, "{}"),
            })
        });
        let client = Client::with_transport(Shared(Arc::clone(&fake)))
            .token_source(Two(first, AtomicUsize::new(0)))
            .fetch_retries(2)
            .build()
            .unwrap();
        let started = tokio::time::Instant::now();

        let fetched = client.app(PACKAGE).subscriptions().get("TOKEN").await;

        let wait = fetched.err().map(|error| {
            let error = error.as_api_error().unwrap();
            assert_eq!(error.status, 403);
            error.retry_after.map(|wait| wait.as_secs())
        });
        assert_eq!(wait, failed, "{first} {asked_for}");
        assert_eq!(fake.requests().len(), sent, "{first} {asked_for}");
        assert_eq!(started.elapsed().as_secs(), waited, "{first} {asked_for}");
    }
}

#[tokio::test(start_paused = true)]
async fn gives_each_request_the_whole_time_limit() {
    let client = Client::with_transport(Silent)
        .token_source(StaticToken::new("test-token"))
        .timeout(Duration::from_secs(10))
        .fetch_retries(2)
        .build()
        .unwrap();
    let started = tokio::time::Instant::now();

    let error = client
        .app(PACKAGE)
        .subscriptions()
        .get("TOKEN")
        .await
        .unwrap_err();

    assert!(error.is_timeout(), "{error:?}");
    // Three times ten seconds, and the waits between them.
    let took = started.elapsed().as_millis();
    assert!((30_300..=30_610).contains(&took), "{took}");
}

#[tokio::test(start_paused = true)]
async fn does_not_try_again_to_get_an_access_token() {
    /// Counts how often it was asked. Its answer never comes, or is an error.
    struct Useless {
        is_silent: bool,
        asked: Arc<AtomicUsize>,
    }

    impl TokenSource for Useless {
        fn access_token(&self) -> TokenFuture<'_> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            if self.is_silent {
                Box::pin(std::future::pending())
            } else {
                Box::pin(std::future::ready(Err("no token".into())))
            }
        }
    }

    for is_silent in [false, true] {
        let asked = Arc::new(AtomicUsize::new(0));
        let source = Useless {
            is_silent,
            asked: Arc::clone(&asked),
        };
        let fake = Fake::with_status(200, "{}");
        let client = Client::with_transport(Shared(Arc::clone(&fake)))
            .token_source(source)
            .fetch_retries(3)
            .build()
            .unwrap();

        let error = client.app(PACKAGE).orders().get("GPA.1").await.unwrap_err();

        assert!(matches!(error, Error::Auth(_)), "{error:?}");
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert!(fake.requests().is_empty());
    }
}

/// A token source that hands out `token-1` until it is told to drop it, then
/// `token-2`, and so on. It keeps what it was told to drop.
#[derive(Clone, Default)]
struct Renewable {
    dropped: Arc<Mutex<Vec<String>>>,
}

impl TokenSource for Renewable {
    fn access_token(&self) -> TokenFuture<'_> {
        let number = self.dropped.lock().unwrap().len() + 1;
        Box::pin(std::future::ready(Ok(format!("token-{number}"))))
    }

    fn discard_access_token(&self, refused: &str) {
        self.dropped.lock().unwrap().push(refused.to_owned());
    }
}

#[tokio::test]
async fn tells_the_token_source_which_token_google_refused() {
    let named = |status: u16, name: &str| {
        json!({ "error": { "code": status, "message": "No.", "status": name } }).to_string()
    };
    let reasoned = |status: u16, reason: &str| {
        json!({ "error": { "code": status, "errors": [{ "reason": reason }] } }).to_string()
    };
    for (status, body, is_refused) in [
        (401, named(401, "UNAUTHENTICATED"), true),
        // From a proxy, for one.
        (401, String::new(), true),
        // The account is known and may not do what it asked.
        (401, reasoned(401, "permissionDenied"), false),
        (403, named(403, "PERMISSION_DENIED"), false),
        (400, reasoned(400, "invalid"), false),
        (503, String::new(), false),
        (200, "{}".to_owned(), false),
    ] {
        let sent = body.clone();
        let fake = Fake::answering(move || Ok(response(status, &body)));
        let tokens = Renewable::default();
        let client = Client::with_transport(Shared(Arc::clone(&fake)))
            .token_source(tokens.clone())
            .build()
            .unwrap();

        let _ = client.app(PACKAGE).subscriptions().get("TOKEN").await;
        let _ = client.app(PACKAGE).orders().refund("GPA.1111").await;

        let requests = fake.requests();
        let carried: Vec<_> = requests
            .iter()
            .map(|request| request.headers()["authorization"].to_str().unwrap())
            .collect();
        let dropped = tokens.dropped.lock().unwrap();
        if is_refused {
            assert_eq!(carried, ["Bearer token-1", "Bearer token-2"], "{sent}");
            assert_eq!(*dropped, ["token-1", "token-2"], "{sent}");
        } else {
            assert_eq!(carried, ["Bearer token-1", "Bearer token-1"], "{sent}");
            assert!(dropped.is_empty(), "{status} {sent}");
        }
    }
}

/// Answers with `statuses` in turn, and with the last of them from then on. A
/// `403` says that a quota ran out.
fn answering_in_turn(statuses: &'static [u16]) -> Arc<Fake> {
    let answered = AtomicUsize::new(0);
    Fake::answering(move || {
        let index = answered.fetch_add(1, Ordering::SeqCst);
        let status = statuses[index.min(statuses.len() - 1)];
        let body = match status {
            200 => "{}",
            403 => r#"{ "error": { "errors": [{ "reason": "rateLimitExceeded" }] } }"#,
            _ => "",
        };
        Ok(response(status, body))
    })
}

/// The access tokens the requests carried.
fn tokens_sent(fake: &Fake) -> Vec<String> {
    let requests = fake.requests();
    let tokens = requests.iter().map(|request| {
        let header = request.headers()["authorization"].to_str().unwrap();
        header.strip_prefix("Bearer ").unwrap().to_owned()
    });
    tokens.collect()
}

#[tokio::test(start_paused = true)]
async fn sends_a_fetch_again_with_another_token_once_google_refused_the_first() {
    /// The statuses of the answers, the retries, the tokens sent and the status
    /// the call fails with.
    type Case = (&'static [u16], u32, &'static [&'static str], Option<u16>);
    let cases: [Case; 9] = [
        (&[401, 200], 1, &["token-1", "token-2"], None),
        // Without being told to retry.
        (&[401, 200], 0, &["token-1"], Some(401)),
        // Once for each call.
        (&[401], 3, &["token-1", "token-2"], Some(401)),
        // As one of the retries there are.
        (&[503, 401, 200], 1, &["token-1", "token-1"], Some(401)),
        (&[401, 503], 1, &["token-1", "token-2"], Some(503)),
        (
            &[401, 503, 200],
            2,
            &["token-1", "token-2", "token-2"],
            None,
        ),
        (
            &[503, 401, 200],
            2,
            &["token-1", "token-1", "token-2"],
            None,
        ),
        (&[401, 403], 1, &["token-1", "token-2"], Some(403)),
        (
            &[401, 403, 200],
            2,
            &["token-1", "token-2", "token-2"],
            None,
        ),
    ];
    for (statuses, times, tokens, error) in cases {
        let fake = answering_in_turn(statuses);
        let client = Client::with_transport(Shared(Arc::clone(&fake)))
            .token_source(Renewable::default())
            .fetch_retries(times)
            .build()
            .unwrap();
        let started = tokio::time::Instant::now();

        let fetched = client.app(PACKAGE).subscriptions().get("TOKEN").await;

        let failed = fetched.err().map(|error| match error {
            Error::Api(error) => error.status,
            other => panic!("{statuses:?}: {other:?}"),
        });
        assert_eq!(failed, error, "{statuses:?} {times}");
        assert_eq!(tokens_sent(&fake), tokens, "{statuses:?} {times}");
        if !statuses.contains(&503) && !statuses.contains(&403) {
            assert_eq!(started.elapsed(), Duration::ZERO);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn blots_the_tokens_sent_before_out_of_an_answer_too() {
    /// Gives another token each time.
    struct Rotating(AtomicUsize);

    impl TokenSource for Rotating {
        fn access_token(&self) -> TokenFuture<'_> {
            let number = self.0.fetch_add(1, Ordering::SeqCst) + 1;
            Box::pin(std::future::ready(Ok(format!("token-{number}"))))
        }
    }

    let quoted = r#"{ "error": { "message": "Got token-1, then token-2." } }"#;
    for (first, second, body) in [
        (503, 400, quoted),
        (401, 401, quoted),
        (401, 400, quoted),
        (401, 400, "token-1, token-2"),
    ] {
        let answered = AtomicUsize::new(0);
        let fake = Fake::answering(move || {
            let is_first = answered.fetch_add(1, Ordering::SeqCst) == 0;
            Ok(response(if is_first { first } else { second }, body))
        });
        let client = Client::with_transport(Shared(Arc::clone(&fake)))
            .token_source(Rotating(AtomicUsize::new(0)))
            .fetch_retries(1)
            .build()
            .unwrap();

        let error = client.app(PACKAGE).orders().get("GPA.1").await.unwrap_err();

        assert_eq!(tokens_sent(&fake), ["token-1", "token-2"]);
        for text in [error.to_string(), format!("{error:?}")] {
            assert!(!text.contains("token-1"), "{text}");
            assert!(!text.contains("token-2"), "{text}");
            assert_eq!(text.matches("[access token]").count(), 2, "{text}");
        }
    }
}

#[tokio::test]
async fn sends_nothing_again_that_another_token_does_not_help() {
    let denied = r#"{ "error": { "errors": [{ "reason": "permissionDenied" }] } }"#;
    let client = |fake: &Arc<Fake>| {
        Client::with_transport(Shared(Arc::clone(fake)))
            .token_source(Renewable::default())
            .fetch_retries(3)
            .build()
            .unwrap()
    };

    let fake = Fake::with_status(401, denied);
    let fetched = client(&fake).app(PACKAGE).orders().get("GPA.1").await;
    assert!(fetched.is_err());
    assert_eq!(tokens_sent(&fake), ["token-1"]);

    // A change.
    let fake = answering_in_turn(&[401, 200]);
    let refunded = client(&fake).app(PACKAGE).orders().refund("GPA.1").await;
    assert!(refunded.is_err());
    assert_eq!(tokens_sent(&fake), ["token-1"]);
}

#[tokio::test]
async fn tells_a_refused_token_from_a_missing_permission_also_when_it_blots_the_reason() {
    let denied = r#"{ "error": { "errors": [{ "reason": "permissionDenied" }] } }"#;
    let refused = r#"{ "error": { "status": "UNAUTHENTICATED" } }"#;
    // Each purchase token is spelled by what Google names.
    let cases: [(&str, &str, &[&str]); 2] = [
        ("permission", denied, &["token-1"]),
        ("AUTH", refused, &["token-1", "token-2"]),
    ];
    for (purchase_token, body, tokens) in cases {
        let fake = Fake::with_status(401, body);
        let client = Client::with_transport(Shared(Arc::clone(&fake)))
            .token_source(Renewable::default())
            .fetch_retries(1)
            .build()
            .unwrap();
        let fetched = client.app(PACKAGE).products().get(purchase_token).await;
        assert!(fetched.is_err());
        assert_eq!(tokens_sent(&fake), tokens, "{purchase_token}");
    }
}

#[tokio::test]
async fn reports_the_refusal_if_there_is_no_other_token() {
    /// Has one token to give, and no other after that.
    #[derive(Default)]
    struct Single(AtomicBool);

    impl TokenSource for Single {
        fn access_token(&self) -> TokenFuture<'_> {
            let token = if self.0.swap(true, Ordering::SeqCst) {
                Err("no other token".into())
            } else {
                Ok("token-1".to_owned())
            };
            Box::pin(std::future::ready(token))
        }
    }

    let fake = Fake::with_status(401, "");
    let client = Client::with_transport(Shared(Arc::clone(&fake)))
        .token_source(Single::default())
        .fetch_retries(1)
        .build()
        .unwrap();

    let error = client.app(PACKAGE).orders().get("GPA.1").await.unwrap_err();

    assert_eq!(error.as_api_error().unwrap().status, 401);
    assert_eq!(fake.requests().len(), 1);
}

#[test]
fn a_call_and_what_it_answers_can_move_between_threads() {
    fn assert_send<T: Send>(_: &T) {}

    let fake = Fake::with_status(200, PURCHASE);
    let client = client_with(&fake);
    let app = client.app(PACKAGE);

    let call = app.subscriptions().get("TOKEN");
    assert_send(&call);
    assert_send(&std::future::IntoFuture::into_future(call));
    assert_send(&app.products().get("TOKEN").raw());
    assert_send(&app.orders().batch_get(&["GPA.1111"]).raw());
}

#[cfg(not(feature = "reqwest"))]
#[test]
fn build_needs_a_transport_without_the_reqwest_feature() {
    // What the deprecation of `Client::builder` warns about there.
    #[allow(deprecated)]
    let error = Client::builder()
        .token_source(StaticToken::new("test-token"))
        .build()
        .unwrap_err();

    assert!(matches!(error, Error::Configuration(_)), "{error:?}");
    assert!(
        error.source().unwrap().to_string().contains("no transport"),
        "{error:?}"
    );
}
