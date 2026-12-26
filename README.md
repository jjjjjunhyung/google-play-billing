# google-play-billing

[![crates.io](https://img.shields.io/crates/v/google-play-billing.svg)](https://crates.io/crates/google-play-billing)
[![docs.rs](https://docs.rs/google-play-billing/badge.svg)](https://docs.rs/google-play-billing)
[![CI](https://github.com/jjjjjunhyung/google-play-billing/actions/workflows/ci.yml/badge.svg)](https://github.com/jjjjjunhyung/google-play-billing/actions/workflows/ci.yml)

Server-side library for [Google Play Billing] in Rust: Android in-app purchase
(IAP) and subscription verification for the backend of an app, and the
real-time developer notifications (RTDN) that tell when a purchase changes.

![The app sends your backend the token of a purchase. This crate looks the
purchase up in the Google Play Developer API and tells your code its state. Your
code stores the purchase for its user, gives the product, then acknowledges the
purchase. When the purchase changes, Google Play sends a push through Cloud
Pub/Sub: this crate checks and parses it, and the purchase is looked up
again.][overview]

## What it does

- **Google Play purchase verification**: in-app purchases and subscriptions
  (receipt validation in other stores)
- **Real-time developer notifications**: parses Google Play's Pub/Sub messages
  and checks the token of a push
- **Purchases**: acknowledges or consumes a Google Play purchase; cancels,
  revokes or defers a subscription
- **Orders**: fetches or refunds a Google Play order, answers refund reviews, and
  lists voided purchases
- **External transactions**: reports what an app sold outside Google Play Billing

## Installation

```toml
[dependencies]
google-play-billing = "1"
```

The client needs a Tokio runtime with time and I/O enabled, as `#[tokio::main]`
sets up. The [feature flags] pick the parts you need: with
`default-features = false` the crate only parses, without an HTTP client.

## Purchase verification

The app sends your backend the purchase token Google Play gave it. Fetch the
purchase from the Google Play Developer API by that token before you give the
user what was bought:

```rust,no_run
use google_play_billing::client::{Client, Error};

/// Builds the client, once for the whole server.
fn client() -> Result<Client, Error> {
    Client::builder()
        // A service account with access to the app in the Google Play Console.
        .service_account_file("service-account.json")?
        .build()
}

/// Verifies an in-app purchase of a one-time product.
async fn verify_purchase(client: &Client, purchase_token: &str) -> Result<(), Error> {
    let products = client.app("com.example.app").products();
    let purchase = products.get(purchase_token).await?;
    // Not while the payment is pending, and not once it was cancelled.
    if !purchase.is_purchased() {
        return Ok(());
    }
    // Give the `product_id` of each item in `purchase.product_line_item` to the
    // user the purchase belongs to, and store the token with it: a purchase gives
    // it once.

    // Only then tell Google Play, or it refunds the purchase. One request settles
    // all of it, whichever of its products the request names.
    let mut items = purchase.product_line_item.iter();
    let Some(product_id) = items.find_map(|item| item.product_id.as_deref()) else {
        return Ok(());
    };
    if purchase.needs_consumption(|product_id| product_id == "coins") {
        // Can be bought again once it is consumed.
        products.consume(product_id, purchase_token).await?;
    } else if purchase.needs_acknowledgement() {
        // Is bought once.
        products.acknowledge(product_id, purchase_token).await?;
    }
    Ok(())
}

/// Verifies the purchase of a Google Play subscription.
async fn verify_subscription(client: &Client, purchase_token: &str) -> Result<(), Error> {
    let subscriptions = client.app("com.example.app").subscriptions();
    let purchase = subscriptions.get(purchase_token).await?;
    // A cancelled subscription gives access until it expires.
    let items: Vec<_> = purchase.items_granting_access().collect();
    // Store the `product_id` and the `expiry_time` of each for the user the
    // purchase belongs to, in place of what you stored for the token before. Once
    // the subscription has ended, there are none.

    // Only then acknowledge what you gave, or Google Play refunds the purchase.
    let product_id = items.iter().find_map(|item| item.product_id.as_deref());
    if let (true, Some(product_id)) = (purchase.needs_acknowledgement(), product_id) {
        subscriptions.acknowledge(product_id, purchase_token).await?;
    }
    Ok(())
}
```

- **Trust the purchase, not the app.** It names the product, and the user's
  account if the app attached its ID.
- **A token Google Play has no purchase for is an error.**
  [`is_invalid_purchase_token`] tells it from an error that may pass.
- **Give a product once** for each purchase token, and as many of it as its line
  item says: `refundable_quantity`, or else `quantity`. A consumed purchase still
  reads as purchased, so record the token with what you gave.
- **Then consume or acknowledge the purchase** within three days, or Google
  Play refunds it. For a prepaid plan shorter than a week, the limit is half its
  duration.
- **A subscription can hold several products**, with add-ons or a change of plan
  under way. `grants_access_to` answers for one product, `grants_access` for any
  of them.
- **Once an expiry time you stored is past, fetch the subscription again** before
  you turn the user away: it may have renewed.
- **Refund a purchase you refuse**, instead of leaving that to Google Play, but
  not one that is another user's: see [Refusing a purchase].
- **A test purchase costs nothing.** It has a `test_purchase_context`, or a
  `test_purchase` if it is a subscription.

The state of a subscription decides first:

| State | Access |
| --- | --- |
| Active, or in its grace period after a failed payment | Yes |
| Cancelled | Until it expires |
| Any other, such as pending, on account hold, paused or expired | No |

[`items_granting_access`] then gives the items that the user has right now, as
an add-on can end while the rest goes on. A change of plan or a top-up that was
never paid for gives nothing, though Google Play can call it active for some
seconds.

## Real-time developer notifications

A notification from Google Play says only that a purchase changed. Fetch the
purchase and act on its state:

```rust,no_run
use google_play_billing::client::Client;
use google_play_billing::rtdn::{Notification, PushEnvelope};

async fn handle_push(client: &Client, body: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let notification = PushEnvelope::from_slice(body)?.notification()?;
    if notification.package_name != "com.example.app" {
        return Ok(()); // Not one of your apps.
    }
    let app = client.app(&notification.package_name);

    match &notification.payload {
        Notification::Subscription(change) => {
            let purchase = app.subscriptions().get(&change.purchase_token).await?;
            // Store what `purchase.items_granting_access()` gives its user now,
            // also when that is nothing any more. Only then acknowledge the
            // purchase, if it `needs_acknowledgement()`.
        }
        Notification::OneTimeProduct(change) => {
            let purchase = app.products().get(&change.purchase_token).await?;
            if purchase.is_purchased() {
                // Give the product for this purchase token. If you already have,
                // take back as many as were refunded since, if any. Then consume
                // the purchase if it `needs_consumption(..)`, or else acknowledge
                // it if it `needs_acknowledgement()`.
            } else {
                // If it was cancelled, take back what you gave for this purchase
                // token, unless you refunded it and let the user keep it.
            }
        }
        Notification::VoidedPurchase(voided) => {
            // Refunded or charged back, as a whole or in part, and not for the
            // user to keep. Fetch the purchase by `voided.purchase_token`, and go
            // by it as above.
        }
        Notification::PendingRefundReview(review) => {
            // The user disputes a charge. Google Play waits 24 hours for what
            // you say to it, with `orders().review_refund(..)`.
        }
        _ => {}
    }
    Ok(())
}
```

- **Check each push before you parse it**, since anyone who finds the endpoint
  can call it. Turn on [authentication for the push subscription], and check its
  token with [`PushVerifier`] (feature `push-auth`).
- **Keep purchase tokens and account IDs out of your logs.** The `Debug` output
  of this crate's types leaves them out, and the buyer's name, email and address,
  but for the country.
- [`examples/push_endpoint.rs`](examples/push_endpoint.rs) puts the pieces
  together in an endpoint on axum.

## Refunds and cancellations

- [`subscriptions().cancel`] stops the next renewal. The user keeps the
  subscription until it expires.
- [`subscriptions().revoke`] ends a subscription, or one item of it, at once and
  with a refund.
- [`orders().refund`] refunds a Google Play order, and no notification tells of
  it. `refund_and_revoke` also takes back what is not consumed.
- [`voided_purchases().pages`] goes through the purchases Google Play recorded as
  voided in the last 30 days.
- [`examples/reconcile_orders.rs`](examples/reconcile_orders.rs) finds the refunds
  among the orders you have on record.

## Why not call the API yourself

The Google Play Developer API is plain REST, and a first client for it is quick
to write. This crate takes care of what a backend for Google Play payments needs
next:

- **Forged pushes.** `PushVerifier` takes only a token Google signed for your
  audience and service account.
- **Repeated changes.** The client retries only what fetches, and only if you ask
  it to with `fetch_retries`. Its errors tell when a request was not sent at all.
- **Leaked tokens.** Errors leave out the access token, the purchase token and
  tokens in the request body.
- **Bad input.** A package name, token or ID that would change a request's path
  is refused before anything is sent.
- **Missing fields.** Tests hold the purchase and order types to every field of
  the API revision they follow.
- **New values.** A notification kind or a state the crate does not know yet
  parses to `Unknown`.

## More in the documentation

- [Failures and retries](https://docs.rs/google-play-billing/latest/google_play_billing/client/index.html#failures)
- [Credentials and permissions](https://docs.rs/google-play-billing/latest/google_play_billing/client/index.html#credentials)
- [Storing a subscription](https://docs.rs/google-play-billing/latest/google_play_billing/purchases/index.html#storing-a-subscription),
  [giving a one-time product](https://docs.rs/google-play-billing/latest/google_play_billing/purchases/index.html#giving-a-one-time-product)
  and [tables for both](https://docs.rs/google-play-billing/latest/google_play_billing/purchases/index.html#a-store-in-sql)
- [Refund reviews](https://docs.rs/google-play-billing/latest/google_play_billing/client/struct.Orders.html#method.review_refund)
- [External transactions](https://docs.rs/google-play-billing/latest/google_play_billing/client/struct.ExternalTransactions.html)
- [Testing your code](https://docs.rs/google-play-billing/latest/google_play_billing/test_util/index.html), with a stand-in for
  Google Play
- [A proxy, or certificates of your own](https://docs.rs/google-play-billing/latest/google_play_billing/client/struct.ReqwestTransportBuilder.html)
- [Your own HTTP client](https://docs.rs/google-play-billing/latest/google_play_billing/client/trait.Transport.html), or metrics
- [Answers as Google sent them](https://docs.rs/google-play-billing/latest/google_play_billing/client/struct.Call.html)

## Scope

- The crate runs on the server. The app itself uses the
  [Google Play Billing Library].
- It covers Google Play Billing only. In-app purchases in the App Store go
  through Apple's [App Store Server API].
- Publishing an app and managing its products are out of scope.

## Status

- The types and requests are checked against Google's description of the Google
  Play Developer API, and the notification codes against its RTDN reference.
- Test purchases made on an Android device were fetched, acknowledged,
  consumed, cancelled, deferred, refunded and revoked on Google Play itself. The
  crate read every answer and every notification that came. See
  [the cases, and what came of each](tools/live-check/README.md#what-to-try).
- `PushVerifier` has checked a real token that Google signed for a service
  account.
- Code that builds against 1.0 builds against every later 1.x release: they only
  add.
- The minimum supported Rust version is 1.85. Only a minor release, such as 1.1,
  raises it.

Report a vulnerability privately, as [SECURITY.md](SECURITY.md) describes.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall
be dual licensed as above, without any additional terms or conditions.

Google Play is a trademark of Google LLC.

[overview]: https://raw.githubusercontent.com/jjjjjunhyung/google-play-billing/main/assets/overview.svg
[Google Play Billing]: https://developer.android.com/google/play/billing
[Google Play Billing Library]: https://developer.android.com/google/play/billing/integrate
[App Store Server API]: https://developer.apple.com/documentation/appstoreserverapi
[authentication for the push subscription]: https://cloud.google.com/pubsub/docs/authenticate-push-subscriptions
[feature flags]: https://docs.rs/google-play-billing/latest/google_play_billing/index.html#features
[`items_granting_access`]: https://docs.rs/google-play-billing/latest/google_play_billing/purchases/struct.SubscriptionPurchaseV2.html#method.items_granting_access
[`is_invalid_purchase_token`]: https://docs.rs/google-play-billing/latest/google_play_billing/client/struct.ApiError.html#method.is_invalid_purchase_token
[Refusing a purchase]: https://docs.rs/google-play-billing/latest/google_play_billing/purchases/index.html#refusing-a-purchase
[`PushVerifier`]: https://docs.rs/google-play-billing/latest/google_play_billing/rtdn/struct.PushVerifier.html
[`subscriptions().cancel`]: https://docs.rs/google-play-billing/latest/google_play_billing/client/struct.Subscriptions.html#method.cancel
[`subscriptions().revoke`]: https://docs.rs/google-play-billing/latest/google_play_billing/client/struct.Subscriptions.html#method.revoke
[`orders().refund`]: https://docs.rs/google-play-billing/latest/google_play_billing/client/struct.Orders.html#method.refund
[`voided_purchases().pages`]: https://docs.rs/google-play-billing/latest/google_play_billing/client/struct.VoidedPurchases.html#method.pages
