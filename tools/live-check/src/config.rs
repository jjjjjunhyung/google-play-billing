//! What the checker is told: the app, the credentials and what to do.

use std::time::Duration;

use crate::shape::is_member_name;

/// How the checker signs in.
#[derive(Clone)]
pub enum Credentials {
    /// The JSON text of a service account key.
    ServiceAccountKey(String),
    /// An access token that is used as it is. For runs against a mock.
    AccessToken(String),
}

/// The settings of a run. They hold the key and purchase tokens, so there is
/// no `Debug` for them.
#[derive(Clone)]
pub struct Config {
    /// Package name of the app.
    pub package_name: String,
    /// How to sign in.
    pub credentials: Credentials,
    /// Full name of the Pub/Sub pull subscription that receives the real-time
    /// developer notifications of the app.
    pub pubsub_subscription: Option<String>,
    /// Purchase tokens of subscriptions to check, besides the ones the
    /// notifications name.
    pub subscription_tokens: Vec<String>,
    /// Purchase tokens of one-time products to check as well.
    pub product_tokens: Vec<String>,
    /// The fingerprint of the purchase `act` changes.
    pub act_purchase: Option<String>,
    /// The ID of the offer `act target-offer` and `act withdraw-offer` are
    /// about.
    pub act_offer: Option<String>,
    /// Whether to acknowledge the purchases that still need it.
    pub acknowledge: bool,
    /// Product IDs of the one-time products to consume once purchased.
    pub consume: Vec<String>,
    /// Whether to answer the refund reviews with a suggestion to decline.
    pub decline_refunds: bool,
    /// Where the Google Play Developer API is.
    pub api_base_url: String,
    /// Where the Pub/Sub API is.
    pub pubsub_base_url: String,
    /// How long a call through the crate may take, with the request for an
    /// access token that the crate makes before it.
    pub call_timeout: Duration,
    /// How long one pull waits for a message.
    pub pull_wait: Duration,
    /// How many orders go into one `orders.batchGet`. Google takes 1000.
    pub batch_size: usize,
    /// On how many messages a run holds a lease at most. With more than
    /// that it could not renew the leases in time.
    pub lease_limit: usize,
    /// How often a long run renews its leases on the messages it pulled.
    pub lease_renewal: Duration,
    /// How long to wait before looking again whether a change shows.
    pub settle_wait: Duration,
    /// How often to look whether a change shows.
    pub settle_tries: u32,
}

/// What a run does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Checks once what the subscription holds and the given tokens name.
    Inspect,
    /// Keeps pulling notifications for that long and checks each purchase
    /// as its notification arrives.
    Watch(Duration),
    /// Changes the purchase the settings name, and checks what became of
    /// it.
    Act(Action),
}

/// A change `act` makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Stops the renewals of a subscription.
    Cancel,
    /// Ends a subscription, and refunds the time that was left. A prepaid plan,
    /// and a subscription that is paused, on hold or in its grace period, is
    /// refunded in full.
    Revoke,
    /// Puts the renewal of a subscription off by a day.
    Defer,
    /// Refunds the latest order of the purchase. The user keeps it.
    Refund,
    /// Refunds the latest order of the purchase and takes it back.
    RefundAndRevoke,
    /// Takes the last item of a subscription with add-ons back, with its
    /// refund.
    RevokeItem,
    /// Schedules the move of a subscription to the transition target of its
    /// plan.
    ScheduleTransition,
    /// Cancels that move.
    CancelTransition,
    /// Makes a retention offer available to the user of a subscription.
    TargetOffer,
    /// Takes that offer back.
    WithdrawOffer,
}

/// The actions, under the names the command line gives them.
const ACTIONS: [(&str, Action); 10] = [
    ("cancel", Action::Cancel),
    ("revoke", Action::Revoke),
    ("revoke-item", Action::RevokeItem),
    ("defer", Action::Defer),
    ("refund", Action::Refund),
    ("refund-and-revoke", Action::RefundAndRevoke),
    ("schedule-transition", Action::ScheduleTransition),
    ("cancel-transition", Action::CancelTransition),
    ("target-offer", Action::TargetOffer),
    ("withdraw-offer", Action::WithdrawOffer),
];

impl Action {
    /// Whether the action is about an offer, which the settings have to name.
    pub fn is_about_an_offer(self) -> bool {
        matches!(self, Self::TargetOffer | Self::WithdrawOffer)
    }
}

/// The two kinds of purchase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A subscription purchase.
    Subscription,
    /// A one-time product purchase.
    Product,
}

impl Mode {
    /// Reads the arguments of the command line.
    pub fn from_args(args: &[String]) -> Result<Self, String> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args.as_slice() {
            ["inspect"] => Ok(Self::Inspect),
            ["watch", minutes] => match minutes.parse() {
                Ok(minutes @ 1..=300_u64) => Ok(Self::Watch(Duration::from_secs(minutes * 60))),
                _ => Err("watch takes a number of minutes from 1 to 300".to_owned()),
            },
            ["act", wanted] => ACTIONS
                .iter()
                .find(|(name, _)| name == wanted)
                .map(|(_, action)| Self::Act(*action))
                .ok_or_else(|| {
                    let names = ACTIONS.map(|(name, _)| format!("`{name}`"));
                    format!("the action is one of {}", names.join(", "))
                }),
            _ => Err("expected `inspect`, `watch <minutes>` or `act <action>`".to_owned()),
        }
    }
}

/// Whether a string is written like the fingerprint of a purchase: the 64
/// hex digits of a SHA-256.
pub fn is_fingerprint(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

impl Config {
    /// The settings of a read-only run against Google, with nothing but the
    /// app and the credentials set.
    pub fn new(package_name: impl Into<String>, credentials: Credentials) -> Self {
        Self {
            package_name: package_name.into(),
            credentials,
            pubsub_subscription: None,
            subscription_tokens: Vec::new(),
            product_tokens: Vec::new(),
            act_purchase: None,
            act_offer: None,
            acknowledge: false,
            consume: Vec::new(),
            decline_refunds: false,
            api_base_url: "https://androidpublisher.googleapis.com/".to_owned(),
            pubsub_base_url: "https://pubsub.googleapis.com/".to_owned(),
            pull_wait: Duration::from_secs(20),
            batch_size: 1000,
            call_timeout: Duration::from_secs(60),
            lease_limit: 900,
            lease_renewal: Duration::from_secs(120),
            settle_wait: Duration::from_secs(5),
            settle_tries: 12,
        }
    }

    /// Reads the settings of a run in `mode` from environment variables,
    /// which `read` looks up. A setting that is for another mode is not
    /// read, and so cannot be wrong.
    ///
    /// A message about a setting names the variable and never its value.
    pub fn from_env(mode: Mode, read: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let read = |name: &str| read(name).filter(|value| !value.trim().is_empty());
        let package_name = read("GPB_PACKAGE_NAME").ok_or("GPB_PACKAGE_NAME is not set")?;
        let package_name = package_name.trim().to_owned();
        let named = package_name.split('.').all(is_member_name) && package_name.contains('.');
        if !named {
            return Err("GPB_PACKAGE_NAME is not a package name".to_owned());
        }
        let credentials = match (read("GPB_SERVICE_ACCOUNT_KEY"), read("GPB_ACCESS_TOKEN")) {
            (Some(key), None) => Credentials::ServiceAccountKey(key),
            (None, Some(token)) => Credentials::AccessToken(token.trim().to_owned()),
            (None, None) => return Err("GPB_SERVICE_ACCOUNT_KEY is not set".to_owned()),
            (Some(_), Some(_)) => {
                return Err("GPB_SERVICE_ACCOUNT_KEY and GPB_ACCESS_TOKEN are both set".to_owned());
            }
        };
        let mut config = Self::new(package_name, credentials);
        if let Some(name) = read("GPB_PUBSUB_SUBSCRIPTION") {
            let name = name.trim().to_owned();
            if !is_subscription_name(&name) {
                return Err(
                    "GPB_PUBSUB_SUBSCRIPTION is not `projects/<project>/subscriptions/<name>`"
                        .to_owned(),
                );
            }
            config.pubsub_subscription = Some(name);
        }
        let list = |name: &str| -> Vec<String> {
            read(name)
                .map(|value| {
                    value
                        .split(|c: char| c == ',' || c.is_whitespace())
                        .filter(|item| !item.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        if matches!(mode, Mode::Act(_)) {
            let purchase = read("GPB_ACT_PURCHASE")
                .ok_or("GPB_ACT_PURCHASE is not set: act changes the one purchase it names")?;
            let purchase = purchase.trim().to_owned();
            if !is_fingerprint(&purchase) {
                return Err(
                    "GPB_ACT_PURCHASE is not the fingerprint of a purchase: the 64 hex digits `inspect` and `watch` print for it"
                        .to_owned(),
                );
            }
            config.act_purchase = Some(purchase);
        }
        if matches!(mode, Mode::Act(action) if action.is_about_an_offer()) {
            config.act_offer = read("GPB_ACT_OFFER").map(|offer| offer.trim().to_owned());
        }
        config.subscription_tokens = list("GPB_SUBSCRIPTION_TOKENS");
        config.product_tokens = list("GPB_PRODUCT_TOKENS");
        config.consume = list("GPB_CONSUME");
        let switch = |name: &str| match read(name).as_deref().map(str::trim) {
            None | Some("0" | "false") => Ok(false),
            Some("1" | "true") => Ok(true),
            Some(_) => Err(format!("{name} is `true` or `false`")),
        };
        config.acknowledge = switch("GPB_ACKNOWLEDGE")?;
        config.decline_refunds = switch("GPB_DECLINE_REFUNDS")?;
        if let Some(url) = read("GPB_API_BASE_URL") {
            config.api_base_url = url.trim().to_owned();
        }
        if let Some(url) = read("GPB_PUBSUB_BASE_URL") {
            config.pubsub_base_url = url.trim().to_owned();
        }
        Ok(config)
    }
}

/// Whether a string is the full name of a Pub/Sub subscription.
fn is_subscription_name(name: &str) -> bool {
    let part = |text: &str| {
        !text.is_empty()
            && text.len() <= 255
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.~+%".contains(&byte))
    };
    match name.split('/').collect::<Vec<_>>().as_slice() {
        ["projects", project, "subscriptions", subscription] => part(project) && part(subscription),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Result<Config, String> {
        env_of(Mode::Inspect, pairs)
    }

    fn env_of(mode: Mode, pairs: &[(&str, &str)]) -> Result<Config, String> {
        let pairs: HashMap<String, String> = pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        Config::from_env(mode, |name| pairs.get(name).cloned())
    }

    fn args(args: &[&str]) -> Result<Mode, String> {
        Mode::from_args(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn reads_the_settings() {
        let config = env(&[
            ("GPB_PACKAGE_NAME", " com.example.app\n"),
            ("GPB_SERVICE_ACCOUNT_KEY", "{}"),
            (
                "GPB_PUBSUB_SUBSCRIPTION",
                "projects/my-project/subscriptions/play-rtdn",
            ),
            ("GPB_SUBSCRIPTION_TOKENS", "one, two\nthree"),
            ("GPB_CONSUME", "coins_100"),
            ("GPB_ACKNOWLEDGE", "true"),
            ("GPB_DECLINE_REFUNDS", "1"),
        ])
        .unwrap_or_else(|message| panic!("{message}"));
        assert_eq!(config.package_name, "com.example.app");
        assert!(matches!(
            config.credentials,
            Credentials::ServiceAccountKey(_)
        ));
        assert_eq!(
            config.pubsub_subscription.as_deref(),
            Some("projects/my-project/subscriptions/play-rtdn")
        );
        assert_eq!(config.subscription_tokens, ["one", "two", "three"]);
        assert!(config.product_tokens.is_empty());
        assert_eq!(config.consume, ["coins_100"]);
        assert!(config.acknowledge);
        assert!(config.decline_refunds);
        assert_eq!(
            config.api_base_url,
            "https://androidpublisher.googleapis.com/"
        );
    }

    #[test]
    fn a_message_about_a_setting_does_not_repeat_its_value() {
        let cases: [&[(&str, &str)]; 6] = [
            &[
                ("GPB_PACKAGE_NAME", "secret value"),
                ("GPB_ACCESS_TOKEN", "t"),
            ],
            &[("GPB_PACKAGE_NAME", "com.example.app")],
            &[
                ("GPB_PACKAGE_NAME", "com.example.app"),
                ("GPB_ACCESS_TOKEN", "t"),
                ("GPB_SERVICE_ACCOUNT_KEY", "secret value"),
            ],
            &[
                ("GPB_PACKAGE_NAME", "com.example.app"),
                ("GPB_ACCESS_TOKEN", "t"),
                ("GPB_PUBSUB_SUBSCRIPTION", "secret value"),
            ],
            &[
                ("GPB_PACKAGE_NAME", "com.example.app"),
                ("GPB_ACCESS_TOKEN", "t"),
                ("GPB_ACKNOWLEDGE", "secret value"),
            ],
            &[
                ("GPB_PACKAGE_NAME", "com.example.app"),
                ("GPB_ACCESS_TOKEN", "t"),
                ("GPB_DECLINE_REFUNDS", "secret value"),
            ],
        ];
        for case in cases {
            let message = env(case).err().expect("the settings are wrong");
            assert!(!message.contains("secret"), "{message}");
        }
    }

    #[test]
    fn reads_the_mode() {
        assert_eq!(args(&["inspect"]), Ok(Mode::Inspect));
        assert_eq!(
            args(&["watch", "30"]),
            Ok(Mode::Watch(Duration::from_secs(1800)))
        );
        assert_eq!(args(&["act", "cancel"]), Ok(Mode::Act(Action::Cancel)));
        assert_eq!(
            args(&["act", "refund-and-revoke"]),
            Ok(Mode::Act(Action::RefundAndRevoke))
        );
        for (name, action) in ACTIONS {
            assert_eq!(args(&["act", name]), Ok(Mode::Act(action)));
        }
        for wrong in [
            &[][..],
            &["watch"],
            &["watch", "0"],
            &["watch", "soon"],
            &["act"],
            &["act", "delete"],
            &["act", "cancel", "more"],
            &["inspect", "more"],
        ] {
            assert!(args(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_message_about_the_arguments_does_not_repeat_them() {
        for wrong in [
            &["act", "secret-action"][..],
            &["secret-mode"],
            &["watch", "secret-minutes"],
            &["act", "cancel", "secret-token"],
        ] {
            let message = args(wrong).expect_err("the arguments are wrong");
            assert!(!message.contains("secret"), "{message}");
        }
    }

    #[test]
    fn reads_the_offer_only_for_an_action_that_is_about_one() {
        let fingerprint = "0123456789abcdef".repeat(4);
        for (_, action) in ACTIONS {
            let config = env_of(
                Mode::Act(action),
                &[
                    ("GPB_PACKAGE_NAME", "com.example.app"),
                    ("GPB_ACCESS_TOKEN", "t"),
                    ("GPB_ACT_PURCHASE", &fingerprint),
                    ("GPB_ACT_OFFER", " stay-for-less\n"),
                ],
            )
            .unwrap_or_else(|message| panic!("{message}"));
            let expected = action.is_about_an_offer().then_some("stay-for-less");
            assert_eq!(config.act_offer.as_deref(), expected, "{action:?}");
        }
    }

    #[test]
    fn reads_the_purchase_to_change_only_as_a_fingerprint() {
        let fingerprint = "0123456789abcdef".repeat(4);
        let with = |mode: Mode, purchase: &str| {
            env_of(
                mode,
                &[
                    ("GPB_PACKAGE_NAME", "com.example.app"),
                    ("GPB_ACCESS_TOKEN", "t"),
                    ("GPB_ACT_PURCHASE", purchase),
                ],
            )
        };
        let act = Mode::Act(Action::Cancel);
        let config =
            with(act, &format!(" {fingerprint}\n")).unwrap_or_else(|message| panic!("{message}"));
        assert_eq!(config.act_purchase, Some(fingerprint.clone()));
        for wrong in [
            "secret-purchase-token",
            &fingerprint[1..],
            &fingerprint.to_uppercase(),
            &format!("{fingerprint}0"),
        ] {
            let message = with(act, wrong).err().expect("it is no fingerprint");
            assert!(
                !message.contains(wrong) && !message.contains("secret"),
                "{message}"
            );
            // The other modes do not read it, so it cannot keep them from
            // running: they are what prints the fingerprint to set.
            for mode in [Mode::Inspect, Mode::Watch(Duration::from_secs(60))] {
                let config = with(mode, wrong).unwrap_or_else(|message| panic!("{message}"));
                assert_eq!(config.act_purchase, None);
            }
        }
        let message = env_of(
            act,
            &[
                ("GPB_PACKAGE_NAME", "com.example.app"),
                ("GPB_ACCESS_TOKEN", "t"),
            ],
        )
        .err()
        .expect("no purchase is named");
        assert_eq!(
            message,
            "GPB_ACT_PURCHASE is not set: act changes the one purchase it names"
        );
    }
}
