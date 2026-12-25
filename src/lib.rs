//! Server-side library for [Google Play Billing]: verify the in-app
//! purchases and subscriptions of an Android app on a backend, and follow
//! them through real-time developer notifications (RTDN).
//!
//! This crate is for backends that sell subscriptions or one-time products
//! through Google Play. It runs on the server: the app buys through Google's
//! [Play Billing Library] and sends each purchase token to the backend, which
//! checks the purchase with this crate. It covers Google Play only, not the
//! App Store.
//!
//! Around the calls themselves, it keeps the access token, the purchase token
//! and the tokens in the body of a request out of its errors, refuses a value
//! that would change the path of a request, sends a change a second time only
//! when the server did not take the first, and parses a value Google adds
//! later to an `Unknown` variant. With the `push-auth` feature it also checks
//! the token Pub/Sub sends with a push.
//!
//! # What is here
//!
//! - [`rtdn`]: parsing of real-time developer notifications, the Cloud Pub/Sub
//!   messages Google Play sends when a purchase changes. With the `push-auth`
//!   feature, also the check of the token Pub/Sub sends with a push.
//! - [`purchases`]: the subscription and one-time product purchase resources
//!   of the Google Play Developer API, with the checks a backend needs: does
//!   the purchase give access, and to which of its products, does it still
//!   need to be acknowledged. Also
//!   the list of voided purchases, and what Google Play is told to change a
//!   subscription.
//! - [`orders`]: the order resource, which says what was paid for a purchase
//!   and what was refunded, and what Google Play is told about a chargeback
//!   under review.
//! - [`external_transactions`]: what an app with alternative billing or
//!   external offers reports to Google Play of the transactions it made
//!   outside Google Play's billing.
#![cfg_attr(
    feature = "client",
    doc = "- [`client`]: an HTTP client that fetches those resources, acknowledges or consumes purchases, changes subscriptions and refunds orders."
)]
#![cfg_attr(
    not(feature = "client"),
    doc = "- `client`, behind the feature of the same name: an HTTP client that fetches those resources, acknowledges or consumes purchases, changes subscriptions and refunds orders."
)]
//!
//! A notification says only that a purchase changed, so the parts are used
//! together: parse the notification, fetch the purchase it names, act on its
//! state.
//!
#![cfg_attr(feature = "client", doc = "```no_run")]
#![cfg_attr(not(feature = "client"), doc = "```ignore")]
//! use google_play_billing::client::Client;
//! use google_play_billing::rtdn::{Notification, PushEnvelope};
//!
//! # async fn example(client: Client, body: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
//! let notification = PushEnvelope::from_slice(body)?.notification()?;
//! if notification.package_name != "com.example.app" {
//!     return Ok(()); // Not one of your apps.
//! }
//! let app = client.app(&notification.package_name);
//!
//! if let Notification::Subscription(change) = &notification.payload {
//!     let purchase = app.subscriptions().get(&change.purchase_token).await?;
//!     let items: Vec<_> = purchase.items_granting_access().collect();
//!     // Store the `product_id` and the `expiry_time` of each for the user the
//!     // purchase belongs to, in place of what you stored for the token before.
//!     // Once the subscription has ended, there are none.
//! }
//! # Ok(())
//! # }
//! ```
//!
//! [Storing a subscription](purchases#storing-a-subscription) says more about
//! what to keep of a purchase.
//!
//! # Times
//!
//! A point in time is a [`Timestamp`] of the `jiff` crate. The type is
//! re-exported here, so a caller needs `jiff` in their own dependencies only
//! for what goes beyond it.
//!
//! # Testing your code
//!
//! The purchase and order types have public fields and a default, so a test
//! can make the purchase it needs:
//!
//! ```
//! use google_play_billing::purchases::{SubscriptionPurchaseV2, SubscriptionState};
//!
//! let mut purchase = SubscriptionPurchaseV2::default();
//! purchase.subscription_state = SubscriptionState::OnHold;
//! assert!(!purchase.grants_access());
//! ```
//!
//! For code that calls the client, the `test-util` feature has a stand-in for
//! Google Play, `test_util::FakeGooglePlay`. A test sets its answers, errors
//! included, and sees what was called. The module also makes purchases, and
//! the pushes that bring a notification. With `push-auth`, its `PushSigner`
//! signs them for the `rtdn::PushVerifier` of a test.
//!
//! The client takes its answers from a mock server or from a transport of your
//! own as well: see `ClientBuilder::base_url` and `Transport`.
//!
//! # Features
//!
//! - `client`: the HTTP client. It sends its requests through a transport,
//!   which the `reqwest` feature provides or the caller writes.
//! - `reqwest` (on by default): the transport of the client, built on
//!   `reqwest` with `rustls`. Turns `client` on.
//! - `gcp-auth` (on by default): access tokens from a service account key or
//!   from Application Default Credentials, through the `gcp_auth` crate.
//!   Turns `client` on.
//! - `push-auth`: `rtdn::PushVerifier`, which checks the token Pub/Sub sends
//!   with each push against Google's public keys. It fetches the keys through
//!   a transport, and checks signatures with `aws-lc-rs`. Turns `client` on.
//! - `tracing`: a span at the level `DEBUG` for each request of the client
//!   and of `rtdn::PushVerifier`, with the operation and the status of the
//!   answer, and an event when it ends. Neither holds the URL, a body or a
//!   token. Also an event at the level `WARN` for each detail that
//!   `ClientBuilder::skip_unreadable_details` left out. Turns `client` on.
//!   The crates below `reqwest` have events of their own, with or without this
//!   feature. Leave those of `h2` at the level `DEBUG` off in production: they
//!   hold the text a server sends when it closes a connection, which can quote
//!   the URL of a request, and with it a purchase token.
//! - `test-util`: the `test_util` module, for the tests of code that uses this
//!   crate. Turns `client` on.
//!
//! Without them the crate only parses, and pulls in no HTTP or TLS stack.
//! That half also builds for `wasm32-unknown-unknown`. The standard library has
//! no clock there, so use the methods that take the time. With `client` alone
//! the crate has no TLS stack either, and a client starts from
//! `Client::with_transport`, which hands it the transport it sends through.
//!
//! # Compatibility
//!
//! Code that builds against 1.0 builds against every later 1.x release: they
//! only add. Of other crates, no more than `http`, `jiff`, `serde` and
//! `serde_json` show in the API, each at version 1. The minimum supported Rust
//! version rises in a minor release only, such as 1.1.
//!
//! Google extends its formats without notice. Types that mirror them are
//! `#[non_exhaustive]`, and values this crate does not know parse to an
//! `Unknown` variant instead of an error.
//!
//! [Google Play Billing]: https://developer.android.com/google/play/billing
//! [Play Billing Library]: https://developer.android.com/google/play/billing/integrate

#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "client")]
pub mod client;
mod clock;
mod conceal;
pub mod external_transactions;
mod json;
pub mod orders;
pub mod purchases;
pub mod rtdn;
mod serde_util;
#[cfg(feature = "test-util")]
pub mod test_util;
mod unknown;

pub use jiff::Timestamp;
pub use unknown::{UnknownCode, UnknownValue};

type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

// Compiles the code blocks of the README as doctests. They use the client,
// with its transport and with a service account key.
#[cfg(all(doctest, feature = "reqwest", feature = "gcp-auth"))]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
