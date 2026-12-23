//! The client with a transport of the caller's own, which needs no network.

#![cfg(feature = "client")]

use std::error::Error as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use google_play_billing::client::http::{self, Request, Response, StatusCode};
use google_play_billing::client::{
    Client, Error, Operation, ResponseBody, StaticToken, TokenFuture, TokenSource, Transport,
    TransportError, TransportFuture, VoidedPurchasesQuery,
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
use serde_json::json;

const PACKAGE: &str = "com.some.thing";
const BASE_URL: &str = "https://play.test/";

/// What a [`Fake`] answers each request with.
type Answer = dyn Fn() -> Result<Response<ResponseBody<'static>>, TransportError> + Send + Sync;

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
