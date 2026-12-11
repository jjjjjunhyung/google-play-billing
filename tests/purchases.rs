//! The purchase resources, checked against Google's discovery document (the
//! fixtures under `tests/fixtures`) and its subscription lifecycle guide.

use std::collections::{BTreeMap, BTreeSet};

use google_play_billing::Timestamp;
use google_play_billing::purchases::{
    AcknowledgementState, CancelSurveyReason, ConsumptionState, FopType, Money,
    OriginalOfferPhaseType, PriceChangeMode, PriceChangeState, PriceStepUpConsentState,
    ProductPurchaseV2, PurchaseState, ReplacementMode, SubscriptionPurchaseV2, SubscriptionState,
    TransitionState,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn differences(expected: &Value, actual: &Value, path: &str, found: &mut Vec<String>) {
    match (expected, actual) {
        (Value::Object(expected), Value::Object(actual)) => {
            for (key, value) in expected {
                match actual.get(key) {
                    Some(other) => differences(value, other, &format!("{path}.{key}"), found),
                    None => found.push(format!("{path}.{key} was dropped")),
                }
            }
            for key in actual.keys().filter(|key| !expected.contains_key(*key)) {
                found.push(format!("{path}.{key} was added"));
            }
        }
        (Value::Array(expected), Value::Array(actual)) if expected.len() == actual.len() => {
            for (index, (value, other)) in expected.iter().zip(actual).enumerate() {
                differences(value, other, &format!("{path}[{index}]"), found);
            }
        }
        _ if expected != actual => found.push(format!("{path}: {expected} became {actual}")),
        _ => {}
    }
}

/// Parses a fixture in which every field of the schema is set and checks that
/// serializing the result gives the fixture back.
fn assert_models_every_field<T: DeserializeOwned + Serialize>(fixture: &str) {
    let expected: Value = serde_json::from_str(fixture).unwrap();
    let parsed: T = serde_json::from_str(fixture).expect("the fixture should parse");
    let actual = serde_json::to_value(&parsed).unwrap();

    let mut found = Vec::new();
    differences(&expected, &actual, "$", &mut found);
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn models_every_field_of_subscription_purchase_v2() {
    assert_models_every_field::<SubscriptionPurchaseV2>(include_str!(
        "fixtures/subscription_purchase_v2.full.json"
    ));
}

#[test]
fn models_every_field_of_product_purchase_v2() {
    assert_models_every_field::<ProductPurchaseV2>(include_str!(
        "fixtures/product_purchase_v2.full.json"
    ));
}

/// The round trip above passes for a constant that parses to `Unknown`, so
/// this checks the constants themselves: each one the discovery document
/// lists has a named variant, and no enum field of the document is skipped.
#[test]
fn names_every_constant_of_every_enum_field() {
    let listed: BTreeMap<String, Vec<String>> =
        serde_json::from_str(include_str!("fixtures/enum_values.json")).unwrap();
    let mut unchecked: BTreeSet<&str> = listed.keys().map(String::as_str).collect();

    macro_rules! check {
        ($field:literal => $name:ident) => {
            let constants = listed
                .get($field)
                .unwrap_or_else(|| panic!("{} is not in the fixture", $field));
            for constant in constants {
                let parsed = $name::from(constant.as_str());
                assert!(
                    !matches!(parsed, $name::Unknown(_)),
                    "{}: {constant} has no named variant",
                    $field
                );
                assert_eq!(parsed.as_str(), constant);
            }
            assert!(unchecked.remove($field));
        };
    }

    check!("SubscriptionPurchaseV2.subscriptionState" => SubscriptionState);
    check!("SubscriptionPurchaseV2.acknowledgementState" => AcknowledgementState);
    check!("ItemReplacement.replacementMode" => ReplacementMode);
    check!("ProrationPeriodOfferPhase.originalOfferPhaseType" => OriginalOfferPhaseType);
    check!("SubscriptionItemPriceChangeDetails.priceChangeMode" => PriceChangeMode);
    check!("SubscriptionItemPriceChangeDetails.priceChangeState" => PriceChangeState);
    check!("PriceStepUpConsentDetails.state" => PriceStepUpConsentState);
    check!("TransitionInfo.transitionState" => TransitionState);
    check!("CancelSurveyResult.reason" => CancelSurveyReason);
    check!("ProductPurchaseV2.acknowledgementState" => AcknowledgementState);
    check!("PurchaseStateContext.purchaseState" => PurchaseState);
    check!("ProductOfferDetails.consumptionState" => ConsumptionState);
    check!("TestPurchaseContext.fopType" => FopType);

    assert!(
        unchecked.is_empty(),
        "enum fields without a check: {unchecked:?}"
    );
}

/// The check above goes through the enums. This one goes through the fields
/// that carry them: in the fixtures each holds the second constant of its
/// enum, and a field that stopped being typed would not compare.
#[test]
fn reads_the_enum_fields_of_a_response_into_named_variants() {
    let subscription: SubscriptionPurchaseV2 =
        serde_json::from_str(include_str!("fixtures/subscription_purchase_v2.full.json")).unwrap();
    let item = &subscription.line_items[0];
    let plan = item.auto_renewing_plan.as_ref().unwrap();
    let price_change = plan.price_change_details.as_ref().unwrap();
    let consent = plan.price_step_up_consent_details.as_ref().unwrap();
    let transition = plan.plan_transition_details.as_ref().unwrap();
    let phase = item.offer_phase.as_ref().unwrap();
    let cancellation = subscription.canceled_state_context.as_ref().unwrap();
    let by_user = cancellation.user_initiated_cancellation.as_ref().unwrap();

    assert_eq!(subscription.subscription_state, SubscriptionState::Pending);
    assert_eq!(
        subscription.acknowledgement_state,
        AcknowledgementState::Pending
    );
    assert_eq!(
        item.item_replacement.as_ref().unwrap().replacement_mode,
        ReplacementMode::WithTimeProration
    );
    assert_eq!(
        phase
            .proration_period
            .as_ref()
            .unwrap()
            .original_offer_phase_type,
        OriginalOfferPhaseType::Base
    );
    assert_eq!(
        price_change.price_change_mode,
        PriceChangeMode::PriceDecrease
    );
    assert_eq!(
        price_change.price_change_state,
        PriceChangeState::Outstanding
    );
    assert_eq!(consent.state, PriceStepUpConsentState::Pending);
    assert_eq!(
        transition
            .transition_info
            .as_ref()
            .unwrap()
            .transition_state,
        TransitionState::Scheduled
    );
    assert_eq!(
        by_user.cancel_survey_result.as_ref().unwrap().reason,
        CancelSurveyReason::NotEnoughUsage
    );

    let product: ProductPurchaseV2 =
        serde_json::from_str(include_str!("fixtures/product_purchase_v2.full.json")).unwrap();
    let offer = product.product_line_item[0]
        .product_offer_details
        .as_ref()
        .unwrap();

    assert_eq!(product.acknowledgement_state, AcknowledgementState::Pending);
    assert_eq!(product.purchase_state(), PurchaseState::Purchased);
    assert_eq!(offer.consumption_state, ConsumptionState::YetToBeConsumed);
    assert_eq!(
        product.test_purchase_context.as_ref().unwrap().fop_type,
        FopType::Test
    );
}

fn time(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn subscription(json: Value) -> SubscriptionPurchaseV2 {
    serde_json::from_value(json).expect("the subscription should parse")
}

fn subscription_in(state: &str, expiry_time: &str) -> SubscriptionPurchaseV2 {
    subscription(json!({
        "subscriptionState": state,
        "acknowledgementState": "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED",
        "lineItems": [{ "productId": "sub_variant_plan01", "expiryTime": expiry_time }]
    }))
}

#[test]
fn parses_new_subscription_purchase() {
    // Shaped like the sample for new purchases in the lifecycle guide,
    // including `latestOrderId`, which the current schema no longer lists.
    let purchase = subscription(json!({
        "kind": "androidpublisher#subscriptionPurchaseV2",
        "startTime": "2022-04-22T18:39:58.270Z",
        "regionCode": "US",
        "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
        "latestOrderId": "GPA.3333-4137-0319-36762",
        "acknowledgementState": "ACKNOWLEDGEMENT_STATE_PENDING",
        "lineItems": [{
            "productId": "sub_variant_plan01",
            "expiryTime": "2022-05-22T18:39:58.270Z",
            "autoRenewingPlan": {
                "autoRenewEnabled": true,
                "recurringPrice": { "currencyCode": "USD", "units": "1", "nanos": 990000000 }
            },
            "offerPhase": { "freeTrial": {} }
        }]
    }));

    assert_eq!(purchase.subscription_state, SubscriptionState::Active);
    assert_eq!(
        purchase.acknowledgement_state,
        AcknowledgementState::Pending
    );
    assert_eq!(purchase.region_code.as_deref(), Some("US"));
    assert_eq!(
        purchase.start_time,
        // 2022-04-22T18:39:58.270Z
        Some(Timestamp::from_millisecond(1_650_652_798_270).unwrap())
    );
    let item = &purchase.line_items[0];
    assert_eq!(item.product_id.as_deref(), Some("sub_variant_plan01"));
    let plan = item.auto_renewing_plan.as_ref().unwrap();
    assert!(plan.auto_renew_enabled);
    let price = plan.recurring_price.as_ref().unwrap();
    assert_eq!(price.currency_code.as_deref(), Some("USD"));
    assert_eq!((price.units, price.nanos), (1, 990_000_000));
    assert!(item.offer_phase.as_ref().unwrap().free_trial.is_some());
    assert!(item.prepaid_plan.is_none());

    assert_eq!(
        purchase.expiry_time(),
        Some(time("2022-05-22T18:39:58.270Z"))
    );
    assert!(purchase.grants_access_at(time("2022-05-01T00:00:00Z")));
    assert!(purchase.needs_acknowledgement());
}

#[test]
fn access_follows_the_subscription_state() {
    let now = time("2026-06-01T00:00:00Z");
    let later = "2026-07-01T00:00:00Z";
    let cases = [
        ("SUBSCRIPTION_STATE_ACTIVE", true),
        ("SUBSCRIPTION_STATE_IN_GRACE_PERIOD", true),
        ("SUBSCRIPTION_STATE_CANCELED", true),
        ("SUBSCRIPTION_STATE_PENDING", false),
        ("SUBSCRIPTION_STATE_PAUSED", false),
        ("SUBSCRIPTION_STATE_ON_HOLD", false),
        ("SUBSCRIPTION_STATE_EXPIRED", false),
        ("SUBSCRIPTION_STATE_PENDING_PURCHASE_CANCELED", false),
        ("SUBSCRIPTION_STATE_UNSPECIFIED", false),
        ("SUBSCRIPTION_STATE_NOT_KNOWN_YET", false),
    ];

    for (state, expected) in cases {
        let purchase = subscription_in(state, later);
        assert_eq!(purchase.grants_access_at(now), expected, "{state}");
    }
}

#[test]
fn cancelled_subscription_loses_access_at_its_expiry_time() {
    let purchase = subscription_in("SUBSCRIPTION_STATE_CANCELED", "2026-06-01T00:00:00Z");

    assert!(purchase.grants_access_at(time("2026-05-31T23:59:59Z")));
    assert!(!purchase.grants_access_at(time("2026-06-01T00:00:00Z")));
    assert!(!purchase.grants_access_at(time("2026-06-02T00:00:00Z")));
}

#[test]
fn cancelled_subscription_without_expiry_time_gives_no_access() {
    let purchase = subscription(json!({ "subscriptionState": "SUBSCRIPTION_STATE_CANCELED" }));

    assert_eq!(purchase.expiry_time(), None);
    assert!(!purchase.grants_access_at(time("2026-06-01T00:00:00Z")));
}

#[test]
fn expiry_time_is_the_latest_among_the_line_items() {
    let purchase = subscription(json!({
        "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
        "lineItems": [
            { "productId": "base", "expiryTime": "2026-06-01T00:00:00Z" },
            { "productId": "addon", "expiryTime": "2026-06-15T00:00:00Z" },
            { "productId": "not-owned-yet" }
        ]
    }));

    assert_eq!(purchase.expiry_time(), Some(time("2026-06-15T00:00:00Z")));
}

#[test]
fn acknowledgement_is_needed_only_for_a_paid_unacknowledged_subscription() {
    let cases = [
        (
            "SUBSCRIPTION_STATE_ACTIVE",
            "ACKNOWLEDGEMENT_STATE_PENDING",
            true,
        ),
        (
            "SUBSCRIPTION_STATE_CANCELED",
            "ACKNOWLEDGEMENT_STATE_PENDING",
            true,
        ),
        (
            "SUBSCRIPTION_STATE_IN_GRACE_PERIOD",
            "ACKNOWLEDGEMENT_STATE_PENDING",
            true,
        ),
        (
            "SUBSCRIPTION_STATE_ACTIVE",
            "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED",
            false,
        ),
        (
            "SUBSCRIPTION_STATE_PENDING",
            "ACKNOWLEDGEMENT_STATE_PENDING",
            false,
        ),
        (
            "SUBSCRIPTION_STATE_EXPIRED",
            "ACKNOWLEDGEMENT_STATE_PENDING",
            false,
        ),
        (
            "SUBSCRIPTION_STATE_ACTIVE",
            "ACKNOWLEDGEMENT_STATE_UNSPECIFIED",
            false,
        ),
    ];

    for (state, acknowledgement, expected) in cases {
        let purchase = subscription(json!({
            "subscriptionState": state,
            "acknowledgementState": acknowledgement
        }));
        assert_eq!(
            purchase.needs_acknowledgement(),
            expected,
            "{state} {acknowledgement}"
        );
    }
}

#[test]
fn absent_fields_read_as_empty() {
    let purchase = subscription(json!({}));

    assert_eq!(purchase, SubscriptionPurchaseV2::default());
    assert_eq!(purchase.subscription_state, SubscriptionState::Unspecified);
    assert_eq!(
        purchase.acknowledgement_state,
        AcknowledgementState::Unspecified
    );
    assert!(purchase.line_items.is_empty());
    assert_eq!(purchase.start_time, None);
    assert_eq!(serde_json::to_value(&purchase).unwrap(), json!({}));
}

#[test]
fn keeps_a_constant_it_does_not_know() {
    let purchase = subscription(json!({ "subscriptionState": "SUBSCRIPTION_STATE_NOT_KNOWN_YET" }));

    let state = &purchase.subscription_state;
    assert!(matches!(state, SubscriptionState::Unknown(_)));
    assert_eq!(state.as_str(), "SUBSCRIPTION_STATE_NOT_KNOWN_YET");
    assert_eq!(state.to_string(), "SUBSCRIPTION_STATE_NOT_KNOWN_YET");
    assert_eq!(
        serde_json::to_value(&purchase).unwrap(),
        json!({ "subscriptionState": "SUBSCRIPTION_STATE_NOT_KNOWN_YET" })
    );
}

#[test]
fn known_constant_never_becomes_unknown() {
    let state = SubscriptionState::from("SUBSCRIPTION_STATE_ACTIVE");

    assert_eq!(state, SubscriptionState::Active);
    assert_eq!(state.as_str(), "SUBSCRIPTION_STATE_ACTIVE");
}

#[test]
fn money_reads_units_as_string_or_number_and_defaults_to_zero() {
    let from_string: Money =
        serde_json::from_value(json!({ "currencyCode": "KRW", "units": "1100" })).unwrap();
    let from_number: Money =
        serde_json::from_value(json!({ "currencyCode": "KRW", "units": 1100 })).unwrap();
    let cents_only: Money =
        serde_json::from_value(json!({ "currencyCode": "USD", "nanos": 990000000 })).unwrap();

    assert_eq!(from_string, from_number);
    assert_eq!((from_string.units, from_string.nanos), (1100, 0));
    assert_eq!((cents_only.units, cents_only.nanos), (0, 990_000_000));
    assert_eq!(
        serde_json::to_value(&from_string).unwrap(),
        json!({ "currencyCode": "KRW", "units": "1100" })
    );
    assert_eq!(
        serde_json::to_value(&cents_only).unwrap(),
        json!({ "currencyCode": "USD", "nanos": 990000000 })
    );
}

#[test]
fn reads_a_time_in_any_precision_and_offset() {
    let expected = time("2026-03-04T05:06:07Z");

    for text in [
        "2026-03-04T05:06:07Z",
        "2026-03-04T05:06:07.000Z",
        "2026-03-04T05:06:07.000000000Z",
        "2026-03-04T14:06:07+09:00",
        "2026-03-03T21:36:07-07:30",
    ] {
        let purchase = subscription(json!({ "startTime": text }));

        assert_eq!(purchase.start_time, Some(expected), "{text}");
    }
    assert!(
        serde_json::from_value::<SubscriptionPurchaseV2>(json!({
            "startTime": "2026-03-04T05:06:07"
        }))
        .is_err()
    );
}

#[test]
fn writes_a_time_the_way_google_does() {
    // RFC 3339 in UTC, with no fractional digits or with three, six or nine.
    for (read, written) in [
        ("2026-03-04T05:06:07Z", "2026-03-04T05:06:07Z"),
        ("2026-03-04T05:06:07.270Z", "2026-03-04T05:06:07.270Z"),
        ("2026-03-04T05:06:07.5Z", "2026-03-04T05:06:07.500Z"),
        ("2026-03-04T05:06:07.123400Z", "2026-03-04T05:06:07.123400Z"),
        ("2026-03-04T05:06:07.1234Z", "2026-03-04T05:06:07.123400Z"),
        (
            "2026-03-04T05:06:07.123456789Z",
            "2026-03-04T05:06:07.123456789Z",
        ),
        ("2026-03-04T14:06:07.5+09:00", "2026-03-04T05:06:07.500Z"),
        ("1969-12-31T23:59:59.990Z", "1969-12-31T23:59:59.990Z"),
    ] {
        let purchase = subscription(json!({ "startTime": read }));

        assert_eq!(
            serde_json::to_value(&purchase).unwrap(),
            json!({ "startTime": written }),
            "{read}"
        );
    }
}

fn product(json: Value) -> ProductPurchaseV2 {
    serde_json::from_value(json).expect("the product purchase should parse")
}

#[test]
fn parses_one_time_product_purchase() {
    let purchase = product(json!({
        "kind": "androidpublisher#productPurchaseV2",
        "productLineItem": [{
            "productId": "sword_001",
            "productOfferDetails": {
                "quantity": 2,
                "refundableQuantity": 2,
                "consumptionState": "CONSUMPTION_STATE_YET_TO_BE_CONSUMED"
            }
        }],
        "purchaseStateContext": { "purchaseState": "PURCHASED" },
        "purchaseCompletionTime": "2026-03-04T05:06:07Z",
        "orderId": "GPA.1234-5678-9012-34567",
        "acknowledgementState": "ACKNOWLEDGEMENT_STATE_PENDING",
        "obfuscatedExternalAccountId": "account-hash",
        "regionCode": "KR"
    }));

    assert_eq!(purchase.purchase_state(), PurchaseState::Purchased);
    assert!(purchase.is_purchased());
    assert!(purchase.needs_acknowledgement());
    assert_eq!(
        purchase.order_id.as_deref(),
        Some("GPA.1234-5678-9012-34567")
    );
    assert_eq!(
        purchase.purchase_completion_time,
        Some(time("2026-03-04T05:06:07Z"))
    );
    let item = &purchase.product_line_item[0];
    assert_eq!(item.product_id.as_deref(), Some("sword_001"));
    let details = item.product_offer_details.as_ref().unwrap();
    assert_eq!(details.quantity, Some(2));
    assert_eq!(details.refundable_quantity, Some(2));
    assert_eq!(details.consumption_state, ConsumptionState::YetToBeConsumed);
}

#[test]
fn pending_or_acknowledged_product_needs_no_acknowledgement() {
    let pending = product(json!({
        "purchaseStateContext": { "purchaseState": "PENDING" },
        "acknowledgementState": "ACKNOWLEDGEMENT_STATE_PENDING"
    }));
    let acknowledged = product(json!({
        "purchaseStateContext": { "purchaseState": "PURCHASED" },
        "acknowledgementState": "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED"
    }));
    let stateless = product(json!({ "acknowledgementState": "ACKNOWLEDGEMENT_STATE_PENDING" }));

    assert_eq!(pending.purchase_state(), PurchaseState::Pending);
    assert!(!pending.is_purchased());
    assert!(!pending.needs_acknowledgement());
    assert!(acknowledged.is_purchased());
    assert!(!acknowledged.needs_acknowledgement());
    assert_eq!(stateless.purchase_state(), PurchaseState::Unspecified);
    assert!(!stateless.needs_acknowledgement());
}
