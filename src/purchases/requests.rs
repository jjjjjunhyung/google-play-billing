use serde::{Deserialize, Serialize};

use crate::serde_util::{is_default, string_enum};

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
        /// plan still has to be paid to its end.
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
    /// the time the subscription had left.
    pub fn prorated_refund() -> Self {
        Self {
            prorated_refund: Some(RevocationContextProratedRefund {}),
            ..Self::default()
        }
    }

    /// A revocation of one item of a subscription with add-ons, named by its
    /// product ID.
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
