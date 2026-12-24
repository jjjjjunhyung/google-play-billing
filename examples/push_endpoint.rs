//! A push endpoint for real-time developer notifications, on axum.
//!
//! It checks the token Pub/Sub sends with each push, parses the
//! notification and fetches the purchase it names. It only reads: recording
//! the purchase for its user and acknowledging it take a store of your own,
//! and the documentation of the `rtdn` module shows the order of those steps.
//! Run it with the settings of the push subscription and the key of a service
//! account that can call the Google Play Developer API:
//!
//! ```text
//! PUSH_AUDIENCE=https://example.com/rtdn \
//! PUSH_SERVICE_ACCOUNT=rtdn-push@my-project.iam.gserviceaccount.com \
//! GOOGLE_PLAY_KEY=service-account.json \
//! cargo run --example push_endpoint --features push-auth
//! ```

use std::env;
use std::time::Duration;

use axum::Router;
use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::routing::post;
use google_play_billing::client::{App, Client, Error};
use google_play_billing::rtdn::{
    DeveloperNotification, Notification, PushEnvelope, PushVerifier, VoidedProductType,
};

/// The largest body read. A notification takes well under a kilobyte.
const LARGEST_BODY: usize = 64 * 1024;

/// How long a push may take. Pub/Sub sends it again after 10 seconds, unless
/// the subscription sets a longer acknowledgement deadline.
const LONGEST_PUSH: Duration = Duration::from_secs(8);

/// What the requests share. Both are cheap to clone.
#[derive(Clone)]
struct Shared {
    verifier: PushVerifier,
    client: Client,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let verifier = PushVerifier::builder()
        .audience(env::var("PUSH_AUDIENCE")?)
        .service_account(env::var("PUSH_SERVICE_ACCOUNT")?)
        // Well below `LONGEST_PUSH`: the verifier has to see a fetch of the
        // keys fail to hold the next ones back.
        .timeout(Duration::from_secs(3))
        .build()?;
    let client = Client::builder()
        .service_account_file(env::var("GOOGLE_PLAY_KEY")?)?
        .build()?;
    let app = Router::new()
        .route("/rtdn", post(push))
        .with_state(Shared { verifier, client });
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await?;
    axum::serve(listener, app).await?;
    Ok(())
}

/// Takes one push. An answer with a success status acknowledges it, and any
/// other answer makes Pub/Sub send it again later.
///
/// All of it only reads, so the time limit can cut it off anywhere. Keep what
/// changes something, such as an acknowledgement, out of the limit.
async fn push(State(shared): State<Shared>, request: Request) -> StatusCode {
    tokio::time::timeout(LONGEST_PUSH, answer(&shared, request))
        .await
        .unwrap_or(StatusCode::SERVICE_UNAVAILABLE)
}

async fn answer(shared: &Shared, request: Request) -> StatusCode {
    let (head, body) = request.into_parts();
    let authorization = head
        .headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    match shared.verifier.verify(authorization).await {
        Ok(_) => {}
        Err(error) if error.is_rejection() => return StatusCode::UNAUTHORIZED,
        // Google's public keys could not be fetched.
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE,
    }

    // The body is read only for a push that checks out.
    let Ok(body) = to_bytes(body, LARGEST_BODY).await else {
        return StatusCode::BAD_REQUEST;
    };
    let parsed = PushEnvelope::from_slice(&body).and_then(|envelope| envelope.notification());
    let notification = match parsed {
        Ok(notification) => notification,
        // It would not parse when Pub/Sub sends it again either.
        Err(error) => {
            eprintln!("dropping a push that does not parse: {error}");
            return StatusCode::NO_CONTENT;
        }
    };
    if notification.package_name != "com.example.app" {
        return StatusCode::NO_CONTENT;
    }

    match handle(&shared.client, &notification).await {
        Ok(()) => StatusCode::NO_CONTENT,
        // A failure may pass, such as a time limit that ran out or a service
        // account without the permission.
        Err(error) => {
            eprintln!("handling a notification failed: {error}");
            StatusCode::SERVICE_UNAVAILABLE
        }
    }
}

/// Fetches the purchase a notification names and says what state it is in.
///
/// A backend records the purchase here, for the user it belongs to, and only
/// then acknowledges it, or consumes a product that can be bought again.
/// Google Play refunds a purchase left unacknowledged for three days.
/// Handling the same notification twice must change nothing, as Pub/Sub can
/// deliver a message more than once.
async fn handle(client: &Client, notification: &DeveloperNotification) -> Result<(), Error> {
    let app = client.app(&notification.package_name);
    match &notification.payload {
        Notification::Subscription(change) => subscription(app, &change.purchase_token).await?,
        Notification::OneTimeProduct(change) => product(app, &change.purchase_token).await?,
        // Refunded or charged back, and not for the user to keep. The purchase
        // says what is left.
        Notification::VoidedPurchase(voided) => {
            println!("voided: {} {}", voided.product_type, voided.refund_type);
            match voided.product_type {
                VoidedProductType::Subscription => {
                    subscription(app, &voided.purchase_token).await?;
                }
                VoidedProductType::OneTime => product(app, &voided.purchase_token).await?,
                _ => {}
            }
        }
        // A backend answers with `orders().review_refund(..)`.
        Notification::PendingRefundReview(review) => {
            println!("refund review: {}", review.refund_reason);
        }
        Notification::Test(_) => println!("Pub/Sub is wired up"),
        _ => {}
    }
    Ok(())
}

async fn subscription(app: App<'_>, purchase_token: &str) -> Result<(), Error> {
    let fetched = app.subscriptions().get(purchase_token).await;
    let Some(purchase) = found(fetched)? else {
        return Ok(());
    };
    // What a backend stores, in place of what it stored before. Once the
    // subscription has ended there are none.
    for item in purchase.items_granting_access() {
        if let (Some(product_id), Some(expiry)) = (&item.product_id, item.expiry_time) {
            println!("subscription: gives {product_id} until {expiry}");
        }
    }
    println!(
        "subscription: {}, needs acknowledgement {}",
        purchase.subscription_state,
        purchase.needs_acknowledgement(),
    );
    Ok(())
}

async fn product(app: App<'_>, purchase_token: &str) -> Result<(), Error> {
    let fetched = app.products().get(purchase_token).await;
    let Some(purchase) = found(fetched)? else {
        return Ok(());
    };
    // What a backend gives, once, or takes back down to, if some were refunded
    // since. A cancelled purchase leaves nothing, unless the backend refunded it
    // and let the user keep the product.
    if purchase.is_purchased() {
        for item in &purchase.product_line_item {
            let Some(product_id) = &item.product_id else {
                continue;
            };
            let offer = item.product_offer_details.as_ref();
            let left = offer.and_then(|offer| offer.refundable_quantity.or(offer.quantity));
            println!(
                "one-time product: leaves {} of {product_id}, needs consumption \
                 if it can be bought again {}",
                left.unwrap_or(1),
                purchase.needs_consumption(product_id),
            );
        }
    }
    println!(
        "one-time product: {}, needs acknowledgement {}",
        purchase.purchase_state(),
        purchase.needs_acknowledgement(),
    );
    Ok(())
}

/// The purchase that was fetched by the token of a notification, or nothing if
/// Google Play has none under it, or no longer. The notification is then done
/// with, as trying again would not help.
///
/// Judge only that fetch this way. Anything else a backend does here, such as
/// fetching the purchase this one replaced, can get the same answer, and then
/// the notification has to come again.
fn found<T>(fetched: Result<T, Error>) -> Result<Option<T>, Error> {
    match fetched {
        Ok(purchase) => Ok(Some(purchase)),
        Err(Error::Api(error)) if error.is_invalid_purchase_token() => {
            eprintln!("dropping a notification: {error}");
            Ok(None)
        }
        Err(error) => Err(error),
    }
}
