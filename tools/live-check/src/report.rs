//! What a run found, in words that can be printed where everyone reads
//! them.
//!
//! The rule is a list of what may be printed, not of what may not: the name
//! of a member only if the API revision the crate mirrors documents it, a
//! constant only if that revision lists it, and besides those the checker's
//! own words and counts. A member or a constant the revision does not have
//! is counted and placed, and never named: its name could be anything.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use serde::Serialize;
use serde_json::Value;

use crate::shape::{Difference, differences, paths, texts};

/// What the answers are called: Google's names of the methods, and
/// `notification` for a real-time developer notification.
pub const NOTIFICATION: &str = "notification";

/// The members of a real-time developer notification, as Google's reference
/// documents them and the crate reads them.
const NOTIFICATION_MEMBERS: &[&str] = &[
    "version",
    "packageName",
    "eventTimeMillis",
    "subscriptionNotification",
    "subscriptionNotification.version",
    "subscriptionNotification.notificationType",
    "subscriptionNotification.purchaseToken",
    "subscriptionNotification.subscriptionId",
    "oneTimeProductNotification",
    "oneTimeProductNotification.version",
    "oneTimeProductNotification.notificationType",
    "oneTimeProductNotification.purchaseToken",
    "oneTimeProductNotification.sku",
    "voidedPurchaseNotification",
    "voidedPurchaseNotification.purchaseToken",
    "voidedPurchaseNotification.orderId",
    "voidedPurchaseNotification.productType",
    "voidedPurchaseNotification.refundType",
    "pendingRefundReviewNotification",
    "pendingRefundReviewNotification.version",
    "pendingRefundReviewNotification.pendingRefundToken",
    "pendingRefundReviewNotification.orderId",
    "pendingRefundReviewNotification.refundReason",
    "pendingRefundReviewNotification.obfuscatedAccountId",
    "pendingRefundReviewNotification.obfuscatedProfileId",
    "testNotification",
    "testNotification.version",
];

/// Members that Google still sends and no longer documents, each with the
/// member that took its place: the answer and the two paths. They are noted
/// and are no findings.
const RETIRED: &[(&str, &str, &str)] = &[(
    SUBSCRIPTION,
    "latestOrderId",
    "lineItems[].latestSuccessfulOrderId",
)];

const SUBSCRIPTION: &str = "purchases.subscriptionsv2.get";
const PRODUCT: &str = "purchases.productsv2.getproductpurchasev2";
const ORDER: &str = "orders.get";
const BATCH: &str = "orders.batchGet";
const VOIDED: &str = "purchases.voidedpurchases.list";

/// The members that hold a constant: the answer, the path, and the name of
/// the list of the constants the member can hold. Two members of the same
/// name can have different lists, so a member is known by its path.
const CONSTANT_MEMBERS: &[(&str, &str, &str)] = &[
    (
        SUBSCRIPTION,
        "acknowledgementState",
        "SubscriptionPurchaseV2.acknowledgementState",
    ),
    (
        SUBSCRIPTION,
        "subscriptionState",
        "SubscriptionPurchaseV2.subscriptionState",
    ),
    (
        SUBSCRIPTION,
        "canceledStateContext.userInitiatedCancellation.cancelSurveyResult.reason",
        "CancelSurveyResult.reason",
    ),
    (
        SUBSCRIPTION,
        "lineItems[].autoRenewingPlan.planTransitionDetails.transitionInfo.transitionState",
        "TransitionInfo.transitionState",
    ),
    (
        SUBSCRIPTION,
        "lineItems[].autoRenewingPlan.priceChangeDetails.priceChangeMode",
        "SubscriptionItemPriceChangeDetails.priceChangeMode",
    ),
    (
        SUBSCRIPTION,
        "lineItems[].autoRenewingPlan.priceChangeDetails.priceChangeState",
        "SubscriptionItemPriceChangeDetails.priceChangeState",
    ),
    (
        SUBSCRIPTION,
        "lineItems[].autoRenewingPlan.priceStepUpConsentDetails.state",
        "PriceStepUpConsentDetails.state",
    ),
    (
        SUBSCRIPTION,
        "lineItems[].itemReplacement.replacementMode",
        "ItemReplacement.replacementMode",
    ),
    (
        SUBSCRIPTION,
        "lineItems[].offerPhase.prorationPeriod.originalOfferPhaseType",
        "ProrationPeriodOfferPhase.originalOfferPhaseType",
    ),
    (
        PRODUCT,
        "acknowledgementState",
        "ProductPurchaseV2.acknowledgementState",
    ),
    (
        PRODUCT,
        "purchaseStateContext.purchaseState",
        "PurchaseStateContext.purchaseState",
    ),
    (
        PRODUCT,
        "productLineItem[].productOfferDetails.consumptionState",
        "ProductOfferDetails.consumptionState",
    ),
    (
        PRODUCT,
        "testPurchaseContext.fopType",
        "TestPurchaseContext.fopType",
    ),
    (ORDER, "state", "Order.state"),
    (ORDER, "salesChannel", "Order.salesChannel"),
    (
        ORDER,
        "orderHistory.refundEvent.refundReason",
        "RefundEvent.refundReason",
    ),
    (
        ORDER,
        "orderHistory.partialRefundEvents[].state",
        "PartialRefundEvent.state",
    ),
    (
        ORDER,
        "lineItems[].subscriptionDetails.offerPhase",
        "SubscriptionDetails.offerPhase",
    ),
    (
        ORDER,
        "lineItems[].subscriptionDetails.offerPhaseDetails.prorationPeriodDetails.originalOfferPhase",
        "ProrationPeriodDetails.originalOfferPhase",
    ),
];

/// The lists of constants of the API revision the crate mirrors, by the name
/// the revision gives each: the type and the member, `Order.state`.
fn constants() -> &'static HashMap<String, HashSet<String>> {
    static CONSTANTS: OnceLock<HashMap<String, HashSet<String>>> = OnceLock::new();
    CONSTANTS.get_or_init(|| {
        serde_json::from_str(include_str!("../../../tests/fixtures/enum_values.json"))
            .expect("the list of constants is a JSON object of lists")
    })
}

/// The constants the member at `path` of an answer can hold, if it is one
/// that holds a constant.
fn listed(what: &str, path: &str) -> Option<&'static HashSet<String>> {
    // An order of a batch is an order.
    let (what, path) = match path.strip_prefix("orders[].") {
        Some(path) if what == BATCH => (ORDER, path),
        _ => (what, path),
    };
    let (_, _, list) = CONSTANT_MEMBERS
        .iter()
        .find(|(answer, member, _)| *answer == what && *member == path)?;
    constants().get(*list)
}

/// Whether a string is a constant of the API revision the crate mirrors.
pub fn is_known_constant(text: &str) -> bool {
    constants().values().any(|known| known.contains(text))
}

/// The members the API revision documents for an answer: the paths of an
/// instance that has every one of them set.
fn documented(what: &str) -> Option<&'static BTreeSet<String>> {
    static DOCUMENTED: OnceLock<HashMap<&'static str, BTreeSet<String>>> = OnceLock::new();
    let documented = DOCUMENTED.get_or_init(|| {
        let instance = |text: &str| -> Value {
            serde_json::from_str(text).expect("a fixture of the crate is JSON")
        };
        let subscription = instance(include_str!(
            "../../../tests/fixtures/subscription_purchase_v2.full.json"
        ));
        let product = instance(include_str!(
            "../../../tests/fixtures/product_purchase_v2.full.json"
        ));
        let orders = instance(include_str!(
            "../../../tests/fixtures/batch_get_orders_response.full.json"
        ));
        let voided = instance(include_str!(
            "../../../tests/fixtures/voided_purchases_list_response.full.json"
        ));
        let notification = NOTIFICATION_MEMBERS.iter().map(|path| (*path).to_owned());
        HashMap::from([
            (SUBSCRIPTION, paths(&subscription)),
            (PRODUCT, paths(&product)),
            (ORDER, paths(&orders["orders"][0])),
            (BATCH, paths(&orders)),
            (VOIDED, paths(&voided)),
            (NOTIFICATION, notification.collect()),
        ])
    });
    documented.get(what)
}

/// The part of a path that can be printed, and whether that is all of it:
/// the path itself if the API revision documents the member, and otherwise
/// the longest beginning of it that leads to a documented member. Empty if
/// there is none.
fn documented_part<'a>(what: &str, path: &'a str) -> (&'a str, bool) {
    let Some(members) = documented(what) else {
        return ("", false);
    };
    let known =
        |candidate: &str| members.contains(candidate.strip_suffix("[]").unwrap_or(candidate));
    if known(path) {
        return (path, true);
    }
    let mut rest = path;
    while let Some((above, _)) = rest.rsplit_once('.') {
        if known(above) {
            return (above, false);
        }
        rest = above;
    }
    ("", false)
}

/// Names a member where everyone can read it: by its path if the API
/// revision documents it, and by the documented member it is under if not.
pub fn place(what: &str, path: &str) -> String {
    match documented_part(what, path) {
        (path, true) => format!("`{path}`"),
        ("", false) => "a member the API revision does not document".to_owned(),
        (above, false) => {
            format!("a member under `{above}` that the API revision does not document")
        }
    }
}

/// What a run found.
#[derive(Default)]
pub struct Report {
    lines: Vec<String>,
    findings: Vec<String>,
    worked: BTreeMap<String, u32>,
    failed: BTreeMap<String, u32>,
    skipped: BTreeMap<String, u32>,
    notifications: BTreeMap<String, u32>,
    seen: BTreeMap<&'static str, BTreeSet<String>>,
    added: BTreeSet<String>,
    retired: BTreeSet<&'static str>,
}

impl Report {
    /// Starts a report with what the run checks: the version of the crate, and
    /// the API revision it mirrors.
    pub fn start() -> Self {
        let version = include_str!("../Cargo.lock")
            .lines()
            .skip_while(|line| *line != "name = \"google-play-billing\"")
            .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
            .expect("the lock file names the crate");
        let revision = include_str!("../../../tests/fixtures/REVISION").trim();
        let mut report = Self::default();
        report.say(format!(
            "google-play-billing {version}, API revision {revision}"
        ));
        report
    }

    /// Prints a line and keeps it.
    pub fn say(&mut self, line: impl Into<String>) {
        let line = line.into();
        println!("{line}");
        self.lines.push(line);
    }

    /// Records something that is wrong: with the crate, or with the run.
    pub fn finding(&mut self, finding: impl Into<String>) {
        let finding = finding.into();
        self.say(format!("FINDING  {finding}"));
        self.findings.push(finding);
    }

    /// Records a call that worked.
    pub fn worked(&mut self, method: &str) {
        *self.worked.entry(method.to_owned()).or_default() += 1;
    }

    /// Records a call that failed, which is a finding.
    pub fn failed(&mut self, method: &str, why: &str) {
        *self.failed.entry(method.to_owned()).or_default() += 1;
        self.finding(format!("{method}: {why}"));
    }

    /// Records a call that had nothing to say: the purchase is gone.
    pub fn skipped(&mut self, method: &str, why: &str) {
        *self.skipped.entry(method.to_owned()).or_default() += 1;
        self.say(format!("  skipped  {method}: {why}"));
    }

    /// Records a notification by its kind and type.
    pub fn notification(&mut self, name: &str) {
        *self.notifications.entry(name.to_owned()).or_default() += 1;
        self.say(format!("notification  {name}"));
    }

    /// Compares what Google sent with what the crate made of it.
    ///
    /// `original` is the answer as JSON and `typed` what the crate parsed it
    /// to. These are findings: a member the API revision does not document,
    /// a documented member the crate does not keep or writes back as
    /// something else, and a constant the revision does not list.
    pub fn examine<T: Serialize>(&mut self, what: &'static str, original: &Value, typed: &T) {
        match serde_json::to_value(typed) {
            Ok(written) => {
                for difference in differences(original, &written) {
                    match difference {
                        // A member the revision does not document is counted
                        // below, whether the crate kept it or not.
                        Difference::Dropped(path) => {
                            if let (path, true) = documented_part(what, &path) {
                                self.finding(format!("{what}: the crate does not keep `{path}`"));
                            }
                        }
                        // The crate does not write the default of a member it
                        // knows, and the others are counted below.
                        Difference::Unwritten(_) => {}
                        Difference::Changed(path) => {
                            let place = place(what, &path);
                            self.finding(format!(
                                "{what}: the crate writes {place} back as something else"
                            ));
                        }
                        Difference::Added(path) => {
                            let place = place(what, &path);
                            if self.added.insert(format!("{what} {place}")) {
                                self.say(format!(
                                    "  note  {what}: the crate writes {place}, which the answer did not have"
                                ));
                            }
                        }
                    }
                }
            }
            Err(_) => self.finding(format!("{what}: the crate cannot write the value back")),
        }

        // The members the revision does not document, counted by the
        // documented member they are under. What is inside such a member is
        // not counted again.
        let members = paths(original);
        let mut strangers: BTreeMap<&str, u32> = BTreeMap::new();
        for path in &members {
            let retired = RETIRED
                .iter()
                .find(|(answer, member, _)| *answer == what && member == path);
            if let Some((_, member, instead)) = retired {
                if self.retired.insert(member) {
                    self.say(format!(
                        "  note  {what}: the answer still has `{member}`, for which Google documents `{instead}` now"
                    ));
                }
                continue;
            }
            let (above, known) = documented_part(what, path);
            let parent = path.rsplit_once('.').map_or("", |(parent, _)| parent);
            if !known && parent == above {
                *strangers.entry(above).or_default() += 1;
            }
        }
        for (above, count) in strangers {
            let place = if above.is_empty() {
                "at the top".to_owned()
            } else {
                format!("under `{above}`")
            };
            self.finding(format!(
                "{what}: the answer has {count} member(s) {place} that the API revision does not document"
            ));
        }

        for text in texts(original) {
            let Some(known) = listed(what, &text.path) else {
                continue;
            };
            if !known.contains(text.text) {
                let place = place(what, &text.path);
                self.finding(format!(
                    "{what}: {place} holds a constant the API revision does not list"
                ));
            }
        }

        let seen = self.seen.entry(what).or_default();
        let fresh: Vec<String> = members
            .into_iter()
            .filter(|path| documented_part(what, path).1 && seen.insert(path.clone()))
            .collect();
        if !fresh.is_empty() {
            self.say(format!(
                "  members first seen in {what}: {}",
                fresh.join(", ")
            ));
        }
    }

    /// Prints the totals of the run.
    pub fn summary(&mut self) {
        let counted = |counts: &BTreeMap<String, u32>| -> String {
            if counts.is_empty() {
                return "none".to_owned();
            }
            let counts: Vec<String> = counts
                .iter()
                .map(|(name, count)| format!("{name} x{count}"))
                .collect();
            counts.join(", ")
        };
        let mut lines = vec![
            "== summary".to_owned(),
            format!("calls that worked: {}", counted(&self.worked)),
            format!("calls that failed: {}", counted(&self.failed)),
            format!("calls skipped: {}", counted(&self.skipped)),
            format!("notifications: {}", counted(&self.notifications)),
        ];
        for (what, seen) in &self.seen {
            let Some(documented) = documented(what) else {
                continue;
            };
            let missing: Vec<&str> = documented
                .iter()
                .filter(|path| !seen.contains(*path))
                .map(String::as_str)
                .collect();
            lines.push(format!(
                "members seen in {what}: {} of the {} documented",
                documented.len() - missing.len(),
                documented.len()
            ));
            if !missing.is_empty() {
                lines.push(format!("  not seen yet: {}", missing.join(", ")));
            }
        }
        lines.push(format!("findings: {}", self.findings.len()));
        for line in lines {
            self.say(line);
        }
    }

    /// What is wrong, in the order it was found.
    pub fn findings(&self) -> &[String] {
        &self.findings
    }

    /// Everything that was printed.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// How often a method worked.
    pub fn times_worked(&self, method: &str) -> u32 {
        self.worked.get(method).copied().unwrap_or_default()
    }

    /// How often a notification of that name was seen.
    pub fn times_notified(&self, name: &str) -> u32 {
        self.notifications.get(name).copied().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use google_play_billing::purchases::SubscriptionPurchaseV2;
    use serde_json::json;

    use super::*;

    const GET: &str = SUBSCRIPTION;

    fn examined(original: Value) -> Report {
        let typed: SubscriptionPurchaseV2 = serde_json::from_value(original.clone()).unwrap();
        let mut report = Report::default();
        report.examine(GET, &original, &typed);
        report
    }

    #[test]
    fn a_full_instance_of_the_revision_gives_no_finding() {
        let original: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/subscription_purchase_v2.full.json"
        ))
        .unwrap();
        let mut report = examined(original);
        assert_eq!(report.findings(), [] as [String; 0]);
        report.summary();
        let all = documented(GET).unwrap().len();
        let line = format!("members seen in {GET}: {all} of the {all} documented");
        assert!(report.lines().contains(&line));
    }

    #[test]
    fn a_member_the_revision_does_not_document_is_counted_and_not_named() {
        let report = examined(json!({
            "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
            "brandNewMember": {"inner": "x", "more": {"deep": 1}},
            "anotherNewMember": null,
            "aThirdNewMember": 0,
            "lineItems": [{"productId": "p", "newInItem": "x"}, {"newInItem": "y", "alsoNew": false}],
        }));
        assert_eq!(
            report.findings(),
            [
                format!(
                    "{GET}: the answer has 3 member(s) at the top that the API revision does not document"
                ),
                format!(
                    "{GET}: the answer has 2 member(s) under `lineItems[]` that the API revision does not document"
                ),
            ]
        );
        for line in report.lines() {
            assert!(!line.contains("New"), "{line}");
        }
    }

    #[test]
    fn a_member_google_no_longer_documents_is_noted_once_and_is_no_finding() {
        let original = json!({"latestOrderId": "GPA.1", "lineItems": [{"productId": "p"}]});
        let typed: SubscriptionPurchaseV2 = serde_json::from_value(original.clone()).unwrap();
        let mut report = Report::default();
        report.examine(GET, &original, &typed);
        report.examine(GET, &original, &typed);
        assert_eq!(report.findings(), [] as [String; 0]);
        let notes = report
            .lines()
            .iter()
            .filter(|line| line.contains("`latestOrderId`"));
        assert_eq!(notes.count(), 1);
    }

    #[test]
    fn a_documented_member_the_crate_would_not_keep_is_named() {
        // What the crate writes back is checked against the answer, so a
        // crate that drops a member shows here as a value that lacks it.
        let original = json!({"regionCode": "KR", "etag": "x", "lineItems": [{"productId": "p"}]});
        let typed = json!({"regionCode": "US", "lineItems": [{}]});
        let mut report = Report::default();
        report.examine(GET, &original, &typed);
        assert_eq!(
            report.findings(),
            [
                format!("{GET}: the crate does not keep `etag`"),
                format!("{GET}: the crate does not keep `lineItems[].productId`"),
                format!("{GET}: the crate writes `regionCode` back as something else"),
            ]
        );
    }

    #[test]
    fn the_default_of_a_documented_member_need_not_be_written_back() {
        let original = json!({
            "acknowledgementState": "ACKNOWLEDGEMENT_STATE_UNSPECIFIED",
            "linkedPurchaseToken": "",
            "lineItems": [{"autoRenewingPlan": {"autoRenewEnabled": false}, "offerDetails": {"offerTags": []}}],
        });
        let typed = json!({"lineItems": [{"autoRenewingPlan": {}, "offerDetails": {}}]});
        let mut report = Report::default();
        report.examine(GET, &original, &typed);
        assert_eq!(report.findings(), [] as [String; 0]);
    }

    #[test]
    fn a_constant_the_revision_does_not_list_is_a_finding_without_its_text() {
        let report = examined(json!({
            "subscriptionState": "SUBSCRIPTION_STATE_BRAND_NEW",
            "lineItems": [{"offerPhase": {"prorationPeriod": {"originalOfferPhaseType": "NEWER"}}}],
        }));
        assert_eq!(
            report.findings(),
            [
                format!(
                    "{GET}: `lineItems[].offerPhase.prorationPeriod.originalOfferPhaseType` holds a constant the API revision does not list"
                ),
                format!(
                    "{GET}: `subscriptionState` holds a constant the API revision does not list"
                ),
            ]
        );
        for line in report.lines() {
            assert!(
                !line.contains("BRAND_NEW") && !line.contains("NEWER"),
                "{line}"
            );
        }
    }

    #[test]
    fn a_text_that_looks_like_the_debug_form_of_an_unknown_constant_is_no_finding() {
        let report = examined(json!({
            "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
            "lineItems": [{"productId": "UnknownValue(x) UnknownCode(1)"}],
        }));
        assert_eq!(report.findings(), [] as [String; 0]);
    }

    #[test]
    fn nothing_a_purchase_says_is_printed() {
        let mut report = examined(json!({
            "subscriptionState": "SECRET_STATE",
            "linkedPurchaseToken": "secret-value",
            "lineItems": [{"productId": "secret-value", "latestSuccessfulOrderId": "SECRET_ID", "secretMember": 1}],
            "secret-value": 1,
            "secretMember": {"state": "SECRET_STATE", "secretInner": "secret-value"},
            "SECRET_MEMBER": "SECRET_VALUE",
            "subscribeWithGoogleInfo": {"emailAddress": "secret-value"},
        }));
        report.summary();
        assert_eq!(report.findings().len(), 3, "{:?}", report.findings());
        for line in report.lines() {
            assert!(!line.to_lowercase().contains("secret"), "{line}");
        }
    }

    #[test]
    fn names_a_member_only_as_far_as_the_revision_documents_it() {
        assert_eq!(
            place(GET, "lineItems[].productId"),
            "`lineItems[].productId`"
        );
        assert_eq!(place(GET, "lineItems[]"), "`lineItems[]`");
        assert_eq!(
            place(GET, "lineItems[].somethingNew.inner"),
            "a member under `lineItems[]` that the API revision does not document"
        );
        assert_eq!(
            place(GET, "somethingNew[].inner"),
            "a member the API revision does not document"
        );
        assert_eq!(
            place(NOTIFICATION, "subscriptionNotification.purchaseToken"),
            "`subscriptionNotification.purchaseToken`"
        );
        assert_eq!(
            place(NOTIFICATION, "subscriptionNotification.somethingNew"),
            "a member under `subscriptionNotification` that the API revision does not document"
        );
        assert_eq!(
            place("another method", "regionCode"),
            "a member the API revision does not document"
        );
    }

    #[test]
    fn knows_the_members_and_the_constants_of_the_revision() {
        for what in [
            GET,
            "purchases.productsv2.getproductpurchasev2",
            "orders.get",
            "orders.batchGet",
            "purchases.voidedpurchases.list",
            NOTIFICATION,
        ] {
            assert!(
                documented(what).is_some_and(|paths| paths.len() > 5),
                "{what}"
            );
        }
        assert!(documented("orders.get").unwrap().contains("orderId"));
        assert!(
            documented("orders.batchGet")
                .unwrap()
                .contains("orders[].orderId")
        );
        assert!(documented("something else").is_none());
        assert!(is_known_constant("SUBSCRIPTION_STATE_ACTIVE"));
        assert!(is_known_constant("PROCESSED"));
        assert!(!is_known_constant("SUBSCRIPTION_STATE_BRAND_NEW"));
        assert!(!is_known_constant("premium"));
    }

    #[test]
    fn knows_every_member_of_the_revision_that_holds_a_constant() {
        // A full instance has one of its constants in every such member, and
        // in no other member something that is listed as a constant of a
        // member of that name.
        let names: HashSet<&str> = constants()
            .keys()
            .filter_map(|list| list.rsplit('.').next())
            .collect();
        let fixtures: [(&str, Value); 4] = [
            (
                SUBSCRIPTION,
                serde_json::from_str(include_str!(
                    "../../../tests/fixtures/subscription_purchase_v2.full.json"
                ))
                .unwrap(),
            ),
            (
                PRODUCT,
                serde_json::from_str(include_str!(
                    "../../../tests/fixtures/product_purchase_v2.full.json"
                ))
                .unwrap(),
            ),
            (
                BATCH,
                serde_json::from_str(include_str!(
                    "../../../tests/fixtures/batch_get_orders_response.full.json"
                ))
                .unwrap(),
            ),
            (
                VOIDED,
                serde_json::from_str(include_str!(
                    "../../../tests/fixtures/voided_purchases_list_response.full.json"
                ))
                .unwrap(),
            ),
        ];
        let mut found = 0;
        for (what, fixture) in &fixtures {
            for text in texts(fixture) {
                match listed(what, &text.path) {
                    Some(known) => {
                        assert!(known.contains(text.text), "{what} {}", text.path);
                        found += 1;
                    }
                    None => assert!(
                        !names.contains(text.member) || !is_known_constant(text.text),
                        "{what} {} holds a constant and is not in the table",
                        text.path
                    ),
                }
            }
        }
        assert_eq!(found, CONSTANT_MEMBERS.len());
        for (what, path, list) in CONSTANT_MEMBERS {
            assert!(documented(what).unwrap().contains(*path), "{what} {path}");
            assert!(constants().contains_key(*list), "{list}");
        }
    }

    #[test]
    fn a_constant_of_another_member_of_the_same_name_is_a_finding() {
        // `PROCESSED_SUCCESSFULLY` is a state of a refund of a part of an
        // order, and not a state of an order.
        let order = |state: &str, part: &str| json!({"state": state, "orderHistory": {"partialRefundEvents": [{"state": part}]}});
        let mut report = Report::default();
        let fine = order("PROCESSED", "PROCESSED_SUCCESSFULLY");
        report.examine(ORDER, &fine, &fine);
        report.examine(
            BATCH,
            &json!({"orders": [fine]}),
            &json!({"orders": [fine]}),
        );
        assert_eq!(report.findings(), [] as [String; 0]);

        let wrong = order("PROCESSED_SUCCESSFULLY", "PROCESSED");
        report.examine(ORDER, &wrong, &wrong);
        report.examine(
            BATCH,
            &json!({"orders": [wrong]}),
            &json!({"orders": [wrong]}),
        );
        assert_eq!(
            report.findings(),
            [
                "orders.get: `orderHistory.partialRefundEvents[].state` holds a constant the API revision does not list",
                "orders.get: `state` holds a constant the API revision does not list",
                "orders.batchGet: `orders[].orderHistory.partialRefundEvents[].state` holds a constant the API revision does not list",
                "orders.batchGet: `orders[].state` holds a constant the API revision does not list",
            ]
        );
    }
}
