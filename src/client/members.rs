//! The member names of the responses the client reads.

/// The members a purchase can be read without. None of them says whether,
/// until when or for whom the purchase gives access to a product, whether it
/// is acknowledged, or whether it is a test purchase, except for the
/// [`DETAILS_OF_A_PAID_CHANGE`].
///
/// `ClientBuilder::skip_unreadable_details` lists them for its users.
pub(crate) const DETAILS: &[&str] = &[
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

/// Those of the [`DETAILS`] that tell a change of plan or a top-up from one that
/// was never paid for: `SubscriptionPurchaseV2::is_unpaid_change` goes by them.
pub(crate) const DETAILS_OF_A_PAID_CHANGE: &[&str] = &["deferredItemReplacement", "startTime"];

/// Every member name of the responses the client reads, in sorted order.
///
/// When the client cannot read a response it names the member it stopped at.
/// A key of the response is repeated there only if it is one of these names,
/// because any other key is text the server chose.
const NAMES: &[&str] = &[
    "acknowledgementState",
    "activateTime",
    "administrativeArea",
    "allowExtendAfterTime",
    "appDownloadEventExternalTransactionId",
    "autoRenewEnabled",
    "autoRenewingPlan",
    "autoResumeTime",
    "baseDetails",
    "basePlanId",
    "basePrice",
    "buyerAddress",
    "buyerCountry",
    "buyerPostcode",
    "buyerState",
    "cancelSurveyResult",
    "cancelTime",
    "canceledStateContext",
    "cancellationEvent",
    "consentDeadlineTime",
    "consumptionState",
    "createTime",
    "currency",
    "currencyCode",
    "currentPreTaxAmount",
    "currentTaxAmount",
    "deferredItemRemoval",
    "deferredItemReplacement",
    "developerInitiatedCancellation",
    "developerRevenueInBuyerCurrency",
    "developerTargetedOffers",
    "emailAddress",
    "etag",
    "eventTime",
    "expectedNewPriceChargeTime",
    "expectedTransitionTime",
    "expiredExternalAccountIdentifiers",
    "expiredPurchaseToken",
    "expiryTime",
    "externalAccountId",
    "externalAccountIdentifiers",
    "externalAppCategory",
    "externalContentLinkDetails",
    "externalOfferDetails",
    "externalSubscription",
    "externalTransactionId",
    "externalTransactionToken",
    "familyName",
    "fopType",
    "freeTrial",
    "freeTrialDetails",
    "givenName",
    "inGracePeriodStateContext",
    "initialCommittedPaymentsCount",
    "initialExternalTransactionId",
    "installedAppCategory",
    "installedAppPackage",
    "installmentDetails",
    "introductoryPrice",
    "introductoryPriceDetails",
    "itemExpiryTimeDetails",
    "itemReplacement",
    "kind",
    "lastEventTime",
    "latestSuccessfulOrderId",
    "lineItems",
    "linkType",
    "linkedPurchaseToken",
    "listingPrice",
    "migratedTransactionProgram",
    "nanos",
    "newPrice",
    "nextPageToken",
    "obfuscatedExternalAccountId",
    "obfuscatedExternalProfileId",
    "offerDetails",
    "offerId",
    "offerPhase",
    "offerPhaseDetails",
    "offerTags",
    "offerToken",
    "onHoldStateContext",
    "oneTimeCode",
    "oneTimePurchaseDetails",
    "oneTimeTransaction",
    "orderDetails",
    "orderHistory",
    "orderId",
    "orders",
    "originalOfferPhase",
    "originalOfferPhaseType",
    "originalPreTaxAmount",
    "originalTaxAmount",
    "otherRecurringProduct",
    "outOfAppPurchaseContext",
    "packageName",
    "pageInfo",
    "paidAppDetails",
    "partialRefundEvents",
    "pausedStateContext",
    "pendingCancellation",
    "pendingOrderId",
    "planTransitionDetails",
    "pointsCouponValue",
    "pointsDetails",
    "pointsDiscountRateMicros",
    "pointsOfferId",
    "pointsSpent",
    "preorderDetails",
    "preorderOfferDetails",
    "preorderReleaseTime",
    "prepaidPlan",
    "previousPageToken",
    "price",
    "priceChangeDetails",
    "priceChangeMode",
    "priceChangeState",
    "priceMicros",
    "priceStepUpConsentDetails",
    "processTime",
    "processedEvent",
    "productId",
    "productLineItem",
    "productOfferDetails",
    "productTitle",
    "profileId",
    "profileName",
    "promotionCode",
    "prorationPeriod",
    "prorationPeriodDetails",
    "purchaseCompletionTime",
    "purchaseOptionId",
    "purchaseState",
    "purchaseStateContext",
    "purchaseTimeMillis",
    "purchaseToken",
    "quantity",
    "reason",
    "reasonUserInput",
    "recurringPrice",
    "recurringTransaction",
    "refundDetails",
    "refundEvent",
    "refundReason",
    "refundableQuantity",
    "regionCode",
    "remainingCommittedPaymentsCount",
    "renewalDeclined",
    "rentOfferDetails",
    "rentalDetails",
    "replacementCancellation",
    "replacementMode",
    "resultPerPage",
    "salesChannel",
    "servicePeriodEndTime",
    "servicePeriodStartTime",
    "signupPromotion",
    "startIndex",
    "startTime",
    "state",
    "subscribeWithGoogleInfo",
    "subscriptionDetails",
    "subscriptionState",
    "subscriptionType",
    "subsequentCommittedPaymentsCount",
    "systemInitiatedCancellation",
    "tax",
    "taxInclusive",
    "testPurchase",
    "testPurchaseContext",
    "tokenPagination",
    "total",
    "totalResults",
    "transactionProgramCode",
    "transactionState",
    "transactionTime",
    "transitionInfo",
    "transitionState",
    "units",
    "userInitiatedCancellation",
    "userTaxAddress",
    "vanityCode",
    "voidedPurchases",
    "voidedQuantity",
    "voidedReason",
    "voidedSource",
    "voidedTimeMillis",
];

/// Whether `name` is a member name of one of the responses.
pub(crate) fn is_known(name: &str) -> bool {
    NAMES.binary_search(&name).is_ok()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::Value;

    use super::{NAMES, is_known};

    fn collect<'a>(value: &'a Value, names: &mut BTreeSet<&'a str>) {
        match value {
            Value::Object(members) => {
                for (name, value) in members {
                    names.insert(name);
                    collect(value, names);
                }
            }
            Value::Array(values) => values.iter().for_each(|value| collect(value, names)),
            _ => {}
        }
    }

    /// The fixtures hold every member of the responses, so the list has to
    /// name the same members, no more and no fewer.
    #[test]
    fn names_the_members_of_the_fixtures() {
        let fixtures: [Value; 7] = [
            include_str!("../../tests/fixtures/subscription_purchase_v2.full.json"),
            include_str!("../../tests/fixtures/product_purchase_v2.full.json"),
            include_str!("../../tests/fixtures/voided_purchases_list_response.full.json"),
            include_str!("../../tests/fixtures/batch_get_orders_response.full.json"),
            include_str!("../../tests/fixtures/defer_subscription_purchase_response.full.json"),
            include_str!("../../tests/fixtures/schedule_plan_transition_response.full.json"),
            include_str!("../../tests/fixtures/external_transaction.full.json"),
        ]
        .map(|fixture| serde_json::from_str(fixture).unwrap());
        let mut in_the_fixtures = BTreeSet::new();
        for fixture in &fixtures {
            collect(fixture, &mut in_the_fixtures);
        }

        let listed: Vec<&str> = NAMES.to_vec();

        assert_eq!(listed, in_the_fixtures.into_iter().collect::<Vec<_>>());
    }

    #[test]
    fn knows_a_member_name_and_nothing_else() {
        assert!(is_known("lineItems"));
        assert!(is_known("expiryTime"));
        assert!(is_known("voidedPurchases"));
        assert!(is_known("orders"));
        assert!(!is_known("lineitems"));
        assert!(!is_known("Bearer ya29.something"));
        assert!(!is_known(""));
    }
}
