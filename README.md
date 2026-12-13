# google-play-billing

[![crates.io](https://img.shields.io/crates/v/google-play-billing.svg)](https://crates.io/crates/google-play-billing)
[![docs.rs](https://docs.rs/google-play-billing/badge.svg)](https://docs.rs/google-play-billing)
[![CI](https://github.com/jjjjjunhyung/google-play-billing/actions/workflows/ci.yml/badge.svg)](https://github.com/jjjjjunhyung/google-play-billing/actions/workflows/ci.yml)

Unofficial server-side library for [Google Play Billing] in Rust. A backend
uses it to verify the in-app purchases and subscriptions of an Android app,
and to follow them through real-time developer notifications (RTDN).

This project is not affiliated with or endorsed by Google. Google Play is a
trademark of Google LLC.

## What it does

The crate is for backends that sell subscriptions or one-time products through
Google Play. It covers the server side of Google Play Billing: purchase
verification by purchase token (what other stores call receipt validation),
acknowledgement and consumption, cancellations and refunds, and the
notifications that tell when a purchase changes.

- **Real-time developer notifications.** Parses the Cloud Pub/Sub messages
  Google Play sends when a purchase changes, from a push or a pull
  subscription.
- **Purchase resources.** Typed subscription and one-time product purchases,
  with the checks a backend needs: does the purchase give access, does it
  still need to be acknowledged.
- **Orders and voided purchases.** Typed orders, which say what was paid for
  a purchase and what was refunded, and the list of the purchases that were
  voided.
- **Client.** Fetches a purchase from the Google Play Developer API by its
  purchase token, and acknowledges or consumes it. Cancels, revokes or defers
  a subscription, schedules its plan transition and targets offers at it.
  Lists the voided purchases, fetches or refunds an order, and answers a
  refund review. Signs in with a service account key or with Application
  Default Credentials.

The other parts of the Google Play Developer API, such as publishing an app
or managing its products, are out of scope.

## Installation

```toml
[dependencies]
google-play-billing = "0.1"
```

To parse notifications and purchases without the HTTP client:

```toml
[dependencies]
google-play-billing = { version = "0.1", default-features = false }
```

## Example

A notification says only that a purchase changed, so a handler parses it,
fetches the purchase it names and acts on its state:

```rust,no_run
use google_play_billing::client::Client;
use google_play_billing::purchases::SubscriptionPurchaseV2;
use google_play_billing::rtdn::{Notification, PushEnvelope};

type Error = Box<dyn std::error::Error>;

async fn handle_push(client: &Client, body: &[u8]) -> Result<(), Error> {
    let notification = PushEnvelope::from_slice(body)?.notification()?;
    let app = client.app(&notification.package_name);

    match &notification.payload {
        Notification::Subscription(change) => {
            let purchase = app.subscriptions().get(&change.purchase_token).await?;
            // Store first. The acknowledgement comes after, and only if
            // storing worked.
            store_subscription(&change.purchase_token, &purchase).await?;
            let product_id = purchase.line_items.first().and_then(|item| item.product_id.as_deref());
            if let (true, Some(product_id)) = (purchase.needs_acknowledgement(), product_id) {
                app.subscriptions()
                    .acknowledge(product_id, &change.purchase_token)
                    .await?;
            }
        }
        Notification::OneTimeProduct(change) => {
            let purchase = app.products().get(&change.purchase_token).await?;
            if purchase.is_purchased() {
                // Store the product for the user, then acknowledge or consume it.
            }
        }
        Notification::Test(_) => println!("Pub/Sub is wired up"),
        _ => {}
    }
    Ok(())
}

/// Stores the purchase token and `purchase.grants_access()` for the user the
/// purchase belongs to.
async fn store_subscription(purchase_token: &str, purchase: &SubscriptionPurchaseV2) -> Result<(), Error> {
    // Find the user through `purchase.external_account_identifiers` or your
    // own record of `purchase.linked_purchase_token`. A resubscription made
    // in the Play Store may have neither. Its
    // `purchase.out_of_app_purchase_context` then names the user's expired
    // purchase, and Google Play drops that once the purchase is acknowledged.
    todo!()
}
```

Purchase tokens, refund tokens and the account and profile IDs identify a
purchase or its buyer, and a purchase made with Subscribe with Google carries
the buyer's name and email address. Keep them, and the `Debug` output of the
notifications, purchases and orders that contain them, out of your logs. The
errors of the client leave out the request URL and the purchase token or
refund token of the request for the same reason.

## Refunds and cancellations

Google Play voids a purchase that was cancelled, charged back, or refunded
and taken back from the user. The user should then lose what the purchase
gave. A voided purchase notification says so when it happens, and the list of
voided purchases shows what a missed notification left behind. The list holds
an entry for 30 days, and a later call returns it again, so handle each entry
once:

```rust,no_run
use google_play_billing::client::{Client, Error, VoidedPurchasesQuery};

async fn take_back_voided_purchases(client: &Client) -> Result<(), Error> {
    let app = client.app("com.example.app");
    let mut query = VoidedPurchasesQuery::new()
        .with_subscriptions()
        .with_quantity_based_partial_refunds();
    loop {
        let page = app.voided_purchases().list(&query).await?;
        for voided in &page.voided_purchases {
            match voided.voided_quantity {
                // That many items of the order `voided.order_id` were
                // refunded. Take them back once, and record that in the
                // same transaction: taking them back again on a later run
                // would take too many. An order can have several such
                // refunds, so its ID alone does not tell whether an entry
                // was handled before.
                Some(_quantity) => {}
                // The order is void as a whole: take back what is left of
                // what it gave the user.
                None => {}
            }
        }
        match page.next_page_token() {
            Some(token) => query = query.page_token(token),
            None => break,
        }
    }
    Ok(())
}
```

The client also ends a subscription and refunds an order. A refund that
leaves the user what was bought voids nothing, and is not on the list above:

```rust,no_run
use google_play_billing::client::{Client, Error};
use google_play_billing::purchases::{CancellationContext, CancellationType, RevocationContext};

/// Stops the renewals. The user keeps the subscription until it expires.
async fn cancel_for_the_user(client: &Client, purchase_token: &str) -> Result<(), Error> {
    let context = CancellationContext::new(CancellationType::UserRequestedStopRenewals);
    client
        .app("com.example.app")
        .subscriptions()
        .cancel(purchase_token, &context)
        .await
}

/// Ends the subscription now and refunds the time that was left.
async fn revoke_with_a_prorated_refund(client: &Client, purchase_token: &str) -> Result<(), Error> {
    client
        .app("com.example.app")
        .subscriptions()
        .revoke(purchase_token, &RevocationContext::prorated_refund())
        .await
}

/// Refunds one order. The user keeps what was bought.
async fn refund(client: &Client, order_id: &str) -> Result<(), Error> {
    client.app("com.example.app").orders().refund(order_id).await
}
```

When a user disputes a charge, Google Play may ask what the developer makes of
it, with a pending refund review notification. The answer is due within 24
hours:

```rust,no_run
use google_play_billing::client::{Client, Error};
use google_play_billing::orders::{OrdersReviewRefundRequest, RefundPreference};
use google_play_billing::rtdn::PendingRefundReviewNotification;

async fn answer_a_refund_review(
    client: &Client,
    review: &PendingRefundReviewNotification,
) -> Result<(), Error> {
    let Some(order_id) = review.order_id.as_deref() else {
        return Ok(());
    };
    // Say what your records show: here, that the user used up the purchase.
    let request = OrdersReviewRefundRequest::new(
        review.pending_refund_token.as_str(),
        RefundPreference::Decline,
    )
    .with_consumption_percentage_milliunits(100_000);
    client
        .app("com.example.app")
        .orders()
        .review_refund(order_id, &request)
        .await
}
```

## Credentials

The client needs an account that has access to the app in the Play Console,
usually a service account:

```rust,no_run
use google_play_billing::client::Client;

fn client() -> Result<Client, google_play_billing::client::Error> {
    Client::builder()
        .service_account_file("service-account.json")?
        .build()
}
```

`application_default_credentials` picks up the environment instead, and
`token_source` takes any other source of access tokens.

## Feature flags

Both are on by default.

- `client`: the HTTP client, built on `reqwest` with `rustls`. It runs on a
  Tokio runtime that has the I/O and time drivers, as the one `#[tokio::main]`
  starts has.
- `gcp-auth`: access tokens through the `gcp_auth` crate.

Without them the crate only parses and pulls in no HTTP or TLS stack. That
half also builds for `wasm32-unknown-unknown`.

## Times

A point in time is a `Timestamp` of the [`jiff`] crate. The type is re-exported
as `google_play_billing::Timestamp`.

## Compatibility with Google's changes

Google adds fields, notification kinds and constants without notice. The types
in this crate are `#[non_exhaustive]`, and a value the crate does not know
parses to an `Unknown` variant instead of an error, so your endpoint keeps
working until you upgrade.

The purchase and order resources mirror revision `20261210` of the API. A test
parses an instance with every field of that revision set, and another goes
through every constant the revision lists, so a field or a constant the crate
misses does not go unnoticed.

## Status

The types are checked against Google's description of the API, and the client
against a mock of it. The error handling of the client has also run against
the real API. What the API answers to valid credentials has not been checked
against live purchases yet, so reports from real use are welcome.

## Minimum supported Rust version

Rust 1.85.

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

[Google Play Billing]: https://developer.android.com/google/play/billing
[`jiff`]: https://crates.io/crates/jiff
