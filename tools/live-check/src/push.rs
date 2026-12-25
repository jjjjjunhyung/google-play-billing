//! Checks a token Google signed for a service account, as Pub/Sub sends with
//! each push of an authenticated push subscription, with the push verifier
//! of the crate: `live-check push-token`. `main.rs` says how it is run.
//!
//! The token is never printed, nor the service account: its email names the
//! project.

use std::io;

use google_play_billing::client::Error;
use google_play_billing::rtdn::{PushAuthError, PushVerifier};

use crate::report::Report;

/// What `push-token` is told. It holds a token, so there is no `Debug`.
pub struct PushSettings {
    /// The token, as `gcloud auth print-identity-token` prints it.
    pub token: String,
    /// The audience the token was made for.
    pub audience: String,
    /// The email of the service account the token was made for.
    pub service_account: String,
}

impl PushSettings {
    /// Reads the settings from `var`, and the token from the file
    /// `GPB_PUSH_TOKEN_FILE` names, through `read`.
    pub fn from_env(
        var: impl Fn(&str) -> Option<String>,
        read: impl Fn(&str) -> io::Result<String>,
    ) -> Result<Self, String> {
        let required = |name: &str| {
            var(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
                .ok_or_else(|| format!("{name} is not set"))
        };
        let file = required("GPB_PUSH_TOKEN_FILE")?;
        let token = read(&file)
            .map_err(|error| {
                format!(
                    "the file GPB_PUSH_TOKEN_FILE names cannot be read: {}",
                    error.kind()
                )
            })?
            .trim()
            .to_owned();
        if token.is_empty() {
            return Err("the file GPB_PUSH_TOKEN_FILE names is empty".to_owned());
        }
        Ok(Self {
            token,
            audience: required("GPB_PUSH_AUDIENCE")?,
            service_account: required("GPB_PUSH_SERVICE_ACCOUNT")?,
        })
    }
}

/// Checks the token with verifiers `verifier` builds for some audiences and a
/// service account. The token has to pass for those it was made for, also with
/// another audience beside them, and be turned away for another audience alone,
/// for another service account and with a signature that was changed. If a
/// verifier cannot be built, nothing is checked and the run fails.
pub async fn run(
    settings: &PushSettings,
    verifier: impl Fn(&[&str], &str) -> Result<PushVerifier, Error>,
) -> Result<Report, String> {
    let built = |audiences: &[&str], account: &str| {
        verifier(audiences, account).map_err(|error| format!("no push verifier: {error}"))
    };
    let (audience, account) = (
        settings.audience.as_str(),
        settings.service_account.as_str(),
    );
    let push = format!("Bearer {}", settings.token);
    // The other audience and service account are made from the given ones,
    // so that they differ from them whatever they are.
    let another_audience = format!("{audience}/not-this-one");
    let given = built(&[&another_audience, audience], account)?;
    let cases = [
        Case {
            what: "another audience",
            verifier: built(&[&another_audience], account)?,
            push: push.clone(),
            expected: |error| matches!(error, PushAuthError::WrongAudience),
        },
        Case {
            what: "another service account",
            verifier: built(&[audience], &format!("not-{account}"))?,
            push: push.clone(),
            expected: |error| matches!(error, PushAuthError::WrongServiceAccount),
        },
        Case {
            what: "a changed signature",
            verifier: given.clone(),
            push: format!("Bearer {}", changed_signature(&settings.token)),
            expected: |error| matches!(error, PushAuthError::InvalidSignature),
        },
    ];

    let mut report = Report::start();
    report.say("== push token");
    match given.verify(&push).await {
        Ok(token) => report.say(format!(
            "  passes  for the audience and the service account given: issued at {}, expires at {}",
            token.issued_at, token.expires_at
        )),
        Err(error) => report.finding(format!(
            "push token: turned away for the audience and the service account given: {error}"
        )),
    }
    for case in cases {
        let what = case.what;
        match case.verifier.verify(&case.push).await {
            Err(error) if (case.expected)(&error) => {
                report.say(format!("  turned away  for {what}: {error}"));
            }
            Err(error) => report.finding(format!(
                "push token: for {what}, turned away for the wrong reason: {error}"
            )),
            Ok(_) => report.finding(format!("push token: passes for {what}")),
        }
    }
    report.say(format!("findings: {}", report.findings().len()));
    Ok(report)
}

/// A check the token has to fail.
struct Case {
    what: &'static str,
    verifier: PushVerifier,
    push: String,
    expected: fn(&PushAuthError) -> bool,
}

/// The token with the first character of its signature changed to another
/// base64url character. The last character is left alone: its low bits are
/// padding, and a change there could make the signature unreadable instead
/// of wrong.
pub fn changed_signature(token: &str) -> String {
    let Some((signed, signature)) = token.rsplit_once('.') else {
        return format!("{token}A");
    };
    let mut characters = signature.chars();
    let changed = match characters.next() {
        Some('A') => 'B',
        Some(_) => 'A',
        None => return format!("{signed}.A"),
    };
    format!("{signed}.{changed}{}", characters.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(var: &[(&str, &str)], file: io::Result<String>) -> Result<PushSettings, String> {
        let file = std::sync::Mutex::new(Some(file));
        PushSettings::from_env(
            |name| {
                var.iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            },
            |_| file.lock().unwrap().take().unwrap(),
        )
    }

    const ALL: [(&str, &str); 3] = [
        ("GPB_PUSH_TOKEN_FILE", "/tmp/push-token.txt"),
        ("GPB_PUSH_AUDIENCE", "https://example.com/rtdn"),
        (
            "GPB_PUSH_SERVICE_ACCOUNT",
            "rtdn-push@my-project.iam.gserviceaccount.com",
        ),
    ];

    /// An RS256 token that names no key: it is turned away before any key
    /// is fetched.
    const NO_KEY: &str = "eyJhbGciOiJSUzI1NiJ9.e30.ZZsecretZZ";

    fn fake() -> PushSettings {
        PushSettings {
            token: NO_KEY.to_owned(),
            audience: "https://example.com/rtdn".to_owned(),
            service_account: "rtdn-push@my-project.iam.gserviceaccount.com".to_owned(),
        }
    }

    fn verifier(audiences: &[&str], account: &str) -> Result<PushVerifier, Error> {
        PushVerifier::builder()
            .audiences(audiences.iter().copied())
            .service_account(account)
            .build()
    }

    #[test]
    fn reads_the_token_from_the_file_and_trims_it() {
        let read = settings(&ALL, Ok("  eyJ.a.b\n".to_owned())).unwrap();
        assert_eq!(read.token, "eyJ.a.b");
        assert_eq!(read.audience, "https://example.com/rtdn");
    }

    #[test]
    fn needs_every_setting_and_a_token() {
        for missing in [
            "GPB_PUSH_TOKEN_FILE",
            "GPB_PUSH_AUDIENCE",
            "GPB_PUSH_SERVICE_ACCOUNT",
        ] {
            let var: Vec<(&str, &str)> = ALL
                .into_iter()
                .filter(|(name, _)| *name != missing)
                .collect();
            let error = settings(&var, Ok("eyJ.a.b".to_owned())).err().unwrap();
            assert!(error.contains(missing), "{error}");
        }
        let error = settings(&ALL, Ok(" \n".to_owned())).err().unwrap();
        assert!(error.contains("empty"), "{error}");
        let error = settings(&ALL, Err(io::ErrorKind::NotFound.into()))
            .err()
            .unwrap();
        assert!(error.contains("cannot be read"), "{error}");
    }

    #[test]
    fn changes_the_first_character_of_the_signature_only() {
        assert_eq!(changed_signature("h.p.Xsig"), "h.p.Asig");
        assert_eq!(changed_signature("h.p.Asig"), "h.p.Bsig");
    }

    #[tokio::test]
    async fn finds_a_bad_token_without_printing_it() {
        let report = run(&fake(), verifier).await.unwrap();
        assert_eq!(report.findings().len(), 4, "{:?}", report.lines());
        for line in report.lines() {
            for secret in ["eyJ", "secret", "my-project"] {
                assert!(!line.contains(secret), "{line}");
            }
        }
    }

    #[tokio::test]
    async fn checks_nothing_without_a_verifier() {
        let error = run(&fake(), |_, _| PushVerifier::builder().build())
            .await
            .err()
            .unwrap();
        assert!(error.starts_with("no push verifier: "), "{error}");
    }
}
