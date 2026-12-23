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
//! # Storing a subscription
//!
//! Ask Google Play for a subscription when the app sends its purchase token,
//! and again after each notification about it. In between, your own records
//! answer. Store under the purchase token whose it is, and which products it
//! gives until when:
//!
//! ```
//! use google_play_billing::Timestamp;
//! use google_play_billing::purchases::SubscriptionPurchaseV2;
//!
//! /// The products a subscription gives its user now, each with the time it
//! /// expires.
//! fn products(purchase: &SubscriptionPurchaseV2) -> Vec<(String, Timestamp)> {
//!     purchase
//!         .items_granting_access()
//!         .filter_map(|item| Some((item.product_id.clone()?, item.expiry_time?)))
//!         .collect()
//! }
//! ```
//!
//! On `wasm32-unknown-unknown`, where the standard library has no clock, give the
//! time to [`items_granting_access_at`](SubscriptionPurchaseV2::items_granting_access_at)
//! instead.
//!
//! - Put these products in place of those the token gave before, also when there
//!   are none. A subscription that has ended, is paused or is on hold gives
//!   nothing, and the user must not keep what it gave until then.
//! - Do not store only that the purchase
//!   [gives access](SubscriptionPurchaseV2::grants_access). That is as true of
//!   the cheapest product as of the dearest.
//! - Once an expiry time you stored is past, fetch the purchase again before you
//!   turn the user away, and go by the items that give access then. It may have
//!   renewed without your having heard of it yet, or Google Play may still be
//!   trying to charge for the renewal.
//! - Fetch and store one at a time for each purchase token. Of two answers that
//!   come at the same moment, the older one could be stored last.
//! - Find the user by the
//!   [account identifiers](SubscriptionPurchaseV2::account_identifiers) of the
//!   purchase, or by an
//!   [earlier purchase](SubscriptionPurchaseV2::earlier_purchase_token) in your
//!   records. Take away what a purchase gave that this one has
//!   [replaced](SubscriptionPurchaseV2::replaced_purchase_token).
//! - Only once all that is stored, acknowledge the purchase if it
//!   [needs it](SubscriptionPurchaseV2::needs_acknowledgement), with the ID of a
//!   product it gives. If it needs it but gives the user nothing, do not:
//!   Google Play refunds a new purchase that stays unacknowledged.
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
