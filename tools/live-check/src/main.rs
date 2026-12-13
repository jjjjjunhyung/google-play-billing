//! Checks the `google-play-billing` crate against the real Google Play
//! Developer API, with the purchases of a test app.

use std::process::ExitCode;

use live_check::config::{Config, Mode};

const USAGE: &str = "\
live-check inspect
    Checks once what the Pub/Sub subscription holds and the given purchase
    tokens name: the notifications, the purchases, their orders and the
    voided purchases.
live-check watch <minutes>
    Keeps pulling notifications for that long, and checks each purchase as
    its notification arrives. Make the test purchases while it runs.
live-check act <cancel|revoke|defer|refund|refund-and-revoke>
    Changes one purchase and checks what became of it: the purchase whose
    fingerprint GPB_ACT_PURCHASE gives. If the run does not come across that
    purchase, it changes nothing.

Every answer is fetched twice, as Google sends it and through the crate. A
member or a constant that the API revision of the crate does not have, a
member the crate does not keep and a call that fails are findings, and a
run with findings exits with status 1.

The output is meant to be readable by anyone. It names a member only if the
API revision documents it, and a constant only if the revision lists it.
What the revision does not have is counted and placed, not named, and
nothing a purchase says is printed: no purchase token, order ID, product ID
or account. A purchase is named by a fingerprint: the SHA-256 of its
purchase token, in hex.

Settings, as environment variables:
  GPB_PACKAGE_NAME          package name of the app
  GPB_SERVICE_ACCOUNT_KEY   JSON text of a service account key, which needs
                            access to the app in the Play Console and, for
                            the notifications, the rights to pull from the
                            Pub/Sub subscription and to see its settings
  GPB_PUBSUB_SUBSCRIPTION   projects/<project>/subscriptions/<name>: a pull
                            subscription of the checker's own to the topic
                            of the app's real-time developer notifications,
                            without a dead-letter policy. The checker leases
                            the messages while a run lasts and acknowledges
                            none, so that every run reads them all again.
  GPB_SUBSCRIPTION_TOKENS   purchase tokens of subscriptions to check as well
  GPB_PRODUCT_TOKENS        purchase tokens of one-time products to check too
  GPB_ACT_PURCHASE          act: the fingerprint of the purchase to change, as
                            inspect and watch print it
  GPB_ACKNOWLEDGE           inspect and watch: `true` to acknowledge the
                            purchases that need it
  GPB_CONSUME               inspect and watch: product IDs of the one-time
                            products to consume
";

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let settings = Mode::from_args(&args).and_then(|mode| {
        Ok((
            Config::from_env(mode, |name| std::env::var(name).ok())?,
            mode,
        ))
    });
    let (config, mode) = match settings {
        Ok(settings) => settings,
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match live_check::check::run(config, mode).await {
        Ok(report) if report.findings().is_empty() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::from(1),
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}
