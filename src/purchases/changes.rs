//! What Google Play is told to change a subscription purchase, and what it
//! answers.

use std::time::Duration;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::PlanTransitionDetails;
use crate::conceal::debug_concealing;
use crate::serde_util::{is_default, string_enum};

/// What Google Play is told with the acknowledgement of a subscription
/// purchase: the body of `purchases.subscriptions.acknowledge`.
///
/// ```
/// use google_play_billing::purchases::{
///     ExternalAccountIds, SubscriptionPurchasesAcknowledgeRequest,
/// };
///
/// let ids = ExternalAccountIds::new("obfuscated-account-id")
///     .with_obfuscated_profile_id("obfuscated-profile-id");
/// let request = SubscriptionPurchasesAcknowledgeRequest::new(ids);
/// assert_eq!(request.developer_payload, None);
/// ```
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct SubscriptionPurchasesAcknowledgeRequest {
    /// The IDs of the user the purchase belongs to. Google Play takes them
    /// for a resubscription only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_account_ids: Option<ExternalAccountIds>,
    /// A text to attach to the purchase. The resources this crate fetches do
    /// not give it back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub developer_payload: Option<String>,
}

debug_concealing! {
SubscriptionPurchasesAcknowledgeRequest {
    external_account_ids,
    developer_payload => "[developer payload]",
}
}

impl SubscriptionPurchasesAcknowledgeRequest {
    /// An acknowledgement that names the user the purchase belongs to.
    pub fn new(external_account_ids: ExternalAccountIds) -> Self {
        Self {
            external_account_ids: Some(external_account_ids),
            developer_payload: None,
        }
    }
}

/// The IDs of a user of the app, as an acknowledgement sends them.
///
/// They are the ones the app gives to `setObfuscatedAccountId` and
/// `setObfuscatedProfileId` when it starts a purchase. An ID has up to 64
/// characters. Make it with a one-way hash or by encryption: Google blocks
/// purchases whose IDs hold personal data, such as an email address in clear.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ExternalAccountIds {
    /// The obfuscated ID of the user's account in the app.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obfuscated_account_id: Option<String>,
    /// The obfuscated ID of the user's profile in the app, where an account
    /// can have several.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obfuscated_profile_id: Option<String>,
}

debug_concealing! {
ExternalAccountIds {
    obfuscated_account_id => "[account ID]",
    obfuscated_profile_id => "[profile ID]",
}
}

impl ExternalAccountIds {
    /// The obfuscated ID of an account, with no profile.
    pub fn new(obfuscated_account_id: impl Into<String>) -> Self {
        Self {
            obfuscated_account_id: Some(obfuscated_account_id.into()),
            obfuscated_profile_id: None,
        }
    }

    /// Adds the obfuscated ID of the profile the purchase belongs to.
    pub fn with_obfuscated_profile_id(mut self, obfuscated_profile_id: impl Into<String>) -> Self {
        self.obfuscated_profile_id = Some(obfuscated_profile_id.into());
        self
    }
}

/// How a subscription purchase is cancelled: the body of
/// `purchases.subscriptionsv2.cancel`.
///
/// ```
/// use google_play_billing::purchases::{CancellationContext, CancellationType};
///
/// let context = CancellationContext::new(CancellationType::UserRequestedStopRenewals);
/// assert_eq!(context.etag, None);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct CancellationContext {
    /// Entity tag of the state the subscription is expected to be in, as
    /// found in [`SubscriptionPurchaseV2::etag`](super::SubscriptionPurchaseV2::etag).
    /// If it is set, Google Play cancels only while the subscription is
    /// still in that state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    /// Who asked for the cancellation and what it stops. Google Play
    /// requires one.
    #[serde(skip_serializing_if = "is_default")]
    pub cancellation_type: CancellationType,
}

impl CancellationContext {
    /// A cancellation of the given type, with no entity tag.
    pub fn new(cancellation_type: CancellationType) -> Self {
        Self {
            etag: None,
            cancellation_type,
        }
    }

    /// Cancels only while the subscription is in the state `etag` stands
    /// for.
    pub fn with_etag(mut self, etag: impl Into<String>) -> Self {
        self.etag = Some(etag.into());
        self
    }
}

string_enum! {
    /// Who asked for a cancellation and what it stops.
    pub enum CancellationType {
        /// Not specified.
        Unspecified => "CANCELLATION_TYPE_UNSPECIFIED",
        /// The user asked for it. Only the next renewal is stopped, and the
        /// subscription can be restored. The commitment of an installment
        /// plan still has to be paid to its end. Until then the subscription
        /// stays active, with a
        /// [pending cancellation](super::InstallmentPlan::pending_cancellation).
        /// With no payment of it left, it was cancelled at once.
        UserRequestedStopRenewals => "USER_REQUESTED_STOP_RENEWALS",
        /// The developer asked for it. The next payment is stopped, and the
        /// subscription cannot be restored. The rest of the commitment of an
        /// installment plan is not charged.
        DeveloperRequestedStopPayments => "DEVELOPER_REQUESTED_STOP_PAYMENTS",
    }
}

/// How a subscription purchase is revoked: the body of
/// `purchases.subscriptionsv2.revoke`.
///
/// Google Play requires one kind of refund, so start from
/// [`full_refund`](Self::full_refund),
/// [`prorated_refund`](Self::prorated_refund) or
/// [`item_based_refund`](Self::item_based_refund).
///
/// ```
/// use google_play_billing::purchases::RevocationContext;
///
/// let context = RevocationContext::prorated_refund().with_etag("etag");
/// assert!(context.prorated_refund.is_some());
/// assert!(context.full_refund.is_none());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct RevocationContext {
    /// Entity tag of the state the subscription is expected to be in, as
    /// found in [`SubscriptionPurchaseV2::etag`](super::SubscriptionPurchaseV2::etag).
    /// If it is set, Google Play revokes only while the subscription is
    /// still in that state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    /// Refunds the latest charge of every item of the subscription in full.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_refund: Option<RevocationContextFullRefund>,
    /// Refunds the part of what the user paid that covers the time the
    /// subscription had left.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prorated_refund: Option<RevocationContextProratedRefund>,
    /// Refunds and revokes one item of a subscription with add-ons.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_based_refund: Option<RevocationContextItemBasedRefund>,
}

impl RevocationContext {
    /// A revocation that refunds the latest charge of every item in full.
    pub fn full_refund() -> Self {
        Self {
            full_refund: Some(RevocationContextFullRefund {}),
            ..Self::default()
        }
    }

    /// A revocation that refunds the part of what the user paid that covers
    /// the time the subscription had left. Google Play refuses it for a
    /// prepaid plan, for a subscription that is paused, on hold or in its
    /// grace period, for one whose latest order was refunded in full already,
    /// and for one that has only the time left which a deferral added.
    /// [`full_refund`](Self::full_refund) takes each of them back.
    pub fn prorated_refund() -> Self {
        Self {
            prorated_refund: Some(RevocationContextProratedRefund {}),
            ..Self::default()
        }
    }

    /// A revocation of one item of a subscription with add-ons, named by its
    /// product ID.
    ///
    /// Fetch the purchase afterwards to see that the item has ended. Of two
    /// items that were paid for with one order, only the first was revoked:
    /// Google Play accepted the request for the second too, but that item went
    /// on and renewed, and could be revoked only then. To take back everything,
    /// use [`full_refund`](Self::full_refund), which also ended the item that
    /// was left.
    pub fn item_based_refund(product_id: impl Into<String>) -> Self {
        Self {
            item_based_refund: Some(RevocationContextItemBasedRefund {
                product_id: Some(product_id.into()),
            }),
            ..Self::default()
        }
    }

    /// Revokes only while the subscription is in the state `etag` stands
    /// for.
    pub fn with_etag(mut self, etag: impl Into<String>) -> Self {
        self.etag = Some(etag.into());
        self
    }
}

/// Marks a revocation with a full refund.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RevocationContextFullRefund {}

/// Marks a revocation with a prorated refund.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RevocationContextProratedRefund {}

/// Names the item a revocation refunds.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct RevocationContextItemBasedRefund {
    /// Product ID of the subscription item to revoke.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
}

/// How long the renewal of a subscription purchase is put off: the body of
/// `purchases.subscriptionsv2.defer`.
///
/// ```
/// use std::time::Duration;
///
/// use google_play_billing::purchases::DeferralContext;
///
/// let a_week = Duration::from_secs(7 * 24 * 60 * 60);
/// let context = DeferralContext::new(a_week, "etag").dry_run();
/// assert!(context.validate_only);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct DeferralContext {
    /// How much later every item of the subscription expires that has not
    /// ended. Google Play requires it.
    #[serde(
        with = "crate::serde_util::option_google_duration",
        skip_serializing_if = "Option::is_none"
    )]
    pub defer_duration: Option<Duration>,
    /// Entity tag of the state the subscription is in, as found in
    /// [`SubscriptionPurchaseV2::etag`](super::SubscriptionPurchaseV2::etag).
    /// Google Play requires it, and defers only while the subscription is
    /// still in that state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    /// Whether the request is a dry run: Google Play answers what the
    /// deferral would do and leaves the subscription as it is.
    #[serde(skip_serializing_if = "is_default")]
    pub validate_only: bool,
}

impl DeferralContext {
    /// A deferral by `defer_duration` of the subscription in the state
    /// `etag` stands for.
    pub fn new(defer_duration: Duration, etag: impl Into<String>) -> Self {
        Self {
            defer_duration: Some(defer_duration),
            etag: Some(etag.into()),
            validate_only: false,
        }
    }

    /// Makes the request a dry run, which leaves the subscription as it is.
    pub fn dry_run(mut self) -> Self {
        self.validate_only = true;
        self
    }
}

/// What `purchases.subscriptionsv2.defer` answers.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct DeferSubscriptionPurchaseResponse {
    /// When each item of the subscription expires after the deferral, without
    /// the items that had ended.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub item_expiry_time_details: Vec<ItemExpiryTimeDetails>,
}

/// When one item of a subscription expires after a deferral.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ItemExpiryTimeDetails {
    /// Product ID of the item, for example `premium_plan`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
    /// The new expiry time of the item.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub expiry_time: Option<Timestamp>,
}

/// Schedules the move of a subscription item to its transition target: the
/// body of `purchases.subscriptionsv2.schedulePlanTransition`.
///
/// The target is not part of the request. It is the base plan the catalog
/// names as the transition target of the plan the item is on.
///
/// Google Play requires one of two modes, so start from
/// [`tentative`](Self::tentative) or [`definite`](Self::definite).
///
/// ```
/// use google_play_billing::Timestamp;
/// use google_play_billing::purchases::SchedulePlanTransitionRequest;
///
/// let earliest: Timestamp = "2027-03-01T00:00:00Z".parse().unwrap();
/// let request = SchedulePlanTransitionRequest::tentative("student_plan", earliest);
/// assert!(request.tentative_transition.is_some());
/// assert!(request.definite_transition.is_none());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct SchedulePlanTransitionRequest {
    /// Product ID of the subscription item to move, for example
    /// `premium_plan`. Google Play requires it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
    /// The earliest time at which the item may move. It moves at its first
    /// renewal at or after this time. Google Play requires it.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub earliest_transition_effective_time: Option<Timestamp>,
    /// Set for a transition that can still be cancelled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tentative_transition: Option<TentativeTransition>,
    /// Set for a transition that cannot be cancelled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definite_transition: Option<DefiniteTransition>,
    /// Entity tag of the state the subscription is expected to be in, as
    /// found in [`SubscriptionPurchaseV2::etag`](super::SubscriptionPurchaseV2::etag).
    /// If it is set, Google Play schedules only while the subscription is
    /// still in that state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
}

impl SchedulePlanTransitionRequest {
    /// A transition that can still be cancelled, for a user who may yet do
    /// what keeps them on their plan.
    pub fn tentative(
        product_id: impl Into<String>,
        earliest_transition_effective_time: Timestamp,
    ) -> Self {
        Self {
            product_id: Some(product_id.into()),
            earliest_transition_effective_time: Some(earliest_transition_effective_time),
            tentative_transition: Some(TentativeTransition {}),
            ..Self::default()
        }
    }

    /// A transition that cannot be cancelled, for a user who cannot stay on
    /// their plan whatever they do. Neither the answer nor the purchase says
    /// that it is one: they look as for a tentative transition.
    pub fn definite(
        product_id: impl Into<String>,
        earliest_transition_effective_time: Timestamp,
    ) -> Self {
        Self {
            product_id: Some(product_id.into()),
            earliest_transition_effective_time: Some(earliest_transition_effective_time),
            definite_transition: Some(DefiniteTransition {}),
            ..Self::default()
        }
    }

    /// Schedules only while the subscription is in the state `etag` stands
    /// for.
    pub fn with_etag(mut self, etag: impl Into<String>) -> Self {
        self.etag = Some(etag.into());
        self
    }
}

/// Marks a plan transition that can still be cancelled.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TentativeTransition {}

/// Marks a plan transition that cannot be cancelled.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DefiniteTransition {}

/// What `purchases.subscriptionsv2.schedulePlanTransition` answers.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct SchedulePlanTransitionResponse {
    /// The transition of the item, as it is scheduled now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_transition_details: Option<PlanTransitionDetails>,
}

/// Cancels the plan transition of a subscription item: the body of
/// `purchases.subscriptionsv2.cancelPlanTransition`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct CancelPlanTransitionRequest {
    /// Product ID of the subscription item whose transition is cancelled,
    /// for example `premium_plan`. Google Play requires it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
    /// Entity tag of the state the subscription is expected to be in, as
    /// found in [`SubscriptionPurchaseV2::etag`](super::SubscriptionPurchaseV2::etag).
    /// If it is set, Google Play cancels only while the subscription is
    /// still in that state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
}

impl CancelPlanTransitionRequest {
    /// Cancels the transition of the item with the given product ID.
    pub fn new(product_id: impl Into<String>) -> Self {
        Self {
            product_id: Some(product_id.into()),
            etag: None,
        }
    }

    /// Cancels only while the subscription is in the state `etag` stands
    /// for.
    pub fn with_etag(mut self, etag: impl Into<String>) -> Self {
        self.etag = Some(etag.into());
        self
    }
}
