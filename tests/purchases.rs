//! The purchase resources, checked against Google's discovery document (the
//! fixtures under `tests/fixtures`) and its subscription lifecycle guide.
//!
//! The checks against the discovery document cover the order resource too.
//! What else there is to say about orders is in `tests/orders.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use google_play_billing::Timestamp;
use google_play_billing::external_transactions::{
    ExternalContentAppCategory, ExternalContentLinkType, ExternalOfferAppCategory,
    ExternalOfferLinkType, ExternalSubscriptionType, ExternalTransaction,
    ExternalTransactionProgram, ExternalTransactionState, RefundExternalTransactionRequest,
};
use google_play_billing::orders::{
    OfferPhase, Order, OrderState, OrdersReviewRefundRequest, PartialRefundState, RefundPreference,
    RefundReason, SalesChannel,
};
use google_play_billing::purchases::{
    AcknowledgementState, CancelPlanTransitionRequest, CancelSurveyReason, CancellationContext,
    CancellationType, ConsumptionState, DeferSubscriptionPurchaseResponse, DeferralContext,
    FopType, Money, OriginalOfferPhaseType, PriceChangeMode, PriceChangeState,
    PriceStepUpConsentState, ProductPurchaseV2, PurchaseState, ReplacementMode, RevocationContext,
    SchedulePlanTransitionRequest, SchedulePlanTransitionResponse, SubscriptionPurchaseV2,
    SubscriptionPurchasesAcknowledgeRequest, SubscriptionState, TransitionState, VoidedPurchase,
    VoidedPurchasesListResponse, VoidedReason, VoidedSource,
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
    assert_models_every_field_of::<T>(serde_json::from_str(fixture).unwrap());
}

/// The same for a part of a fixture.
fn assert_models_every_field_of<T: DeserializeOwned + Serialize>(expected: Value) {
    let parsed: T = serde_json::from_value(expected.clone()).expect("the fixture should parse");
    let actual = serde_json::to_value(&parsed).unwrap();

    let mut found = Vec::new();
    differences(&expected, &actual, "$", &mut found);
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// The member `name` of a fixture.
fn member(fixture: &str, name: &str) -> Value {
    let fixture: Value = serde_json::from_str(fixture).unwrap();
    fixture
        .get(name)
        .unwrap_or_else(|| panic!("the fixture has no member {name}"))
        .clone()
}

/// The order of the `orders.batchGet` fixture.
fn full_order() -> Value {
    member(
        include_str!("fixtures/batch_get_orders_response.full.json"),
        "orders",
    )[0]
    .clone()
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

#[test]
fn models_every_field_of_external_transaction() {
    assert_models_every_field::<ExternalTransaction>(include_str!(
        "fixtures/external_transaction.full.json"
    ));
}

#[test]
fn models_every_field_of_refund_external_transaction_request() {
    assert_models_every_field::<RefundExternalTransactionRequest>(include_str!(
        "fixtures/refund_external_transaction_request.full.json"
    ));
}

#[test]
fn models_every_field_of_voided_purchases_list_response() {
    assert_models_every_field::<VoidedPurchasesListResponse>(include_str!(
        "fixtures/voided_purchases_list_response.full.json"
    ));
}

#[test]
fn models_every_field_of_order() {
    assert_models_every_field_of::<Order>(full_order());
}

#[test]
fn models_every_field_of_the_acknowledgement_of_a_subscription() {
    assert_models_every_field::<SubscriptionPurchasesAcknowledgeRequest>(include_str!(
        "fixtures/subscription_purchases_acknowledge_request.full.json"
    ));
}

/// `Products::acknowledge` sends an empty object, which leaves out the
/// payload. This tells when Google adds something else to leave out.
#[test]
fn acknowledgement_of_a_product_has_nothing_but_a_payload_to_send() {
    let request: BTreeMap<String, Value> = serde_json::from_str(include_str!(
        "fixtures/product_purchases_acknowledge_request.full.json"
    ))
    .unwrap();

    assert_eq!(request.keys().collect::<Vec<_>>(), ["developerPayload"]);
}

#[test]
fn models_every_field_of_the_contexts_of_a_cancellation_and_a_revocation() {
    assert_models_every_field_of::<CancellationContext>(member(
        include_str!("fixtures/cancel_subscription_purchase_request.full.json"),
        "cancellationContext",
    ));
    assert_models_every_field_of::<RevocationContext>(member(
        include_str!("fixtures/revoke_subscription_purchase_request.full.json"),
        "revocationContext",
    ));
}

#[test]
fn models_every_field_of_a_deferral_and_of_a_plan_transition() {
    assert_models_every_field_of::<DeferralContext>(member(
        include_str!("fixtures/defer_subscription_purchase_request.full.json"),
        "deferralContext",
    ));
    assert_models_every_field::<DeferSubscriptionPurchaseResponse>(include_str!(
        "fixtures/defer_subscription_purchase_response.full.json"
    ));
    assert_models_every_field::<SchedulePlanTransitionRequest>(include_str!(
        "fixtures/schedule_plan_transition_request.full.json"
    ));
    assert_models_every_field::<SchedulePlanTransitionResponse>(include_str!(
        "fixtures/schedule_plan_transition_response.full.json"
    ));
    assert_models_every_field::<CancelPlanTransitionRequest>(include_str!(
        "fixtures/cancel_plan_transition_request.full.json"
    ));
}

#[test]
fn models_every_field_of_orders_review_refund_request() {
    assert_models_every_field::<OrdersReviewRefundRequest>(include_str!(
        "fixtures/orders_review_refund_request.full.json"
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
    check!("CancellationContext.cancellationType" => CancellationType);
    check!("Order.state" => OrderState);
    check!("Order.salesChannel" => SalesChannel);
    check!("RefundEvent.refundReason" => RefundReason);
    check!("PartialRefundEvent.state" => PartialRefundState);
    check!("SubscriptionDetails.offerPhase" => OfferPhase);
    check!("ProrationPeriodDetails.originalOfferPhase" => OfferPhase);
    check!("OrdersReviewRefundRequest.refundPreference" => RefundPreference);
    check!("ExternalTransaction.transactionState" => ExternalTransactionState);
    check!("ExternalSubscription.subscriptionType" => ExternalSubscriptionType);
    check!("RecurringExternalTransaction.migratedTransactionProgram" => ExternalTransactionProgram);
    check!("ExternalOfferDetails.linkType" => ExternalOfferLinkType);
    check!("ExternalOfferDetails.installedAppCategory" => ExternalOfferAppCategory);
    check!("ExternalContentLinkDetails.linkType" => ExternalContentLinkType);
    check!("ExternalContentLinkDetails.externalAppCategory" => ExternalContentAppCategory);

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

    let external: ExternalTransaction =
        serde_json::from_str(include_str!("fixtures/external_transaction.full.json")).unwrap();
    let recurring = external.recurring_transaction.as_ref().unwrap();
    let offer_details = external.external_offer_details.as_ref().unwrap();
    let link_details = external.external_content_link_details.as_ref().unwrap();

    assert_eq!(
        external.transaction_state,
        ExternalTransactionState::Reported
    );
    assert_eq!(
        recurring
            .external_subscription
            .as_ref()
            .unwrap()
            .subscription_type,
        ExternalSubscriptionType::Recurring
    );
    assert_eq!(
        recurring.migrated_transaction_program,
        ExternalTransactionProgram::UserChoiceBilling
    );
    // The two programs spell their link types alike, in enums of their own.
    assert_eq!(
        offer_details.link_type,
        ExternalOfferLinkType::DigitalContentOffer
    );
    assert_eq!(
        offer_details.installed_app_category,
        ExternalOfferAppCategory::App
    );
    assert_eq!(
        link_details.link_type,
        ExternalContentLinkType::DigitalContentOffer
    );
    assert_eq!(
        link_details.external_app_category,
        ExternalContentAppCategory::App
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

    let order: Order = serde_json::from_value(full_order()).unwrap();
    let history = order.order_history.as_ref().unwrap();
    let details = order.line_items[0].subscription_details.as_ref().unwrap();
    let funded_phase = details.offer_phase_details.as_ref().unwrap();

    assert_eq!(order.state, OrderState::Pending);
    assert_eq!(order.sales_channel, SalesChannel::InApp);
    assert_eq!(
        history.refund_event.as_ref().unwrap().refund_reason,
        RefundReason::Other
    );
    assert_eq!(
        history.partial_refund_events[0].state,
        PartialRefundState::Pending
    );
    assert_eq!(details.offer_phase, OfferPhase::Base);
    assert_eq!(
        funded_phase
            .proration_period_details
            .as_ref()
            .unwrap()
            .original_offer_phase,
        OfferPhase::Base
    );

    let context: CancellationContext = serde_json::from_value(member(
        include_str!("fixtures/cancel_subscription_purchase_request.full.json"),
        "cancellationContext",
    ))
    .unwrap();

    assert_eq!(
        context.cancellation_type,
        CancellationType::UserRequestedStopRenewals
    );

    let review: OrdersReviewRefundRequest = serde_json::from_str(include_str!(
        "fixtures/orders_review_refund_request.full.json"
    ))
    .unwrap();
    let scheduled: SchedulePlanTransitionResponse = serde_json::from_str(include_str!(
        "fixtures/schedule_plan_transition_response.full.json"
    ))
    .unwrap();

    assert_eq!(review.refund_preference, RefundPreference::Decline);
    assert_eq!(
        scheduled
            .plan_transition_details
            .as_ref()
            .unwrap()
            .transition_info
            .as_ref()
            .unwrap()
            .transition_state,
        TransitionState::Scheduled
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
fn finds_the_account_of_a_purchase_or_of_the_expired_one_it_resubscribes() {
    let attached = json!({ "obfuscatedExternalAccountId": "account-1" });
    let expired = json!({
        "expiredPurchaseToken": "old-token",
        "expiredExternalAccountIdentifiers": { "obfuscatedExternalAccountId": "account-0" },
    });
    let account = |json: Value| {
        subscription(json)
            .account_identifiers()
            .and_then(|identifiers| identifiers.obfuscated_external_account_id.clone())
    };

    assert_eq!(
        account(json!({ "externalAccountIdentifiers": attached })).as_deref(),
        Some("account-1")
    );
    // A resubscription made in the Play Store carries those of the expired
    // subscription.
    assert_eq!(
        account(json!({ "outOfAppPurchaseContext": expired })).as_deref(),
        Some("account-0")
    );
    // Identifiers with nothing in them do not hide the expired ones.
    for nothing in [json!({}), json!({ "obfuscatedExternalAccountId": "" })] {
        assert_eq!(
            account(
                json!({ "externalAccountIdentifiers": nothing, "outOfAppPurchaseContext": expired })
            )
            .as_deref(),
            Some("account-0")
        );
    }
    assert_eq!(
        account(
            json!({ "externalAccountIdentifiers": attached, "outOfAppPurchaseContext": expired })
        )
        .as_deref(),
        Some("account-1")
    );
    assert!(subscription(json!({})).account_identifiers().is_none());
    assert!(
        subscription(
            json!({ "outOfAppPurchaseContext": { "expiredExternalAccountIdentifiers": {} } })
        )
        .account_identifiers()
        .is_none()
    );
}

#[test]
fn names_the_earlier_purchase_by_its_linked_or_its_expired_token() {
    let earlier = |json: Value| {
        subscription(json)
            .earlier_purchase_token()
            .map(str::to_owned)
    };
    let expired = json!({ "expiredPurchaseToken": "expired-token" });

    assert_eq!(
        earlier(json!({ "linkedPurchaseToken": "linked-token" })).as_deref(),
        Some("linked-token")
    );
    assert_eq!(
        earlier(json!({ "outOfAppPurchaseContext": expired })).as_deref(),
        Some("expired-token")
    );
    assert_eq!(
        earlier(
            json!({ "linkedPurchaseToken": "linked-token", "outOfAppPurchaseContext": expired })
        )
        .as_deref(),
        Some("linked-token")
    );
    assert_eq!(earlier(json!({})), None);
}

#[test]
fn names_the_replaced_purchase_only_once_the_replacement_took_effect() {
    let cases = [
        ("SUBSCRIPTION_STATE_ACTIVE", true),
        ("SUBSCRIPTION_STATE_IN_GRACE_PERIOD", true),
        ("SUBSCRIPTION_STATE_ON_HOLD", true),
        ("SUBSCRIPTION_STATE_PAUSED", true),
        ("SUBSCRIPTION_STATE_CANCELED", true),
        ("SUBSCRIPTION_STATE_EXPIRED", true),
        // Still waiting for its payment, or cancelled while it waited: the
        // old subscription goes on.
        ("SUBSCRIPTION_STATE_PENDING", false),
        ("SUBSCRIPTION_STATE_PENDING_PURCHASE_CANCELED", false),
        ("SUBSCRIPTION_STATE_UNSPECIFIED", false),
        ("SUBSCRIPTION_STATE_NOT_KNOWN_YET", false),
    ];

    for (state, replaced) in cases {
        let purchase = subscription(json!({
            "startTime": "2026-12-14T00:00:00Z",
            "subscriptionState": state,
            "linkedPurchaseToken": "old-token",
        }));
        let expected = replaced.then_some("old-token");
        assert_eq!(purchase.replaced_purchase_token(), expected, "{state}");
        // The earlier purchase still leads to the user.
        assert_eq!(
            purchase.earlier_purchase_token(),
            Some("old-token"),
            "{state}"
        );
    }
    let unlinked = subscription(json!({
        "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
        "outOfAppPurchaseContext": { "expiredPurchaseToken": "expired-token" },
    }));
    // An expired purchase is not replaced: it had ended.
    assert_eq!(unlinked.replaced_purchase_token(), None);
}

#[test]
fn a_change_with_a_declined_payment_gives_nothing_and_replaces_nothing() {
    // How Google Play answered for a top-up of a prepaid plan: as active with
    // the expiry time of the old purchase, and three seconds later as expired.
    for (state, expiry_time) in [
        ("SUBSCRIPTION_STATE_PENDING", "1970-01-01T00:00:00Z"),
        ("SUBSCRIPTION_STATE_ACTIVE", "2026-12-25T05:08:46.444Z"),
        ("SUBSCRIPTION_STATE_EXPIRED", "2026-12-25T05:06:24.824Z"),
    ] {
        let purchase = subscription(json!({
            "subscriptionState": state,
            "acknowledgementState": "ACKNOWLEDGEMENT_STATE_PENDING",
            "linkedPurchaseToken": "old-token",
            "lineItems": [{
                "productId": "premium",
                "expiryTime": expiry_time,
                "latestSuccessfulOrderId": "GPA.1",
                "prepaidPlan": {},
                "offerDetails": { "basePlanId": "prepaid-monthly" },
            }],
        }));
        let then = time("2026-12-25T05:06:20Z");

        assert!(!purchase.grants_access(), "{state}");
        assert!(!purchase.grants_access_at(then), "{state}");
        assert_eq!(purchase.items_granting_access().count(), 0, "{state}");
        assert!(!purchase.grants_access_to_at("premium", then), "{state}");
        assert!(!purchase.needs_acknowledgement(), "{state}");
        assert_eq!(purchase.replaced_purchase_token(), None, "{state}");
        assert_eq!(
            purchase.earlier_purchase_token(),
            Some("old-token"),
            "{state}"
        );
    }
}

#[test]
fn a_deferred_change_counts_without_a_start_time() {
    // Google's guide says that the time comes once the change takes effect.
    let purchase = subscription(json!({
        "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
        "acknowledgementState": "ACKNOWLEDGEMENT_STATE_PENDING",
        "linkedPurchaseToken": "old-token",
        "lineItems": [
            {
                "productId": "basic",
                "expiryTime": "2027-01-14T00:00:00Z",
                "latestSuccessfulOrderId": "GPA.1",
                "deferredItemReplacement": { "productId": "premium" },
            },
            { "productId": "premium" },
        ],
    }));
    let then = time("2026-12-25T00:00:00Z");

    assert!(purchase.grants_access_at(then));
    assert!(purchase.grants_access_to_at("basic", then));
    assert!(!purchase.grants_access_to_at("premium", then));
    assert!(purchase.needs_acknowledgement());
    assert_eq!(purchase.replaced_purchase_token(), Some("old-token"));
}

#[test]
fn items_grant_access_while_the_user_owns_them_and_they_have_not_expired() {
    let purchase = subscription(json!({
        "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
        "lineItems": [
            {
                "productId": "base",
                "expiryTime": "2026-07-01T00:00:00Z",
                "latestSuccessfulOrderId": "GPA.1",
            },
            {
                "productId": "addon",
                "expiryTime": "2026-07-01T00:00:00Z",
                "latestSuccessfulOrderId": "GPA.2",
            },
            // An add-on the user removed, past the end of its billing period.
            {
                "productId": "removed",
                "expiryTime": "2026-05-15T00:00:00Z",
                "latestSuccessfulOrderId": "GPA.3",
            },
            // The product that is to replace the base item later.
            { "productId": "next", "expiryTime": "2026-08-01T00:00:00Z" },
            {
                "productId": "no-order",
                "expiryTime": "2026-08-01T00:00:00Z",
                "latestSuccessfulOrderId": "",
            },
            { "productId": "undated", "latestSuccessfulOrderId": "GPA.4" },
        ],
    }));

    let products: Vec<_> = purchase
        .items_granting_access_at(time("2026-06-01T00:00:00Z"))
        .filter_map(|item| item.product_id.as_deref())
        .collect();
    assert_eq!(products, ["base", "addon"]);
    // An item gives no access from its expiry time on.
    assert_eq!(
        purchase
            .items_granting_access_at(time("2026-07-01T00:00:00Z"))
            .count(),
        0
    );
}

/// Google says that a purchase with a promo code has no order.
#[test]
fn items_without_an_order_grant_access_if_no_item_has_one() {
    let later = "2026-07-01T00:00:00Z";
    let promo = json!({ "productId": "base", "expiryTime": later });
    let ordered = json!({
        "productId": "addon", "expiryTime": later, "latestSuccessfulOrderId": "GPA.1",
    });
    // The product that is to replace the base item later.
    let next = json!({ "productId": "next" });
    let cases = [
        (vec![promo.clone()], vec!["base"]),
        (vec![promo.clone(), next], vec!["base"]),
        (vec![promo, ordered], vec!["addon"]),
    ];

    for (items, expected) in cases {
        for (state, gives_access) in [
            ("SUBSCRIPTION_STATE_ACTIVE", true),
            ("SUBSCRIPTION_STATE_IN_GRACE_PERIOD", true),
            ("SUBSCRIPTION_STATE_CANCELED", true),
            ("SUBSCRIPTION_STATE_PENDING", false),
            ("SUBSCRIPTION_STATE_ON_HOLD", false),
        ] {
            let purchase = subscription(json!({ "subscriptionState": state, "lineItems": items }));
            let granted = |now: &str| -> Vec<&str> {
                purchase
                    .items_granting_access_at(time(now))
                    .filter_map(|item| item.product_id.as_deref())
                    .collect()
            };

            let expected = if gives_access { &expected[..] } else { &[] };
            assert_eq!(granted("2026-06-01T00:00:00Z"), expected, "{state}");
            assert!(granted(later).is_empty(), "{state}");
        }
    }
}

#[test]
fn items_grant_access_only_while_the_subscription_does() {
    let now = time("2026-06-01T00:00:00Z");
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
        let purchase = subscription(json!({
            "subscriptionState": state,
            "lineItems": [{
                "productId": "base",
                "expiryTime": "2026-07-01T00:00:00Z",
                "latestSuccessfulOrderId": "GPA.1",
            }],
        }));
        let granted = purchase.items_granting_access_at(now).count();
        assert_eq!(granted, usize::from(expected), "{state}");
        assert_eq!(purchase.grants_access_at(now), expected, "{state}");
    }
}

#[test]
fn items_of_a_cancelled_subscription_keep_access_until_each_expires() {
    let purchase = subscription(json!({
        "subscriptionState": "SUBSCRIPTION_STATE_CANCELED",
        "lineItems": [
            {
                "productId": "base",
                "expiryTime": "2026-07-01T00:00:00Z",
                "latestSuccessfulOrderId": "GPA.1",
            },
            {
                "productId": "addon",
                "expiryTime": "2026-06-15T00:00:00Z",
                "latestSuccessfulOrderId": "GPA.2",
            },
        ],
    }));
    let granted = |now: &str| -> Vec<String> {
        purchase
            .items_granting_access_at(time(now))
            .filter_map(|item| item.product_id.clone())
            .collect()
    };

    assert_eq!(granted("2026-06-01T00:00:00Z"), ["base", "addon"]);
    assert_eq!(granted("2026-06-20T00:00:00Z"), ["base"]);
    assert!(granted("2026-07-02T00:00:00Z").is_empty());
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

#[test]
fn tells_whether_a_purchase_is_still_to_be_consumed() {
    let (pending, acknowledged) = (
        "ACKNOWLEDGEMENT_STATE_PENDING",
        "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED",
    );
    let (unconsumed, consumed) = (
        json!({ "consumptionState": "CONSUMPTION_STATE_YET_TO_BE_CONSUMED" }),
        json!({ "consumptionState": "CONSUMPTION_STATE_CONSUMED" }),
    );
    let cases = [
        ("PURCHASED", pending, &unconsumed, true),
        // The app has acknowledged it.
        ("PURCHASED", acknowledged, &unconsumed, true),
        ("PURCHASED", acknowledged, &consumed, false),
        ("PENDING", pending, &unconsumed, false),
        ("CANCELLED", acknowledged, &unconsumed, false),
        // It does not say whether it was consumed.
        ("PURCHASED", pending, &json!({}), true),
        ("PURCHASED", acknowledged, &json!({}), false),
        ("PURCHASED", pending, &Value::Null, true),
        ("PURCHASED", acknowledged, &Value::Null, false),
    ];

    for (state, acknowledgement, details, expected) in cases {
        let purchase = product(json!({
            "purchaseStateContext": { "purchaseState": state },
            "acknowledgementState": acknowledgement,
            "productLineItem": [{ "productId": "coins", "productOfferDetails": details }],
        }));

        let case = format!("{state} {acknowledgement} {details}");
        let needs_consumption = purchase.needs_consumption(|product_id| product_id == "coins");
        assert_eq!(needs_consumption, expected, "{case}");
        assert!(!purchase.needs_consumption(|_| false), "{case}");
    }
}

/// Google Play consumes the products of a purchase together.
#[test]
fn a_purchase_with_a_product_to_keep_is_not_to_be_consumed() {
    let purchase = |product_ids: &[Option<&str>]| {
        let item = |product_id| {
            json!({
                "productId": product_id,
                "productOfferDetails": { "consumptionState": "CONSUMPTION_STATE_YET_TO_BE_CONSUMED" },
            })
        };
        product(json!({
            "purchaseStateContext": { "purchaseState": "PURCHASED" },
            "acknowledgementState": "ACKNOWLEDGEMENT_STATE_PENDING",
            "productLineItem": product_ids.iter().map(item).collect::<Vec<_>>(),
        }))
    };
    let can_be_bought_again = |product_id: &str| product_id != "sword";

    let both = purchase(&[Some("coins"), Some("gems")]);
    assert!(both.needs_consumption(can_be_bought_again));
    for product_ids in [
        [Some("coins"), Some("sword")],
        [Some("sword"), Some("coins")],
    ] {
        let mixed = purchase(&product_ids);
        assert!(!mixed.needs_consumption(can_be_bought_again));
        assert!(mixed.needs_acknowledgement());
    }
    for product_ids in [&[][..], &[None], &[Some("coins"), None]] {
        assert!(!purchase(product_ids).needs_consumption(|_| true));
    }
}

fn voided_purchases(json: Value) -> VoidedPurchasesListResponse {
    serde_json::from_value(json).expect("the list should parse")
}

#[test]
fn parses_a_page_of_voided_purchases() {
    // The first entry writes its two codes as strings, as the sample in
    // Google's guide to the Voided Purchases API does.
    let page = voided_purchases(json!({
        "tokenPagination": { "nextPageToken": "next-page" },
        "voidedPurchases": [
            {
                "kind": "androidpublisher#voidedPurchase",
                "purchaseToken": "some-purchase-token",
                "purchaseTimeMillis": "1468825200000",
                "voidedTimeMillis": "1469430000000",
                "orderId": "some-order-id",
                "voidedSource": "0",
                "voidedReason": "4"
            },
            {
                "purchaseToken": "subscription-token",
                "orderId": "GPA.3333-4137-0319-36762..2",
                "voidedSource": 2,
                "voidedReason": 7,
                "voidedQuantity": 1
            }
        ]
    }));

    assert_eq!(page.next_page_token(), Some("next-page"));
    let [by_user, by_google] = &page.voided_purchases[..] else {
        panic!("two voided purchases should parse");
    };
    assert_eq!(
        by_user.purchase_token.as_deref(),
        Some("some-purchase-token")
    );
    assert_eq!(by_user.order_id.as_deref(), Some("some-order-id"));
    assert_eq!(
        by_user.purchase_time,
        Some(Timestamp::from_millisecond(1_468_825_200_000).unwrap())
    );
    assert_eq!(
        by_user.voided_time,
        Some(Timestamp::from_millisecond(1_469_430_000_000).unwrap())
    );
    assert_eq!(by_user.voided_source, VoidedSource::User);
    assert_eq!(by_user.voided_reason, VoidedReason::AccidentalPurchase);
    assert_eq!(by_user.voided_quantity, None);
    assert_eq!(by_google.voided_source, VoidedSource::Google);
    assert_eq!(by_google.voided_reason, VoidedReason::Chargeback);
    assert_eq!(by_google.voided_quantity, Some(1));
    assert_eq!(by_google.purchase_time, None);
}

#[test]
fn page_without_a_next_page_token_is_the_last() {
    assert_eq!(voided_purchases(json!({})).next_page_token(), None);
    assert_eq!(
        voided_purchases(json!({ "tokenPagination": { "previousPageToken": "previous-page" } }))
            .next_page_token(),
        None
    );
}

#[test]
fn voided_purchase_names_every_code_google_lists() {
    // The discovery document lists these in prose, not as an enum, so the
    // generated fixtures do not cover them.
    let reasons = [
        (0, VoidedReason::Other, "Other"),
        (1, VoidedReason::Remorse, "Remorse"),
        (2, VoidedReason::NotReceived, "Not_received"),
        (3, VoidedReason::Defective, "Defective"),
        (4, VoidedReason::AccidentalPurchase, "Accidental_purchase"),
        (5, VoidedReason::Fraud, "Fraud"),
        (6, VoidedReason::FriendlyFraud, "Friendly_fraud"),
        (7, VoidedReason::Chargeback, "Chargeback"),
        (
            8,
            VoidedReason::UnacknowledgedPurchase,
            "Unacknowledged_purchase",
        ),
    ];
    let sources = [
        (0, VoidedSource::User, "User"),
        (1, VoidedSource::Developer, "Developer"),
        (2, VoidedSource::Google, "Google"),
    ];

    for (code, reason, name) in reasons {
        assert_eq!(VoidedReason::from(code), reason);
        assert_eq!(reason.name(), Some(name));
    }
    for (code, source, name) in sources {
        assert_eq!(VoidedSource::from(code), source);
        assert_eq!(source.name(), Some(name));
    }
}

#[test]
fn voided_purchase_keeps_a_code_it_does_not_know() {
    let voided: VoidedPurchase =
        serde_json::from_value(json!({ "voidedReason": 99, "voidedSource": 3 })).unwrap();

    assert!(matches!(voided.voided_reason, VoidedReason::Unknown(_)));
    assert_eq!(voided.voided_reason.code(), 99);
    assert!(matches!(voided.voided_source, VoidedSource::Unknown(_)));
    assert_eq!(voided.voided_source.code(), 3);
    assert_eq!(
        serde_json::to_value(&voided).unwrap(),
        json!({ "voidedReason": 99, "voidedSource": 3 })
    );
}

#[test]
fn voided_purchase_reads_absent_codes_as_zero() {
    let voided: VoidedPurchase = serde_json::from_value(json!({})).unwrap();

    assert_eq!(voided, VoidedPurchase::default());
    assert_eq!(voided.voided_source, VoidedSource::User);
    assert_eq!(voided.voided_reason, VoidedReason::Other);
    assert_eq!(voided.purchase_time, None);
    assert_eq!(serde_json::to_value(&voided).unwrap(), json!({}));
}

#[test]
fn voided_purchase_reads_a_time_as_string_or_number_and_writes_a_string() {
    let voided: VoidedPurchase = serde_json::from_value(json!({
        "purchaseTimeMillis": 1500,
        "voidedTimeMillis": "2500"
    }))
    .unwrap();
    let without: VoidedPurchase =
        serde_json::from_value(json!({ "purchaseTimeMillis": null })).unwrap();

    assert_eq!(
        voided.purchase_time,
        Some(Timestamp::from_millisecond(1_500).unwrap())
    );
    assert_eq!(
        voided.voided_time,
        Some(Timestamp::from_millisecond(2_500).unwrap())
    );
    assert_eq!(
        serde_json::to_value(&voided).unwrap(),
        json!({ "purchaseTimeMillis": "1500", "voidedTimeMillis": "2500" })
    );
    assert_eq!(without.purchase_time, None);
}

#[test]
fn cancellation_context_is_written_the_way_the_api_takes_it() {
    let by_user = CancellationContext::new(CancellationType::UserRequestedStopRenewals);
    let by_developer = CancellationContext::new(CancellationType::DeveloperRequestedStopPayments)
        .with_etag("etag-1");

    assert_eq!(
        serde_json::to_value(&by_user).unwrap(),
        json!({ "cancellationType": "USER_REQUESTED_STOP_RENEWALS" })
    );
    assert_eq!(
        serde_json::to_value(&by_developer).unwrap(),
        json!({ "cancellationType": "DEVELOPER_REQUESTED_STOP_PAYMENTS", "etag": "etag-1" })
    );
}

#[test]
fn revocation_context_names_one_kind_of_refund() {
    let cases = [
        (
            RevocationContext::full_refund(),
            json!({ "fullRefund": {} }),
        ),
        (
            RevocationContext::prorated_refund(),
            json!({ "proratedRefund": {} }),
        ),
        (
            RevocationContext::item_based_refund("addon_01"),
            json!({ "itemBasedRefund": { "productId": "addon_01" } }),
        ),
        (
            RevocationContext::full_refund().with_etag("etag-1"),
            json!({ "fullRefund": {}, "etag": "etag-1" }),
        ),
    ];

    for (context, expected) in cases {
        assert_eq!(serde_json::to_value(&context).unwrap(), expected);
    }
}

fn deferral(duration: &str) -> Result<DeferralContext, serde_json::Error> {
    serde_json::from_value(json!({ "deferDuration": duration }))
}

#[test]
fn reads_a_deferral_duration_in_seconds_with_up_to_nine_fractional_digits() {
    for (text, expected) in [
        ("604800s", Duration::from_secs(604_800)),
        ("0s", Duration::ZERO),
        ("3.5s", Duration::from_millis(3_500)),
        ("3.500s", Duration::from_millis(3_500)),
        ("0.000001s", Duration::from_micros(1)),
        ("3.000000001s", Duration::new(3, 1)),
        ("18446744073709551615.999999999s", Duration::MAX),
    ] {
        assert_eq!(
            deferral(text).unwrap().defer_duration,
            Some(expected),
            "{text}"
        );
    }
}

#[test]
fn refuses_a_deferral_duration_that_is_not_one() {
    for text in [
        "",
        "s",
        "3",
        "3.5",
        "3.s",
        ".5s",
        "-3s",
        "+3s",
        "3 s",
        " 3s",
        "3s ",
        "3S",
        "1e3s",
        "3.0000000001s",
        "18446744073709551616s",
    ] {
        assert!(deferral(text).is_err(), "{text:?}");
    }
    assert!(serde_json::from_value::<DeferralContext>(json!({ "deferDuration": 3 })).is_err());
}

#[test]
fn writes_a_deferral_duration_the_way_google_does() {
    // In seconds, with no fractional digits or with three, six or nine.
    for (duration, written) in [
        (Duration::from_secs(604_800), "604800s"),
        (Duration::ZERO, "0s"),
        (Duration::from_millis(3_500), "3.500s"),
        (Duration::from_millis(42_670), "42.670s"),
        (Duration::from_micros(1), "0.000001s"),
        (Duration::new(3, 1), "3.000000001s"),
    ] {
        let context = DeferralContext::new(duration, "etag-1");

        assert_eq!(
            serde_json::to_value(&context).unwrap(),
            json!({ "deferDuration": written, "etag": "etag-1" }),
            "{duration:?}"
        );
    }
}

#[test]
fn deferral_is_a_dry_run_only_when_asked_to_be() {
    let a_week = Duration::from_secs(604_800);
    let for_real = DeferralContext::new(a_week, "etag-1");
    let dry_run = for_real.clone().dry_run();
    let absent: DeferralContext = serde_json::from_value(json!({})).unwrap();

    assert!(!for_real.validate_only);
    assert_eq!(
        serde_json::to_value(&dry_run).unwrap(),
        json!({ "deferDuration": "604800s", "etag": "etag-1", "validateOnly": true })
    );
    assert_eq!(absent, DeferralContext::default());
    assert_eq!(absent.defer_duration, None);
    assert_eq!(serde_json::to_value(&absent).unwrap(), json!({}));
}

#[test]
fn plan_transition_request_names_one_mode() {
    let earliest = time("2027-03-01T00:00:00Z");
    let tentative = SchedulePlanTransitionRequest::tentative("student_plan", earliest);
    let definite =
        SchedulePlanTransitionRequest::definite("student_plan", earliest).with_etag("etag-1");

    assert_eq!(
        serde_json::to_value(&tentative).unwrap(),
        json!({
            "productId": "student_plan",
            "earliestTransitionEffectiveTime": "2027-03-01T00:00:00Z",
            "tentativeTransition": {}
        })
    );
    assert_eq!(
        serde_json::to_value(&definite).unwrap(),
        json!({
            "productId": "student_plan",
            "earliestTransitionEffectiveTime": "2027-03-01T00:00:00Z",
            "definiteTransition": {},
            "etag": "etag-1"
        })
    );
}

#[test]
fn plan_transition_is_cancelled_by_product_id() {
    let plain = CancelPlanTransitionRequest::new("student_plan");
    let guarded = plain.clone().with_etag("etag-1");

    assert_eq!(
        serde_json::to_value(&plain).unwrap(),
        json!({ "productId": "student_plan" })
    );
    assert_eq!(
        serde_json::to_value(&guarded).unwrap(),
        json!({ "productId": "student_plan", "etag": "etag-1" })
    );
}

#[test]
fn tells_which_product_a_subscription_gives_access_to() {
    let item = |product: &str, order: &str, expiry: &str| {
        serde_json::json!({
            "productId": product, "latestSuccessfulOrderId": order, "expiryTime": expiry,
        })
    };
    let later = "2199-01-01T00:00:00Z";
    let purchase = |state: &str, items: Vec<serde_json::Value>| -> SubscriptionPurchaseV2 {
        serde_json::from_value(serde_json::json!({
            "subscriptionState": state, "lineItems": items,
        }))
        .unwrap()
    };

    let basic = purchase(
        "SUBSCRIPTION_STATE_ACTIVE",
        vec![item("basic", "GPA.1", later)],
    );
    assert!(basic.grants_access());
    assert!(basic.grants_access_to("basic"));
    assert!(!basic.grants_access_to("premium"));

    // A change to a dearer product that is not the user's yet.
    let deferred = purchase(
        "SUBSCRIPTION_STATE_ACTIVE",
        vec![item("basic", "GPA.1", later), item("premium", "", later)],
    );
    assert!(deferred.grants_access_to("basic"));
    assert!(!deferred.grants_access_to("premium"));

    let expired_add_on = purchase(
        "SUBSCRIPTION_STATE_ACTIVE",
        vec![
            item("basic", "GPA.1", later),
            item("add_on", "GPA.2", "2020-01-01T00:00:00Z"),
        ],
    );
    assert!(expired_add_on.grants_access_to("basic"));
    assert!(!expired_add_on.grants_access_to("add_on"));

    let on_hold = purchase(
        "SUBSCRIPTION_STATE_ON_HOLD",
        vec![item("basic", "GPA.1", later)],
    );
    assert!(!on_hold.grants_access_to("basic"));

    // The clock of the server is past the expiry time, and Google Play still
    // calls the subscription active: the item that expires last goes on.
    let earlier = "2020-01-01T00:00:00Z";
    let just_past = "2020-02-01T00:00:00Z";
    for (state, goes_on) in [
        ("SUBSCRIPTION_STATE_ACTIVE", true),
        ("SUBSCRIPTION_STATE_IN_GRACE_PERIOD", true),
        ("SUBSCRIPTION_STATE_CANCELED", false),
    ] {
        let renewing = purchase(
            state,
            vec![
                item("basic", "GPA.1", just_past),
                item("add_on", "GPA.2", earlier),
            ],
        );
        assert_eq!(renewing.grants_access(), goes_on, "{state}");
        assert_eq!(renewing.grants_access_to("basic"), goes_on, "{state}");
        assert!(!renewing.grants_access_to("add_on"), "{state}");
    }

    // The item that expires last is not the user's, so it says nothing about
    // the other one.
    let deferred = purchase(
        "SUBSCRIPTION_STATE_ACTIVE",
        vec![item("basic", "GPA.1", earlier), item("premium", "", later)],
    );
    assert!(!deferred.grants_access_to("basic"));
    assert!(!deferred.grants_access_to("premium"));

    // Nor can an item be the last when another does not say when it expires.
    let mut without_expiry = item("basic", "GPA.1", later);
    without_expiry["expiryTime"].take();
    let unknown = purchase(
        "SUBSCRIPTION_STATE_ACTIVE",
        vec![without_expiry, item("add_on", "GPA.2", earlier)],
    );
    assert!(!unknown.grants_access_to("add_on"));
    assert!(!unknown.grants_access_to("basic"));
}

#[test]
fn lists_the_items_that_give_access_now_by_the_state_and_the_clock() {
    let item = |product: &str, order: &str, expiry: &str| json!({ "productId": product, "latestSuccessfulOrderId": order, "expiryTime": expiry });
    let products = |state: &str, items: &[Value]| -> Vec<String> {
        subscription(json!({ "subscriptionState": state, "lineItems": items }))
            .items_granting_access()
            .filter_map(|item| item.product_id.clone())
            .collect()
    };
    let (earlier, past) = ("2020-01-01T00:00:00Z", "2020-02-01T00:00:00Z");
    let later = "2199-01-01T00:00:00Z";

    let running = [
        item("base", "GPA.1", later),
        item("add_on", "GPA.2", later),
        item("removed", "GPA.3", past),
        item("next", "", later),
    ];
    // The clock is past every expiry time.
    let renewing = [
        item("base", "GPA.1", past),
        item("add_on", "GPA.2", past),
        item("removed", "GPA.3", earlier),
        item("next", "", past),
    ];
    for state in [
        "SUBSCRIPTION_STATE_ACTIVE",
        "SUBSCRIPTION_STATE_IN_GRACE_PERIOD",
    ] {
        assert_eq!(products(state, &running), ["base", "add_on"], "{state}");
        assert_eq!(products(state, &renewing), ["base", "add_on"], "{state}");
    }
    let canceled = "SUBSCRIPTION_STATE_CANCELED";
    assert_eq!(products(canceled, &running), ["base", "add_on"]);
    assert!(products(canceled, &renewing).is_empty());
    for state in [
        "SUBSCRIPTION_STATE_PENDING",
        "SUBSCRIPTION_STATE_PAUSED",
        "SUBSCRIPTION_STATE_ON_HOLD",
        "SUBSCRIPTION_STATE_EXPIRED",
        "SUBSCRIPTION_STATE_NOT_KNOWN_YET",
    ] {
        assert!(products(state, &running).is_empty(), "{state}");
    }
}

/// What Google Play answered for some seconds once the old item had expired.
#[test]
fn an_item_gives_access_until_a_deferred_change_has_replaced_it() {
    let mut purchase = subscription(json!({
        "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
        "lineItems": [
            {
                "productId": "premium",
                "autoRenewingPlan": {
                    "recurringPrice": { "currencyCode": "KRW", "units": "1000" },
                },
                "offerDetails": { "basePlanId": "monthly" },
            },
            {
                "productId": "pro",
                "expiryTime": "2020-01-01T00:00:00Z",
                "autoRenewingPlan": {},
                "deferredItemReplacement": { "productId": "premium" },
                "latestSuccessfulOrderId": "GPA.1",
            },
        ],
    }));
    let given = |purchase: &SubscriptionPurchaseV2| {
        ["premium", "pro"].map(|product| purchase.grants_access_to(product))
    };

    let mut unmarked = purchase.clone();
    unmarked.line_items[1].deferred_item_replacement = None;
    // Google says that a purchase with a promo code has no order.
    let mut without_an_order = purchase.clone();
    without_an_order.line_items[1].latest_successful_order_id = None;
    for purchase in [&purchase, &unmarked, &without_an_order] {
        assert_eq!(given(purchase), [false, true]);
    }

    // Nothing says that this item without an expiry time is not the last.
    for product_id in [None, Some(String::new())] {
        let mut nameless = purchase.clone();
        nameless.line_items[0].product_id = product_id.clone();
        nameless.line_items[0].latest_successful_order_id = Some("GPA.2".to_owned());
        let next = &mut nameless.line_items[1].deferred_item_replacement;
        next.get_or_insert_default().product_id = product_id;
        assert_eq!(given(&nameless), [false, false]);
    }

    purchase.line_items[0].expiry_time = Some(time("2199-01-01T00:00:00Z"));
    purchase.line_items[0].latest_successful_order_id = Some("GPA.2".to_owned());
    assert_eq!(given(&purchase), [true, false]);
}

#[test]
fn tells_which_product_a_subscription_gives_access_to_at_a_time() {
    let purchase = subscription(json!({
        "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
        "lineItems": [
            {
                "productId": "base",
                "expiryTime": "2020-07-01T00:00:00Z",
                "latestSuccessfulOrderId": "GPA.1",
            },
            {
                "productId": "add_on",
                "expiryTime": "2020-06-15T00:00:00Z",
                "latestSuccessfulOrderId": "GPA.2",
            },
            // The product that is to replace the base item later.
            { "productId": "next", "expiryTime": "2020-07-01T00:00:00Z" },
        ],
    }));
    let given = |now: &str| {
        ["base", "add_on", "next"].map(|product| purchase.grants_access_to_at(product, time(now)))
    };

    assert_eq!(given("2020-06-01T00:00:00Z"), [true, true, false]);
    assert_eq!(given("2020-06-20T00:00:00Z"), [true, false, false]);
    // The time decides, although the purchase was active when it was fetched.
    assert_eq!(given("2020-07-01T00:00:00Z"), [false, false, false]);
    assert!(purchase.grants_access_to("base"));
}
