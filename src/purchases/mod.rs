//! The purchase resources of the Google Play Developer API.
//!
//! [`SubscriptionPurchaseV2`] and [`ProductPurchaseV2`] are what Google Play
//! answers when asked about a purchase token, and
//! [`VoidedPurchasesListResponse`] when asked which purchases were voided.
//! [`CancellationContext`] and [`RevocationContext`] are what it is told to
//! end a subscription, [`DeferralContext`] to put off its renewal, and
//! [`SchedulePlanTransitionRequest`] to move it to another plan.
//! [`SubscriptionPurchasesAcknowledgeRequest`] tells it whose a subscription
//! is. They need no network access: parse a response body with `serde_json`,
//! or let the client of this crate fetch and parse it.
//!
//! The types mirror revision `20261216` of the API. Each keeps the name of
//! the schema it mirrors, so the Google reference applies to it directly.
//!
//! # Absent fields
//!
//! Google leaves out fields that are unset. A field it left out reads as
//! `None`, as an empty list, as `false`, or as the `Unspecified` variant of
//! its enum. The two codes of a [`VoidedPurchase`] have no such variant and
//! read as code 0.
//!
//! # Fields this crate does not know
//!
//! A field the crate does not model is ignored when parsing, so it is lost if
//! the value is serialized again. A constant it does not know is kept in the
//! `Unknown` variant of its enum.
//!
//! # Times
//!
//! A time is a [`Timestamp`](crate::Timestamp). It is read the way the `jiff`
//! crate reads one: RFC 3339, which is what Google sends, with any offset
//! and up to nine fractional digits, and also the ISO 8601 forms close to
//! it, such as a time without seconds. It is written the way Google writes
//! it: in UTC, with no fractional digits or with three, six or nine.
//!
//! # Logging
//!
//! A purchase holds values that identify it or its buyer: the linked and
//! expired purchase tokens, the account and profile IDs, and for a purchase
//! made with Subscribe with Google the buyer's name and email address. A
//! voided purchase holds its purchase token, and an acknowledgement the IDs
//! it sends. Keep them out of your logs. The `Debug` output of the types here
//! shows that each is there and not what it is, as in
//! `linked_purchase_token: Some([purchase token])`. The fields themselves have
//! the values, and so has the purchase when it is serialized.

mod changes;
mod common;
mod product;
mod subscription;
mod voided;

pub use changes::{
    CancelPlanTransitionRequest, CancellationContext, CancellationType,
    DeferSubscriptionPurchaseResponse, DeferralContext, DefiniteTransition, ExternalAccountIds,
    ItemExpiryTimeDetails, RevocationContext, RevocationContextFullRefund,
    RevocationContextItemBasedRefund, RevocationContextProratedRefund,
    SchedulePlanTransitionRequest, SchedulePlanTransitionResponse,
    SubscriptionPurchasesAcknowledgeRequest, TentativeTransition,
};
pub use common::{AcknowledgementState, Money};
pub use product::{
    ConsumptionState, FopType, PreorderOfferDetails, ProductLineItem, ProductOfferDetails,
    ProductPurchaseV2, PurchaseState, PurchaseStateContext, RentOfferDetails, TestPurchaseContext,
};
pub use subscription::{
    AutoRenewingPlan, BasePriceOfferPhase, CancelSurveyReason, CancelSurveyResult,
    CanceledStateContext, DeferredItemRemoval, DeferredItemReplacement,
    DeveloperInitiatedCancellation, DeveloperTargetedOffer, ExternalAccountIdentifiers,
    FreeTrialOfferPhase, InGracePeriodStateContext, InstallmentPlan, IntroductoryPriceOfferPhase,
    ItemReplacement, OfferDetails, OfferPhase, OnHoldStateContext, OneTimeCode,
    OriginalOfferPhaseType, OutOfAppPurchaseContext, PausedStateContext, PendingCancellation,
    PlanTransitionDetails, PrepaidPlan, PriceChangeMode, PriceChangeState,
    PriceStepUpConsentDetails, PriceStepUpConsentState, ProrationPeriodOfferPhase,
    RenewalDeclinedContext, ReplacementCancellation, ReplacementMode, SignupPromotion,
    SubscribeWithGoogleInfo, SubscriptionItemPriceChangeDetails, SubscriptionPurchaseLineItem,
    SubscriptionPurchaseV2, SubscriptionState, SystemInitiatedCancellation, TestPurchase,
    TransitionInfo, TransitionState, UserInitiatedCancellation, VanityCode,
};
pub use voided::{
    PageInfo, TokenPagination, VoidedPurchase, VoidedPurchasesListResponse, VoidedReason,
    VoidedSource,
};
