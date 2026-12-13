//! The order resource. Its check against Google's discovery document is in
//! `tests/purchases.rs`, with the checks of the other resources.

use google_play_billing::Timestamp;
use google_play_billing::orders::{
    ConsumptionUsageEvent, OfferPhase, Order, OrderState, OrdersReviewRefundRequest,
    PartialRefundState, PointsDetails, RefundPreference, RefundReason, SalesChannel,
};
use serde_json::{Value, json};

fn order(json: Value) -> Order {
    serde_json::from_value(json).expect("the order should parse")
}

fn time(text: &str) -> Timestamp {
    text.parse().unwrap()
}

#[test]
fn parses_the_order_of_a_subscription_renewal() {
    let order = order(json!({
        "orderId": "GPA.3333-4137-0319-36762..1",
        "purchaseToken": "subscription-token",
        "state": "PROCESSED",
        "createTime": "2026-05-22T18:39:58.270Z",
        "lastEventTime": "2026-05-22T18:40:03Z",
        "buyerAddress": { "buyerCountry": "KR" },
        "total": { "currencyCode": "KRW", "units": "5500" },
        "tax": { "currencyCode": "KRW", "units": "500" },
        "orderDetails": { "taxInclusive": true },
        "orderHistory": { "processedEvent": { "eventTime": "2026-05-22T18:40:03Z" } },
        "salesChannel": "IN_APP",
        "developerRevenueInBuyerCurrency": { "currencyCode": "KRW", "units": "4250" },
        "lineItems": [{
            "productTitle": "Monthly plan",
            "productId": "monthly001",
            "listingPrice": { "currencyCode": "KRW", "units": "5500" },
            "total": { "currencyCode": "KRW", "units": "5500" },
            "tax": { "currencyCode": "KRW", "units": "500" },
            "subscriptionDetails": {
                "basePlanId": "monthly",
                "offerPhase": "BASE",
                "offerPhaseDetails": { "baseDetails": {} },
                "servicePeriodStartTime": "2026-05-22T18:39:58.270Z",
                "servicePeriodEndTime": "2026-06-22T18:39:58.270Z"
            }
        }]
    }));

    assert_eq!(
        order.order_id.as_deref(),
        Some("GPA.3333-4137-0319-36762..1")
    );
    assert_eq!(order.purchase_token.as_deref(), Some("subscription-token"));
    assert_eq!(order.state, OrderState::Processed);
    assert_eq!(order.sales_channel, SalesChannel::InApp);
    assert_eq!(order.create_time, Some(time("2026-05-22T18:39:58.270Z")));
    assert_eq!(order.last_event_time, Some(time("2026-05-22T18:40:03Z")));
    let address = order.buyer_address.as_ref().unwrap();
    assert_eq!(address.buyer_country.as_deref(), Some("KR"));
    assert_eq!(address.buyer_state, None);
    let total = order.total.as_ref().unwrap();
    assert_eq!(total.currency_code.as_deref(), Some("KRW"));
    assert_eq!((total.units, total.nanos), (5500, 0));
    assert!(order.order_details.as_ref().unwrap().tax_inclusive);
    let history = order.order_history.as_ref().unwrap();
    assert_eq!(
        history.processed_event.as_ref().unwrap().event_time,
        Some(time("2026-05-22T18:40:03Z"))
    );
    assert!(history.refund_event.is_none());
    assert!(history.partial_refund_events.is_empty());

    let item = &order.line_items[0];
    assert_eq!(item.product_id.as_deref(), Some("monthly001"));
    assert_eq!(item.product_title.as_deref(), Some("Monthly plan"));
    assert!(item.one_time_purchase_details.is_none());
    let subscription = item.subscription_details.as_ref().unwrap();
    assert_eq!(subscription.base_plan_id.as_deref(), Some("monthly"));
    assert_eq!(subscription.offer_phase, OfferPhase::Base);
    assert!(
        subscription
            .offer_phase_details
            .as_ref()
            .unwrap()
            .base_details
            .is_some()
    );
    assert_eq!(
        subscription.service_period_end_time,
        Some(time("2026-06-22T18:39:58.270Z"))
    );
}

#[test]
fn parses_the_refunds_of_an_order() {
    let order = order(json!({
        "state": "REFUNDED",
        "orderHistory": {
            "refundEvent": {
                "eventTime": "2026-06-01T00:00:00Z",
                "refundReason": "CHARGEBACK",
                "refundDetails": {
                    "total": { "currencyCode": "USD", "units": "4", "nanos": 990000000 },
                    "tax": { "currencyCode": "USD", "nanos": 410000000 }
                }
            },
            "partialRefundEvents": [{
                "createTime": "2026-05-30T00:00:00Z",
                "processTime": "2026-05-30T00:05:00Z",
                "state": "PROCESSED_SUCCESSFULLY",
                "refundDetails": { "total": { "currencyCode": "USD", "units": "1" } }
            }]
        }
    }));

    assert_eq!(order.state, OrderState::Refunded);
    let history = order.order_history.as_ref().unwrap();
    let refund = history.refund_event.as_ref().unwrap();
    assert_eq!(refund.refund_reason, RefundReason::Chargeback);
    assert_eq!(refund.event_time, Some(time("2026-06-01T00:00:00Z")));
    let refunded = refund.refund_details.as_ref().unwrap();
    let total = refunded.total.as_ref().unwrap();
    assert_eq!((total.units, total.nanos), (4, 990_000_000));
    assert_eq!(refunded.tax.as_ref().unwrap().nanos, 410_000_000);
    let partial = &history.partial_refund_events[0];
    assert_eq!(partial.state, PartialRefundState::ProcessedSuccessfully);
    assert_eq!(partial.process_time, Some(time("2026-05-30T00:05:00Z")));
}

#[test]
fn parses_the_order_of_a_one_time_purchase() {
    let order = order(json!({
        "state": "PENDING",
        "salesChannel": "PLAY_STORE",
        "lineItems": [{
            "productId": "sword_001",
            "oneTimePurchaseDetails": {
                "quantity": 2,
                "offerId": "launch",
                "purchaseOptionId": "buy",
                "preorderDetails": {}
            }
        }]
    }));

    assert_eq!(order.state, OrderState::Pending);
    assert_eq!(order.sales_channel, SalesChannel::PlayStore);
    let details = order.line_items[0]
        .one_time_purchase_details
        .as_ref()
        .unwrap();
    assert_eq!(details.quantity, Some(2));
    assert_eq!(details.offer_id.as_deref(), Some("launch"));
    assert_eq!(details.purchase_option_id.as_deref(), Some("buy"));
    assert!(details.preorder_details.is_some());
    assert!(details.rental_details.is_none());
}

#[test]
fn absent_fields_read_as_empty() {
    let order = order(json!({}));

    assert_eq!(order, Order::default());
    assert_eq!(order.state, OrderState::Unspecified);
    assert_eq!(order.sales_channel, SalesChannel::Unspecified);
    assert!(order.line_items.is_empty());
    assert_eq!(order.create_time, None);
    assert_eq!(serde_json::to_value(&order).unwrap(), json!({}));
}

#[test]
fn keeps_a_constant_it_does_not_know() {
    let order = order(json!({ "state": "STATE_NOT_KNOWN_YET", "salesChannel": "SMART_FRIDGE" }));

    assert!(matches!(order.state, OrderState::Unknown(_)));
    assert_eq!(order.state.as_str(), "STATE_NOT_KNOWN_YET");
    assert_eq!(order.sales_channel.as_str(), "SMART_FRIDGE");
    assert_eq!(
        serde_json::to_value(&order).unwrap(),
        json!({ "state": "STATE_NOT_KNOWN_YET", "salesChannel": "SMART_FRIDGE" })
    );
}

#[test]
fn points_are_read_as_string_or_number_and_written_as_strings() {
    let from_strings: PointsDetails = serde_json::from_value(json!({
        "pointsOfferId": "offer-1",
        "pointsSpent": "100",
        "pointsDiscountRateMicros": "500000",
        "pointsCouponValue": { "currencyCode": "USD", "units": "2" }
    }))
    .unwrap();
    let from_numbers: PointsDetails = serde_json::from_value(json!({
        "pointsOfferId": "offer-1",
        "pointsSpent": 100,
        "pointsDiscountRateMicros": 500000,
        "pointsCouponValue": { "currencyCode": "USD", "units": 2 }
    }))
    .unwrap();
    let without: PointsDetails = serde_json::from_value(json!({ "pointsSpent": null })).unwrap();

    assert_eq!(from_strings, from_numbers);
    assert_eq!(from_strings.points_spent, Some(100));
    assert_eq!(from_strings.points_discount_rate_micros, Some(500_000));
    assert_eq!(
        serde_json::to_value(&from_numbers).unwrap(),
        json!({
            "pointsOfferId": "offer-1",
            "pointsSpent": "100",
            "pointsDiscountRateMicros": "500000",
            "pointsCouponValue": { "currencyCode": "USD", "units": "2" }
        })
    );
    assert_eq!(without.points_spent, None);
    assert_eq!(serde_json::to_value(&without).unwrap(), json!({}));
}

#[test]
fn refund_review_always_says_whether_a_sample_was_provided() {
    // Google Play requires the member, so `false` is written too.
    let plain = OrdersReviewRefundRequest::new("refund-token", RefundPreference::Approve);
    let with_a_sample = plain.clone().with_sample_content_provided();

    assert_eq!(
        serde_json::to_value(&plain).unwrap(),
        json!({
            "pendingRefundToken": "refund-token",
            "refundPreference": "APPROVE",
            "sampleContentProvided": false
        })
    );
    assert_eq!(
        serde_json::to_value(&with_a_sample).unwrap(),
        json!({
            "pendingRefundToken": "refund-token",
            "refundPreference": "APPROVE",
            "sampleContentProvided": true
        })
    );
}

#[test]
fn refund_review_carries_what_the_user_consumed() {
    let mut event = ConsumptionUsageEvent::default();
    event.consumption_time = Some(time("2026-12-01T09:30:00Z"));
    event.consumption_item_description = Some("Downloaded the album".to_owned());
    event.ip_address = Some("203.0.113.7".to_owned());

    let request = OrdersReviewRefundRequest::new("refund-token", RefundPreference::Decline)
        .with_consumption_percentage_milliunits(45_200)
        .with_consumption_usage_events(vec![event]);

    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        json!({
            "pendingRefundToken": "refund-token",
            "refundPreference": "DECLINE",
            "sampleContentProvided": false,
            "consumptionPercentageMilliunits": 45200,
            "consumptionUsageEvents": [{
                "consumptionTime": "2026-12-01T09:30:00Z",
                "consumptionItemDescription": "Downloaded the album",
                "ipAddress": "203.0.113.7"
            }]
        })
    );
}

#[test]
fn refund_preference_keeps_a_constant_it_does_not_know() {
    let preference = RefundPreference::from("PARTIAL");

    assert!(matches!(preference, RefundPreference::Unknown(_)));
    assert_eq!(preference.as_str(), "PARTIAL");
    assert_eq!(
        serde_json::to_value(OrdersReviewRefundRequest::new("refund-token", preference)).unwrap(),
        json!({
            "pendingRefundToken": "refund-token",
            "refundPreference": "PARTIAL",
            "sampleContentProvided": false
        })
    );
}
