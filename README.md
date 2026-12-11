# google-play-billing

Unofficial server-side library for [Google Play Billing] in Rust.

> **Status: work in progress.** The crate is not on crates.io yet and its API
> can still change before 0.1.0.

This project is not affiliated with or endorsed by Google. Google Play is a
trademark of Google LLC.

## What it does

The crate is for backends that sell subscriptions or one-time products through
Google Play.

- **Real-time developer notifications.** Parses the Cloud Pub/Sub messages
  Google Play sends when a purchase changes. Available now.
- **Purchases API client.** Fetches subscription and one-time product
  purchases, acknowledges and consumes them. In progress.

## Example

Handling the body of a Pub/Sub push request:

```rust
use google_play_billing::rtdn::{Notification, ParseError, PushEnvelope};

fn handle_push(body: &[u8]) -> Result<(), ParseError> {
    let envelope = PushEnvelope::from_slice(body)?;
    let notification = envelope.notification()?;

    match &notification.payload {
        Notification::Subscription(subscription) => {
            // The notification says only that something changed. Fetch the
            // purchase behind `subscription.purchase_token` from the Google
            // Play Developer API to learn its state.
            println!("subscription: {}", subscription.notification_type);
        }
        Notification::OneTimeProduct(product) => {
            println!("one-time product: {}", product.notification_type);
        }
        Notification::VoidedPurchase(voided) => {
            println!("voided {}: {}", voided.product_type, voided.refund_type);
        }
        Notification::Test(_) => println!("Pub/Sub is wired up"),
        _ => println!("a kind of notification this handler does not use"),
    }
    Ok(())
}
```

The example prints only the kind of event. Purchase tokens, refund tokens and
the obfuscated account and profile IDs identify a purchase or its buyer, so
keep them, and the `Debug` output that contains them, out of your logs.

## Compatibility with Google's changes

Google adds fields, notification kinds and type codes without notice. The types
in this crate are `#[non_exhaustive]`, and a value the crate does not know
parses to an `Unknown` variant instead of an error, so your endpoint keeps
working until you upgrade.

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
