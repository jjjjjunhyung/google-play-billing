//! The run itself: what is fetched, what it is compared with, and what is
//! changed when the run is told to change something.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::future::IntoFuture;
use std::time::Duration;

use base64::Engine as _;
use google_play_billing::Timestamp;
use google_play_billing::client::{self, Client, StaticToken, VoidedPurchasesQuery};
use google_play_billing::orders::{Order, OrderState, OrdersReviewRefundRequest, RefundPreference};
use google_play_billing::purchases::{
    AcknowledgementState, CancelPlanTransitionRequest, CancellationContext, CancellationType,
    ConsumptionState, DeferSubscriptionPurchaseResponse, DeferralContext,
    ExternalAccountIdentifiers, ExternalAccountIds, PlanTransitionDetails, ProductPurchaseV2,
    RevocationContext, SchedulePlanTransitionRequest, SubscriptionPurchaseLineItem,
    SubscriptionPurchaseV2, SubscriptionPurchasesAcknowledgeRequest, SubscriptionState,
    TransitionState, VoidedPurchasesListResponse,
};
use google_play_billing::rtdn::{
    DeveloperNotification, Notification, PendingRefundReviewNotification, PushEnvelope,
    VoidedProductType,
};
use reqwest::Url;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use crate::config::{Action, Config, Credentials, Mode, Target};
use crate::google::{Failure, LONGEST_LEASE, Raw, Received, reason_name, status_name};
use crate::report::{NOTIFICATION, Report, is_known_constant, place};
use crate::shape::{is_between, member};

const SUBSCRIPTION_GET: &str = "purchases.subscriptionsv2.get";
const PRODUCT_GET: &str = "purchases.productsv2.getproductpurchasev2";
const ORDER_GET: &str = "orders.get";
const ORDER_BATCH_GET: &str = "orders.batchGet";
const VOIDED_LIST: &str = "purchases.voidedpurchases.list";
/// How many orders `orders.batchGet` takes at most.
const BATCH: usize = 1000;
/// What is wrong with a subscription that counts deliveries.
const DEAD_LETTER: &str = "Pub/Sub: the subscription has a dead-letter policy, under which reading the same messages run after run uses up their deliveries, so the run does not read it. Give the checker a pull subscription of its own without such a policy";
/// What a run says that Ctrl-C ended.
const STOPPED: &str = "stopped before its time";
/// A day, which is by how much `act defer` defers.
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// How far ahead `act schedule-transition` asks for the move. Google Play
/// wants 30 days, and 10 minutes for a purchase of a license tester.
const TRANSITION_AHEAD: Duration = Duration::from_secs(31 * 24 * 60 * 60);
const TEST_TRANSITION_AHEAD: Duration = Duration::from_secs(11 * 60);

/// Runs the checker and returns what it found. The error is a setting that
/// kept the run from starting.
pub async fn run(config: Config, mode: Mode) -> Result<Report, String> {
    run_until(config, mode, std::future::pending()).await
}

/// Runs the checker, and ends a `watch` before its time once `stop` is done.
/// The run is brought to its end all the same: it hands its messages back and
/// sums up what it found.
pub async fn run_until(
    config: Config,
    mode: Mode,
    stop: impl Future<Output = ()>,
) -> Result<Report, String> {
    if config.decline_refunds && !matches!(mode, Mode::Watch(_)) {
        return Err("GPB_DECLINE_REFUNDS applies to watch alone".to_owned());
    }
    if matches!(mode, Mode::Act(_)) {
        if config.acknowledge || !config.consume.is_empty() {
            return Err(
                "GPB_ACKNOWLEDGE and GPB_CONSUME apply to inspect and watch, not to act".to_owned(),
            );
        }
        if config.act_purchase.is_none() {
            return Err(
                "GPB_ACT_PURCHASE is not set: act changes the one purchase it names".to_owned(),
            );
        }
    }
    if matches!(mode, Mode::Act(action) if action.is_about_an_offer()) && config.act_offer.is_none()
    {
        return Err("GPB_ACT_OFFER is not set: it names the offer the action is about".to_owned());
    }
    let mut session = Session::open(config)?;
    match mode {
        Mode::Inspect => session.inspect().await,
        Mode::Watch(length) => session.watch(length, stop).await,
        Mode::Act(action) => session.act(action).await,
    }
    session.release().await;
    session.report.summary();
    Ok(session.report)
}

/// A purchase token a notification named or the settings gave, and when a
/// notification last spoke of it.
struct Known {
    token: String,
    at: Option<Timestamp>,
}

/// Why a lookup gave nothing. Either way it was reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Miss {
    /// The resource is gone, where that may be.
    Gone,
    /// The lookup failed, or what it returned is wrong.
    Failed,
}

/// What an answer of 404 or 410 means for a lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IfGone {
    /// Nothing: a purchase that a notification named long ago may be gone.
    Skip,
    /// A failure: the resource was there a moment ago.
    Fail,
}

struct Session {
    config: Config,
    client: Client,
    raw: Raw,
    report: Report,
    /// IDs of the Pub/Sub messages that were looked at.
    handled: HashSet<String>,
    /// The deliveries the run holds a lease on: the ID of each message, and
    /// the ID of the delivery that brought it last.
    leased: HashMap<String, String>,
    renewed: Instant,
    /// Whether the run looked at the settings of the subscription.
    looked: bool,
    /// Whether the subscription is one the run must not read.
    closed: bool,
    subscriptions: Vec<Known>,
    products: Vec<Known>,
    /// Order IDs the purchases named, still to be checked.
    orders: Vec<String>,
    checked_orders: HashSet<String>,
}

/// The answer of `orders.batchGet`.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Batch {
    #[serde(default)]
    orders: Vec<Order>,
}

impl Session {
    fn open(mut config: Config) -> Result<Self, String> {
        // The times and sizes that keep the leases from running out, whatever
        // the settings say. A lease lasts 600 seconds. A run looks whether
        // to renew its leases before every pull and every lookup, and
        // renews them if 120 seconds have passed. A lookup is at most two
        // rounds of a plain request (30 seconds for a token, 30 for the
        // answer) and a call through the crate (60), so 240 seconds, and a
        // renewal of at most 1000 leases is two requests of at most 30
        // seconds. That is 420 seconds at the longest from one renewal of a
        // lease to the next.
        config.pull_wait = config.pull_wait.min(Duration::from_secs(30));
        config.call_timeout = config.call_timeout.min(Duration::from_secs(60));
        config.lease_renewal = config.lease_renewal.min(Duration::from_secs(120));
        config.lease_limit = config.lease_limit.min(900);
        config.settle_wait = config.settle_wait.min(Duration::from_secs(30));
        let raw = Raw::new(&config)?;
        let builder = Client::builder().base_url(config.api_base_url.clone());
        let builder = match &config.credentials {
            Credentials::AccessToken(token) => {
                builder.token_source(StaticToken::new(token.clone()))
            }
            Credentials::ServiceAccountKey(key) => builder
                .service_account_json(key)
                .map_err(|error| describe(&Refusal::Client(error)))?,
        };
        let client = builder
            .build()
            .map_err(|error| describe(&Refusal::Client(error)))?;
        Ok(Self {
            config,
            client,
            raw,
            report: Report::start(),
            handled: HashSet::new(),
            leased: HashMap::new(),
            renewed: Instant::now(),
            looked: false,
            closed: false,
            subscriptions: Vec::new(),
            products: Vec::new(),
            orders: Vec::new(),
            checked_orders: HashSet::new(),
        })
    }

    /// Checks once what the Pub/Sub subscription holds and what the settings
    /// name.
    async fn inspect(&mut self) {
        self.drain().await;
        self.take_given_tokens();
        for token in newest_first(&self.subscriptions) {
            self.look_at_subscription(&token).await;
        }
        for token in newest_first(&self.products) {
            self.look_at_product(&token).await;
        }
        self.check_orders().await;
        self.check_voided_purchases().await;
    }

    /// Checks each purchase as its notification arrives, for `length` or
    /// until `stop` is done.
    async fn watch(&mut self, length: Duration, stop: impl Future<Output = ()>) {
        if self.config.pubsub_subscription.is_none() {
            self.report
                .finding("watch: GPB_PUBSUB_SUBSCRIPTION is not set");
            return;
        }
        self.look_until(length, stop).await;
        self.check_voided_purchases().await;
    }

    async fn look_until(&mut self, length: Duration, stop: impl Future<Output = ()>) {
        let mut stop = std::pin::pin!(stop);
        self.take_given_tokens();
        let given = [
            (Target::Subscription, newest_first(&self.subscriptions)),
            (Target::Product, newest_first(&self.products)),
        ];
        for (target, tokens) in given {
            for token in tokens {
                // The first look is also what has the run listen for Ctrl-C.
                if is_done(stop.as_mut()).await {
                    self.report.say(STOPPED);
                    return;
                }
                self.look_at(target, &token).await;
            }
        }
        let end = Instant::now() + length;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            let started = Instant::now();
            let wait = left.min(self.config.pull_wait);
            // Only the wait for messages is cut short, and no purchase that
            // is being looked at or changed.
            let pulled = tokio::select! {
                biased;
                () = &mut stop => {
                    self.report.say(STOPPED);
                    return;
                }
                pulled = self.pull(wait) => pulled,
            };
            let Ok((received, fresh)) = pulled else {
                return;
            };
            let mut touched: Vec<(Target, String)> = Vec::new();
            for notification in &fresh {
                if let Notification::PendingRefundReview(review) = &notification.payload
                    && self.config.decline_refunds
                {
                    self.decline(review).await;
                }
                if let Some(purchase) = purchase_of(notification)
                    && !touched.contains(&purchase)
                {
                    touched.push(purchase);
                }
            }
            for (target, token) in touched {
                self.look_at(target, &token).await;
            }
            self.check_orders().await;
            // An empty answer can come at once. Do not ask again right away.
            if received == 0 && started.elapsed() < Duration::from_secs(1) {
                tokio::time::sleep(Duration::from_secs(2).min(left)).await;
            }
        }
    }

    /// Changes the purchase whose fingerprint the settings give, and checks
    /// what became of it.
    ///
    /// The run changes no purchase but the one it was told by name. Which
    /// notifications a pull hands out is up to Pub/Sub, so a purchase can be
    /// missing from a run, and then nothing is changed.
    async fn act(&mut self, action: Action) {
        let Some(purchase) = self.config.act_purchase.clone() else {
            return;
        };
        self.take_given_tokens();
        self.drain().await;
        let named = |known: &[Known]| -> Vec<String> {
            known
                .iter()
                .filter(|known| fingerprint(&known.token) == purchase)
                .map(|known| known.token.clone())
                .collect()
        };
        let (subscriptions, products) = (named(&self.subscriptions), named(&self.products));
        let revoke = action == Action::RefundAndRevoke;
        match (subscriptions.as_slice(), products.as_slice()) {
            ([], []) => self.report.finding(
                "act: the run knows no purchase with that fingerprint, so nothing was changed",
            ),
            ([token], []) => {
                let Ok(before) = self.subscription(token, IfGone::Fail).await else {
                    return;
                };
                let active = match before.subscription_state {
                    SubscriptionState::Active | SubscriptionState::InGracePeriod => true,
                    // A user can cancel first and ask for the money back later.
                    SubscriptionState::Canceled => action == Action::Revoke,
                    // It would go on once it is paid for or resumed.
                    SubscriptionState::OnHold | SubscriptionState::Paused => {
                        matches!(action, Action::Cancel | Action::Revoke)
                    }
                    _ => false,
                };
                match action {
                    Action::Refund | Action::RefundAndRevoke => {
                        if let Some(order_id) = self.latest_order(&before).await {
                            self.refund(Target::Subscription, token, &order_id, revoke)
                                .await;
                        }
                    }
                    _ if !active => self
                        .report
                        .finding("act: the subscription is not active, so nothing was changed"),
                    Action::Cancel => self.cancel(token, &before).await,
                    Action::Revoke => self.revoke(token, &before).await,
                    Action::RevokeItem => self.revoke_item(token, &before).await,
                    Action::Defer => self.defer(token, &before).await,
                    Action::ScheduleTransition => self.schedule_transition(token, &before).await,
                    Action::CancelTransition => self.cancel_transition(token, &before).await,
                    Action::TargetOffer => self.target_offer(token, true).await,
                    Action::WithdrawOffer => self.target_offer(token, false).await,
                }
            }
            ([], [token]) => {
                let Ok(before) = self.product(token, IfGone::Fail).await else {
                    return;
                };
                match (action, before.order_id.clone()) {
                    (Action::Refund | Action::RefundAndRevoke, Some(order_id))
                        if before.is_purchased() =>
                    {
                        self.refund(Target::Product, token, &order_id, revoke).await;
                    }
                    (Action::Refund | Action::RefundAndRevoke, _) => self.report.finding(
                        "act: the purchase is not paid or names no order, so nothing was changed",
                    ),
                    _ => self
                        .report
                        .finding("act: a one-time product can only be refunded"),
                }
            }
            _ => self.report.finding(
                "act: more than one purchase has that fingerprint, so nothing was changed",
            ),
        }
    }

    /// Hands the messages the run leased back to the subscription, so the
    /// next run finds them.
    async fn release(&mut self) {
        let Some(subscription) = self.config.pubsub_subscription.clone() else {
            return;
        };
        let leased: Vec<String> = std::mem::take(&mut self.leased).into_values().collect();
        if leased.is_empty() {
            return;
        }
        if let Err(failure) = self.raw.lease(&subscription, &leased, 0).await {
            self.report.say(format!(
                "  note  the messages could not be handed back ({failure}): Pub/Sub does that itself within ten minutes"
            ));
        }
    }

    /// Keeps the messages of a long run from coming again while it lasts.
    async fn renew_leases(&mut self) {
        if self.renewed.elapsed() < self.config.lease_renewal {
            return;
        }
        self.renewed = Instant::now();
        let Some(subscription) = self.config.pubsub_subscription.clone() else {
            return;
        };
        let leased: Vec<String> = self.leased.values().cloned().collect();
        if leased.is_empty() {
            return;
        }
        if let Err(failure) = self.raw.lease(&subscription, &leased, LONGEST_LEASE).await {
            self.report
                .failed("Pub/Sub modifyAckDeadline", &failure.to_string());
        }
    }

    /// Looks at the settings of the subscription before the first pull.
    ///
    /// The run reads the same messages again and again and never
    /// acknowledges one. Under a dead-letter policy every such delivery is
    /// counted, also when its lease just runs out, and Pub/Sub moves the
    /// message away once the count is used up. So a subscription with such
    /// a policy is not read at all, and neither is one whose settings the
    /// run cannot see.
    async fn look_at_the_subscription(&mut self, subscription: &str) {
        match self.raw.subscription(subscription).await {
            Ok(settings) if settings.get("deadLetterPolicy").is_none_or(Value::is_null) => {}
            Ok(_) => {
                self.closed = true;
                self.report.finding(DEAD_LETTER);
            }
            Err(failure) => {
                self.closed = true;
                self.report.failed(
                    "Pub/Sub subscriptions.get",
                    &format!("{failure}, and the run does not pull before it has seen that the subscription has no dead-letter policy"),
                );
            }
        }
    }

    /// Pulls until the subscription has nothing more to give. Returns
    /// whether it got that far.
    async fn drain(&mut self) -> bool {
        if self.config.pubsub_subscription.is_none() {
            self.report
                .say("no Pub/Sub subscription is set: only the given purchase tokens are checked");
            return true;
        }
        // Pub/Sub may answer a pull with nothing while it still holds
        // messages, so one empty answer is not taken for the end.
        let mut empty = 0;
        for _ in 0..50 {
            match self.pull(self.config.pull_wait).await {
                Ok((0, _)) => empty += 1,
                Ok(_) => empty = 0,
                Err(()) => return false,
            }
            if empty == 2 {
                return true;
            }
        }
        self.report
            .say("  note  the subscription holds more messages than one run reads");
        false
    }

    /// Pulls once. Returns how many messages came and the notifications of
    /// the ones that are new to the run. An error was reported already.
    async fn pull(&mut self, wait: Duration) -> Result<(usize, Vec<DeveloperNotification>), ()> {
        let Some(subscription) = self.config.pubsub_subscription.clone() else {
            return Ok((0, Vec::new()));
        };
        if !self.looked {
            self.looked = true;
            self.look_at_the_subscription(&subscription).await;
        }
        if self.closed {
            return Err(());
        }
        // A pull brings up to a hundred messages, and each is one more lease
        // to renew.
        if self.leased.len() >= self.config.lease_limit {
            self.closed = true;
            self.report.finding(
                "Pub/Sub: the run holds leases on as many messages as it can renew in time, so it stops reading the subscription. Give the checker a subscription with fewer messages in it",
            );
            return Err(());
        }
        // A pull can wait for a while, and a run makes many of them.
        self.renew_leases().await;
        let received = match self.raw.pull(&subscription, wait).await {
            Ok(received) => received,
            Err(failure) => {
                self.report.failed("Pub/Sub pull", &failure.to_string());
                return Err(());
            }
        };
        // The settings said that deliveries are not counted. If a message
        // says they are, the settings have changed since.
        if received.iter().any(|one| one.counted) {
            self.closed = true;
            self.report.finding(DEAD_LETTER);
            return Err(());
        }
        // Keeps the messages from coming again while the run lasts.
        let mut ack_ids = Vec::new();
        for one in &received {
            let id = one.message.get("messageId").and_then(Value::as_str);
            self.leased
                .insert(id.unwrap_or(&one.ack_id).to_owned(), one.ack_id.clone());
            ack_ids.push(one.ack_id.clone());
        }
        if !ack_ids.is_empty()
            && let Err(failure) = self.raw.lease(&subscription, &ack_ids, LONGEST_LEASE).await
        {
            self.report
                .failed("Pub/Sub modifyAckDeadline", &failure.to_string());
        }
        let mut fresh = Vec::new();
        for one in &received {
            if let Some(notification) = self.notification(one) {
                self.remember(&notification);
                fresh.push(notification);
            }
        }
        Ok((received.len(), fresh))
    }

    /// Parses a message the way the crate offers, in each way it offers, and
    /// compares the result with the JSON the message carries. Returns nothing
    /// for a message the run saw before.
    fn notification(&mut self, received: &Received) -> Option<DeveloperNotification> {
        let message = &received.message;
        let Some(id) = message.get("messageId").and_then(Value::as_str) else {
            self.report
                .finding("notification: the Pub/Sub message has no messageId");
            return None;
        };
        if !self.handled.insert(id.to_owned()) {
            return None;
        }
        let data = message
            .get("data")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let typed = match DeveloperNotification::from_base64(data) {
            Ok(typed) => typed,
            // The crate's own words for the error. What is underneath can
            // quote the message, and is left out.
            Err(error) => {
                self.report.finding(format!("notification: {error}"));
                return None;
            }
        };
        let push = json!({"message": message, "subscription": self.config.pubsub_subscription});
        let pushed = PushEnvelope::from_slice(push.to_string().as_bytes())
            .and_then(|envelope| envelope.notification());
        match pushed {
            Ok(pushed) if pushed == typed => {}
            Ok(_) => self
                .report
                .finding("notification: the push envelope gives another notification"),
            Err(error) => self
                .report
                .finding(format!("notification: as a push body, {error}")),
        }
        let original = base64::engine::general_purpose::STANDARD
            .decode(data)
            .ok()
            .and_then(|json| serde_json::from_slice::<Value>(&json).ok());
        match original {
            Some(original) => self.report.examine(NOTIFICATION, &original, &typed),
            None => self
                .report
                .finding("notification: the crate parsed data that is not base64 of JSON"),
        }

        // The names of the types are the crate's own, and a type it does not
        // know shows as its number.
        let name = match &typed.payload {
            Notification::Subscription(change) => {
                format!("subscription {}", change.notification_type)
            }
            Notification::OneTimeProduct(change) => {
                format!("one-time product {}", change.notification_type)
            }
            Notification::VoidedPurchase(voided) => {
                format!(
                    "voided purchase {} {}",
                    voided.product_type, voided.refund_type
                )
            }
            Notification::PendingRefundReview(review) => {
                format!("pending refund review {}", review.refund_reason)
            }
            Notification::Test(_) => "test".to_owned(),
            Notification::Unknown(_) => "of a kind the crate does not know".to_owned(),
            _ => "of a kind the checker does not know".to_owned(),
        };
        self.report.notification(&name);
        if name.contains("UNKNOWN(") || name.contains("does not know") {
            self.report.finding(format!("notification: {name}"));
        }
        Some(typed)
    }

    /// Keeps the purchase token a notification names.
    fn remember(&mut self, notification: &DeveloperNotification) {
        let Some((target, token)) = purchase_of(notification) else {
            return;
        };
        let known = match target {
            Target::Subscription => &mut self.subscriptions,
            Target::Product => &mut self.products,
        };
        let at = Some(notification.event_time);
        match known.iter_mut().find(|known| known.token == token) {
            Some(known) => known.at = known.at.max(at),
            None => known.push(Known { token, at }),
        }
    }

    fn take_given_tokens(&mut self) {
        for (given, known) in [
            (&self.config.subscription_tokens, &mut self.subscriptions),
            (&self.config.product_tokens, &mut self.products),
        ] {
            for token in given {
                if !known.iter().any(|known| &known.token == token) {
                    known.push(Known {
                        token: token.clone(),
                        at: None,
                    });
                }
            }
        }
    }

    async fn look_at(&mut self, target: Target, token: &str) {
        match target {
            Target::Subscription => self.look_at_subscription(token).await,
            Target::Product => self.look_at_product(token).await,
        }
    }

    /// Fetches a subscription purchase, and acknowledges it if it needs that
    /// and the run is told to.
    async fn look_at_subscription(&mut self, token: &str) {
        let Ok(purchase) = self.subscription(token, IfGone::Skip).await else {
            return;
        };
        self.orders.extend(
            purchase
                .line_items
                .iter()
                .filter_map(|item| item.latest_successful_order_id.clone()),
        );
        if !(self.config.acknowledge && purchase.needs_acknowledgement()) {
            return;
        }
        let method = "purchases.subscriptions.acknowledge";
        let product_id = purchase
            .line_items
            .iter()
            .find_map(|item| item.product_id.clone());
        let Some(product_id) = product_id else {
            self.report.finding(format!(
                "{method}: the purchase names no product to acknowledge"
            ));
            return;
        };
        let (client, package_name) = (self.client.clone(), self.config.package_name.clone());
        let subscriptions = client.app(&package_name).subscriptions();
        // The app attaches no IDs to a resubscription made outside of it.
        // Those of the expired purchase go over to it with the
        // acknowledgement.
        let ids = purchase
            .out_of_app_purchase_context
            .as_ref()
            .and_then(|context| context.expired_external_account_identifiers.as_ref())
            .and_then(account_ids);
        let acknowledged = match &ids {
            Some(ids) => {
                self.report
                    .say("  acknowledging with the account IDs of the expired purchase");
                let request = SubscriptionPurchasesAcknowledgeRequest::new(ids.clone());
                let acknowledged = subscriptions.acknowledge_with(&product_id, token, &request);
                bounded(self.config.call_timeout, acknowledged).await
            }
            None => {
                let acknowledged = subscriptions.acknowledge(&product_id, token);
                bounded(self.config.call_timeout, acknowledged).await
            }
        };
        if let Err(error) = acknowledged {
            self.report.failed(method, &describe(&error));
            return;
        }
        self.report.worked(method);
        let Ok(after) = self.subscription(token, IfGone::Fail).await else {
            return;
        };
        if after.acknowledgement_state != AcknowledgementState::Acknowledged {
            let state = constant(&after.acknowledgement_state);
            self.report
                .finding(format!("{method}: the purchase is {state} afterwards"));
        }
        let attached = after.external_account_identifiers.as_ref();
        if ids.is_some() && attached.and_then(account_ids) != ids {
            self.report.finding(format!(
                "{method}: the purchase does not have the account IDs it was acknowledged with"
            ));
        }
    }

    /// Answers a refund review with the suggestion to decline the refund.
    async fn decline(&mut self, review: &PendingRefundReviewNotification) {
        // One pull can bring many reviews.
        self.renew_leases().await;
        let method = "orders.reviewrefund";
        let Some(order_id) = review.order_id.as_deref() else {
            self.report
                .finding(format!("{method}: the refund review names no order"));
            return;
        };
        self.orders.push(order_id.to_owned());
        let request = OrdersReviewRefundRequest::new(
            review.pending_refund_token.as_str(),
            RefundPreference::Decline,
        );
        let (client, package_name) = (self.client.clone(), self.config.package_name.clone());
        let answered = client
            .app(&package_name)
            .orders()
            .review_refund(order_id, &request);
        match bounded(self.config.call_timeout, answered).await {
            Ok(()) => {
                self.report.worked(method);
                self.report.say(format!("{method}  suggested to decline"));
            }
            Err(error) => self.report.failed(method, &describe(&error)),
        }
    }

    /// Fetches a one-time product purchase, and consumes or acknowledges it
    /// if the run is told to.
    async fn look_at_product(&mut self, token: &str) {
        let Ok(purchase) = self.product(token, IfGone::Skip).await else {
            return;
        };
        self.orders.extend(purchase.order_id.clone());
        if !purchase.is_purchased() {
            return;
        }
        let product_id = purchase
            .product_line_item
            .iter()
            .find_map(|item| item.product_id.clone());
        let (client, package_name) = (self.client.clone(), self.config.package_name.clone());
        let app = client.app(&package_name);
        let is_named = |product_id: &str| self.config.consume.iter().any(|one| one == product_id);
        let to_consume = purchase.needs_consumption(is_named);
        // One request would consume the others too.
        let names_one = purchase
            .product_line_item
            .iter()
            .any(|item| item.product_id.as_deref().is_some_and(is_named));
        if names_one && !to_consume && purchase.needs_consumption(|_| true) {
            self.report
                .say("  not consumed: GPB_CONSUME does not name all of its products");
        }
        let is_consumed = |after: &ProductPurchaseV2| {
            purchase.product_line_item.iter().all(|before| {
                after.product_line_item.iter().any(|item| {
                    let details = item.product_offer_details.as_ref();
                    item.product_id == before.product_id
                        && details.is_some_and(|details| {
                            details.consumption_state == ConsumptionState::Consumed
                        })
                })
            })
        };
        match product_id {
            Some(product_id) if to_consume => {
                let method = "purchases.products.consume";
                let consumed_now = app.products().consume(&product_id, token);
                match bounded(self.config.call_timeout, consumed_now).await {
                    Ok(()) => {
                        self.report.worked(method);
                        if let Ok(after) = self.product(token, IfGone::Fail).await
                            && !is_consumed(&after)
                        {
                            self.report.finding(format!(
                                "{method}: the purchase is not consumed afterwards"
                            ));
                        }
                    }
                    Err(error) => self.report.failed(method, &describe(&error)),
                }
            }
            Some(product_id) if self.config.acknowledge && purchase.needs_acknowledgement() => {
                let method = "purchases.products.acknowledge";
                let acknowledged = app.products().acknowledge(&product_id, token);
                match bounded(self.config.call_timeout, acknowledged).await {
                    Ok(()) => {
                        self.report.worked(method);
                        if let Ok(after) = self.product(token, IfGone::Fail).await
                            && after.acknowledgement_state != AcknowledgementState::Acknowledged
                        {
                            let state = constant(&after.acknowledgement_state);
                            self.report
                                .finding(format!("{method}: the purchase is {state} afterwards"));
                        }
                    }
                    Err(error) => self.report.failed(method, &describe(&error)),
                }
            }
            _ => {}
        }
    }

    async fn subscription(
        &mut self,
        token: &str,
        if_gone: IfGone,
    ) -> Result<SubscriptionPurchaseV2, Miss> {
        let name = fingerprint(token);
        let url = self
            .raw
            .app_url(&["purchases", "subscriptionsv2", "tokens", token]);
        let (client, package_name, token) = (
            self.client.clone(),
            self.config.package_name.clone(),
            token.to_owned(),
        );
        let purchase: SubscriptionPurchaseV2 = self
            .fetch(SUBSCRIPTION_GET, url, if_gone, move || {
                let (client, package_name, token) =
                    (client.clone(), package_name.clone(), token.clone());
                async move { client.app(&package_name).subscriptions().get(&token).await }
            })
            .await?;
        self.report.say(format!(
            "{SUBSCRIPTION_GET}  purchase {name}: {} {}, {} line item(s)",
            constant(&purchase.subscription_state),
            constant(&purchase.acknowledgement_state),
            purchase.line_items.len()
        ));
        let gives = if purchase.grants_access() {
            "gives"
        } else {
            "does not give"
        };
        self.report.say(format!("  the purchase {gives} access"));
        Ok(purchase)
    }

    async fn product(&mut self, token: &str, if_gone: IfGone) -> Result<ProductPurchaseV2, Miss> {
        let name = fingerprint(token);
        let url = self
            .raw
            .app_url(&["purchases", "productsv2", "tokens", token]);
        let (client, package_name, token) = (
            self.client.clone(),
            self.config.package_name.clone(),
            token.to_owned(),
        );
        let purchase: ProductPurchaseV2 = self
            .fetch(PRODUCT_GET, url, if_gone, move || {
                let (client, package_name, token) =
                    (client.clone(), package_name.clone(), token.clone());
                async move { client.app(&package_name).products().get(&token).await }
            })
            .await?;
        self.report.say(format!(
            "{PRODUCT_GET}  purchase {name}: {} {}, {} line item(s)",
            constant(&purchase.purchase_state()),
            constant(&purchase.acknowledgement_state),
            purchase.product_line_item.len()
        ));
        Ok(purchase)
    }

    /// Fetches an order a purchase named. Such an order is there.
    async fn order(&mut self, order_id: &str) -> Result<Order, Miss> {
        let url = self.raw.app_url(&["orders", order_id]);
        let (client, package_name, order_id) = (
            self.client.clone(),
            self.config.package_name.clone(),
            order_id.to_owned(),
        );
        let order: Order = self
            .fetch(ORDER_GET, url, IfGone::Fail, move || {
                let (client, package_name, order_id) =
                    (client.clone(), package_name.clone(), order_id.clone());
                async move { client.app(&package_name).orders().get(&order_id).await }
            })
            .await?;
        self.report.say(format!(
            "{ORDER_GET}  {}, {} line item(s)",
            constant(&order.state),
            order.line_items.len()
        ));
        Ok(order)
    }

    /// Fetches the orders the purchases named and the run has not fetched
    /// yet, one by one and as many in one request as Google takes.
    async fn check_orders(&mut self) {
        let mut fresh = Vec::new();
        for order_id in std::mem::take(&mut self.orders) {
            if self.checked_orders.insert(order_id.clone()) {
                fresh.push(order_id);
            }
        }
        for order_id in &fresh {
            // Reported if it failed, and the batch below says the rest.
            let _ = self.order(order_id).await;
        }
        for order_ids in fresh.chunks(self.config.batch_size.clamp(1, BATCH)) {
            let mut url = self.raw.app_url(&["orders:batchGet"]);
            url.query_pairs_mut().extend_pairs(
                order_ids
                    .iter()
                    .map(|order_id| ("orderIds", order_id.as_str())),
            );
            let (client, package_name, order_ids) = (
                self.client.clone(),
                self.config.package_name.clone(),
                order_ids.to_vec(),
            );
            let batch: Result<Batch, Miss> = self
                .fetch(ORDER_BATCH_GET, url, IfGone::Fail, move || {
                    let (client, package_name, order_ids) =
                        (client.clone(), package_name.clone(), order_ids.clone());
                    async move {
                        let orders = client
                            .app(&package_name)
                            .orders()
                            .batch_get(&order_ids)
                            .await?;
                        Ok(Batch { orders })
                    }
                })
                .await;
            if let Ok(batch) = batch {
                self.report.say(format!(
                    "{ORDER_BATCH_GET}  {} order(s)",
                    batch.orders.len()
                ));
            }
        }
    }

    /// Fetches the first page of the voided purchases of the app.
    async fn check_voided_purchases(&mut self) {
        let mut url = self.raw.app_url(&["purchases", "voidedpurchases"]);
        url.query_pairs_mut()
            .append_pair("type", "1")
            .append_pair("includeQuantityBasedPartialRefund", "true");
        let (client, package_name) = (self.client.clone(), self.config.package_name.clone());
        let page: Result<VoidedPurchasesListResponse, Miss> = self
            .fetch(VOIDED_LIST, url, IfGone::Fail, move || {
                let (client, package_name) = (client.clone(), package_name.clone());
                async move {
                    let query = VoidedPurchasesQuery::new()
                        .with_subscriptions()
                        .with_quantity_based_partial_refunds();
                    client
                        .app(&package_name)
                        .voided_purchases()
                        .list(&query)
                        .await
                }
            })
            .await;
        let Ok(page) = page else {
            return;
        };
        self.report.say(format!(
            "{VOIDED_LIST}  {} voided purchase(s)",
            page.voided_purchases.len()
        ));
        // These two are numbers, which the list of constants does not cover.
        let unknown = page.voided_purchases.iter().any(|voided| {
            voided.voided_source.name().is_none() || voided.voided_reason.name().is_none()
        });
        if unknown {
            self.report.finding(format!(
                "{VOIDED_LIST}: a voided purchase has a source or a reason the crate does not know"
            ));
        }
    }

    /// Fetches a resource twice: as the bytes Google sends, and through the
    /// crate. The bytes have to parse to what the crate returns, and the
    /// crate has to keep everything the bytes say.
    async fn fetch<T, F, Fut>(
        &mut self,
        method: &'static str,
        url: Url,
        if_gone: IfGone,
        through_crate: F,
    ) -> Result<T, Miss>
    where
        T: DeserializeOwned + Serialize + PartialEq,
        F: Fn() -> Fut,
        Fut: Future<Output = Result<T, client::Error>>,
    {
        // A run with many purchases to look at spends its time here.
        self.renew_leases().await;
        // What Google sent and what the client then returned, if it was
        // something else.
        let mut unequal: Option<(T, T)> = None;
        let mut explained = true;
        for attempt in 0..3 {
            let body = match self.raw.get(url.clone()).await {
                Ok(body) => body,
                Err(Failure::Status(code @ (404 | 410), _)) if if_gone == IfGone::Skip => {
                    self.report
                        .skipped(method, &format!("HTTP {code}, the purchase is gone"));
                    return Err(Miss::Gone);
                }
                Err(failure) => {
                    self.report.failed(method, &failure.to_string());
                    return Err(Miss::Failed);
                }
            };
            let Ok(original) = serde_json::from_slice::<Value>(&body) else {
                self.report.failed(method, "the answer is not JSON");
                return Err(Miss::Failed);
            };
            let mut text = serde_json::Deserializer::from_slice(&body);
            let typed: T = match serde_path_to_error::deserialize(&mut text) {
                Ok(typed) => typed,
                Err(error) => {
                    let place = place_of(method, error.path());
                    self.report
                        .failed(method, &format!("the answer does not parse at {place}"));
                    return Err(Miss::Failed);
                }
            };
            if let Some((before, between)) = &unequal {
                explained &= changed_meanwhile(before, between, &typed);
            }
            // The client was asked twice, and this answer only shows what
            // changes between two of them.
            if attempt == 2 {
                if !explained {
                    self.report.failed(
                        method,
                        "the client returns something else than the answer parses to",
                    );
                    return Err(Miss::Failed);
                }
                self.report.examine(method, &original, &typed);
                self.report.skipped(
                    method,
                    "each answer is another one, so what changes between them was not compared",
                );
                return Ok(typed);
            }
            match bounded(self.config.call_timeout, through_crate()).await {
                Ok(other) if other == typed => {
                    self.report.examine(method, &original, &typed);
                    self.report.worked(method);
                    return Ok(typed);
                }
                // The resource may have changed, or gone, between the two
                // requests. The next round tells. While Google Play renews a
                // subscription, each answer has another expiry time.
                Ok(other) => unequal = Some((typed, other)),
                Err(Refusal::Client(client::Error::Api(error)))
                    if attempt == 0 && (error.is_not_found() || error.is_gone()) => {}
                Err(error) => {
                    let why = format!(
                        "the client failed where the plain request worked: {}",
                        describe(&error)
                    );
                    self.report.failed(method, &why);
                    return Err(Miss::Failed);
                }
            }
        }
        Err(Miss::Failed)
    }

    /// The order of a subscription purchase that was created last. Each
    /// item of a subscription names an order of its own.
    async fn latest_order(&mut self, purchase: &SubscriptionPurchaseV2) -> Option<String> {
        let mut order_ids: Vec<String> = Vec::new();
        for item in &purchase.line_items {
            if let Some(order_id) = &item.latest_successful_order_id
                && !order_ids.contains(order_id)
            {
                order_ids.push(order_id.clone());
            }
        }
        if order_ids.len() < 2 {
            if order_ids.is_empty() {
                self.report.finding("act: the purchase names no order");
            }
            return order_ids.pop();
        }
        let mut latest: Option<(Timestamp, String)> = None;
        for order_id in order_ids {
            let created = match self.order(&order_id).await {
                Ok(order) => order.create_time,
                Err(_) => None,
            };
            let Some(created) = created else {
                self.report.finding(
                    "act: which order of the purchase is the newest is not known, so nothing was changed",
                );
                return None;
            };
            if latest.as_ref().is_none_or(|(at, _)| created > *at) {
                latest = Some((created, order_id));
            }
        }
        latest.map(|(_, order_id)| order_id)
    }

    /// Stops the renewals of a subscription. One that is paused or on hold
    /// gives no access that it could keep until it expires, so it ends.
    async fn cancel(&mut self, token: &str, before: &SubscriptionPurchaseV2) {
        let method = "purchases.subscriptionsv2.cancel";
        let (client, package_name) = (self.client.clone(), self.config.package_name.clone());
        let ends = matches!(
            before.subscription_state,
            SubscriptionState::OnHold | SubscriptionState::Paused
        );
        let mut context = CancellationContext::new(CancellationType::UserRequestedStopRenewals);
        if ends {
            // Google Play refuses it if the user has paid or resumed meanwhile.
            context.etag.clone_from(&before.etag);
        }
        let cancelled = client
            .app(&package_name)
            .subscriptions()
            .cancel(token, &context);
        let cancelled = bounded(self.config.call_timeout, cancelled).await;
        if let Err(error) = cancelled {
            self.report.failed(method, &describe(&error));
            return;
        }
        self.report.worked(method);
        let Ok(after) = self.subscription(token, IfGone::Fail).await else {
            return;
        };
        let (was, is) = (
            constant(&before.subscription_state),
            constant(&after.subscription_state),
        );
        self.report.say(format!("{method}  {was} -> {is}"));
        let expected = if ends {
            SubscriptionState::Expired
        } else {
            SubscriptionState::Canceled
        };
        // A subscription that is paid in instalments stays active until they
        // are paid, with the cancellation pending.
        let pending = after.line_items.iter().any(|item| {
            item.auto_renewing_plan
                .as_ref()
                .and_then(|plan| plan.installment_details.as_ref())
                .is_some_and(|plan| plan.pending_cancellation.is_some())
        });
        if after.subscription_state != expected && !pending {
            self.report.finding(format!(
                "{method}: the purchase is {is} afterwards, and no cancellation is pending"
            ));
        }
    }

    /// Ends a subscription, and refunds the time that was left. Google Play
    /// refuses that for a prepaid plan, and for a subscription that is paused,
    /// on hold or in its grace period. Those are refunded in full.
    async fn revoke(&mut self, token: &str, before: &SubscriptionPurchaseV2) {
        let method = "purchases.subscriptionsv2.revoke";
        let (client, package_name) = (self.client.clone(), self.config.package_name.clone());
        let prepaid = before
            .line_items
            .iter()
            .any(|item| item.prepaid_plan.is_some());
        let paid_for = matches!(
            before.subscription_state,
            SubscriptionState::Active | SubscriptionState::Canceled
        );
        let context = if paid_for && !prepaid {
            RevocationContext::prorated_refund()
        } else {
            // Google Play refuses it if the user has paid meanwhile.
            let mut context = RevocationContext::full_refund();
            context.etag.clone_from(&before.etag);
            context
        };
        let revoked = client
            .app(&package_name)
            .subscriptions()
            .revoke(token, &context);
        let revoked = bounded(self.config.call_timeout, revoked).await;
        if let Err(error) = revoked {
            self.report.failed(method, &describe(&error));
            return;
        }
        self.report.worked(method);
        let Ok(after) = self.subscription(token, IfGone::Fail).await else {
            return;
        };
        let (was, is) = (
            constant(&before.subscription_state),
            constant(&after.subscription_state),
        );
        self.report.say(format!("{method}  {was} -> {is}"));
        if after.subscription_state != SubscriptionState::Expired {
            self.report
                .finding(format!("{method}: the purchase is {is} afterwards"));
        }
    }

    /// Takes the last item of a subscription with add-ons back, with its
    /// refund. The other items have to stay.
    async fn revoke_item(&mut self, token: &str, before: &SubscriptionPurchaseV2) {
        let method = "purchases.subscriptionsv2.revoke, for one item";
        let last = before.line_items.last();
        let last = last.and_then(|item| item.product_id.as_deref());
        // A deferred change of plan has two items too, and one gives access.
        let given = products(before);
        let product_id =
            last.filter(|last| given.contains(last) && given.iter().any(|product| product != last));
        let Some(product_id) = product_id else {
            self.report.finding(format!(
                "{method}: the last item and another one do not both give access, so nothing was changed"
            ));
            return;
        };
        let (client, package_name) = (self.client.clone(), self.config.package_name.clone());
        let context = RevocationContext::item_based_refund(product_id);
        let revoked = client
            .app(&package_name)
            .subscriptions()
            .revoke(token, &context);
        if let Err(error) = bounded(self.config.call_timeout, revoked).await {
            self.report.failed(method, &describe(&error));
            return;
        }
        self.report.worked(method);
        let Ok(after) = self.subscription(token, IfGone::Fail).await else {
            return;
        };
        let left = products(&after);
        if left.contains(&product_id) {
            self.report
                .finding(format!("{method}: the item still gives access afterwards"));
        } else if given
            .iter()
            .any(|product| *product != product_id && !left.contains(product))
        {
            self.report
                .finding(format!("{method}: another item gives no access afterwards"));
        } else {
            self.report.say(format!(
                "{method}  the item gives no access any more, and the others do"
            ));
        }
    }

    /// Schedules the move of an item to the transition target of its plan, for
    /// about as soon as Google Play allows, in the way that can be cancelled.
    async fn schedule_transition(&mut self, token: &str, before: &SubscriptionPurchaseV2) {
        let method = "purchases.subscriptionsv2.schedulePlanTransition";
        let Some((product_id, was)) = transitions(before).next() else {
            self.report.finding(format!(
                "{method}: no item of the purchase is on a plan with a transition target"
            ));
            return;
        };
        let ahead = if before.test_purchase.is_some() {
            TEST_TRANSITION_AHEAD
        } else {
            TRANSITION_AHEAD
        };
        let request =
            SchedulePlanTransitionRequest::tentative(product_id, Timestamp::now() + ahead);
        let (client, package_name) = (self.client.clone(), self.config.package_name.clone());
        let app = client.app(&package_name);
        let scheduled = app
            .subscriptions()
            .schedule_plan_transition(token, &request);
        let answer = match bounded(self.config.call_timeout, scheduled).await {
            Ok(answer) => answer,
            Err(error) => {
                self.report.failed(method, &describe(&error));
                return;
            }
        };
        self.report.worked(method);
        let Ok(after) = self.subscription(token, IfGone::Fail).await else {
            return;
        };
        let is = transition_of(&after, product_id);
        self.report.say(format!(
            "{method}  {} -> {}",
            standing(Some(was)),
            standing(is)
        ));
        if !is.is_some_and(is_under_way) {
            self.report.finding(format!(
                "{method}: the transition is {} afterwards",
                standing(is)
            ));
        } else if is != answer.plan_transition_details.as_ref() {
            self.report.finding(format!(
                "{method}: the purchase tells of another transition than the answer"
            ));
        }
    }

    /// Cancels the transition of an item.
    async fn cancel_transition(&mut self, token: &str, before: &SubscriptionPurchaseV2) {
        let method = "purchases.subscriptionsv2.cancelPlanTransition";
        let Some((product_id, was)) = transitions(before).next() else {
            self.report.finding(format!(
                "{method}: no item of the purchase is on a plan with a transition target"
            ));
            return;
        };
        let request = CancelPlanTransitionRequest::new(product_id);
        let (client, package_name) = (self.client.clone(), self.config.package_name.clone());
        let cancelled = client
            .app(&package_name)
            .subscriptions()
            .cancel_plan_transition(token, &request);
        if let Err(error) = bounded(self.config.call_timeout, cancelled).await {
            self.report.failed(method, &describe(&error));
            return;
        }
        self.report.worked(method);
        let Ok(after) = self.subscription(token, IfGone::Fail).await else {
            return;
        };
        let is = transition_of(&after, product_id);
        self.report.say(format!(
            "{method}  {} -> {}",
            standing(Some(was)),
            standing(is)
        ));
        if is.is_some_and(is_under_way) {
            self.report.finding(format!(
                "{method}: the transition is {} afterwards",
                standing(is)
            ));
        }
    }

    /// Makes the offer the settings name available to the user of a
    /// subscription, or takes it back.
    async fn target_offer(&mut self, token: &str, available: bool) {
        let method = if available {
            "purchases.subscriptionsv2.activateOfferTargeting"
        } else {
            "purchases.subscriptionsv2.deactivateOfferTargeting"
        };
        let Some(offer_id) = self.config.act_offer.clone() else {
            return;
        };
        let (client, package_name) = (self.client.clone(), self.config.package_name.clone());
        let app = client.app(&package_name);
        let timeout = self.config.call_timeout;
        let answered = if available {
            let subscriptions = app.subscriptions();
            bounded(
                timeout,
                subscriptions.activate_offer_targeting(token, &offer_id),
            )
            .await
        } else {
            let subscriptions = app.subscriptions();
            bounded(
                timeout,
                subscriptions.deactivate_offer_targeting(token, &offer_id),
            )
            .await
        };
        if let Err(error) = answered {
            self.report.failed(method, &describe(&error));
            return;
        }
        self.report.worked(method);
        let Ok(after) = self.subscription(token, IfGone::Fail).await else {
            return;
        };
        let targeted = after
            .line_items
            .iter()
            .flat_map(|item| &item.developer_targeted_offers)
            .any(|offer| offer.offer_id.as_ref() == Some(&offer_id));
        let is = if targeted { "has" } else { "does not have" };
        self.report
            .say(format!("{method}  the purchase {is} the offer"));
        if targeted != available {
            self.report
                .finding(format!("{method}: the purchase {is} the offer afterwards"));
        }
    }

    /// Defers the renewal by a day: as a dry run, which has to change
    /// nothing, and then for real, which has to move every item by a day but
    /// the ones that have ended.
    async fn defer(&mut self, token: &str, before: &SubscriptionPurchaseV2) {
        let method = "purchases.subscriptionsv2.defer";
        let (client, package_name) = (self.client.clone(), self.config.package_name.clone());
        let app = client.app(&package_name);
        let Some(etag) = before.etag.clone() else {
            self.report
                .finding(format!("{method}: the purchase has no etag to defer with"));
            return;
        };
        let (ended, running): (Vec<_>, Vec<_>) =
            before.line_items.iter().partition(|item| has_ended(item));
        if running.is_empty() {
            self.report
                .finding(format!("{method}: the purchase has no item to defer"));
            return;
        }
        // What the items have to become: the same products, a day later.
        let expected: Option<Vec<Expiry>> = expiries(running)
            .into_iter()
            .map(|(product, at)| Some((product, Some(at?.checked_add(DAY).ok()?))))
            .collect();
        let Some(mut expected) = expected else {
            self.report.finding(format!(
                "{method}: an item of the purchase has no expiry time to defer"
            ));
            return;
        };
        expected.sort();

        let dry_run = DeferralContext::new(DAY, etag.clone()).dry_run();
        let timeout = self.config.call_timeout;
        let foreseen = match bounded(timeout, app.subscriptions().defer(token, &dry_run)).await {
            Ok(answer) => answered(&answer),
            Err(error) => {
                self.report
                    .failed(method, &format!("the dry run: {}", describe(&error)));
                return;
            }
        };
        let Ok(unchanged) = self.subscription(token, IfGone::Fail).await else {
            return;
        };
        if expiries(&unchanged.line_items) != expiries(&before.line_items) {
            self.report.finding(format!(
                "{method}: the dry run changed when the purchase expires"
            ));
            return;
        }
        if foreseen != expected {
            self.report.finding(format!(
                "{method}: the dry run does not answer with every item a day later, so the purchase was not deferred"
            ));
            return;
        }

        let deferral = DeferralContext::new(DAY, etag);
        let answer = match bounded(timeout, app.subscriptions().defer(token, &deferral)).await {
            Ok(answer) => answer,
            Err(error) => {
                self.report.failed(method, &describe(&error));
                return;
            }
        };
        self.report.worked(method);
        let Ok(after) = self.subscription(token, IfGone::Fail).await else {
            return;
        };
        let mut afterwards = [expected.clone(), expiries(ended)].concat();
        afterwards.sort();
        if expiries(&after.line_items) != afterwards {
            self.report.finding(format!(
                "{method}: not every item of the purchase expires a day later afterwards"
            ));
        } else if answered(&answer) != expected {
            self.report.finding(format!(
                "{method}: the answer names other items or expiry times than the purchase has"
            ));
        } else {
            self.report.say(format!(
                "{method}  every item expires a day later, as the answer says"
            ));
        }
    }

    /// Refunds an order, and waits for the refund to show: in the order,
    /// and with `revoke` in the purchase, which is taken back.
    async fn refund(&mut self, target: Target, token: &str, order_id: &str, revoke: bool) {
        let method = if revoke {
            "orders.refund, with revoke"
        } else {
            "orders.refund"
        };
        let Ok(before) = self.order(order_id).await else {
            return;
        };
        let (client, package_name) = (self.client.clone(), self.config.package_name.clone());
        let app = client.app(&package_name);
        let timeout = self.config.call_timeout;
        let refunded = if revoke {
            bounded(timeout, app.orders().refund_and_revoke(order_id)).await
        } else {
            bounded(timeout, app.orders().refund(order_id)).await
        };
        if let Err(error) = refunded {
            self.report.failed(method, &describe(&error));
            return;
        }
        self.report.worked(method);

        let in_refund = |order: &Order| {
            matches!(
                order.state,
                OrderState::PendingRefund | OrderState::PartiallyRefunded | OrderState::Refunded
            )
        };
        // The refund shows some time after the call, as a refund state on an
        // order whose state or refunds are no longer what they were. An order
        // can be in such a state before, from a refund of a part of it, and
        // what else an order says can change for other reasons.
        let mut after = None;
        for attempt in 0..self.config.settle_tries.max(1) {
            if attempt > 0 {
                tokio::time::sleep(self.config.settle_wait).await;
            }
            let Ok(order) = self.order(order_id).await else {
                return;
            };
            let done = in_refund(&order) && refunds(&order) != refunds(&before);
            after = Some(order);
            if done {
                break;
            }
        }
        let Some(after) = after else {
            return;
        };
        let (was, is) = (constant(&before.state), constant(&after.state));
        self.report.say(format!("{method}  {was} -> {is}"));
        if refunds(&after) == refunds(&before) {
            self.report.finding(format!(
                "{method}: the state and the refunds of the order are as they were before"
            ));
            return;
        }
        if !in_refund(&after) {
            self.report
                .finding(format!("{method}: the order is {is} afterwards"));
            return;
        }
        if !revoke {
            return;
        }

        for attempt in 0..self.config.settle_tries.max(1) {
            if attempt > 0 {
                tokio::time::sleep(self.config.settle_wait).await;
            }
            let bought = match target {
                Target::Subscription => self
                    .subscription(token, IfGone::Fail)
                    .await
                    .map(|purchase| purchase.grants_access()),
                Target::Product => self
                    .product(token, IfGone::Fail)
                    .await
                    .map(|purchase| purchase.is_purchased()),
            };
            match bought {
                Ok(true) => {}
                Ok(false) => {
                    self.report
                        .say(format!("{method}  the purchase no longer counts as bought"));
                    return;
                }
                Err(_) => return,
            }
        }
        self.report.finding(format!(
            "{method}: the purchase still counts as bought afterwards"
        ));
    }
}

/// A name for a purchase that can be printed: the SHA-256 of its purchase
/// token, in hex. It says nothing of the token, and no two purchases share
/// it.
pub fn fingerprint(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether `stop` is done, without waiting for it. It must not be asked again
/// once it is.
async fn is_done(stop: impl Future<Output = ()>) -> bool {
    tokio::select! {
        biased;
        () = stop => true,
        () = std::future::ready(()) => false,
    }
}

/// The purchase tokens, the one a notification spoke of last first. The ones
/// no notification spoke of keep their order, at the end.
fn newest_first(known: &[Known]) -> Vec<String> {
    let mut known: Vec<&Known> = known.iter().collect();
    known.sort_by_key(|known| std::cmp::Reverse(known.at));
    known.into_iter().map(|known| known.token.clone()).collect()
}

/// The purchase a notification is about, if it names one.
fn purchase_of(notification: &DeveloperNotification) -> Option<(Target, String)> {
    match &notification.payload {
        Notification::Subscription(change) => {
            Some((Target::Subscription, change.purchase_token.clone()))
        }
        Notification::OneTimeProduct(change) => {
            Some((Target::Product, change.purchase_token.clone()))
        }
        Notification::VoidedPurchase(voided) => match voided.product_type {
            VoidedProductType::Subscription => {
                Some((Target::Subscription, voided.purchase_token.clone()))
            }
            VoidedProductType::OneTime => Some((Target::Product, voided.purchase_token.clone())),
            _ => None,
        },
        _ => None,
    }
}

/// The obfuscated IDs of a purchase the way an acknowledgement sends them,
/// if it has an account ID.
fn account_ids(identifiers: &ExternalAccountIdentifiers) -> Option<ExternalAccountIds> {
    let given = |id: &Option<String>| id.clone().filter(|id| !id.is_empty());
    let ids = ExternalAccountIds::new(given(&identifiers.obfuscated_external_account_id)?);
    Some(match given(&identifiers.obfuscated_external_profile_id) {
        Some(profile_id) => ids.with_obfuscated_profile_id(profile_id),
        None => ids,
    })
}

/// What an order says of refunds: its state, the refund of all of it and
/// the refunds of parts of it. A history that lists neither says nothing of
/// refunds, like no history.
fn refunds(order: &Order) -> impl PartialEq + '_ {
    let history = order.order_history.as_ref();
    (
        &order.state,
        history.and_then(|history| history.refund_event.as_ref()),
        history
            .map(|history| history.partial_refund_events.as_slice())
            .unwrap_or_default(),
    )
}

/// A product of a subscription and when the item of it expires.
type Expiry = (Option<String>, Option<Timestamp>);

/// Whether an item of a subscription that goes on has ended, such as an add-on
/// that was removed, or an item that moved to a plan of another product. It
/// stays in the purchase.
fn has_ended(item: &SubscriptionPurchaseLineItem) -> bool {
    let renews = item
        .auto_renewing_plan
        .as_ref()
        .is_none_or(|plan| plan.auto_renew_enabled);
    !renews && item.expiry_time.is_some_and(|at| at <= Timestamp::now())
}

/// When each of `items` expires, in an order that does not depend on theirs.
fn expiries<'a>(items: impl IntoIterator<Item = &'a SubscriptionPurchaseLineItem>) -> Vec<Expiry> {
    let mut expiries: Vec<Expiry> = items
        .into_iter()
        .map(|item| (item.product_id.clone(), item.expiry_time))
        .collect();
    expiries.sort();
    expiries
}

/// When each item expires according to the answer to a deferral, in the
/// same order.
fn answered(answer: &DeferSubscriptionPurchaseResponse) -> Vec<Expiry> {
    let mut expiries: Vec<Expiry> = answer
        .item_expiry_time_details
        .iter()
        .map(|item| (item.product_id.clone(), item.expiry_time))
        .collect();
    expiries.sort();
    expiries
}

/// The products a subscription gives access to, in the order of its items.
fn products(purchase: &SubscriptionPurchaseV2) -> Vec<&str> {
    purchase
        .items_granting_access()
        .filter_map(|item| item.product_id.as_deref())
        .collect()
}

/// Whether what the client returned `between` two answers of Google Play is
/// not the one `before` it because the purchase was changing.
fn changed_meanwhile<T: Serialize>(before: &T, between: &T, after: &T) -> bool {
    let value = |answer: &T| serde_json::to_value(answer).unwrap_or_default();
    let (before, between, after) = (value(before), value(between), value(after));
    between != before && is_between(&before, &between, &after)
}

/// The items on a plan with a transition target, by their product IDs, and
/// what the purchase tells of the transition of each.
fn transitions(
    purchase: &SubscriptionPurchaseV2,
) -> impl Iterator<Item = (&str, &PlanTransitionDetails)> {
    purchase.line_items.iter().filter_map(|item| {
        let plan = item.auto_renewing_plan.as_ref()?;
        let details = plan.plan_transition_details.as_ref()?;
        Some((item.product_id.as_deref()?, details))
    })
}

fn transition_of<'a>(
    purchase: &'a SubscriptionPurchaseV2,
    product_id: &str,
) -> Option<&'a PlanTransitionDetails> {
    transitions(purchase).find_map(|(id, details)| (id == product_id).then_some(details))
}

/// Whether a transition is still to come.
fn is_under_way(details: &PlanTransitionDetails) -> bool {
    details.transition_info.as_ref().is_some_and(|info| {
        matches!(
            info.transition_state,
            TransitionState::Scheduled | TransitionState::InProgress
        )
    })
}

/// Where a transition stands, as it can be printed.
fn standing(details: Option<&PlanTransitionDetails>) -> String {
    match details.and_then(|details| details.transition_info.as_ref()) {
        Some(info) => constant(&info.transition_state),
        None => "not scheduled".to_owned(),
    }
}

/// A constant as it can be printed: one the API revision lists. What Google
/// sent in the place of a constant could be anything.
fn constant(value: &impl fmt::Display) -> String {
    let text = value.to_string();
    if is_known_constant(&text) {
        text
    } else {
        "(a constant the API revision does not list)".to_owned()
    }
}

/// Why a call through the crate gave nothing.
enum Refusal {
    /// The client returned an error.
    Client(client::Error),
    /// The call took longer than the run allows.
    Slow,
}

/// Bounds a call through the crate, as a whole: the request for an access
/// token and the request to the API.
async fn bounded<T>(
    limit: Duration,
    call: impl IntoFuture<Output = Result<T, client::Error>>,
) -> Result<T, Refusal> {
    match tokio::time::timeout(limit, call).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(Refusal::Client(error)),
        Err(_) => Err(Refusal::Slow),
    }
}

/// What a call through the crate failed with, in words that hold nothing of
/// the request or of the answer: the status, with the name and the reasons
/// Google gave if they are ones this checker knows and a count of the others,
/// or the crate's own name for the error.
fn describe(refusal: &Refusal) -> String {
    match refusal {
        Refusal::Client(client::Error::Api(api)) => {
            let mut text = format!("HTTP {}", api.status);
            let name = api.status_name.as_deref().and_then(status_name);
            let given = || {
                api.reasons
                    .iter()
                    .filter_map(|entry| entry.reason.as_deref())
            };
            for part in name.into_iter().chain(given().filter_map(reason_name)) {
                text.push(' ');
                text.push_str(part);
            }
            // Something Google says and this checker does not know is worth a
            // look, by a call made by hand.
            match given()
                .filter(|reason| reason_name(reason).is_none())
                .count()
            {
                0 => {}
                1 => text.push_str(" and a reason that is not listed"),
                more => text.push_str(&format!(" and {more} reasons that are not listed")),
            }
            text
        }
        // Its own words for what went wrong, without what is underneath.
        Refusal::Client(other) => other.to_string(),
        Refusal::Slow => "no answer within the time the run allows".to_owned(),
    }
}

/// Where in an answer parsing stopped, as far as it can be named.
fn place_of(what: &str, path: &serde_path_to_error::Path) -> String {
    use serde_path_to_error::Segment;

    let mut raw = String::new();
    for segment in path.iter() {
        match segment {
            Segment::Seq { .. } => raw.push_str("[]"),
            Segment::Map { key } => raw = member(&raw, key),
            Segment::Enum { variant } => raw = member(&raw, variant),
            Segment::Unknown => raw = member(&raw, "?"),
        }
    }
    if raw.is_empty() {
        "the top".to_owned()
    } else {
        place(what, &raw)
    }
}

#[cfg(test)]
mod tests {
    use google_play_billing::purchases::SubscriptionState;

    use super::*;

    #[test]
    fn prints_a_constant_only_if_the_revision_lists_it() {
        assert_eq!(
            constant(&SubscriptionState::Active),
            "SUBSCRIPTION_STATE_ACTIVE"
        );
        assert_eq!(
            constant(&SubscriptionState::from("ACCOUNT_SECRET_1")),
            "(a constant the API revision does not list)"
        );
        assert_eq!(
            constant(&"secret"),
            "(a constant the API revision does not list)"
        );
    }

    #[test]
    fn orders_the_purchases_by_their_newest_notification() {
        let at = |second: i64| Timestamp::from_second(second).ok();
        let known = [
            Known {
                token: "given first".to_owned(),
                at: None,
            },
            Known {
                token: "older".to_owned(),
                at: at(100),
            },
            Known {
                token: "given second".to_owned(),
                at: None,
            },
            Known {
                token: "newer".to_owned(),
                at: at(200),
            },
        ];
        assert_eq!(
            newest_first(&known),
            ["newer", "older", "given first", "given second"]
        );
    }
}
