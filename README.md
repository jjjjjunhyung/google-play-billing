# google-play-billing

[![crates.io](https://img.shields.io/crates/v/google-play-billing.svg)](https://crates.io/crates/google-play-billing)
[![docs.rs](https://docs.rs/google-play-billing/badge.svg)](https://docs.rs/google-play-billing)
[![CI](https://github.com/jjjjjunhyung/google-play-billing/actions/workflows/ci.yml/badge.svg)](https://github.com/jjjjjunhyung/google-play-billing/actions/workflows/ci.yml)

Server-side library for [Google Play Billing] in Rust. A backend uses it to
verify the in-app purchases and subscriptions of an Android app, and to follow
them through real-time developer notifications (RTDN).

## What it does

The crate is for backends that sell subscriptions or one-time products through
Google Play. It covers the server side of Google Play Billing: purchase
verification by purchase token (what other stores call receipt validation),
acknowledgement and consumption, cancellations and refunds, and the
notifications that tell when a purchase changes.

- **Real-time developer notifications.** Parses the Cloud Pub/Sub messages
  Google Play sends when a purchase changes, from a push or a pull
  subscription, and checks the token Pub/Sub sends with a push.
- **Purchase resources.** Typed subscription and one-time product purchases,
  with the checks a backend needs: does the purchase give access, and to
  which of its products, does it still need to be acknowledged, which user
  does it belong to, which earlier purchase did it replace.
- **Orders and voided purchases.** Typed orders, which say what was paid for
  a purchase and what was refunded, and the list of the purchases that were
  voided.
- **External transactions.** Reports what an app with alternative billing or
  external offers sold outside Google Play's billing, within the 24 hours
  Google Play requires, and the refunds of it.
- **Client.** Fetches a purchase from the Google Play Developer API by its
  purchase token, and acknowledges or consumes it. Cancels, revokes or defers
  a subscription, schedules its plan transition and targets offers at it.
  Lists the voided purchases, fetches or refunds an order, answers a refund
  review, and reports external transactions. Signs in with a service account
  key or with Application Default Credentials. Sends its requests through
  `reqwest`, or through an HTTP client or middleware of your own, and hands
  back the body of an answer as Google sent it when asked.

The other parts of the Google Play Developer API, such as publishing an app
or managing its products, are out of scope.

The crate runs on the server. In the app, purchases go through Google's
[Play Billing Library], and the app sends each purchase token to your backend,
which checks the purchase with this crate. It covers Google Play only: an app
that also sells through the App Store needs a library for Apple's
[App Store Server API] too.

## Why not call the API yourself

The Google Play Developer API is plain REST, and a first client for it with
`reqwest` and `serde` is quick to write. What takes longer is what a payment
backend needs around those calls, which this crate takes care of:

- **Pushes are checked.** The endpoint that takes the notifications is open
  to anyone who finds it. With the `push-auth` feature, `PushVerifier` takes a
  push only with a token Google signed for the audience and the service
  account of your push subscription.
- **Tokens stay out of errors.** The access token, the purchase token and the
  tokens a request carries in its body are kept out of error messages, also
  where a server's answer repeats them as they were sent or percent-encoded.
  The default transport follows no redirect, which would carry the purchase
  token in the path to another server, and logs no bytes of its connections.
- **Inputs are checked before anything is sent.** A package name, a purchase
  token or an ID that goes into the path of a request is refused when it is
  empty, `.` or `..`, or holds an ASCII control character, so that it cannot
  change the path.
- **A change is made once.** The client does not retry. Its default transport
  sends a request a second time only when the server did not take the first,
  and its errors tell when a request was not sent at all, so a refund is made
  a second time only if you send it again.
- **Every field is typed.** The purchase and order types follow Google's
  description of the API field by field, and tests hold them to every field
  and every constant of the revision they follow.
- **What Google adds does not break your endpoint.** A notification kind, a
  state or another value the crate does not know yet parses to `Unknown`, and
  the body of an answer can be kept as Google sent it.
- **Access is spelled out.** Whether a purchase gives access and to which of
  its products, whether it still needs to be acknowledged, which user it
  belongs to and which earlier purchase it replaced.

## Installation

```toml
[dependencies]
google-play-billing = "0.2"
```

To parse notifications and purchases without the HTTP client:

```toml
[dependencies]
google-play-billing = { version = "0.2", default-features = false }
```

To check the token of each push as well:

```toml
[dependencies]
google-play-billing = { version = "0.2.2", features = ["push-auth"] }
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
    if notification.package_name != "com.example.app" {
        return Ok(()); // Not one of your apps.
    }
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
                // Give the product for this purchase token unless you already
                // have, then acknowledge or consume the purchase.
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
    // Find the user through `purchase.account_identifiers()`, or through your
    // own record of `purchase.earlier_purchase_token()`. For a resubscription
    // made in the Play Store both come from the expired purchase, which Google
    // Play drops once the new purchase is acknowledged.
    //
    // Stop granting access by `purchase.replaced_purchase_token()`, if there
    // is one: this purchase took its place.
    todo!()
}
```

The endpoint that takes the pushes can be called by anyone who finds it. Turn
on [authentication for the push subscription] and check the token Pub/Sub
sends with each push before you parse the body: that one of Google's keys
signed it, that Google issued it (`https://accounts.google.com` or
`accounts.google.com`), that its audience is the one set on the subscription,
that its email is the service account set there and is verified, and that it
has not expired. With the `push-auth` feature, `PushVerifier` makes these
checks:

```rust,no_run
use google_play_billing::client::Error;
use google_play_billing::rtdn::PushVerifier;

fn verifier() -> Result<PushVerifier, Error> {
    PushVerifier::builder()
        // As set on the push subscription. Where no audience is set there,
        // Pub/Sub uses the URL of the push endpoint.
        .audience("https://example.com/rtdn")
        .service_account("rtdn-push@my-project.iam.gserviceaccount.com")
        .build()
}

/// The status to answer a push with if its token does not check out.
async fn turn_away(verifier: &PushVerifier, authorization: Option<&str>) -> Option<u16> {
    match verifier.verify(authorization.unwrap_or_default()).await {
        Ok(_) => None,
        Err(error) if error.is_rejection() => Some(401),
        // Google's public keys could not be fetched.
        Err(_) => Some(503),
    }
}
```

It fetches Google's public keys and keeps them for what is left of the
`max-age` of Google's answer, from a minute to a day: for a minute if the
answer says not to keep them, and for an hour if it gives no `max-age`. A
token that passes says that Google made it for that audience and that service
account, and nothing about the body, so give the endpoint an audience of its
own.
[`examples/push_endpoint.rs`](examples/push_endpoint.rs) puts the pieces
together in an endpoint on axum.

The handler acts on the purchase it fetches, not on the notification: it
checks the package name and finds the user from the purchase. Handling the
same notification twice changes nothing: it stores the state of a
subscription as fetched, and gives a one-time product once for each purchase
token. Pub/Sub can deliver a notification more than once, and a forged one
can name a real purchase.

Purchase tokens, refund tokens, external transaction tokens and the account
and profile IDs identify a purchase or its buyer, and a purchase made with
Subscribe with Google carries the buyer's name and email address. Keep them,
and the `Debug` output of the notifications, purchases, orders and external
transactions that contain them, out of your logs. The errors of the client
leave out the request URL and the token the request carries for the same
reason.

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

## External transactions

An app with alternative billing or external offers reports each transaction
it makes outside Google Play's billing within 24 hours of its completion: the
first payment of a purchase with the external transaction token the app got
from Google Play Billing, and each later payment of a subscription with the
ID of the first. It reports refunds as well, for which Google's guide sets no
time limit. The ID of each transaction is yours to choose: 1 to 63 letters,
digits, `_` and `-`, unique within the app and without personal information.
The service account needs the Play Console permission *Manage orders and
subscriptions*.

```rust,no_run
use google_play_billing::Timestamp;
use google_play_billing::client::{Client, Error};
use google_play_billing::external_transactions::{
    ExternalSubscriptionType, ExternalTransaction, ExternalTransactionAddress, Price,
    RecurringExternalTransaction, RefundExternalTransactionRequest,
};

async fn report(client: &Client, token: &str, paid: Timestamp) -> Result<(), Error> {
    let transactions = client.app("com.example.app").external_transactions();
    let payment = |recurring| {
        ExternalTransaction::recurring(
            recurring,
            paid,
            Price::new(12_634_000_000, "KRW"), // before tax
            Price::new(1_263_000_000, "KRW"),  // tax
            ExternalTransactionAddress::new("KR"),
        )
    };

    // The first payment of a subscription, under an ID of your own.
    let first = RecurringExternalTransaction::first(token, ExternalSubscriptionType::Recurring);
    transactions.create("order-1001", &payment(first)).await?;

    // A renewal names the first payment.
    let renewal = RecurringExternalTransaction::later("order-1001", ExternalSubscriptionType::Recurring);
    transactions.create("order-1002", &payment(renewal)).await?;

    // A refund names the payment it refunds.
    let refund = RefundExternalTransactionRequest::full(Timestamp::now());
    transactions.refund("order-1002", &refund).await?;
    Ok(())
}
```

The app gets the external transaction token before the user pays, so report a
transaction only once your payment system says it is complete. Record it in
your own store first and report from there, so that a report that fails is
made again within the 24 hours. Keep the token out of your logs. The errors of
the client leave it out.

Google Play has a report once it answers with a success status. A report that
fails without an answer may have been recorded all the same, and one that
Google Play turns away because it has a transaction under the ID may come from
an earlier attempt that went through. Look the ID up, and compare what Google
Play holds under it with your transaction before you count yours as reported:

```rust,no_run
use google_play_billing::client::{Error, ExternalTransactions};
use google_play_billing::external_transactions::ExternalTransaction;

/// What became of a report.
enum Report {
    /// Google Play took it.
    Taken,
    /// Google Play holds a transaction under the ID, which an earlier attempt
    /// may have reported. Compare it with yours.
    Held(ExternalTransaction),
}

/// Reports a transaction. After an error it may not be known whether Google
/// Play has the transaction, so call this again later with the same ID, once
/// the cause is gone. `Error::InvalidArgument` comes before anything is sent:
/// fix the input it names, such as the ID or the transaction.
async fn report_once(
    transactions: ExternalTransactions<'_>,
    id: &str,
    transaction: &ExternalTransaction,
) -> Result<Report, Error> {
    let error = match transactions.create(id, transaction).await {
        Ok(()) => return Ok(Report::Taken),
        Err(error) => error,
    };
    let taken = error.as_api_error().is_some_and(|api| api.is_already_exists());
    let unanswered = matches!(error, Error::Transport(_)) && !error.is_connect();
    if !taken && !unanswered {
        return Err(error);
    }
    match transactions.get(id).await {
        Ok(held) => Ok(Report::Held(held)),
        Err(lookup) if lookup.as_api_error().is_some_and(|api| api.is_not_found()) => {
            Err(error)
        }
        Err(lookup) => Err(lookup),
    }
}
```

Compare the time of the transaction, its amounts and, for a recurring one,
the ID of the first transaction of the series: the first payment of a
subscription and a renewal can share the rest. A member that the transaction
Google Play holds leaves out tells nothing either way. Report a transaction
under an ID of its own only once you know the ID holds another one.

`get` also hands back what Google Play recorded of a report: when it took it,
the state of the transaction, and whether it was a test purchase.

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
`token_source` takes any other source of access tokens. An error that
`ApiError::is_permission_denied` tells means the Play Console does not let
the account do what it asked: give it access to the app, and the
permissions the method needs.

## Failures and retries

The client does not retry, so that a retry policy stays yours. An error tells
what a retry can do:

- `Error::is_connect`: no connection was made, so the request was not sent
  and sending it again cannot repeat it.
- `ApiError::is_retryable`: the status was 429, 500, 502, 503 or 504.
- `ApiError::retry_after`: how long Google asked to wait, if it did.

A request that timed out may have been carried out all the same: fetch the
purchase or the order to find out before you repeat a change. Getting the
access token and sending the request each give up after 30 seconds unless
`token_timeout` and `timeout` on the builder say otherwise.

Retry around the call, so that each attempt gets the whole time limit and
Google's wait is known:

```rust,no_run
use std::time::Duration;

use google_play_billing::client::{Client, Error};
use google_play_billing::purchases::SubscriptionPurchaseV2;

async fn fetch(client: &Client, purchase_token: &str) -> Result<SubscriptionPurchaseV2, Error> {
    let mut attempt = 0;
    loop {
        let answer = client
            .app("com.example.app")
            .subscriptions()
            .get(purchase_token)
            .await;
        match answer {
            Err(Error::Api(error)) if error.is_retryable() && attempt < 3 => {
                // Google's wait if it named one. The number comes from the
                // server, so it is capped.
                let wait = error
                    .retry_after
                    .unwrap_or(Duration::from_millis(200 << attempt))
                    .min(Duration::from_secs(30));
                tokio::time::sleep(wait).await;
            }
            // Not sent at all.
            Err(error) if error.is_connect() && attempt < 3 => {}
            answer => return answer,
        }
        attempt += 1;
    }
}
```

Only the methods that fetch should be retried like this whatever went wrong.
A method that changes something, such as a refund, may have been carried out
by a request that failed, unless `is_connect` says it was not sent.

## Answers as Google sent them

A method that fetches a resource also hands back the body of the answer, the
JSON text untouched by this crate. Keep it for an audit, read a member Google
adds later, or decode the body your own way:

```rust,no_run
use google_play_billing::client::{Client, Error};

async fn fetch_and_keep(client: &Client, purchase_token: &str) -> Result<(), Error> {
    let answer = client
        .app("com.example.app")
        .subscriptions()
        .get(purchase_token)
        .raw()
        .await?;
    let (body, purchase) = answer.into_parts();
    // Store `body` next to what you decide from `purchase?`.
    Ok(())
}
```

## Your own HTTP client

The client sends its requests through a `Transport`. The one the `reqwest`
feature provides is the default. Implement the trait to send the requests
through an HTTP client you already have, or to wrap the default one with
logging, metrics or retries:

```rust,no_run
use std::time::Instant;

use google_play_billing::client::http::Request;
use google_play_billing::client::{
    Client, Error, Operation, ReqwestTransport, Transport, TransportFuture,
};

/// Measures each request to Google.
struct Timed(ReqwestTransport);

impl Transport for Timed {
    fn send(&self, request: Request<Vec<u8>>) -> TransportFuture<'_> {
        // Named by the method it calls. Never by its URL: the URL can hold
        // the purchase token, and every token would make a label of its own.
        let name = request
            .extensions()
            .get::<Operation>()
            .map_or("unknown", Operation::id);
        Box::pin(async move {
            let started = Instant::now();
            let answer = self.0.send(request).await;
            let status = answer.as_ref().ok().map(|response| response.status());
            println!("{name} {status:?} in {:?}", started.elapsed());
            answer
        })
    }
}

fn client() -> Result<Client, Error> {
    Client::with_transport(Timed(ReqwestTransport::new()?))
        .service_account_file("service-account.json")?
        .build()
}
```

Every request carries an `Operation` among its extensions: the ID of the
method it calls, its path with placeholders in place of the values, and
whether it changes something. With the `client` feature alone, a client
starts from `Client::with_transport`. To set up `reqwest` yourself, for a
proxy, the pool of connections or TLS, make the default transport with
`ReqwestTransport::from_builder`. A `PushVerifier` takes a transport the same
way, through `PushVerifier::with_transport`, and its requests for Google's
public keys carry the operation `oauth2.v3.certs`.

A transport hands back the head of a response as soon as it arrives, with a
`ResponseBody` that reads the rest, so that a body that breaks off does not
take the status with it. It must not follow redirects, and it keeps the URL,
the headers and the body of a request out of its errors and logs: they carry
the purchase token, the access token and the refund token of a refund review.
In tests, a transport that answers with canned responses replaces a mock
server.

## Feature flags

- `reqwest` (on by default): the transport, built on `reqwest` with `rustls`.
- `gcp-auth` (on by default): access tokens through the `gcp_auth` crate.
- `client`: the HTTP client without a transport of its own. Both features
  above turn it on.
- `push-auth`: `rtdn::PushVerifier`, which checks the token Pub/Sub sends
  with each push. It fetches Google's public keys through a transport, the
  one of the `reqwest` feature unless it is given another, and checks
  signatures with `aws-lc-rs`. Turns `client` on.
- `tracing`: a span for each request of the client and of `PushVerifier`,
  through the `tracing` crate at the level `DEBUG`: the operation it calls
  and the status of the answer, ended by an event that says how it went and
  how long it took. None of them holds the URL, a body or a token. Turns
  `client` on.

The client runs on a Tokio runtime that has the time driver, and the I/O
driver for the `reqwest` transport and the `gcp-auth` tokens, as the one
`#[tokio::main]` starts has.
Without these features the crate only parses and pulls in no HTTP or TLS
stack. That half also builds for `wasm32-unknown-unknown`.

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

The types are checked against Google's description of the API, and so are the
requests the client sends.

`PushVerifier` has checked a real token with Google's public keys: an ID token
Google signed for a service account, with its email, the kind of token Pub/Sub
sends with a push. It took the token for the audience and the service account
it was made for, and turned it away for another audience, for another service
account and with a changed signature. `live-check push-token` in
`tools/live-check` runs this check.

## Stability

Code that builds against 0.2.0 builds against every later 0.2 release: they
only add. A change that would break code waits for 0.3, and the changelog says
how to move to it.

## Minimum supported Rust version

Rust 1.85.

## Security

Report a vulnerability privately, as [SECURITY.md](SECURITY.md) describes, not
in a public issue.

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
[`jiff`]: https://crates.io/crates/jiff
