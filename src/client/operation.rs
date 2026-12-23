//! What a request does.

/// The method of the Google Play Developer API a request calls.
///
/// The client puts it into the extensions of every request it hands to a
/// [`Transport`](super::Transport). It names a request without the URL,
/// which can hold a purchase token, so name requests by it in logs and in
/// metrics:
///
/// ```
/// use google_play_billing::client::Operation;
/// use google_play_billing::client::http::Request;
///
/// fn label(request: &Request<Vec<u8>>) -> &'static str {
///     request
///         .extensions()
///         .get::<Operation>()
///         .map_or("unknown", Operation::id)
/// }
/// ```
///
/// It also says whether the method changes something, which tells a
/// transport whether sending a request again can do harm.
///
/// The push verifier of the `push-auth` feature puts one into its requests
/// too. They fetch the public keys Google signs the tokens of pushes with,
/// from `https://www.googleapis.com/oauth2/v3/certs`, as the operation
/// `oauth2.v3.certs`, which changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Operation {
    id: &'static str,
    path_template: &'static str,
    changes_state: bool,
}

impl Operation {
    /// The ID of the method in Google's description of the API, such as
    /// `androidpublisher.purchases.subscriptionsv2.get`, or
    /// `oauth2.v3.certs` for the public keys a push verifier fetches.
    pub fn id(&self) -> &'static str {
        self.id
    }

    /// The path of the method, with a placeholder in braces for each value a
    /// request fills in, such as
    /// `androidpublisher/v3/applications/{packageName}/purchases/subscriptionsv2/tokens/{token}`.
    /// It follows the base URL of the client, or `https://www.googleapis.com/`
    /// for the public keys a push verifier fetches.
    pub fn path_template(&self) -> &'static str {
        self.path_template
    }

    /// Whether the method changes something on Google's side, such as an
    /// acknowledgement, a consumption, a cancellation, a deferral or a
    /// refund. Only the methods that fetch change nothing.
    ///
    /// Go by this and not by the HTTP method: a fetch with a long query is
    /// sent as a `POST` (see [`Transport`](super::Transport)).
    ///
    /// A request that changes something and fails without an answer may
    /// have been carried out, so sending it again can repeat the change.
    /// That is safe only when the failure says the request was not sent:
    /// see [`TransportError::is_connect`](super::TransportError::is_connect).
    pub fn changes_state(&self) -> bool {
        self.changes_state
    }

    /// Whether the method fetches the purchase that a purchase token stands
    /// for.
    pub(crate) fn fetches_a_purchase(&self) -> bool {
        [methods::SUBSCRIPTIONS_V2_GET, methods::PRODUCTS_V2_GET].contains(self)
    }
}

/// A method that fetches.
const fn fetching(id: &'static str, path_template: &'static str) -> Operation {
    Operation {
        id,
        path_template,
        changes_state: false,
    }
}

/// A method that changes something.
const fn changing(id: &'static str, path_template: &'static str) -> Operation {
    Operation {
        id,
        path_template,
        changes_state: true,
    }
}

/// The methods the client calls, as revision 20261216 of the discovery
/// document of the API names them.
pub(crate) mod methods {
    use super::{Operation, changing, fetching};

    pub(crate) const SUBSCRIPTIONS_V2_GET: Operation = fetching(
        "androidpublisher.purchases.subscriptionsv2.get",
        "androidpublisher/v3/applications/{packageName}/purchases/subscriptionsv2/tokens/{token}",
    );
    pub(crate) const SUBSCRIPTIONS_ACKNOWLEDGE: Operation = changing(
        "androidpublisher.purchases.subscriptions.acknowledge",
        "androidpublisher/v3/applications/{packageName}/purchases/subscriptions/{subscriptionId}/tokens/{token}:acknowledge",
    );
    pub(crate) const SUBSCRIPTIONS_V2_CANCEL: Operation = changing(
        "androidpublisher.purchases.subscriptionsv2.cancel",
        "androidpublisher/v3/applications/{packageName}/purchases/subscriptionsv2/tokens/{token}:cancel",
    );
    pub(crate) const SUBSCRIPTIONS_V2_REVOKE: Operation = changing(
        "androidpublisher.purchases.subscriptionsv2.revoke",
        "androidpublisher/v3/applications/{packageName}/purchases/subscriptionsv2/tokens/{token}:revoke",
    );
    pub(crate) const SUBSCRIPTIONS_V2_DEFER: Operation = changing(
        "androidpublisher.purchases.subscriptionsv2.defer",
        "androidpublisher/v3/applications/{packageName}/purchases/subscriptionsv2/tokens/{token}:defer",
    );
    pub(crate) const SUBSCRIPTIONS_V2_SCHEDULE_PLAN_TRANSITION: Operation = changing(
        "androidpublisher.purchases.subscriptionsv2.scheduleplantransition",
        "androidpublisher/v3/applications/{packageName}/purchases/subscriptionsv2/tokens/{token}:schedulePlanTransition",
    );
    pub(crate) const SUBSCRIPTIONS_V2_CANCEL_PLAN_TRANSITION: Operation = changing(
        "androidpublisher.purchases.subscriptionsv2.cancelplantransition",
        "androidpublisher/v3/applications/{packageName}/purchases/subscriptionsv2/tokens/{token}:cancelPlanTransition",
    );
    pub(crate) const SUBSCRIPTIONS_V2_ACTIVATE_OFFER_TARGETING: Operation = changing(
        "androidpublisher.purchases.subscriptionsv2.activateoffertargeting",
        "androidpublisher/v3/applications/{packageName}/purchases/subscriptionsv2/tokens/{purchaseToken}:activateOfferTargeting",
    );
    pub(crate) const SUBSCRIPTIONS_V2_DEACTIVATE_OFFER_TARGETING: Operation = changing(
        "androidpublisher.purchases.subscriptionsv2.deactivateoffertargeting",
        "androidpublisher/v3/applications/{packageName}/purchases/subscriptionsv2/tokens/{purchaseToken}:deactivateOfferTargeting",
    );
    pub(crate) const PRODUCTS_V2_GET: Operation = fetching(
        "androidpublisher.purchases.productsv2.getproductpurchasev2",
        "androidpublisher/v3/applications/{packageName}/purchases/productsv2/tokens/{token}",
    );
    pub(crate) const PRODUCTS_ACKNOWLEDGE: Operation = changing(
        "androidpublisher.purchases.products.acknowledge",
        "androidpublisher/v3/applications/{packageName}/purchases/products/{productId}/tokens/{token}:acknowledge",
    );
    pub(crate) const PRODUCTS_CONSUME: Operation = changing(
        "androidpublisher.purchases.products.consume",
        "androidpublisher/v3/applications/{packageName}/purchases/products/{productId}/tokens/{token}:consume",
    );
    pub(crate) const VOIDED_PURCHASES_LIST: Operation = fetching(
        "androidpublisher.purchases.voidedpurchases.list",
        "androidpublisher/v3/applications/{packageName}/purchases/voidedpurchases",
    );
    pub(crate) const ORDERS_GET: Operation = fetching(
        "androidpublisher.orders.get",
        "androidpublisher/v3/applications/{packageName}/orders/{orderId}",
    );
    pub(crate) const ORDERS_BATCH_GET: Operation = fetching(
        "androidpublisher.orders.batchget",
        "androidpublisher/v3/applications/{packageName}/orders:batchGet",
    );
    pub(crate) const ORDERS_REFUND: Operation = changing(
        "androidpublisher.orders.refund",
        "androidpublisher/v3/applications/{packageName}/orders/{orderId}:refund",
    );
    pub(crate) const ORDERS_REVIEW_REFUND: Operation = changing(
        "androidpublisher.orders.reviewrefund",
        "androidpublisher/v3/applications/{packageName}/orders/{orderId}:reviewrefund",
    );
    pub(crate) const EXTERNAL_TRANSACTIONS_CREATE: Operation = changing(
        "androidpublisher.externaltransactions.createexternaltransaction",
        "androidpublisher/v3/applications/{packageName}/externalTransactions",
    );
    pub(crate) const EXTERNAL_TRANSACTIONS_GET: Operation = fetching(
        "androidpublisher.externaltransactions.getexternaltransaction",
        "androidpublisher/v3/applications/{packageName}/externalTransactions/{externalTransactionId}",
    );
    pub(crate) const EXTERNAL_TRANSACTIONS_REFUND: Operation = changing(
        "androidpublisher.externaltransactions.refundexternaltransaction",
        "androidpublisher/v3/applications/{packageName}/externalTransactions/{externalTransactionId}:refund",
    );

    /// Not a method of the API: the public keys Google signs the tokens of
    /// pushes with, which a push verifier fetches.
    #[cfg(feature = "push-auth")]
    pub(crate) const GOOGLE_PUBLIC_KEYS: Operation = fetching("oauth2.v3.certs", "oauth2/v3/certs");
}
