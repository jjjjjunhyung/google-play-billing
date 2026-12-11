//! The member names of the purchase resources.

/// Every member name of the resources this module mirrors, in sorted order.
///
/// When the client cannot read a response it names the member it stopped at.
/// A key of the response is repeated there only if it is one of these names,
/// because any other key is text the server chose.
const NAMES: &[&str] = &[
    "acknowledgementState",
    "activateTime",
    "allowExtendAfterTime",
    "autoRenewEnabled",
    "autoRenewingPlan",
    "autoResumeTime",
    "basePlanId",
    "basePrice",
    "cancelSurveyResult",
    "cancelTime",
    "canceledStateContext",
    "consentDeadlineTime",
    "consumptionState",
    "currencyCode",
    "deferredItemRemoval",
    "deferredItemReplacement",
    "developerInitiatedCancellation",
    "developerTargetedOffers",
    "emailAddress",
    "etag",
    "expectedNewPriceChargeTime",
    "expectedTransitionTime",
    "expiredExternalAccountIdentifiers",
    "expiredPurchaseToken",
    "expiryTime",
    "externalAccountId",
    "externalAccountIdentifiers",
    "familyName",
    "fopType",
    "freeTrial",
    "givenName",
    "inGracePeriodStateContext",
    "initialCommittedPaymentsCount",
    "installmentDetails",
    "introductoryPrice",
    "itemReplacement",
    "kind",
    "latestSuccessfulOrderId",
    "lineItems",
    "linkedPurchaseToken",
    "nanos",
    "newPrice",
    "obfuscatedExternalAccountId",
    "obfuscatedExternalProfileId",
    "offerDetails",
    "offerId",
    "offerPhase",
    "offerTags",
    "offerToken",
    "onHoldStateContext",
    "oneTimeCode",
    "orderId",
    "originalOfferPhaseType",
    "outOfAppPurchaseContext",
    "pausedStateContext",
    "pendingCancellation",
    "pendingOrderId",
    "planTransitionDetails",
    "preorderOfferDetails",
    "preorderReleaseTime",
    "prepaidPlan",
    "price",
    "priceChangeDetails",
    "priceChangeMode",
    "priceChangeState",
    "priceStepUpConsentDetails",
    "productId",
    "productLineItem",
    "productOfferDetails",
    "profileId",
    "profileName",
    "promotionCode",
    "prorationPeriod",
    "purchaseCompletionTime",
    "purchaseOptionId",
    "purchaseState",
    "purchaseStateContext",
    "quantity",
    "reason",
    "reasonUserInput",
    "recurringPrice",
    "refundableQuantity",
    "regionCode",
    "remainingCommittedPaymentsCount",
    "renewalDeclined",
    "rentOfferDetails",
    "replacementCancellation",
    "replacementMode",
    "signupPromotion",
    "startTime",
    "state",
    "subscribeWithGoogleInfo",
    "subscriptionState",
    "subsequentCommittedPaymentsCount",
    "systemInitiatedCancellation",
    "testPurchase",
    "testPurchaseContext",
    "transitionInfo",
    "transitionState",
    "units",
    "userInitiatedCancellation",
    "vanityCode",
];

/// Whether `name` is a member name of one of the purchase resources.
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

    /// The fixtures hold every member of the two resources, so the list has
    /// to name the same members, no more and no fewer.
    #[test]
    fn names_the_members_of_the_fixtures() {
        let fixtures: [Value; 2] = [
            include_str!("../../tests/fixtures/subscription_purchase_v2.full.json"),
            include_str!("../../tests/fixtures/product_purchase_v2.full.json"),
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
        assert!(!is_known("lineitems"));
        assert!(!is_known("Bearer ya29.something"));
        assert!(!is_known(""));
    }
}
