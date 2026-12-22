# google-play-billing

[![crates.io](https://img.shields.io/crates/v/google-play-billing.svg)](https://crates.io/crates/google-play-billing)
[![docs.rs](https://docs.rs/google-play-billing/badge.svg)](https://docs.rs/google-play-billing)
[![CI](https://github.com/jjjjjunhyung/google-play-billing/actions/workflows/ci.yml/badge.svg)](https://github.com/jjjjjunhyung/google-play-billing/actions/workflows/ci.yml)

Server-side library for [Google Play Billing] in Rust: Android in-app purchase
(IAP) and subscription verification for the backend of an app, and the
real-time developer notifications (RTDN) that tell when a purchase changes.

## What it does

- **Purchase verification.** Fetches an in-app purchase or a subscription from
  the Google Play Developer API by the purchase token the app sends (what other
  stores call receipt validation or receipt verification), and tells whether it
  is paid for, whether it gives access and which account the app attached to it.
- **Real-time developer notifications.** Parses the Cloud Pub/Sub messages
  Google Play sends when a purchase changes, and checks the token Pub/Sub
  sends with a push.
- **Purchases and subscriptions.** Acknowledges or consumes a Google Play
  purchase. Cancels, revokes or defers a subscription, schedules its plan
  transition and targets offers at it.
- **Orders and voided purchases.** Fetches or refunds a Google Play order,
  answers a refund review, and lists the voided purchases.
- **External transactions.** Reports what an app with alternative billing or
  external offers sold outside Google Play's billing, and the refunds of it.

The crate runs on the server. In the app, purchases go through Google's
[Play Billing Library], and the app sends each purchase token to your backend.
It covers Google Play only: an app that also sells through the App Store needs
a library for Apple's [App Store Server API] too. The other parts of the Google
Play Developer API, such as publishing an app or managing its products, are out
of scope.

## Installation

```toml
[dependencies]
google-play-billing = "0.2"
```

The HTTP client runs on a Tokio runtime with its time and I/O drivers on, as the
one `#[tokio::main]` starts has. With `default-features = false` the crate only
parses notifications and purchases. The documentation lists the
[feature flags].

## Purchase verification

Google Play gives the app a purchase token for each purchase, and the app sends
it to your backend. Fetch the purchase by that token before you give the user
what was bought:

```rust,no_run
use google_play_billing::client::{Client, Error};

/// Verifies an in-app purchase of a one-time product.
async fn verify_purchase(client: &Client, purchase_token: &str) -> Result<bool, Error> {
    let purchase = client
        .app("com.example.app")
        .products()
        .get(purchase_token)
        .await?;
    // Not while the payment is pending, and not once it was cancelled.
    Ok(purchase.is_purchased())
}

/// Verifies a subscription.
async fn verify_subscription(client: &Client, purchase_token: &str) -> Result<bool, Error> {
    let purchase = client
        .app("com.example.app")
        .subscriptions()
        .get(purchase_token)
        .await?;
    // A cancelled subscription gives access until it expires.
    Ok(purchase.grants_access())
}
```

`grants_access` speaks for the subscription as a whole. For one with add-ons or
a change of plan under way, `items_granting_access_at` tells which of its
products the user has now.

The purchase names the product, and the account of the user if the app attached
its ID. Go by those, not by what the app sent, and give a product once for each
purchase token. Then consume or acknowledge the purchase within three days, or
within half the plan's duration for a prepaid plan shorter than a week:
otherwise Google Play refunds it.

## Real-time developer notifications

A notification says only that a purchase changed, so a handler parses it,
fetches the purchase it names and acts on its state:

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
            // Store `purchase.grants_access()` for the user the purchase
            // belongs to. Only then acknowledge the purchase, if it
            // `needs_acknowledgement()`.
        }
        Notification::OneTimeProduct(change) => {
            let purchase = app.products().get(&change.purchase_token).await?;
            if purchase.is_purchased() {
                // Give the product for this purchase token, then consume or
                // acknowledge the purchase, each unless you already have.
            }
        }
        _ => {}
    }
    Ok(())
}
```

Anyone who finds the endpoint can call it. Turn on [authentication for the push
subscription], and check the token Pub/Sub then sends with each push before you
parse the body: [`PushVerifier`], behind the `push-auth` feature, does.
[`examples/push_endpoint.rs`](examples/push_endpoint.rs) puts the pieces
together in an endpoint on axum.

Purchase tokens and account IDs identify a purchase or its buyer. Keep them,
and the `Debug` output of the notifications and purchases that contain them,
out of your logs.

## Refunds and cancellations

Google Play voids a purchase that was cancelled, charged back, or refunded and
taken back from the user. A voided purchase notification says so when it
happens, and the list of the purchases Google Play recorded as voided in the
last 30 days shows what a missed notification left behind. The client also ends
a subscription and refunds an order:

```rust,no_run
use google_play_billing::client::{Client, Error};
use google_play_billing::purchases::RevocationContext;

/// Ends the subscription now and refunds the time that was left.
async fn revoke_subscription(client: &Client, purchase_token: &str) -> Result<(), Error> {
    client
        .app("com.example.app")
        .subscriptions()
        .revoke(purchase_token, &RevocationContext::prorated_refund())
        .await
}

/// Refunds one order. The user keeps what was bought.
async fn refund_order(client: &Client, order_id: &str) -> Result<(), Error> {
    client.app("com.example.app").orders().refund(order_id).await
}
```

## Credentials

The client calls the Google Play Developer API as an account that has access to
the app in the Play Console, usually a service account:

```rust,no_run
use google_play_billing::client::{Client, Error};

fn client() -> Result<Client, Error> {
    Client::builder()
        .service_account_file("service-account.json")?
        .build()
}
```

## Why not call the API yourself

The Google Play Developer API is plain REST, and a first client for it is quick
to write. What takes longer is what a payment backend needs around the calls:

- **Pushes are checked.** `PushVerifier` takes a push only with a token Google
  signed for the audience and the service account of your push subscription.
- **A change is made once.** The client does not retry, and its errors tell
  when a request was not sent at all, so a refund is made a second time only if
  you send it again.
- **Tokens stay out of errors.** The access token, the purchase token and the
  tokens in the body of a request are kept out of error messages.
- **Inputs are checked before anything is sent.** A package name, a purchase
  token or an ID that would change the path of a request is refused.
- **Every field is typed.** Tests hold the purchase and order types to every
  field and every constant of the revision of the API they follow.
- **What Google adds does not break your endpoint.** A notification kind or a
  state the crate does not know yet parses to `Unknown`.

## More in the documentation

- [Failures and retries](https://docs.rs/google-play-billing/latest/google_play_billing/client/index.html#failures)
- [Credentials and permissions](https://docs.rs/google-play-billing/latest/google_play_billing/client/index.html#credentials)
- [Storing a purchase for its user](https://docs.rs/google-play-billing/latest/google_play_billing/rtdn/index.html#push-subscriptions)
- [Voided purchases](https://docs.rs/google-play-billing/latest/google_play_billing/client/struct.VoidedPurchases.html#method.list) and
  [refund reviews](https://docs.rs/google-play-billing/latest/google_play_billing/client/struct.Orders.html#method.review_refund)
- [External transactions](https://docs.rs/google-play-billing/latest/google_play_billing/client/struct.ExternalTransactions.html)
- [Your own HTTP client](https://docs.rs/google-play-billing/latest/google_play_billing/client/trait.Transport.html), for a proxy,
  metrics or tests
- [Answers as Google sent them](https://docs.rs/google-play-billing/latest/google_play_billing/client/struct.Call.html)

## Status

The types and the requests of the client are checked against Google's
description of the Google Play Developer API. `PushVerifier` has checked a real
token, which Google signed for a service account, with Google's public keys.

Code that builds against 0.2.0 builds against every later 0.2 release: they
only add. The minimum supported Rust version is 1.85.

Report a vulnerability privately, as [SECURITY.md](SECURITY.md) describes.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or
  <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall
be dual licensed as above, without any additional terms or conditions.

Google Play is a trademark of Google LLC.

[Google Play Billing]: https://developer.android.com/google/play/billing
[Play Billing Library]: https://developer.android.com/google/play/billing/integrate
[App Store Server API]: https://developer.apple.com/documentation/appstoreserverapi
[authentication for the push subscription]: https://cloud.google.com/pubsub/docs/authenticate-push-subscriptions
[feature flags]: https://docs.rs/google-play-billing/latest/google_play_billing/index.html#features
[`PushVerifier`]: https://docs.rs/google-play-billing/latest/google_play_billing/rtdn/struct.PushVerifier.html
