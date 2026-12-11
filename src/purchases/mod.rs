//! The purchase resources of the Google Play Developer API.
//!
//! [`SubscriptionPurchaseV2`] and [`ProductPurchaseV2`] are what Google Play
//! answers when asked about a purchase token. They need no network access:
//! parse a response body with `serde_json`, or let the client of this crate
//! fetch and parse it.
//!
//! The types mirror revision `20261210` of the API. Each keeps the name of
//! the schema it mirrors, so the Google reference applies to it directly.
//!
//! # Absent fields
//!
//! Google leaves out fields that are unset. A field it left out reads as
//! `None`, as an empty list, as `false`, or as the `Unspecified` variant of
//! its enum.
//!
//! # Fields this crate does not know
//!
//! A field the crate does not model is ignored when parsing, so it is lost if
//! the value is serialized again. A constant it does not know is kept in the
//! `Unknown` variant of its enum.
//!
//! # Logging
//!
//! A purchase holds values that identify it or its buyer: the linked and
//! expired purchase tokens, the account and profile IDs, and for a purchase
//! made with Subscribe with Google the buyer's name and email address. The
//! `Debug` output of a purchase contains them, so keep it out of your logs.

mod common;
mod product;
mod subscription;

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
