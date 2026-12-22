//! What the `Debug` output of the resources shows and what it conceals.

use google_play_billing::external_transactions::ExternalTransaction;
use google_play_billing::orders::{Order, OrdersReviewRefundRequest};
use google_play_billing::purchases::{
    ProductPurchaseV2, SubscriptionPurchaseV2, SubscriptionPurchasesAcknowledgeRequest,
    VoidedPurchasesListResponse,
};
use google_play_billing::rtdn::{DeveloperNotification, PushEnvelope};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// The members that hold a token or tell who the user is.
const CONCEALED: &[&str] = &[
    "administrativeArea",
    "buyerPostcode",
    "buyerState",
    "consumptionItemDescription",
    "developerPayload",
    "emailAddress",
    "expiredPurchaseToken",
    "externalAccountId",
    "externalTransactionToken",
    "familyName",
    "givenName",
    "ipAddress",
    "linkedPurchaseToken",
    "locality",
    "obfuscatedAccountId",
    "obfuscatedExternalAccountId",
    "obfuscatedExternalProfileId",
    "obfuscatedProfileId",
    "pendingRefundToken",
    "profileId",
    "profileName",
    "purchaseToken",
    "reasonUserInput",
    "sublocality",
];

/// Members whose name could be that of a token or of personal data, and that
/// are shown because they are neither.
const SHOWN: &[&str] = &[
    "nextPageToken",
    "offerToken",
    "packageName",
    "previousPageToken",
];

/// The texts of a generated fixture, each of which is `<member>-value`, by
/// the name of their member.
fn texts<'a>(value: &'a Value, found: &mut Vec<(&'a str, &'a str)>) {
    match value {
        Value::Object(members) => {
            for (name, value) in members {
                match value {
                    Value::String(text) if *text == format!("{name}-value") => {
                        found.push((name, text));
                    }
                    other => texts(other, found),
                }
            }
        }
        Value::Array(entries) => entries.iter().for_each(|entry| texts(entry, found)),
        _ => {}
    }
}

#[track_caller]
fn check<T: DeserializeOwned + std::fmt::Debug>(document: &Value) {
    let shown = format!("{:?}", T::deserialize(document).unwrap());
    let mut found = Vec::new();
    texts(document, &mut found);
    assert!(!found.is_empty());
    for (name, text) in found {
        if CONCEALED.contains(&name) {
            assert!(!shown.contains(text), "{name} is shown: {shown}");
            continue;
        }
        assert!(shown.contains(text), "{name} is not shown: {shown}");
        let lowercase = name.to_lowercase();
        let suspicious = [
            "token", "account", "profile", "email", "name", "address", "payload", "input",
            "postcode",
        ]
        .iter()
        .any(|part| lowercase.contains(part));
        assert!(
            !suspicious || SHOWN.contains(&name),
            "decide whether `{name}` may be shown"
        );
    }
}

fn fixture(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn resources_conceal_tokens_and_personal_data() {
    check::<SubscriptionPurchaseV2>(&fixture(include_str!(
        "fixtures/subscription_purchase_v2.full.json"
    )));
    check::<ProductPurchaseV2>(&fixture(include_str!(
        "fixtures/product_purchase_v2.full.json"
    )));
    check::<VoidedPurchasesListResponse>(&fixture(include_str!(
        "fixtures/voided_purchases_list_response.full.json"
    )));
    check::<SubscriptionPurchasesAcknowledgeRequest>(&fixture(include_str!(
        "fixtures/subscription_purchases_acknowledge_request.full.json"
    )));
    check::<Order>(
        &fixture(include_str!("fixtures/batch_get_orders_response.full.json"))["orders"][0],
    );
    check::<OrdersReviewRefundRequest>(&fixture(include_str!(
        "fixtures/orders_review_refund_request.full.json"
    )));
    check::<ExternalTransaction>(&fixture(include_str!(
        "fixtures/external_transaction.full.json"
    )));
}

#[test]
fn notifications_conceal_tokens_and_personal_data() {
    for (kind, body) in [
        (
            "subscriptionNotification",
            r#"{"version":"1.0","notificationType":4,"purchaseToken":"SECRET"}"#,
        ),
        (
            "oneTimeProductNotification",
            r#"{"version":"1.0","notificationType":1,"purchaseToken":"SECRET","sku":"coins"}"#,
        ),
        (
            "voidedPurchaseNotification",
            r#"{"purchaseToken":"SECRET","orderId":"GPA.1","productType":1,"refundType":1}"#,
        ),
        (
            "pendingRefundReviewNotification",
            r#"{"version":"1.0","pendingRefundToken":"SECRET","orderId":"GPA.1","refundReason":7,"obfuscatedAccountId":"SECRET","obfuscatedProfileId":"SECRET"}"#,
        ),
        ("futureNotification", r#"{"purchaseToken":"SECRET"}"#),
    ] {
        let json = format!(
            r#"{{"version":"1.0","packageName":"com.example.app","eventTimeMillis":"1","{kind}":{body}}}"#
        );
        let notification: DeveloperNotification = json.parse().unwrap();
        let shown = format!("{notification:?}");
        assert!(!shown.contains("SECRET"), "{shown}");
        if kind == "futureNotification" {
            assert!(shown.contains(kind), "{shown}");
        }
    }
    let envelope: PushEnvelope = r#"{"message":{"data":"SECRET","messageId":"7","attributes":{"is_test_purchase":"SECRET"},"orderingKey":"SECRET"},"subscription":"projects/p/subscriptions/s"}"#
        .parse()
        .unwrap();
    let shown = format!("{envelope:?}");
    assert!(!shown.contains("SECRET"), "{shown}");
    assert!(
        shown.contains(r#"attributes: {"is_test_purchase": [value]}"#),
        "{shown}"
    );
}

#[test]
fn whether_a_concealed_member_is_there_still_shows() {
    let purchase: SubscriptionPurchaseV2 = serde_json::from_str(
        r#"{"subscriptionState":"SUBSCRIPTION_STATE_ACTIVE",
            "linkedPurchaseToken":"SECRET",
            "externalAccountIdentifiers":{"externalAccountId":"","obfuscatedExternalAccountId":"SECRET"},
            "subscribeWithGoogleInfo":{"emailAddress":"someone@example.com","givenName":"SECRET"}}"#,
    )
    .unwrap();
    let shown = format!("{purchase:?}");
    assert!(
        shown.contains("linked_purchase_token: Some([purchase token])"),
        "{shown}"
    );
    assert!(
        shown.contains(r#"external_account_id: Some("")"#),
        "{shown}"
    );
    assert!(
        shown.contains("obfuscated_external_account_id: Some([account ID])"),
        "{shown}"
    );
    assert!(
        shown.contains("obfuscated_external_profile_id: None"),
        "{shown}"
    );
    // The original is there for whoever asks for it.
    assert_eq!(purchase.linked_purchase_token.as_deref(), Some("SECRET"));
    assert!(serde_json::to_string(&purchase).unwrap().contains("SECRET"));
}
