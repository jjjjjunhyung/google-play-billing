//! Parsing of real-time developer notifications, checked against the samples
//! in Google's RTDN reference and Pub/Sub push documentation.

use std::collections::BTreeMap;
use std::error::Error as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use google_play_billing::Timestamp;
use google_play_billing::rtdn::{
    DeveloperNotification, Notification, OneTimeProductNotificationType, ParseError, PushEnvelope,
    RefundReason, SubscriptionNotificationType, VoidedProductType, VoidedRefundType,
};
use serde_json::{Value, json};

const SUBSCRIPTION_PURCHASED: &str = r#"{
  "version": "1.0",
  "packageName": "com.some.thing",
  "eventTimeMillis": "1503349566168",
  "subscriptionNotification": {
    "version": "1.0",
    "notificationType": 4,
    "purchaseToken": "PURCHASE_TOKEN"
  }
}"#;

fn parse(json: &str) -> DeveloperNotification {
    json.parse().expect("notification should parse")
}

#[test]
fn parses_subscription_notification() {
    let notification = parse(SUBSCRIPTION_PURCHASED);

    assert_eq!(notification.version, "1.0");
    assert_eq!(notification.package_name, "com.some.thing");
    assert_eq!(
        notification.event_time,
        Timestamp::from_millisecond(1_503_349_566_168).unwrap()
    );
    let Notification::Subscription(subscription) = &notification.payload else {
        panic!("expected a subscription notification: {notification:?}");
    };
    assert_eq!(subscription.version, "1.0");
    assert_eq!(
        subscription.notification_type,
        SubscriptionNotificationType::Purchased
    );
    assert_eq!(subscription.purchase_token, "PURCHASE_TOKEN");
    assert_eq!(subscription.subscription_id, None);
    assert_eq!(notification.purchase_token(), Some("PURCHASE_TOKEN"));
}

#[test]
fn keeps_subscription_id_when_present() {
    let notification = parse(
        r#"{
          "version": "1.0",
          "packageName": "com.some.thing",
          "eventTimeMillis": "1503349566168",
          "subscriptionNotification": {
            "version": "1.0",
            "notificationType": 2,
            "purchaseToken": "PURCHASE_TOKEN",
            "subscriptionId": "monthly001"
          }
        }"#,
    );

    let Notification::Subscription(subscription) = notification.payload else {
        panic!("expected a subscription notification");
    };
    assert_eq!(subscription.subscription_id.as_deref(), Some("monthly001"));
    assert_eq!(
        subscription.notification_type,
        SubscriptionNotificationType::Renewed
    );
}

#[test]
fn parses_one_time_product_notification() {
    let notification = parse(
        r#"{
          "version": "1.0",
          "packageName": "com.some.thing",
          "eventTimeMillis": "1503349566168",
          "oneTimeProductNotification": {
            "version": "1.0",
            "notificationType": 1,
            "purchaseToken": "PURCHASE_TOKEN",
            "sku": "my.sku"
          }
        }"#,
    );

    let Notification::OneTimeProduct(product) = &notification.payload else {
        panic!("expected a one-time product notification: {notification:?}");
    };
    assert_eq!(
        product.notification_type,
        OneTimeProductNotificationType::Purchased
    );
    assert_eq!(product.purchase_token, "PURCHASE_TOKEN");
    assert_eq!(product.sku.as_deref(), Some("my.sku"));
    assert_eq!(notification.purchase_token(), Some("PURCHASE_TOKEN"));
}

#[test]
fn parses_the_notification_of_a_reward() {
    let notification = parse(
        r#"{
          "version": "1.0",
          "packageName": "com.some.thing",
          "eventTimeMillis": "1503349566168",
          "oneTimeProductNotification": {
            "version": "1.0",
            "notificationType": 3,
            "purchaseToken": "PURCHASE_TOKEN",
            "sku": "my.sku"
          }
        }"#,
    );

    let Notification::OneTimeProduct(product) = &notification.payload else {
        panic!("expected a one-time product notification: {notification:?}");
    };
    assert_eq!(
        product.notification_type,
        OneTimeProductNotificationType::Rewarded
    );
}

#[test]
fn parses_voided_purchase_notification() {
    let notification = parse(
        r#"{
          "version": "1.0",
          "packageName": "com.some.app",
          "eventTimeMillis": "1503349566168",
          "voidedPurchaseNotification": {
            "purchaseToken": "PURCHASE_TOKEN",
            "orderId": "GS.0000-0000-0000",
            "productType": 1,
            "refundType": 1
          }
        }"#,
    );

    let Notification::VoidedPurchase(voided) = &notification.payload else {
        panic!("expected a voided purchase notification: {notification:?}");
    };
    assert_eq!(voided.purchase_token, "PURCHASE_TOKEN");
    assert_eq!(voided.order_id.as_deref(), Some("GS.0000-0000-0000"));
    assert_eq!(voided.product_type, VoidedProductType::Subscription);
    assert_eq!(voided.refund_type, VoidedRefundType::FullRefund);
    assert_eq!(notification.purchase_token(), Some("PURCHASE_TOKEN"));
}

#[test]
fn voided_purchase_without_order_id_has_none() {
    let notification = parse(
        r#"{
          "version": "1.0",
          "packageName": "com.some.app",
          "eventTimeMillis": "1503349566168",
          "voidedPurchaseNotification": {
            "purchaseToken": "PURCHASE_TOKEN",
            "productType": 2,
            "refundType": 2
          }
        }"#,
    );

    let Notification::VoidedPurchase(voided) = notification.payload else {
        panic!("expected a voided purchase notification");
    };
    assert_eq!(voided.order_id, None);
    assert_eq!(voided.product_type, VoidedProductType::OneTime);
    assert_eq!(
        voided.refund_type,
        VoidedRefundType::QuantityBasedPartialRefund
    );
}

#[test]
fn parses_pending_refund_review_notification() {
    let notification = parse(
        r#"{
          "version": "1.0",
          "packageName": "com.some.thing",
          "eventTimeMillis": "1503350156918",
          "pendingRefundReviewNotification": {
            "version": "1.0",
            "pendingRefundToken": "example-token",
            "orderId": "GPA.1234-5678-9012-34567",
            "refundReason": 7,
            "obfuscatedAccountId": "user-account-id",
            "obfuscatedProfileId": "user-profile-id"
          }
        }"#,
    );

    let Notification::PendingRefundReview(review) = &notification.payload else {
        panic!("expected a pending refund review notification: {notification:?}");
    };
    assert_eq!(review.pending_refund_token, "example-token");
    assert_eq!(review.order_id.as_deref(), Some("GPA.1234-5678-9012-34567"));
    assert_eq!(review.refund_reason, RefundReason::Chargeback);
    assert_eq!(
        review.obfuscated_account_id.as_deref(),
        Some("user-account-id")
    );
    assert_eq!(
        review.obfuscated_profile_id.as_deref(),
        Some("user-profile-id")
    );
    assert_eq!(notification.purchase_token(), None);
}

#[test]
fn parses_test_notification() {
    let notification = parse(
        r#"{
          "version": "1.0",
          "packageName": "com.some.thing",
          "eventTimeMillis": "1503350156918",
          "testNotification": { "version": "1.0" }
        }"#,
    );

    let Notification::Test(test) = &notification.payload else {
        panic!("expected a test notification: {notification:?}");
    };
    assert_eq!(test.version, "1.0");
    assert_eq!(notification.purchase_token(), None);
}

#[test]
fn accepts_event_time_as_number() {
    let notification = parse(
        r#"{
          "version": "1.0",
          "packageName": "com.some.thing",
          "eventTimeMillis": 1503350156918,
          "testNotification": { "version": "1.0" }
        }"#,
    );

    assert_eq!(notification.event_time.as_millisecond(), 1_503_350_156_918);
}

#[test]
fn rejects_number_that_is_not_written_as_an_integer() {
    for number in ["1503350156918.5", "1.503350156918E12", "4.0"] {
        let error = format!(
            r#"{{ "packageName": "com.some.thing", "eventTimeMillis": {number}, "testNotification": {{}} }}"#
        )
        .parse::<DeveloperNotification>()
        .unwrap_err();

        assert!(
            matches!(error, ParseError::Notification(_)),
            "{number}: {error:?}"
        );
    }
}

#[test]
fn rejects_type_code_with_a_fraction_the_parser_would_round() {
    let error = r#"{
          "packageName": "com.some.thing",
          "eventTimeMillis": "1503349566168",
          "subscriptionNotification": {
            "notificationType": 4.00000000000000001,
            "purchaseToken": "PURCHASE_TOKEN"
          }
        }"#
    .parse::<DeveloperNotification>()
    .unwrap_err();

    assert!(matches!(error, ParseError::Notification(_)), "{error:?}");
}

#[test]
fn accepts_type_code_as_string() {
    let notification = parse(
        r#"{
          "packageName": "com.some.thing",
          "eventTimeMillis": "1503349566168",
          "subscriptionNotification": { "notificationType": "13", "purchaseToken": "TOKEN" }
        }"#,
    );

    let Notification::Subscription(subscription) = notification.payload else {
        panic!("expected a subscription notification");
    };
    assert_eq!(
        subscription.notification_type,
        SubscriptionNotificationType::Expired
    );
    assert_eq!(subscription.version, "");
}

#[test]
fn keeps_unknown_type_code() {
    let notification = parse(
        r#"{
          "version": "1.0",
          "packageName": "com.some.thing",
          "eventTimeMillis": "1503349566168",
          "subscriptionNotification": {
            "version": "1.0",
            "notificationType": 99,
            "purchaseToken": "PURCHASE_TOKEN"
          }
        }"#,
    );

    let Notification::Subscription(subscription) = &notification.payload else {
        panic!("expected a subscription notification");
    };
    let kind = subscription.notification_type;
    assert!(matches!(kind, SubscriptionNotificationType::Unknown(_)));
    assert_eq!(kind, SubscriptionNotificationType::from(99));
    assert_eq!(kind.code(), 99);
    assert_eq!(kind.name(), None);
    assert_eq!(kind.to_string(), "UNKNOWN(99)");
    assert_eq!(serde_json::to_value(kind).unwrap(), json!(99));
}

#[test]
fn missing_type_code_reads_as_code_zero() {
    let notification = parse(
        r#"{
          "packageName": "com.some.thing",
          "eventTimeMillis": "1503349566168",
          "oneTimeProductNotification": { "purchaseToken": "TOKEN" }
        }"#,
    );

    let Notification::OneTimeProduct(product) = notification.payload else {
        panic!("expected a one-time product notification");
    };
    assert_eq!(
        product.notification_type,
        OneTimeProductNotificationType::from(0)
    );
    assert_eq!(product.notification_type.name(), None);
    assert_eq!(product.sku, None);
}

#[test]
fn keeps_unknown_notification_kind() {
    let notification = parse(
        r#"{
          "version": "1.0",
          "packageName": "com.some.thing",
          "eventTimeMillis": "1503349566168",
          "somethingNewNotification": { "version": "1.0", "value": 3 }
        }"#,
    );

    let Notification::Unknown(unknown) = &notification.payload else {
        panic!("expected an unknown notification: {notification:?}");
    };
    assert_eq!(
        unknown.members().get("somethingNewNotification"),
        Some(&json!({ "version": "1.0", "value": 3 }))
    );
    assert_eq!(unknown.members().len(), 1);
    assert_eq!(notification.purchase_token(), None);
}

#[test]
fn keeps_an_unknown_notification_kind_as_it_was_written() {
    // The key `serde_json` reads as a raw value when its `raw_value` feature
    // is on, which this crate leaves off: the object stays what it was.
    let notification = parse(
        r#"{
          "packageName": "com.some.thing",
          "eventTimeMillis": "0",
          "newNotification": { "$serde_json::private::RawValue": "null" }
        }"#,
    );

    let Notification::Unknown(unknown) = &notification.payload else {
        panic!("expected an unknown notification: {notification:?}");
    };
    assert_eq!(
        unknown.members().get("newNotification"),
        Some(&json!({ "$serde_json::private::RawValue": "null" }))
    );
}

/// The discovery document says nothing about the notifications, so the codes
/// are held against Google's reference of them: each type names the same ones,
/// no more and no fewer.
#[test]
fn names_the_codes_of_googles_reference() {
    type NameOf = fn(i32) -> Option<&'static str>;
    // What the names of the codes of each type begin with.
    let types: [(&str, NameOf); 5] = [
        ("SUBSCRIPTION_", |code| {
            SubscriptionNotificationType::from(code).name()
        }),
        ("ONE_TIME_PRODUCT_", |code| {
            OneTimeProductNotificationType::from(code).name()
        }),
        ("PRODUCT_TYPE_", |code| VoidedProductType::from(code).name()),
        ("REFUND_TYPE_", |code| VoidedRefundType::from(code).name()),
        ("CHARGEBACK", |code| RefundReason::from(code).name()),
    ];
    let mut documented: BTreeMap<&str, i32> =
        serde_json::from_str(include_str!("fixtures/rtdn_codes.json")).unwrap();

    for (beginning, name_of) in types {
        let named: BTreeMap<&str, i32> = (0..100)
            .filter_map(|code| Some((name_of(code)?, code)))
            .collect();
        let of_type: BTreeMap<&str, i32> = documented
            .iter()
            .filter(|(name, _)| name.starts_with(beginning))
            .map(|(name, code)| (*name, *code))
            .collect();
        assert_eq!(named, of_type);
        documented.retain(|name, _| !name.starts_with(beginning));
    }

    assert!(documented.is_empty(), "of no type: {documented:?}");
}

#[test]
fn knows_every_documented_subscription_type() {
    let documented = [
        (1, "SUBSCRIPTION_RECOVERED"),
        (2, "SUBSCRIPTION_RENEWED"),
        (3, "SUBSCRIPTION_CANCELED"),
        (4, "SUBSCRIPTION_PURCHASED"),
        (5, "SUBSCRIPTION_ON_HOLD"),
        (6, "SUBSCRIPTION_IN_GRACE_PERIOD"),
        (7, "SUBSCRIPTION_RESTARTED"),
        (8, "SUBSCRIPTION_PRICE_CHANGE_CONFIRMED"),
        (9, "SUBSCRIPTION_DEFERRED"),
        (10, "SUBSCRIPTION_PAUSED"),
        (11, "SUBSCRIPTION_PAUSE_SCHEDULE_CHANGED"),
        (12, "SUBSCRIPTION_REVOKED"),
        (13, "SUBSCRIPTION_EXPIRED"),
        (17, "SUBSCRIPTION_ITEMS_CHANGED"),
        (18, "SUBSCRIPTION_CANCELLATION_SCHEDULED"),
        (19, "SUBSCRIPTION_PRICE_CHANGE_UPDATED"),
        (20, "SUBSCRIPTION_PENDING_PURCHASE_CANCELED"),
        (21, "SUBSCRIPTION_PLAN_TRANSITION_UPDATED"),
        (22, "SUBSCRIPTION_PRICE_STEP_UP_CONSENT_UPDATED"),
    ];

    for (code, name) in documented {
        let kind = SubscriptionNotificationType::from(code);
        assert_eq!(kind.name(), Some(name), "code {code}");
        assert_eq!(kind.code(), code);
        assert_eq!(kind.to_string(), name);
    }
    for code in [0, 14, 15, 16, 23] {
        let kind = SubscriptionNotificationType::from(code);
        assert!(matches!(kind, SubscriptionNotificationType::Unknown(_)));
        assert_eq!(kind.code(), code);
    }
}

#[test]
fn serializes_back_to_the_wire_format() {
    let notification = parse(SUBSCRIPTION_PURCHASED);

    let value = serde_json::to_value(&notification).unwrap();

    assert_eq!(
        value,
        json!({
            "version": "1.0",
            "packageName": "com.some.thing",
            "eventTimeMillis": "1503349566168",
            "subscriptionNotification": {
                "version": "1.0",
                "notificationType": 4,
                "purchaseToken": "PURCHASE_TOKEN"
            }
        })
    );
    let again: DeveloperNotification = serde_json::from_value(value).unwrap();
    assert_eq!(again, notification);
}

#[test]
fn unknown_kind_survives_a_round_trip() {
    let json = json!({
        "version": "1.0",
        "packageName": "com.some.thing",
        "eventTimeMillis": "1503349566168",
        "somethingNewNotification": { "value": 3 }
    });
    let notification: DeveloperNotification = serde_json::from_value(json.clone()).unwrap();

    assert_eq!(serde_json::to_value(&notification).unwrap(), json);
}

#[test]
fn rejects_notification_without_package_name() {
    let error = r#"{ "version": "1.0", "eventTimeMillis": "1503349566168" }"#
        .parse::<DeveloperNotification>()
        .unwrap_err();

    assert!(matches!(error, ParseError::Notification(_)), "{error:?}");
    assert!(error.source().is_some());
}

#[test]
fn rejects_event_time_that_is_not_a_number() {
    let error = r#"{ "packageName": "com.some.thing", "eventTimeMillis": "yesterday" }"#
        .parse::<DeveloperNotification>()
        .unwrap_err();

    assert!(matches!(error, ParseError::Notification(_)), "{error:?}");
}

#[test]
fn rejects_event_time_beyond_what_a_timestamp_holds() {
    // The latest time a `Timestamp` holds is in the year 9999.
    for millis in ["253402300800000", "9223372036854775807"] {
        let error =
            format!(r#"{{ "packageName": "com.some.thing", "eventTimeMillis": "{millis}" }}"#)
                .parse::<DeveloperNotification>()
                .unwrap_err();

        assert!(matches!(error, ParseError::Notification(_)), "{error:?}");
    }
}

#[test]
fn reads_event_time_before_1970() {
    let notification = parse(
        r#"{
          "version": "1.0",
          "packageName": "com.some.thing",
          "eventTimeMillis": "-1",
          "testNotification": { "version": "1.0" }
        }"#,
    );

    assert_eq!(notification.event_time.as_millisecond(), -1);
}

#[test]
fn writes_event_time_rounded_down_to_the_millisecond() {
    let mut notification = parse(
        r#"{
          "version": "1.0",
          "packageName": "com.some.thing",
          "eventTimeMillis": "1503349566168",
          "testNotification": { "version": "1.0" }
        }"#,
    );

    for (nanoseconds, written) in [
        (1_503_349_566_168_999_999, "1503349566168"),
        (999_999, "0"),
        // One nanosecond before 1970 lies in the millisecond before it.
        (-1, "-1"),
        (-1_000_000, "-1"),
        (-1_000_001, "-2"),
    ] {
        notification.event_time = Timestamp::from_nanosecond(nanoseconds).unwrap();

        let json = serde_json::to_value(&notification).unwrap();

        assert_eq!(json["eventTimeMillis"], written, "{nanoseconds}");
    }
}

fn push_body(data: &str) -> String {
    format!(
        r#"{{
          "deliveryAttempt": 5,
          "message": {{
            "attributes": {{ "key": "value" }},
            "data": "{data}",
            "messageId": "2070443601311540",
            "message_id": "2070443601311540",
            "orderingKey": "key",
            "publishTime": "2021-02-26T19:13:55.749Z",
            "publish_time": "2021-02-26T19:13:55.749Z"
          }},
          "subscription": "projects/myproject/subscriptions/mysubscription"
        }}"#
    )
}

#[test]
fn parses_push_envelope_with_every_documented_member() {
    let body = push_body(&STANDARD.encode(SUBSCRIPTION_PURCHASED));

    let envelope = PushEnvelope::from_slice(body.as_bytes()).unwrap();

    assert_eq!(envelope.delivery_attempt, Some(5));
    assert_eq!(
        envelope.subscription.as_deref(),
        Some("projects/myproject/subscriptions/mysubscription")
    );
    assert_eq!(envelope.message.message_id, "2070443601311540");
    assert_eq!(
        envelope.message.publish_time,
        // 2021-02-26T19:13:55.749Z
        Some(Timestamp::from_millisecond(1_614_366_835_749).unwrap())
    );
    assert_eq!(envelope.message.ordering_key.as_deref(), Some("key"));
    assert_eq!(
        envelope.message.attributes.get("key").map(String::as_str),
        Some("value")
    );
    assert_eq!(
        envelope.notification().unwrap(),
        parse(SUBSCRIPTION_PURCHASED)
    );
}

#[test]
fn parses_push_envelope_with_minimum_members() {
    let body = format!(
        r#"{{ "message": {{ "data": "{}", "messageId": "136969346945" }} }}"#,
        STANDARD.encode(SUBSCRIPTION_PURCHASED)
    );

    let envelope: PushEnvelope = body.parse().unwrap();

    assert_eq!(envelope.message.message_id, "136969346945");
    assert_eq!(envelope.message.publish_time, None);
    assert_eq!(envelope.subscription, None);
    assert_eq!(envelope.delivery_attempt, None);
    assert!(envelope.message.attributes.is_empty());
    assert!(envelope.notification().is_ok());
}

#[test]
fn reads_snake_case_only_message_id() {
    let body = r#"{ "message": { "data": "", "message_id": "42", "publish_time": "2021-02-26T19:13:55Z" } }"#;

    let envelope: PushEnvelope = body.parse().unwrap();

    assert_eq!(envelope.message.message_id, "42");
    assert!(envelope.message.publish_time.is_some());
}

#[test]
fn rejects_envelope_without_message_id() {
    for message in [
        r#"{ "data": "" }"#,
        r#"{ "data": "", "messageId": "", "message_id": "" }"#,
    ] {
        let body = format!(r#"{{ "message": {message} }}"#);

        let error = PushEnvelope::from_slice(body.as_bytes()).unwrap_err();

        assert!(matches!(error, ParseError::Envelope(_)), "{error:?}");
        let cause = error.source().expect("the cause is kept").to_string();
        assert!(cause.contains("no message ID"), "{cause}");
    }
}

#[test]
fn rejects_body_that_is_not_an_envelope() {
    let error = PushEnvelope::from_slice(br#"{ "hello": "world" }"#).unwrap_err();

    assert!(matches!(error, ParseError::Envelope(_)), "{error:?}");
    assert_eq!(error.to_string(), "invalid Pub/Sub push envelope");
    assert!(error.source().is_some());
}

/// Everything an error says: its message, its `Debug` output and the messages
/// of its causes.
fn all_text(error: &ParseError) -> String {
    let mut text = format!("{error}\n{error:?}");
    let mut cause = error.source();
    while let Some(inner) = cause {
        text.push('\n');
        text.push_str(&inner.to_string());
        cause = inner.source();
    }
    text
}

/// The JSON pointers of the members of `value`, and of the members of those.
fn pointers(value: &Value) -> Vec<String> {
    let mut pointers = Vec::new();
    for (name, value) in value.as_object().into_iter().flatten() {
        pointers.push(format!("/{name}"));
        let below = self::pointers(value).into_iter();
        pointers.extend(below.map(|rest| format!("/{name}{rest}")));
    }
    pointers
}

#[test]
fn says_which_member_does_not_parse_and_not_what_it_holds() {
    const SECRET: &str = "S3CRET";
    fn notification(json: &[u8]) -> Result<(), ParseError> {
        DeveloperNotification::from_slice(json).map(drop)
    }
    fn envelope(json: &[u8]) -> Result<(), ParseError> {
        PushEnvelope::from_slice(json).map(drop)
    }
    type Parse = fn(&[u8]) -> Result<(), ParseError>;

    // Every member there is.
    let documents: [(Parse, Value); 2] = [
        (
            notification,
            json!({
                "version": "1.0",
                "packageName": "com.some.thing",
                "eventTimeMillis": "1503349566168",
                "subscriptionNotification": {
                    "version": "1.0",
                    "notificationType": 4,
                    "purchaseToken": "TOKEN",
                    "subscriptionId": "monthly001",
                },
                "oneTimeProductNotification": {
                    "version": "1.0",
                    "notificationType": 1,
                    "purchaseToken": "TOKEN",
                    "sku": "sword_001",
                },
                "voidedPurchaseNotification": {
                    "purchaseToken": "TOKEN",
                    "orderId": "GPA.1111",
                    "productType": 1,
                    "refundType": 1,
                },
                "pendingRefundReviewNotification": {
                    "version": "1.0",
                    "pendingRefundToken": "TOKEN",
                    "orderId": "GPA.1111",
                    "refundReason": 1,
                    "obfuscatedAccountId": "account",
                    "obfuscatedProfileId": "profile",
                },
                "testNotification": { "version": "1.0" },
            }),
        ),
        (
            envelope,
            json!({
                "message": {
                    "data": "e30=",
                    "messageId": "1",
                    "message_id": "1",
                    "publishTime": "2021-02-26T19:13:55.749Z",
                    "publish_time": "2021-02-26T19:13:55.749Z",
                    "attributes": { SECRET: "value" },
                    "orderingKey": "key",
                },
                "subscription": "projects/p/subscriptions/s",
                "deliveryAttempt": 5,
            }),
        ),
    ];
    for (parse, document) in documents {
        parse(document.to_string().as_bytes()).unwrap();
        for pointer in pointers(&document) {
            let mut broken = document.clone();
            let member = broken.pointer_mut(&pointer).unwrap();
            *member = if member.is_string() {
                json!({ SECRET: SECRET })
            } else {
                json!(SECRET)
            };

            let error = parse(broken.to_string().as_bytes()).unwrap_err();

            // A key of the attributes is as unknown as a value.
            let path = pointer[1..].replace('/', ".").replace(SECRET, "?");
            let text = all_text(&error);
            assert!(text.contains(&format!(" at `{path}` (line 1, ")), "{text}");
            assert!(!text.contains(SECRET), "{text}");
        }
    }
}

#[test]
fn says_which_member_is_missing() {
    for (json, missing) in [
        (r#"{ "eventTimeMillis": 1 }"#, "packageName"),
        (r#"{ "packageName": "com.some.thing" }"#, "eventTimeMillis"),
        (
            r#"{ "packageName": "com.some.thing", "eventTimeMillis": 1, "subscriptionNotification": {} }"#,
            "subscriptionNotification.purchaseToken",
        ),
    ] {
        let error = json.parse::<DeveloperNotification>().unwrap_err();

        let cause = error.source().unwrap().to_string();
        let start = format!("the notification has nothing at `{missing}` (line 1, ");
        assert!(cause.starts_with(&start), "{cause}");
    }
}

#[test]
fn reports_message_without_data() {
    let envelope: PushEnvelope = r#"{ "message": { "messageId": "1" } }"#.parse().unwrap();

    let error = envelope.notification().unwrap_err();

    assert!(matches!(error, ParseError::EmptyData), "{error:?}");
}

#[test]
fn reports_data_that_is_not_base64() {
    let envelope: PushEnvelope = push_body("not base64!").parse().unwrap();

    let error = envelope.notification().unwrap_err();

    assert!(matches!(error, ParseError::Base64(_)), "{error:?}");
}

#[test]
fn says_what_is_wrong_with_base64_and_not_what_it_holds() {
    for (data, why) in [
        ("AAA*", "invalid symbol at offset 3"),
        ("AB==", "invalid symbol at offset 1"),
        ("AAAAA", "invalid length of 5 symbols"),
        ("AA", "invalid padding"),
    ] {
        let error = DeveloperNotification::from_base64(data).unwrap_err();

        assert_eq!(error.source().unwrap().to_string(), why);
        assert_eq!(format!("{error:?}"), format!("Base64({why:?})"));
    }
}

#[test]
fn reports_data_that_is_not_a_notification() {
    let envelope: PushEnvelope = push_body(&STANDARD.encode("Hello Cloud Pub/Sub!"))
        .parse()
        .unwrap();

    let error = envelope.notification().unwrap_err();

    assert!(matches!(error, ParseError::Notification(_)), "{error:?}");
}
