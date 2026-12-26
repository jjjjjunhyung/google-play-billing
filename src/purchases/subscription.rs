use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::{AcknowledgementState, Money};
use crate::clock;
use crate::conceal::debug_concealing;
use crate::serde_util::{is_default, string_enum};

/// The state of a subscription purchase, as returned by
/// `purchases.subscriptionsv2.get`.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct SubscriptionPurchaseV2 {
    /// Resource kind, `androidpublisher#subscriptionPurchaseV2`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// ISO 3166-1 alpha-2 billing region of the user when the subscription
    /// was granted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region_code: Option<String>,
    /// The items of the purchase. All of them are auto-renewing or all of
    /// them are prepaid.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub line_items: Vec<SubscriptionPurchaseLineItem>,
    /// When the subscription was granted. Absent while the first payment is
    /// pending, and if that payment never came.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub start_time: Option<Timestamp>,
    /// The current state of the subscription.
    #[serde(skip_serializing_if = "is_default")]
    pub subscription_state: SubscriptionState,
    /// Token of the purchase this one replaces: a re-signup before expiry, an
    /// upgrade or downgrade, an item the user added or removed, a top-up, or a
    /// switch between prepaid and auto-renewing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linked_purchase_token: Option<String>,
    /// Details of a pause: when the subscription resumes. Google Play gives
    /// them from the moment the user asks for the pause, while the
    /// subscription is still active, and not only in the paused state as its
    /// reference says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused_state_context: Option<PausedStateContext>,
    /// Details of a cancellation. Present only in the cancelled and expired
    /// states.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canceled_state_context: Option<CanceledStateContext>,
    /// Details of the grace period. Present only in the grace period state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_grace_period_state_context: Option<InGracePeriodStateContext>,
    /// Details of the account hold. Present only in the on-hold state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_hold_state_context: Option<OnHoldStateContext>,
    /// Present only for a test purchase.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_purchase: Option<TestPurchase>,
    /// Whether the purchase has been acknowledged.
    #[serde(skip_serializing_if = "is_default")]
    pub acknowledgement_state: AcknowledgementState,
    /// The identifiers the app attached to the purchase.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_account_identifiers: Option<ExternalAccountIdentifiers>,
    /// The user's profile, for a purchase made with Subscribe with Google.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscribe_with_google_info: Option<SubscribeWithGoogleInfo>,
    /// Entity tag of the current state. The endpoints that change a
    /// subscription take it to guard against concurrent changes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    /// Details of a purchase made outside the app. Present only for an
    /// unacknowledged resubscription made in the Play subscriptions center
    /// after the previous subscription expired. The acknowledgement can name
    /// its user, with [`ExternalAccountIds`](super::ExternalAccountIds).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub out_of_app_purchase_context: Option<OutOfAppPurchaseContext>,
}

debug_concealing! {
SubscriptionPurchaseV2 {
    kind,
    region_code,
    line_items,
    start_time,
    subscription_state,
    linked_purchase_token => "[purchase token]",
    paused_state_context,
    canceled_state_context,
    in_grace_period_state_context,
    on_hold_state_context,
    test_purchase,
    acknowledgement_state,
    external_account_identifiers,
    subscribe_with_google_info,
    etag,
    out_of_app_purchase_context,
}
}

impl SubscriptionPurchaseV2 {
    /// The latest expiry time among the items of the purchase.
    pub fn expiry_time(&self) -> Option<Timestamp> {
        self.line_items
            .iter()
            .filter_map(|item| item.expiry_time)
            .max()
    }

    /// Whether the purchase entitles the user to the subscription at `now`.
    ///
    /// This follows Google's subscription lifecycle guidance. Access is given
    /// while the subscription is active or in its grace period. A cancelled
    /// subscription keeps access until its expiry time. Every other state,
    /// including pending payment, account hold and pause, gives none.
    ///
    /// Nor does a change of plan or a top-up that was never paid for. After its
    /// payment was declined or cancelled, it came as active for some seconds,
    /// with the [`linked_purchase_token`](Self::linked_purchase_token) of the
    /// subscription that goes on, and without a
    /// [`start_time`](Self::start_time).
    ///
    /// The answer is for the purchase as a whole. A purchase with add-ons has
    /// several line items, and an active purchase can list an item that has
    /// expired or that the user does not own yet, such as the target of a
    /// deferred replacement. To decide access product by product, see
    /// [`items_granting_access_at`](Self::items_granting_access_at).
    pub fn grants_access_at(&self, now: Timestamp) -> bool {
        self.grants_access_when(|| now)
    }

    /// Whether the purchase entitles the user to the subscription right now.
    ///
    /// This is true for a purchase of any of your products. Ask
    /// `grants_access_to` for one of them, and store what
    /// `items_granting_access` returns.
    ///
    /// See [`grants_access_at`](Self::grants_access_at). The purchase is a
    /// snapshot, so fetch it again rather than keeping it around.
    ///
    /// The system clock is read only for a cancelled subscription. A clock
    /// set beyond the years a [`Timestamp`] holds counts as the earliest or
    /// the latest time there is.
    ///
    /// # Panics
    ///
    /// On `wasm32-unknown-unknown` the standard library has no clock. There
    /// the time comes from `jiff`, which reads it from JavaScript if its `js`
    /// feature is on and panics if it is not. Without it, give the time to
    /// [`grants_access_at`](Self::grants_access_at).
    pub fn grants_access(&self) -> bool {
        self.grants_access_when(clock::now)
    }

    /// The time is asked for only where the answer depends on it.
    fn grants_access_when(&self, now: impl FnOnce() -> Timestamp) -> bool {
        if self.is_unpaid_change() {
            return false;
        }
        match self.subscription_state {
            SubscriptionState::Active | SubscriptionState::InGracePeriod => true,
            SubscriptionState::Canceled => self.expiry_time().is_some_and(|expiry| expiry > now()),
            _ => false,
        }
    }

    /// Whether the purchase is a change of plan or a top-up that was never paid
    /// for. Google Play gives the time at which a subscription was granted. Of
    /// a deferred change its guide says that the time comes only once the
    /// change takes effect, so there a missing one tells nothing.
    pub(crate) fn is_unpaid_change(&self) -> bool {
        let deferred =
            |item: &SubscriptionPurchaseLineItem| item.deferred_item_replacement.is_some();
        self.linked_purchase_token.is_some()
            && self.start_time.is_none()
            && !self.line_items.iter().any(deferred)
    }

    /// The line items that entitle the user at `now`, product by product,
    /// as for a subscription with add-ons: the items the user owns and that
    /// have not expired, while the purchase is active, in its grace period or
    /// cancelled. In every other state, including pending payment, account
    /// hold and pause, no item does. Nor does one of a change that was never
    /// paid for, as [`grants_access_at`](Self::grants_access_at) says.
    ///
    /// An item is the user's once it has a
    /// [`latest_successful_order_id`](SubscriptionPurchaseLineItem::latest_successful_order_id)
    /// that is not empty: a purchase lists the product that is to replace an
    /// item before the user owns it. A purchase can have no order at all, as
    /// Google says of those with a promo code, so if no item of the purchase
    /// has that ID, a missing one does not count. An item has expired once its
    /// [`expiry_time`](SubscriptionPurchaseLineItem::expiry_time) is past, as
    /// an add-on the user removed does at the end of its billing period, and
    /// an item without an expiry time gives no access. During the grace
    /// period Google Play moves the expiry time of the items on.
    ///
    /// The time is the caller's to give, for example
    /// [`Timestamp::now`](crate::Timestamp::now) on a server. The purchase is
    /// a snapshot, so fetch it again rather than keeping it around.
    pub fn items_granting_access_at(
        &self,
        now: Timestamp,
    ) -> impl Iterator<Item = &SubscriptionPurchaseLineItem> {
        self.items_until_they_expire()
            .filter(move |item| item.expiry_time.is_some_and(|expiry| expiry > now))
    }

    /// The line items that entitle the user as long as they have not expired.
    fn items_until_they_expire(&self) -> impl Iterator<Item = &SubscriptionPurchaseLineItem> {
        let gives_access = matches!(
            self.subscription_state,
            SubscriptionState::Active
                | SubscriptionState::InGracePeriod
                | SubscriptionState::Canceled
        ) && !self.is_unpaid_change();
        // The user owns at least one item of a purchase that gives access. So
        // if none has an order, a missing one does not tell what is not owned.
        let has_orders = self.line_items.iter().any(|item| item.has_order());
        self.line_items
            .iter()
            .filter(move |item| gives_access && (item.has_order() || !has_orders))
    }

    /// Whether another item of the purchase names the product of `item` as the
    /// one that is to replace it.
    #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
    fn is_to_replace_another(&self, item: &SubscriptionPurchaseLineItem) -> bool {
        let product_id = item.product_id.as_deref();
        product_id.is_some_and(|product_id| !product_id.is_empty())
            && self.line_items.iter().any(|other| {
                let next = other.deferred_item_replacement.as_ref();
                !std::ptr::eq(other, item)
                    && next.is_some_and(|next| next.product_id.as_deref() == product_id)
            })
    }

    /// The line items that entitle the user right now. The product ID and the
    /// expiry time of each are what to store for the user: see
    /// [Storing a subscription](crate::purchases#storing-a-subscription).
    ///
    /// An item does if it is the user's and has not expired, by the rules of
    /// [`items_granting_access_at`](Self::items_granting_access_at). At least
    /// one item of a purchase that is active or in its grace period has not
    /// expired: that is what these states mean. So if all of the user's items
    /// say when they expire, the one that expires last has not, whatever the
    /// system clock shows, and gives access if it is the user's. The clock
    /// decides for the others. A deferred change of plan needs that: for some
    /// seconds after the old item had expired, the purchase was active and the
    /// new item was not the user's yet.
    ///
    /// The purchase is a snapshot, so fetch it again rather than keeping it
    /// around.
    ///
    /// The method is not there on `wasm32-unknown-unknown`, where the standard
    /// library has no clock. Give the time to
    /// [`items_granting_access_at`](Self::items_granting_access_at) there.
    #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
    pub fn items_granting_access(&self) -> impl Iterator<Item = &SubscriptionPurchaseLineItem> {
        let goes_on = self.subscription_state != SubscriptionState::Canceled;
        // An item that does not say when it expires may be the last, unless
        // it is not the user's yet.
        let all_say_when = self
            .items_until_they_expire()
            .all(|item| item.expiry_time.is_some() || self.is_to_replace_another(item));
        let last = if goes_on && all_say_when {
            self.expiry_time()
        } else {
            None
        };
        let now = clock::now();
        self.items_until_they_expire().filter(move |item| {
            item.expiry_time
                .is_some_and(|expiry| expiry > now || Some(expiry) == last)
        })
    }

    /// Whether the purchase gives the user the product `product_id` right now:
    /// whether one of its
    /// [`items_granting_access`](Self::items_granting_access) is for it.
    ///
    /// Ask this for each product your app sells rather than
    /// [`grants_access`](Self::grants_access), which is true for a purchase
    /// of any of them, the cheapest included.
    ///
    /// ```
    /// use google_play_billing::purchases::SubscriptionPurchaseV2;
    ///
    /// # fn main() -> Result<(), serde_json::Error> {
    /// let purchase: SubscriptionPurchaseV2 = serde_json::from_str(
    ///     r#"{
    ///         "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
    ///         "lineItems": [{
    ///             "productId": "basic",
    ///             "expiryTime": "2027-03-01T00:00:00Z",
    ///             "latestSuccessfulOrderId": "GPA.3345-1234-5678-90123"
    ///         }]
    ///     }"#,
    /// )?;
    ///
    /// assert!(purchase.grants_access());
    /// assert!(purchase.grants_access_to("basic"));
    /// assert!(!purchase.grants_access_to("premium"));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The purchase is a snapshot, so fetch it again rather than keeping it
    /// around.
    ///
    /// The method is not there on `wasm32-unknown-unknown`, where the standard
    /// library has no clock. Give the time to
    /// [`grants_access_to_at`](Self::grants_access_to_at) there.
    #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
    pub fn grants_access_to(&self, product_id: &str) -> bool {
        self.items_granting_access()
            .any(|item| item.product_id.as_deref() == Some(product_id))
    }

    /// Whether the purchase gives the user the product `product_id` at `now`:
    /// whether one of the
    /// [`items_granting_access_at`](Self::items_granting_access_at) that time
    /// is for it.
    ///
    /// The expiry time of an item decides here, also for a purchase that is
    /// active. So this can tell that an answer you kept is out of date:
    ///
    /// ```
    /// use google_play_billing::Timestamp;
    /// use google_play_billing::purchases::SubscriptionPurchaseV2;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let kept_since_february: SubscriptionPurchaseV2 = serde_json::from_str(
    ///     r#"{
    ///         "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
    ///         "lineItems": [{
    ///             "productId": "premium",
    ///             "expiryTime": "2027-03-01T00:00:00Z",
    ///             "latestSuccessfulOrderId": "GPA.3345-1234-5678-90123"
    ///         }]
    ///     }"#,
    /// )?;
    ///
    /// let february: Timestamp = "2027-02-14T00:00:00Z".parse()?;
    /// assert!(kept_since_february.grants_access_to_at("premium", february));
    /// // It may have renewed since: fetch it again.
    /// let march: Timestamp = "2027-03-14T00:00:00Z".parse()?;
    /// assert!(!kept_since_february.grants_access_to_at("premium", march));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Ask `grants_access_to` of an answer that just came. There the state of
    /// the purchase can count for more than the system clock:
    /// `items_granting_access` says when.
    pub fn grants_access_to_at(&self, product_id: &str, now: Timestamp) -> bool {
        self.items_granting_access_at(now)
            .any(|item| item.product_id.as_deref() == Some(product_id))
    }

    /// The identifiers that tie the purchase to an account in the app: those
    /// the app attached to it, or for a resubscription made in the Play Store
    /// after the subscription expired, those of the expired subscription.
    /// Identifiers that are all absent or empty count as none.
    ///
    /// Google suggests either to find the user a purchase belongs to. The
    /// expired subscription's are there only until the purchase is
    /// acknowledged, so record the purchase for its user before you
    /// acknowledge it.
    pub fn account_identifiers(&self) -> Option<&ExternalAccountIdentifiers> {
        let attached = self
            .external_account_identifiers
            .as_ref()
            .filter(|identifiers| identifiers.has_any());
        attached.or_else(|| {
            self.out_of_app_purchase_context
                .as_ref()?
                .expired_external_account_identifiers
                .as_ref()
                .filter(|identifiers| identifiers.has_any())
        })
    }

    /// The token of a purchase of the same user that came before this one,
    /// to find the user in your records: the purchase this one follows, as
    /// [`linked_purchase_token`](Self::linked_purchase_token) names it, or
    /// for a resubscription made in the Play Store after the subscription
    /// expired, the expired purchase.
    ///
    /// ```
    /// use std::collections::HashMap;
    ///
    /// use google_play_billing::purchases::SubscriptionPurchaseV2;
    ///
    /// /// The account a purchase belongs to. `accounts` is what your records
    /// /// say of the purchase tokens they know.
    /// fn account_of(
    ///     purchase: &SubscriptionPurchaseV2,
    ///     accounts: &HashMap<String, String>,
    /// ) -> Option<String> {
    ///     let attached = purchase
    ///         .account_identifiers()
    ///         .and_then(|identifiers| identifiers.obfuscated_external_account_id.clone());
    ///     attached.or_else(|| accounts.get(purchase.earlier_purchase_token()?).cloned())
    /// }
    /// ```
    ///
    /// It is for finding the user only. Whether the earlier purchase lost its
    /// access to this one is what
    /// [`replaced_purchase_token`](Self::replaced_purchase_token) says.
    pub fn earlier_purchase_token(&self) -> Option<&str> {
        self.linked_purchase_token.as_deref().or_else(|| {
            self.out_of_app_purchase_context
                .as_ref()?
                .expired_purchase_token
                .as_deref()
        })
    }

    /// The token of the purchase this one has replaced: by an upgrade, a
    /// downgrade, a re-signup before the old subscription expired, a switch
    /// between prepaid and auto-renewing, or a top-up of a prepaid plan.
    ///
    /// Google asks that the old token give no more access, so stop granting
    /// access by it and move its user to this purchase.
    ///
    /// ```
    /// use google_play_billing::purchases::{SubscriptionPurchaseV2, SubscriptionState};
    ///
    /// // The user changed to another plan.
    /// let mut purchase = SubscriptionPurchaseV2::default();
    /// purchase.linked_purchase_token = Some("old-token".to_owned());
    ///
    /// purchase.subscription_state = SubscriptionState::Pending;
    /// assert_eq!(purchase.replaced_purchase_token(), None);
    /// // It is paid for.
    /// purchase.subscription_state = SubscriptionState::Active;
    /// purchase.start_time = Some("2026-12-14T00:00:00Z".parse()?);
    /// assert_eq!(purchase.replaced_purchase_token(), Some("old-token"));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// It is `None` while this purchase waits for its payment, and if that
    /// payment never came: then the linked purchase token leads to the
    /// subscription the purchase was meant to replace, and that subscription
    /// goes on. The state does not tell: after its payment was declined or
    /// cancelled, such a purchase came as active for some seconds, and then as
    /// expired. What tells is that it has no [`start_time`](Self::start_time).
    /// Only a deferred change counts without one too, since Google's guide says
    /// that it gets one once it takes effect.
    ///
    /// It is `None` too in a state this version of the crate does not know.
    pub fn replaced_purchase_token(&self) -> Option<&str> {
        if self.is_unpaid_change() {
            return None;
        }
        match self.subscription_state {
            SubscriptionState::Active
            | SubscriptionState::InGracePeriod
            | SubscriptionState::OnHold
            | SubscriptionState::Paused
            | SubscriptionState::Canceled
            | SubscriptionState::Expired => self.linked_purchase_token.as_deref(),
            _ => None,
        }
    }

    /// Whether the purchase should be acknowledged.
    ///
    /// True while the purchase is unacknowledged and paid for, that is active,
    /// in its grace period or cancelled.
    ///
    /// Acknowledge only once the purchase is recorded for the user it belongs
    /// to. An acknowledgement tells Google Play that the user got what they
    /// paid for, and it removes
    /// [`out_of_app_purchase_context`](Self::out_of_app_purchase_context),
    /// which is what links a resubscription made in the Play Store to the
    /// user's expired purchase.
    ///
    /// Google Play refunds and revokes a new purchase that stays
    /// unacknowledged for three days, or for five minutes if it was made with
    /// a test card. A prepaid plan shorter than a week has half its duration
    /// instead. Each top-up of a prepaid plan is a new
    /// purchase with a purchase token of its own, and needs acknowledging
    /// like the first.
    ///
    /// Acknowledge a purchase of any of your products, not only of the one
    /// your code looks for, with the ID of a product it gives:
    ///
    /// ```
    /// use google_play_billing::purchases::SubscriptionPurchaseV2;
    ///
    /// /// The product ID to acknowledge a purchase with. `None` if it needs no
    /// /// acknowledgement, and also if it needs one but gives the user nothing.
    /// /// Google Play refunds that one if it stays unacknowledged.
    /// fn to_acknowledge(purchase: &SubscriptionPurchaseV2) -> Option<&str> {
    ///     if !purchase.needs_acknowledgement() {
    ///         return None;
    ///     }
    ///     purchase
    ///         .items_granting_access()
    ///         .find_map(|item| item.product_id.as_deref())
    /// }
    /// ```
    pub fn needs_acknowledgement(&self) -> bool {
        self.acknowledgement_state == AcknowledgementState::Pending
            && matches!(
                self.subscription_state,
                SubscriptionState::Active
                    | SubscriptionState::InGracePeriod
                    | SubscriptionState::Canceled
            )
            && !self.is_unpaid_change()
    }
}

string_enum! {
    /// The state of a subscription.
    pub enum SubscriptionState {
        /// Not specified.
        Unspecified => "SUBSCRIPTION_STATE_UNSPECIFIED",
        /// Created, with the first payment still pending.
        Pending => "SUBSCRIPTION_STATE_PENDING",
        /// Active.
        Active => "SUBSCRIPTION_STATE_ACTIVE",
        /// Paused. Auto-renewing plans only.
        Paused => "SUBSCRIPTION_STATE_PAUSED",
        /// A renewal payment failed and the grace period is running.
        /// Auto-renewing plans only.
        InGracePeriod => "SUBSCRIPTION_STATE_IN_GRACE_PERIOD",
        /// On account hold after a failed renewal. Auto-renewing plans only.
        OnHold => "SUBSCRIPTION_STATE_ON_HOLD",
        /// Cancelled but not expired yet. Auto-renewing plans only.
        Canceled => "SUBSCRIPTION_STATE_CANCELED",
        /// Expired. A purchase whose pending payment was declined or cancelled
        /// came so too, without a
        /// [`start_time`](SubscriptionPurchaseV2::start_time).
        Expired => "SUBSCRIPTION_STATE_EXPIRED",
        /// The pending transaction was cancelled. If it was for an existing
        /// subscription, the linked purchase token leads to that subscription.
        /// A payment that was declined, and one that the user cancelled in the
        /// Play Store, led to [`Expired`](Self::Expired) instead.
        PendingPurchaseCanceled => "SUBSCRIPTION_STATE_PENDING_PURCHASE_CANCELED",
    }
}

/// One item of a subscription purchase.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct SubscriptionPurchaseLineItem {
    /// Product ID of the subscription, for example `monthly001`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
    /// When the item expired, or will expire unless it is extended, for
    /// example by a renewal.
    ///
    /// Absent for the product a deferred change leads to, until the change
    /// takes effect. While the first payment is pending it is
    /// `1970-01-01T00:00:00Z`.
    ///
    /// A later time does not mean that the item was renewed: while Google Play
    /// renewed a test subscription, which took up to three minutes, each
    /// answer had another time, about two minutes ahead. The item has another
    /// [`latest_successful_order_id`](Self::latest_successful_order_id) once
    /// it is renewed.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub expiry_time: Option<Timestamp>,
    /// Present if the item renews automatically.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_renewing_plan: Option<AutoRenewingPlan>,
    /// Present if the item is prepaid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prepaid_plan: Option<PrepaidPlan>,
    /// The base plan and offer the item was bought with. Google's guide says
    /// that a transition to another plan of the product changes it, but it went
    /// on naming the old plan, also after the next renewal. The plan the item
    /// has moved to is the one that
    /// [`plan_transition_details`](AutoRenewingPlan::plan_transition_details)
    /// names. A transition to a plan of another product adds an item, which
    /// names its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_details: Option<OfferDetails>,
    /// The pricing phase the item is in. It says nothing for an item the user
    /// does not own yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_phase: Option<OfferPhase>,
    /// ID of the latest successful order for the item. Absent for the product a
    /// deferred change leads to, until the change takes effect, and where there
    /// is no order, as Google says of purchases with a promo code. So do not use
    /// it as a key in your records. Nor does it mean that the user paid: a
    /// purchase whose first payment is pending has one. An item that ended when
    /// it moved to a plan of another product went on having the newest order of
    /// the purchase.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_successful_order_id: Option<String>,
    /// The promotion applied at signup, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signup_promotion: Option<SignupPromotion>,
    /// The item this one replaced. Available for 60 days after the purchase.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_replacement: Option<ItemReplacement>,
    /// Present if another product is set to replace the item later.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deferred_item_replacement: Option<DeferredItemReplacement>,
    /// Present if the item is set to be removed at the next renewal. From then
    /// on this is absent, and the item is still listed, with the time it
    /// expired.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deferred_item_removal: Option<DeferredItemRemoval>,
    /// Developer-targeted offers registered for the item.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub developer_targeted_offers: Vec<DeveloperTargetedOffer>,
}

impl SubscriptionPurchaseLineItem {
    fn has_order(&self) -> bool {
        let order_id = self.latest_successful_order_id.as_deref();
        order_id.is_some_and(|order_id| !order_id.is_empty())
    }
}

/// An item that renews automatically.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct AutoRenewingPlan {
    /// Whether the item is set to renew, that is, the user has not cancelled.
    /// It stays true while the cancellation of an installment plan is
    /// [pending](InstallmentPlan::pending_cancellation).
    #[serde(skip_serializing_if = "is_default")]
    pub auto_renew_enabled: bool,
    /// The current recurring price, before discounts and taxes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recurring_price: Option<Money>,
    /// The latest price change of the item since signup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_change_details: Option<SubscriptionItemPriceChangeDetails>,
    /// The latest price step-up that needs the user's consent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_step_up_consent_details: Option<PriceStepUpConsentDetails>,
    /// The commitment of an installment plan and its state. For a plan that goes
    /// on from month to month after its commitment, it was absent from the last
    /// committed payment on. A pending cancellation was not to be seen any more
    /// then, and still the item expired at the end of that period. For a plan
    /// whose commitment starts again, both stayed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installment_details: Option<InstallmentPlan>,
    /// The latest plan transition attached to the item.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_transition_details: Option<PlanTransitionDetails>,
}

/// A prepaid item.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct PrepaidPlan {
    /// When top-up purchases become possible. Absent once the plan expired.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub allow_extend_after_time: Option<Timestamp>,
}

/// The base plan and offer of a line item.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct OfferDetails {
    /// ID of the base plan.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_plan_id: Option<String>,
    /// ID of the offer. Present only for discounted offers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_id: Option<String>,
    /// The latest tags of the offer, including those inherited from the base
    /// plan.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub offer_tags: Vec<String>,
}

/// The pricing phase of a line item. One member is set.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct OfferPhase {
    /// Set during a free trial.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_trial: Option<FreeTrialOfferPhase>,
    /// Set during an introductory price phase.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub introductory_price: Option<IntroductoryPriceOfferPhase>,
    /// Set during the base price phase.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_price: Option<BasePriceOfferPhase>,
    /// Set during a proration period.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proration_period: Option<ProrationPeriodOfferPhase>,
}

/// Marks a free trial phase.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FreeTrialOfferPhase {}

/// Marks an introductory price phase.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct IntroductoryPriceOfferPhase {}

/// Marks the base price phase.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BasePriceOfferPhase {}

/// A proration period phase.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ProrationPeriodOfferPhase {
    /// The phase the item was in before the proration period. Set only when
    /// the proration period replaced an existing phase.
    #[serde(skip_serializing_if = "is_default")]
    pub original_offer_phase_type: OriginalOfferPhaseType,
}

string_enum! {
    /// The pricing phase that preceded a proration period.
    pub enum OriginalOfferPhaseType {
        /// Not specified.
        Unspecified => "ORIGINAL_OFFER_PHASE_TYPE_UNSPECIFIED",
        /// The base price phase.
        Base => "BASE",
        /// An introductory price phase.
        Introductory => "INTRODUCTORY",
        /// A free trial.
        FreeTrial => "FREE_TRIAL",
    }
}

/// The promotion applied to an item at signup. One member is set.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct SignupPromotion {
    /// Set if a one-time code was applied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub one_time_code: Option<OneTimeCode>,
    /// Set if a vanity code was applied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vanity_code: Option<VanityCode>,
}

/// Marks a single-use promotion code.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct OneTimeCode {}

/// A predefined promotion code that can be used many times.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct VanityCode {
    /// The promotion code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub promotion_code: Option<String>,
}

/// The item a line item replaced.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ItemReplacement {
    /// Product ID of the replaced item.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
    /// Base plan ID of the replaced item.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_plan_id: Option<String>,
    /// Offer ID of the replaced item, if it had one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_id: Option<String>,
    /// How the replacement was applied.
    #[serde(skip_serializing_if = "is_default")]
    pub replacement_mode: ReplacementMode,
}

string_enum! {
    /// How one subscription item replaces another.
    pub enum ReplacementMode {
        /// Not specified.
        Unspecified => "REPLACEMENT_MODE_UNSPECIFIED",
        /// The new plan is prorated and credited from the old plan.
        WithTimeProration => "WITH_TIME_PRORATION",
        /// The user is charged a prorated price for the new plan.
        ChargeProratedPrice => "CHARGE_PRORATED_PRICE",
        /// The new plan replaces the old one without prorating the time.
        WithoutProration => "WITHOUT_PRORATION",
        /// The user is charged the full price of the new plan.
        ChargeFullPrice => "CHARGE_FULL_PRICE",
        /// The old plan is cancelled and the new plan starts when it expires.
        Deferred => "DEFERRED",
        /// The plan stays unchanged.
        KeepExisting => "KEEP_EXISTING",
    }
}

/// The product set to replace a line item later.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct DeferredItemReplacement {
    /// Product ID that will replace the current one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
}

/// Marks a line item that is set to be removed later.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DeferredItemRemoval {}

/// A developer-targeted offer registered for a line item.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct DeveloperTargetedOffer {
    /// ID of the targeted offer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_id: Option<String>,
    /// When the targeting was activated.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub activate_time: Option<Timestamp>,
}

/// A price change of a subscription item.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct SubscriptionItemPriceChangeDetails {
    /// The new recurring price.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_price: Option<Money>,
    /// How the price changes.
    #[serde(skip_serializing_if = "is_default")]
    pub price_change_mode: PriceChangeMode,
    /// Where the price change stands.
    #[serde(skip_serializing_if = "is_default")]
    pub price_change_state: PriceChangeState,
    /// The renewal at which the new price starts to apply. It can move later,
    /// for example because of a pause or a deferral. Present until the change
    /// takes effect or is cancelled, or the subscription is cancelled.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub expected_new_price_charge_time: Option<Timestamp>,
}

string_enum! {
    /// How the price of a subscription item changes.
    pub enum PriceChangeMode {
        /// Not specified.
        Unspecified => "PRICE_CHANGE_MODE_UNSPECIFIED",
        /// The price goes down.
        PriceDecrease => "PRICE_DECREASE",
        /// The price goes up and the user has to accept it. If they do not, the
        /// subscription expires at the renewal the new price would start with.
        PriceIncrease => "PRICE_INCREASE",
        /// The price goes up unless the user opts out.
        OptOutPriceIncrease => "OPT_OUT_PRICE_INCREASE",
    }
}

string_enum! {
    /// Where a price change stands.
    pub enum PriceChangeState {
        /// Not specified.
        Unspecified => "PRICE_CHANGE_STATE_UNSPECIFIED",
        /// Waiting for the user to agree.
        Outstanding => "OUTSTANDING",
        /// Confirmed, and not applied yet. A decrease, and an increase the user
        /// can opt out of, came confirmed from the start.
        Confirmed => "CONFIRMED",
        /// Applied: the user is charged the new price. It came too where that
        /// payment was declined and the grace period began.
        Applied => "APPLIED",
        /// The price change was cancelled. It came once the base plan had its
        /// old price back and that was applied to existing subscribers, and
        /// the subscription then renewed at the old price. Google's guide says
        /// that another price change cancels one in progress too, and takes
        /// its place at once. When the subscription was cancelled, revoked or
        /// replaced, the change stayed in the state it was in.
        Canceled => "CANCELED",
    }
}

/// A price step-up that needs the user's consent.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct PriceStepUpConsentDetails {
    /// Where the consent stands.
    #[serde(skip_serializing_if = "is_default")]
    pub state: PriceStepUpConsentState,
    /// The price that needs consent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_price: Option<Money>,
    /// When the consent is due. Without it by then, the subscription is
    /// cancelled.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub consent_deadline_time: Option<Timestamp>,
}

string_enum! {
    /// Where the consent to a price step-up stands.
    pub enum PriceStepUpConsentState {
        /// Not specified.
        Unspecified => "CONSENT_STATE_UNSPECIFIED",
        /// The user has not consented yet.
        Pending => "PENDING",
        /// The user consented and the new price has not taken effect yet.
        Confirmed => "CONFIRMED",
        /// The user consented and the new price has taken effect.
        Completed => "COMPLETED",
    }
}

/// The commitment of an installment plan.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct InstallmentPlan {
    /// Number of payments the user first committed to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_committed_payments_count: Option<i32>,
    /// Number of payments the user commits to after each commitment period.
    /// Absent if the plan turns into a normal auto-renewing subscription
    /// after the first commitment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subsequent_committed_payments_count: Option<i32>,
    /// Number of committed payments still to be made in this renewal cycle.
    /// With a commitment of three that starts again it was 2, 1 and 0 after
    /// the first three payments, and 2 after the fourth.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_committed_payments_count: Option<i32>,
    /// Present if the plan is set to cancel once the committed payments are
    /// made. Until then the subscription stays active, and has no
    /// [`canceled_state_context`](SubscriptionPurchaseV2::canceled_state_context).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_cancellation: Option<PendingCancellation>,
}

/// Marks an installment plan that is set to cancel.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PendingCancellation {}

/// A transition of an item to another plan.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct PlanTransitionDetails {
    /// Product ID the item moves to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
    /// Base plan ID the item moves to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_plan_id: Option<String>,
    /// Offer ID the item moves to, if the target is a discounted offer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_id: Option<String>,
    /// The schedule of the transition. Present once it has been scheduled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transition_info: Option<TransitionInfo>,
}

/// The schedule of a plan transition.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct TransitionInfo {
    /// Where the transition stands.
    #[serde(skip_serializing_if = "is_default")]
    pub transition_state: TransitionState,
    /// The default price of the base plan the item moves to. It came once the
    /// transition had started.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<Money>,
    /// When the transition is expected. It can move later, for example
    /// because of a pause or an account hold, and it moved by one renewal when
    /// the transition started. Absent once the transition is completed.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub expected_transition_time: Option<Timestamp>,
}

string_enum! {
    /// Where a plan transition stands.
    pub enum TransitionState {
        /// Not specified.
        Unspecified => "TRANSITION_STATE_UNSPECIFIED",
        /// Scheduled for the future. It was still so once the subscription was
        /// cancelled, and after it had ended, though the item renews no more.
        Scheduled => "SCHEDULED",
        /// Started: the user has been notified.
        InProgress => "IN_PROGRESS",
        /// Completed.
        Completed => "COMPLETED",
        /// Cancelled.
        Canceled => "CANCELED",
    }
}

/// Details of a paused subscription.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct PausedStateContext {
    /// When the subscription resumes automatically.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub auto_resume_time: Option<Timestamp>,
}

/// Details of a cancelled or expired subscription. One member is set.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct CanceledStateContext {
    /// Set if the user cancelled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_initiated_cancellation: Option<UserInitiatedCancellation>,
    /// Set if Google Play cancelled, for example after a billing problem.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_initiated_cancellation: Option<SystemInitiatedCancellation>,
    /// Set if the developer cancelled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub developer_initiated_cancellation: Option<DeveloperInitiatedCancellation>,
    /// Set if a new subscription replaced this one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement_cancellation: Option<ReplacementCancellation>,
}

/// A cancellation by the user.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct UserInitiatedCancellation {
    /// When the user cancelled. Access can continue after this time: the
    /// expiry time of the line items decides. After a
    /// [pending cancellation](InstallmentPlan::pending_cancellation) it was the
    /// time the commitment ended.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub cancel_time: Option<Timestamp>,
    /// What the user answered in the cancellation survey of the Play Store. It
    /// was gone once the backend had cancelled the subscription too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_survey_result: Option<CancelSurveyResult>,
}

/// The user's answer to the cancellation survey.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct CancelSurveyResult {
    /// The reason the user picked.
    #[serde(skip_serializing_if = "is_default")]
    pub reason: CancelSurveyReason,
    /// The user's own words. Set only for the reason
    /// [`Others`](CancelSurveyReason::Others).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason_user_input: Option<String>,
}

debug_concealing! {
CancelSurveyResult {
    reason,
    reason_user_input => "[user input]",
}
}

string_enum! {
    /// A reason offered by the cancellation survey.
    pub enum CancelSurveyReason {
        /// Not specified.
        Unspecified => "CANCEL_SURVEY_REASON_UNSPECIFIED",
        /// The subscription was not used enough.
        NotEnoughUsage => "CANCEL_SURVEY_REASON_NOT_ENOUGH_USAGE",
        /// Technical problems with the app.
        TechnicalIssues => "CANCEL_SURVEY_REASON_TECHNICAL_ISSUES",
        /// The cost.
        CostRelated => "CANCEL_SURVEY_REASON_COST_RELATED",
        /// The user found a better app.
        FoundBetterApp => "CANCEL_SURVEY_REASON_FOUND_BETTER_APP",
        /// Another reason.
        Others => "CANCEL_SURVEY_REASON_OTHERS",
    }
}

/// Marks a cancellation by Google Play.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SystemInitiatedCancellation {}

/// Marks a cancellation by the developer.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DeveloperInitiatedCancellation {}

/// Marks a cancellation caused by a replacing subscription.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ReplacementCancellation {}

/// Details of a subscription in its grace period.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct InGracePeriodStateContext {
    /// Set if the renewal payment was declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renewal_declined: Option<RenewalDeclinedContext>,
}

/// Details of a subscription on account hold.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct OnHoldStateContext {
    /// Set if the renewal payment was declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renewal_declined: Option<RenewalDeclinedContext>,
}

/// A declined renewal payment.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct RenewalDeclinedContext {
    /// ID of the pending or failed order behind the state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_order_id: Option<String>,
}

/// Marks a test purchase.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TestPurchase {}

/// The identifiers the app attached to a purchase.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ExternalAccountIdentifiers {
    /// The account in the third-party service. Present only if account
    /// linking was part of the purchase flow.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_account_id: Option<String>,
    /// The obfuscated ID of the user's account in the app, if the app set one
    /// or account linking was part of the purchase flow.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obfuscated_external_account_id: Option<String>,
    /// The obfuscated ID of the user's profile in the app, if the app set one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obfuscated_external_profile_id: Option<String>,
}

debug_concealing! {
ExternalAccountIdentifiers {
    external_account_id => "[account ID]",
    obfuscated_external_account_id => "[account ID]",
    obfuscated_external_profile_id => "[profile ID]",
}
}

impl ExternalAccountIdentifiers {
    /// Whether one of the identifiers is there and not empty.
    fn has_any(&self) -> bool {
        [
            &self.external_account_id,
            &self.obfuscated_external_account_id,
            &self.obfuscated_external_profile_id,
        ]
        .into_iter()
        .any(|identifier| identifier.as_deref().is_some_and(|text| !text.is_empty()))
    }
}

/// The user's profile for a purchase made with Subscribe with Google.
///
/// The values are those at the time of the purchase.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct SubscribeWithGoogleInfo {
    /// Google profile ID of the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    /// Profile name of the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_name: Option<String>,
    /// Email address of the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email_address: Option<String>,
    /// Given name of the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub given_name: Option<String>,
    /// Family name of the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family_name: Option<String>,
}

debug_concealing! {
SubscribeWithGoogleInfo {
    profile_id => "[profile ID]",
    profile_name => "[name]",
    email_address => "[email address]",
    given_name => "[name]",
    family_name => "[name]",
}
}

/// Details of a subscription bought outside the app.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct OutOfAppPurchaseContext {
    /// Token of the last expired subscription for the same product. Use it
    /// only to find the user in your own records: Google stops answering for
    /// it 60 days after expiry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expired_purchase_token: Option<String>,
    /// The identifiers attached to that expired subscription.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expired_external_account_identifiers: Option<ExternalAccountIdentifiers>,
}

debug_concealing! {
OutOfAppPurchaseContext {
    expired_purchase_token => "[purchase token]",
    expired_external_account_identifiers,
}
}
