use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::AcknowledgementState;
use crate::conceal::debug_concealing;
use crate::serde_util::{is_default, string_enum};

/// The state of a one-time product purchase, as returned by
/// `purchases.productsv2.getproductpurchasev2`.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ProductPurchaseV2 {
    /// Resource kind, `androidpublisher#productPurchaseV2`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The items of the purchase.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub product_line_item: Vec<ProductLineItem>,
    /// The purchase state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_state_context: Option<PurchaseStateContext>,
    /// When the payment completed. Absent while the purchase is pending.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub purchase_completion_time: Option<Timestamp>,
    /// ID of the order. Absent while the payment is pending, and if the
    /// purchase has no order, such as one made with a promo code or a Play
    /// Games reward.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_id: Option<String>,
    /// Whether the purchase has been acknowledged.
    #[serde(skip_serializing_if = "is_default")]
    pub acknowledgement_state: AcknowledgementState,
    /// The obfuscated ID of the user's account in the app, if the app set one.
    /// Google Play can also recommend a product by itself, or give one as a
    /// reward, and what a user got that way came without the IDs of the app.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obfuscated_external_account_id: Option<String>,
    /// The obfuscated ID of the user's profile in the app, if the app set one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obfuscated_external_profile_id: Option<String>,
    /// ISO 3166-1 alpha-2 billing region of the user when the product was
    /// granted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region_code: Option<String>,
    /// Present only for a test purchase.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_purchase_context: Option<TestPurchaseContext>,
}

debug_concealing! {
ProductPurchaseV2 {
    kind,
    product_line_item,
    purchase_state_context,
    purchase_completion_time,
    order_id,
    acknowledgement_state,
    obfuscated_external_account_id => "[account ID]",
    obfuscated_external_profile_id => "[profile ID]",
    region_code,
    test_purchase_context,
}
}

impl ProductPurchaseV2 {
    /// The purchase state, [`Unspecified`](PurchaseState::Unspecified) if the
    /// response carries none.
    pub fn purchase_state(&self) -> PurchaseState {
        self.purchase_state_context
            .as_ref()
            .map(|context| context.purchase_state.clone())
            .unwrap_or_default()
    }

    /// Whether the payment completed.
    ///
    /// Google's guidance is to give the user the product only in this state,
    /// not while the purchase is pending. A purchase that was refunded as a whole
    /// is not in it any more: take back what you gave for it, unless you made the
    /// refund and let the user keep it. After a refund of some of the items it
    /// stays in this state, with fewer left, and after one of a part of the price
    /// with as many as before. See
    /// [Giving a one-time product](crate::purchases#giving-a-one-time-product).
    ///
    /// A purchase stays in this state once it is acknowledged or consumed, so
    /// this does not tell whether the user has the product already. Record
    /// the purchase token with what you give, and give it once for each
    /// token.
    ///
    /// ```
    /// use google_play_billing::purchases::ProductPurchaseV2;
    ///
    /// /// The products to give for a purchase, and how many of each.
    /// fn products(purchase: &ProductPurchaseV2) -> Vec<(&str, i32)> {
    ///     if !purchase.is_purchased() {
    ///         return Vec::new();
    ///     }
    ///     let items = purchase.product_line_item.iter();
    ///     items
    ///         .filter_map(|item| {
    ///             let offer = item.product_offer_details.as_ref();
    ///             // After a refund of some of them, fewer than were bought.
    ///             let left = offer.and_then(|offer| offer.refundable_quantity.or(offer.quantity));
    ///             Some((item.product_id.as_deref()?, left.unwrap_or(1)))
    ///         })
    ///         .collect()
    /// }
    ///
    /// # fn main() -> Result<(), serde_json::Error> {
    /// let purchase: ProductPurchaseV2 = serde_json::from_str(
    ///     r#"{
    ///         "purchaseStateContext": { "purchaseState": "PURCHASED" },
    ///         "productLineItem": [
    ///             { "productId": "coins", "productOfferDetails": { "quantity": 3 } }
    ///         ]
    ///     }"#,
    /// )?;
    /// assert_eq!(products(&purchase), [("coins", 3)]);
    /// # Ok(())
    /// # }
    /// ```
    pub fn is_purchased(&self) -> bool {
        self.purchase_state() == PurchaseState::Purchased
    }

    /// Whether the purchase should be acknowledged or consumed.
    ///
    /// True while the purchase is paid for and unacknowledged. Consuming a
    /// purchase also acknowledges it. Acknowledge or consume only once the
    /// product is recorded for the user. Google Play refunds and revokes a
    /// purchase that stays unacknowledged for three days, or for five minutes
    /// if it was made with a test card.
    ///
    /// This is false for a purchase that is acknowledged already, also for one
    /// that is still to be consumed: see
    /// [`needs_consumption`](Self::needs_consumption). The app can have
    /// acknowledged it itself. A product that Google Play recommended to the user
    /// came acknowledged, and one from a promo code redeemed in the Play Store
    /// can. Google Play does not refund such a purchase if you miss it.
    pub fn needs_acknowledgement(&self) -> bool {
        self.is_purchased() && self.acknowledgement_state == AcknowledgementState::Pending
    }

    /// Whether the purchase should be consumed, so that the user can buy again
    /// what it holds. The purchase does not say which products can be bought
    /// again, so `can_be_bought_again` tells that of a product ID.
    ///
    /// True while the purchase is paid for and unconsumed, whether it is
    /// acknowledged or not. Until it is consumed the user cannot buy any of it
    /// again. Consume it only once what it holds is recorded for the user.
    ///
    /// ```
    /// use google_play_billing::purchases::ProductPurchaseV2;
    ///
    /// # fn main() -> Result<(), serde_json::Error> {
    /// // The app has acknowledged it.
    /// let purchase: ProductPurchaseV2 = serde_json::from_str(
    ///     r#"{
    ///         "purchaseStateContext": { "purchaseState": "PURCHASED" },
    ///         "acknowledgementState": "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED",
    ///         "productLineItem": [{
    ///             "productId": "coins",
    ///             "productOfferDetails": {
    ///                 "consumptionState": "CONSUMPTION_STATE_YET_TO_BE_CONSUMED"
    ///             }
    ///         }]
    ///     }"#,
    /// )?;
    /// assert!(!purchase.needs_acknowledgement());
    /// assert!(purchase.needs_consumption(|product_id| product_id == "coins"));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The products of one purchase are consumed together: a request that named
    /// one of them consumed all. So this is false for a purchase that also holds
    /// a product to be bought once. What is left to do then, as for any other
    /// purchase, [`needs_acknowledgement`](Self::needs_acknowledgement) tells.
    /// The user cannot buy the rest of it again after that, so do not sell the
    /// two kinds in one purchase.
    ///
    /// Where the purchase does not say whether it was consumed, this is what
    /// `needs_acknowledgement` says, since consuming a purchase acknowledges it.
    pub fn needs_consumption(&self, mut can_be_bought_again: impl FnMut(&str) -> bool) -> bool {
        let is_unconsumed = |item: &ProductLineItem| {
            let details = item.product_offer_details.as_ref();
            match details.map(|details| &details.consumption_state) {
                Some(ConsumptionState::YetToBeConsumed) => true,
                Some(ConsumptionState::Consumed) => false,
                _ => self.needs_acknowledgement(),
            }
        };
        self.is_purchased()
            && self.product_line_item.iter().any(is_unconsumed)
            && self.product_line_item.iter().all(|item| {
                let product_id = item.product_id.as_deref();
                product_id.is_some_and(&mut can_be_bought_again)
            })
    }
}

/// The purchase state of a one-time product purchase.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct PurchaseStateContext {
    /// The purchase state.
    #[serde(skip_serializing_if = "is_default")]
    pub purchase_state: PurchaseState,
}

string_enum! {
    /// The state of a one-time product purchase.
    pub enum PurchaseState {
        /// Not specified.
        Unspecified => "PURCHASE_STATE_UNSPECIFIED",
        /// The payment completed.
        Purchased => "PURCHASED",
        /// The purchase was cancelled.
        Cancelled => "CANCELLED",
        /// The payment has not completed yet.
        Pending => "PENDING",
    }
}

/// One item of a one-time product purchase.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ProductLineItem {
    /// Product ID of the purchased product.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
    /// The offer the item was bought with and its state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_offer_details: Option<ProductOfferDetails>,
}

/// The offer of a one-time product line item and its state.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct ProductOfferDetails {
    /// ID of the purchase option.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_option_id: Option<String>,
    /// ID of the offer. Present only for offers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_id: Option<String>,
    /// The offer token the purchase was made with. It did not come with any
    /// purchase of a test app, made with an offer or without one, so go by
    /// [`offer_id`](Self::offer_id).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_token: Option<String>,
    /// The latest tags of the offer, including those inherited from the
    /// purchase option.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub offer_tags: Vec<String>,
    /// Quantity that was purchased. It can be more than one if the Play
    /// Console lets users buy several of the product at once: give the user
    /// that many, or as many as
    /// [`refundable_quantity`](Self::refundable_quantity) says are left.
    ///
    /// Google does not say here what an absent quantity means. For the older
    /// `purchases.products.get` it says that the quantity is then 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantity: Option<i32>,
    /// Quantity that has not been refunded. After a refund of some of a
    /// multi-quantity purchase, the user keeps this many.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refundable_quantity: Option<i32>,
    /// Whether the item has been consumed.
    #[serde(skip_serializing_if = "is_default")]
    pub consumption_state: ConsumptionState,
    /// Present only for a rental, which gives the user the product for a time:
    /// see [`RentOfferDetails`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rent_offer_details: Option<RentOfferDetails>,
    /// Present only for a preorder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preorder_offer_details: Option<PreorderOfferDetails>,
}

string_enum! {
    /// Whether a one-time product has been consumed.
    pub enum ConsumptionState {
        /// Not specified.
        Unspecified => "CONSUMPTION_STATE_UNSPECIFIED",
        /// Not consumed yet.
        YetToBeConsumed => "CONSUMPTION_STATE_YET_TO_BE_CONSUMED",
        /// Consumed.
        Consumed => "CONSUMPTION_STATE_CONSUMED",
    }
}

/// Marks a rental.
///
/// The purchase does not say when the rental ends. Work it out from the periods
/// you set for the purchase option that
/// [`purchase_option_id`](ProductOfferDetails::purchase_option_id) names: the
/// rental period starts at the
/// [`purchase_completion_time`](ProductPurchaseV2::purchase_completion_time), and
/// an expiration period, if you set one, when the user first uses the product.
/// The rental ends with the one that is over first.
///
/// `ClientBuilder::skip_unreadable_details` of the client can leave the completion
/// time out. Do not give a rental without it: look at the answer as Google sent
/// it, with `Call::raw`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RentOfferDetails {}

/// Details of a preorder.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct PreorderOfferDetails {
    /// When the preordered item is released.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::google_datetime"
    )]
    pub preorder_release_time: Option<Timestamp>,
}

/// Details of a test purchase.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[non_exhaustive]
pub struct TestPurchaseContext {
    /// The form of payment the test purchase used.
    #[serde(skip_serializing_if = "is_default")]
    pub fop_type: FopType,
}

string_enum! {
    /// The form of payment of a test purchase.
    pub enum FopType {
        /// Not specified.
        Unspecified => "FOP_TYPE_UNSPECIFIED",
        /// A test card.
        Test => "TEST",
    }
}
