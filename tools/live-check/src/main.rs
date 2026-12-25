//! Checks the `google-play-billing` crate against the real Google Play
//! Developer API, with the purchases of a test app.

use std::process::ExitCode;

use google_play_billing::rtdn::PushVerifier;
use live_check::config::{Config, Mode};
use live_check::push::PushSettings;

const USAGE: &str = "\
live-check inspect
    Checks once what the Pub/Sub subscription holds and the given purchase
    tokens name: the notifications, the purchases, their orders and the
    voided purchases.
live-check watch <minutes>
    Keeps pulling notifications for that long, and checks each purchase as
    its notification arrives. Make the test purchases while it runs. Ctrl-C
    ends it before that: the messages go back to the subscription, and the
    run sums up what it found.
live-check act <action>
    Changes one purchase and checks what became of it: the purchase whose
    fingerprint GPB_ACT_PURCHASE gives. If the run does not come across that
    purchase, it changes nothing. The actions:
      cancel, revoke, defer   for a subscription
      revoke-item             for the last item of a subscription with add-ons
      schedule-transition,    for a subscription on a plan with a transition
      cancel-transition       target
      target-offer,           for a subscription and the retention offer that
      withdraw-offer          GPB_ACT_OFFER names
      refund,                 for either kind of purchase
      refund-and-revoke
    revoke refunds the time that was left. Google Play refuses that, and the
    action fails, once the latest order was refunded in full or only the time
    that defer added is left. A prepaid plan, and a subscription that is
    paused, on hold or in its grace period, it refunds in full.
live-check push-token
    Checks a token Google signed for a service account, as Pub/Sub sends
    with each push of an authenticated push subscription, with the push
    verifier of the crate and Google's public keys. The token has to pass
    for the audience and the service account given, also with another
    audience beside it, and be turned away for another audience alone, for
    another service account and with a changed signature. Make one, valid for
    an hour, with
      gcloud auth print-identity-token --include-email \
        --impersonate-service-account=<email> --audiences=<audience>
    This mode needs only the GPB_PUSH_ settings. It prints neither the
    token nor the email of the service account.

Every answer is fetched twice, as Google sends it and through the crate. A
member or a constant that the API revision of the crate does not have, a
member the crate does not keep and a call that fails are findings, and a
run with findings exits with status 1. `latestOrderId` of a subscription,
which Google still sends and no longer documents, is noted and is none.

The output is meant to be readable by anyone. It names a member only if the
API revision documents it or if it is `latestOrderId`, and a constant only if
the revision lists it. What the revision does not have is counted and placed,
not named, and nothing a purchase says is printed: no purchase token, order
ID, product ID or account. A purchase is named by a fingerprint: the SHA-256
of its purchase token, in hex.

Settings, as environment variables:
  GPB_PACKAGE_NAME          package name of the app
  GPB_SERVICE_ACCOUNT_KEY   JSON text of a service account key, which needs
                            access to the app in the Play Console and, for
                            the notifications, the rights to pull from the
                            Pub/Sub subscription and to see its settings
  GPB_ACCESS_TOKEN          in place of GPB_SERVICE_ACCOUNT_KEY: an OAuth 2.0
                            access token of such a service account, with the
                            scope androidpublisher and, for the
                            notifications, pubsub. It is used as it is for
                            the whole run, so a run must end before the
                            token expires. tools/live-check/README.md shows
                            how to make one without a key
  GPB_PUBSUB_SUBSCRIPTION   projects/<project>/subscriptions/<name>: a pull
                            subscription of the checker's own to the topic
                            of the app's real-time developer notifications,
                            without a dead-letter policy. The checker leases
                            the messages while a run lasts and acknowledges
                            none, so that a later run can read them again.
                            To be sure a run comes across a purchase, name
                            its token in GPB_SUBSCRIPTION_TOKENS or
                            GPB_PRODUCT_TOKENS as well
  GPB_SUBSCRIPTION_TOKENS   purchase tokens of subscriptions to check as well
  GPB_PRODUCT_TOKENS        purchase tokens of one-time products to check too
  GPB_ACT_PURCHASE          act: the fingerprint of the purchase to change, as
                            inspect and watch print it
  GPB_ACT_OFFER             act target-offer and act withdraw-offer: the ID of
                            the offer
  GPB_ACKNOWLEDGE           inspect and watch: `true` to acknowledge the
                            purchases that need it
  GPB_CONSUME               inspect and watch: product IDs of the one-time
                            products to consume. A purchase of several is
                            consumed if all of its products are named
  GPB_DECLINE_REFUNDS       watch: `true` to answer each refund review with
                            the suggestion to decline the refund, also that
                            of a purchase that is not a test purchase
  GPB_PUSH_TOKEN_FILE       push-token: a file that holds the token
  GPB_PUSH_AUDIENCE         push-token: the audience the token was made for
  GPB_PUSH_SERVICE_ACCOUNT  push-token: the email of the service account the
                            token was made for
  GPB_API_BASE_URL          for tests: another server to send the requests of
  GPB_PUBSUB_BASE_URL       the Play Developer API or of Pub/Sub to, with the
                            credentials. Leave both unset for a real run
";

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if args == ["push-token"] {
        return push_token().await;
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
    let stop = async {
        let watches = matches!(mode, Mode::Watch(_));
        if !watches || tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    match live_check::check::run_until(config, mode, stop).await {
        Ok(report) if report.findings().is_empty() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::from(1),
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}

/// Runs `push-token`, which needs none of the settings of the other modes.
async fn push_token() -> ExitCode {
    let settings = match PushSettings::from_env(
        |name| std::env::var(name).ok(),
        |path: &str| std::fs::read_to_string(path),
    ) {
        Ok(settings) => settings,
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let checked = live_check::push::run(&settings, |audiences: &[&str], account: &str| {
        PushVerifier::builder()
            .audiences(audiences.iter().copied())
            .service_account(account)
            .build()
    })
    .await;
    match checked {
        Ok(report) if report.findings().is_empty() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::from(1),
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}
