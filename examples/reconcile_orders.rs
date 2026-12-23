//! Finds the refunds among the orders a backend has on record.
//!
//! No notification tells of a refund made with `orders().refund(..)`, and it is
//! not on the list of voided purchases either: only the order says so. The
//! notification of any other refund can get lost. So a backend asks for the
//! orders on its records from time to time.
//!
//! This only reads. It takes the order IDs from the standard input, one a line,
//! and prints what there is to record. Run it with the key of a service account
//! that can call the Google Play Developer API for your app:
//!
//! ```text
//! GOOGLE_PLAY_KEY=service-account.json \
//! PACKAGE_NAME=com.example.app \
//! cargo run --example reconcile_orders < order-ids.txt
//! ```

use std::collections::{BTreeSet, HashMap};
use std::{env, io};

use google_play_billing::client::{App, Client, Error, VoidedPurchasesQuery};
use google_play_billing::orders::{Order, OrderState};
use google_play_billing::purchases::VoidedPurchase;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Each ID once: Google Play refuses a request that holds one twice.
    let order_ids: BTreeSet<String> = io::stdin().lines().collect::<Result<_, _>>()?;
    let order_ids: Vec<String> = order_ids.into_iter().filter(|id| !id.is_empty()).collect();
    let client = Client::builder()
        .service_account_file(env::var("GOOGLE_PLAY_KEY")?)?
        .build()?;
    let package_name = env::var("PACKAGE_NAME")?;
    let app = client.app(&package_name);

    let voided = voided_purchases(app).await?;
    for order in fetch(app, &order_ids).await? {
        let order_id = order.order_id.unwrap_or_default();
        if let Some(entries) = voided.get(&order_id) {
            // Take back what each entry says, unless you did so before. An order
            // can have several, so record when it was voided and not only that.
            for entry in entries {
                let time = entry
                    .voided_time
                    .map_or("an unknown time".to_owned(), |time| time.to_string());
                match entry.voided_quantity {
                    // That many of the items of the order.
                    Some(quantity) => {
                        println!("{order_id}: {}, voided {quantity} at {time}", order.state);
                    }
                    // What is left of what the order gave the user.
                    None => println!("{order_id}: {}, voided at {time}", order.state),
                }
            }
        } else if matches!(
            order.state,
            OrderState::Refunded | OrderState::PartiallyRefunded
        ) {
            // The money went back, or a part of it. Fetch the purchase of a
            // subscription to see whether it goes on.
            println!("{order_id}: {}", order.state);
        }
    }
    Ok(())
}

/// The purchases that were voided in the last 30 days, which is how long Google
/// Play lists them, by the ID of their order.
async fn voided_purchases(app: App<'_>) -> Result<HashMap<String, Vec<VoidedPurchase>>, Error> {
    let mut by_order: HashMap<_, Vec<_>> = HashMap::new();
    let mut query = VoidedPurchasesQuery::new()
        .with_subscriptions()
        .with_quantity_based_partial_refunds();
    loop {
        let page = app.voided_purchases().list(&query).await?;
        let next = page.next_page_token().map(str::to_owned);
        for purchase in page.voided_purchases {
            let Some(order_id) = purchase.order_id.clone() else {
                continue;
            };
            by_order.entry(order_id).or_default().push(purchase);
        }
        match next {
            Some(token) => query = query.page_token(token),
            None => return Ok(by_order),
        }
    }
}

/// Fetches those of the orders that Google Play has.
///
/// An order it does not have fails the whole request. The batch is then
/// fetched in halves, until that order is left on its own.
async fn fetch(app: App<'_>, order_ids: &[String]) -> Result<Vec<Order>, Error> {
    let mut orders = Vec::new();
    let mut batches: Vec<&[String]> = order_ids.chunks(1000).collect();
    while let Some(batch) = batches.pop() {
        match app.orders().batch_get(batch).await {
            Ok(found) => orders.extend(found),
            // Not `is_not_found()`: that is true for a wrong package name too.
            Err(Error::Api(error)) if error.reason() == Some("notFound") => match batch {
                [order_id] => eprintln!("{order_id}: not found"),
                _ => {
                    let (first, second) = batch.split_at(batch.len() / 2);
                    batches.extend([first, second]);
                }
            },
            Err(error) => return Err(error),
        }
    }
    Ok(orders)
}
