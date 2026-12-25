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
//! - Find the user by the purchase token, if you have stored it before. For a
//!   new one, go by the
//!   [account identifiers](SubscriptionPurchaseV2::account_identifiers) of the
//!   purchase, or by an
//!   [earlier purchase](SubscriptionPurchaseV2::earlier_purchase_token) in your
//!   records. A resubscription made in the Play Store can lose both when it is
//!   acknowledged, and then only your own record says whose it is.
//! - Take away what a purchase gave that this one has
//!   [replaced](SubscriptionPurchaseV2::replaced_purchase_token), and record that
//!   it was replaced: an older answer about it may still be on its way to your
//!   store.
//! - Do not store a change of plan or a top-up that still waits for its payment.
//!   The app has a token for it, from `PendingPurchaseUpdate`. Once it is paid
//!   for, the purchase has another token, which the app and the notifications
//!   give you.
//! - Only once all that is stored, acknowledge the purchase if it
//!   [needs it](SubscriptionPurchaseV2::needs_acknowledgement), with the ID of a
//!   product it gives. If it needs it but gives the user nothing, do not:
//!   Google Play refunds a new purchase that stays unacknowledged. With a top-up
//!   of a prepaid plan, it takes back what was left of the plan as well.
//!
//! # Giving a one-time product
//!
//! Store under the purchase token how many of each product the user has from the
//! purchase, and compare it with how many are left each time you fetch the
//! purchase:
//!
//! ```
//! use google_play_billing::purchases::{ProductLineItem, ProductPurchaseV2, PurchaseState};
//!
//! /// How many of `item` the purchase leaves the user. `None` says to change
//! /// nothing, as while the payment is pending.
//! fn left(purchase: &ProductPurchaseV2, item: &ProductLineItem) -> Option<i32> {
//!     match purchase.purchase_state() {
//!         PurchaseState::Purchased => {
//!             let offer = item.product_offer_details.as_ref();
//!             // A refund of some of them leaves fewer than were bought.
//!             let left = offer.and_then(|offer| offer.refundable_quantity.or(offer.quantity));
//!             Some(left.unwrap_or(1))
//!         }
//!         PurchaseState::Cancelled => Some(0),
//!         _ => None,
//!     }
//! }
//!
//! # fn main() -> Result<(), serde_json::Error> {
//! // Five were bought, and two of them refunded.
//! let purchase: ProductPurchaseV2 = serde_json::from_str(
//!     r#"{
//!         "purchaseStateContext": { "purchaseState": "PURCHASED" },
//!         "productLineItem": [{
//!             "productId": "coins",
//!             "productOfferDetails": { "quantity": 5, "refundableQuantity": 3 }
//!         }]
//!     }"#,
//! )?;
//! assert_eq!(left(&purchase, &purchase.product_line_item[0]), Some(3));
//! # Ok(())
//! # }
//! ```
//!
//! - Find the user by the purchase token, if you have stored it before. For a new
//!   one, go by the
//!   [account ID](ProductPurchaseV2::obfuscated_external_account_id) of the
//!   purchase. A product that Google Play itself recommended or gave as a reward
//!   came without one, and then the user is the one whose app sends you the token.
//!   Do not consume it before that: the app no longer sees it afterwards. What
//!   Google Play recommended came acknowledged already, so Google Play does not
//!   refund it if you never give it.
//! - Nothing is stored yet: give as many as are left, if any, and store how many.
//! - Fewer are left than you stored: take the difference back, and store what is
//!   left. One refund can show in a notification that the purchase was cancelled,
//!   in another that it was voided, and on the list of voided purchases. This way
//!   it counts once.
//! - A refund of a part of the price, as one made in Play Console, leaves as many
//!   as before: the user keeps them all. Only the order shows it, as
//!   [partially refunded](crate::orders::OrderState::PartiallyRefunded).
//! - Never give more than you stored, also when it is 0.
//! - `Orders::refund` of the client lets the user keep what was bought, and yet
//!   the purchase reads as cancelled from then on. Record such a refund before you
//!   make it. As long as the purchase reads as purchased, go on as above. Once it
//!   reads as cancelled, take back what is left only if it was voided as a whole, as
//!   a [`VoidedPurchase`] without a `voided_quantity` says, or if its order was
//!   refunded for a [chargeback](crate::orders::RefundReason::Chargeback). That can
//!   happen when your own refund has failed. A notification of a
//!   [full refund](crate::rtdn::VoidedRefundType::FullRefund) is a reason to look
//!   there, and no proof: the token of a push does not cover what the push says. A
//!   refund that lets the user keep the product voids nothing.
//! - A rental has [`rent_offer_details`](ProductOfferDetails::rent_offer_details),
//!   and gives the product for a time only.
//! - Only once all that is stored, consume the purchase if it
//!   [needs it](ProductPurchaseV2::needs_consumption), or else acknowledge it if it
//!   [needs that](ProductPurchaseV2::needs_acknowledgement). One request is for all
//!   the products of the purchase.
//!
//! # Refusing a purchase
//!
//! A purchase that is paid for can fail your own checks, such as one by an account
//! that you have banned. Then do not give what was bought, and do not acknowledge
//! or consume it. Google's guide says to refund it at once, rather than wait until
//! Google Play does for want of an acknowledgement: a one-time product with
//! `Orders::refund_and_revoke` of the client, and a subscription with
//! `Subscriptions::revoke` and [`RevocationContext::full_refund`].
//!
//! - If the purchase is another user's, turn down the request that sent its token
//!   and nothing more. A refund would take the purchase from the user who made it.
//!   Whose it is, your record of the token says. If you have none yet, go by the
//!   account ID of the purchase, if your app sets one
//!   ([one-time product](ProductPurchaseV2::obfuscated_external_account_id),
//!   [subscription](SubscriptionPurchaseV2::account_identifiers)), or by your
//!   record of an [earlier purchase](SubscriptionPurchaseV2::earlier_purchase_token).
//! - A one-time product without an order ID, as one that came with a promo code or
//!   as a Play Games reward, cannot be refunded. Google Play takes back a reward
//!   that has been unacknowledged for three days. What a promo code gave can come
//!   acknowledged already, and is not taken back then: just do not give the
//!   product. The user cannot buy it again until you consume it.
//!
//! # A store in SQL
//!
//! These tables, for PostgreSQL, hold what the sections above ask for:
//!
//! ```sql
//! CREATE TABLE purchase (
//!     purchase_token text PRIMARY KEY,
//!     user_id        bigint,
//!     -- Goes up with each change.
//!     version        integer NOT NULL,
//!     -- Another purchase took its place.
//!     replaced       boolean NOT NULL DEFAULT false,
//!     -- You refund it and let the user keep what it gave, unless it is voided.
//!     kept           boolean NOT NULL DEFAULT false,
//!     -- You are still to acknowledge or consume it.
//!     unsettled      boolean NOT NULL DEFAULT false
//! );
//! CREATE TABLE purchase_item (
//!     purchase_token text REFERENCES purchase,
//!     product_id     text,
//!     -- For a subscription.
//!     expiry_time    timestamptz,
//!     -- For a one-time product: how many the user has.
//!     quantity       integer,
//!     PRIMARY KEY (purchase_token, product_id)
//! );
//! ```
//!
//! Before you fetch a purchase, read what you have of it. No row counts as version
//! 0:
//!
//! ```sql
//! SELECT version, user_id, replaced, kept FROM purchase WHERE purchase_token = $1;
//! ```
//!
//! Begin the transaction once the answer is there, so that it does not wait for
//! Google Play. `$2` is the version you read, `$3` the user, and `$4` whether you
//! are to acknowledge or consume the purchase. For a subscription:
//!
//! ```sql
//! BEGIN;
//! INSERT INTO purchase (purchase_token, version) VALUES ($1, 0) ON CONFLICT DO NOTHING;
//! UPDATE purchase SET version = version + 1, user_id = $3, unsettled = $4
//!     WHERE purchase_token = $1 AND version = $2;
//! -- If that changed no row, the purchase was stored while you fetched it, and your
//! -- answer may be the older one. Roll back, and start again from the first query.
//!
//! DELETE FROM purchase_item WHERE purchase_token = $1;
//! -- For each item that gives access, unless the purchase was replaced:
//! INSERT INTO purchase_item (purchase_token, product_id, expiry_time) VALUES ($1, $5, $6);
//!
//! -- If this purchase has replaced `$7`:
//! INSERT INTO purchase (purchase_token, version, user_id, replaced) VALUES ($7, 1, $3, true)
//!     ON CONFLICT (purchase_token)
//!     DO UPDATE SET version = purchase.version + 1, replaced = true;
//! DELETE FROM purchase_item WHERE purchase_token = $7;
//! COMMIT;
//! ```
//!
//! - For a one-time product, compare `quantity` with what is left in place of the
//!   `DELETE` and what follows it, and change in the same transaction what the user
//!   has, such as a number of coins. Keep the row when nothing is left, so that the
//!   product is not given again.
//! - Acknowledge or consume the purchase after the `COMMIT`, and then set
//!   `unsettled` to false. A server can stop before it gets there, and no
//!   notification comes again for that. So look for rows that are `unsettled` from
//!   time to time, and handle each as if there had been a notification. Two of your
//!   servers can then send the request for the same purchase. That gives the user
//!   nothing twice, but Google Play may refuse the later one: fetch the purchase
//!   again to see that it is settled. Set `unsettled` to false without a request
//!   only if the purchase needs none any more. For products that can be bought
//!   again, [`needs_consumption`](ProductPurchaseV2::needs_consumption) says so:
//!   the purchase can be acknowledged and still unconsumed.
//! - Raise `version` with every other change of a row too, such as when you set
//!   `kept`.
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
