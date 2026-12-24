//! The tokens of pushes, signed with a key that a test made.

use std::fmt;
use std::sync::Arc;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http::{Request, Response};
use serde_json::json;

use crate::client::{ResponseBody, Transport, TransportFuture};
use crate::clock;

/// The ID of the key, in the tokens and in what the verifier fetches.
const KEY_ID: &str = "test";

/// How long a token is valid, in seconds. Google's are valid for an hour.
const VALID_FOR: i64 = 3600;

/// Signs pushes as Google does for Pub/Sub, with a key of its own.
///
/// It is also a transport, which gives a
/// [`PushVerifier`](crate::rtdn::PushVerifier) the public half of that key in
/// place of Google's. That verifier accepts what this signer has signed, and
/// turns away anything else, a push that Google signed included:
///
/// ```
/// use google_play_billing::rtdn::PushVerifier;
/// use google_play_billing::test_util::PushSigner;
///
/// const AUDIENCE: &str = "https://example.com/rtdn";
/// const SERVICE_ACCOUNT: &str = "rtdn-push@my-project.iam.gserviceaccount.com";
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() {
/// let signer = PushSigner::new();
/// // The verifier your endpoint is given in the test.
/// let verifier = PushVerifier::with_transport(signer.clone())
///     .audience(AUDIENCE)
///     .service_account(SERVICE_ACCOUNT)
///     .build()
///     .unwrap();
///
/// // The `Authorization` header to send with the body of `push_body`.
/// let authorization = signer.authorization(AUDIENCE, SERVICE_ACCOUNT);
/// assert!(verifier.verify(&authorization).await.is_ok());
///
/// // One that your endpoint is to turn away.
/// let authorization = signer.authorization("https://example.com/other", SERVICE_ACCOUNT);
/// let error = verifier.verify(&authorization).await.unwrap_err();
/// assert!(error.is_rejection());
/// # }
/// ```
///
/// For a push that cannot be checked, as Google's keys cannot be fetched, give
/// the verifier a [`FakeGooglePlay`](super::FakeGooglePlay) that answers with an
/// error.
///
/// Making the key takes a moment. A clone has the same key.
#[derive(Clone)]
pub struct PushSigner {
    key: Arc<KeyPair>,
}

impl PushSigner {
    /// A signer with a new key.
    ///
    /// # Panics
    ///
    /// If the key cannot be made.
    pub fn new() -> Self {
        let key = KeyPair::generate(KeySize::Rsa2048).expect("a key can be made");
        Self { key: Arc::new(key) }
    }

    /// The value of the `Authorization` header of a push that is sent now, for
    /// a push subscription with this audience and this service account.
    ///
    /// # Panics
    ///
    /// If the token cannot be signed.
    pub fn authorization(&self, audience: &str, service_account: &str) -> String {
        let now = clock::now().as_second();
        let header = json!({ "alg": "RS256", "kid": KEY_ID, "typ": "JWT" });
        let claims = json!({
            "iss": "https://accounts.google.com",
            "aud": audience,
            "email": service_account,
            "email_verified": true,
            "iat": now,
            "exp": now + VALID_FOR,
        });
        let signed = format!(
            "{}.{}",
            base64url(header.to_string()),
            base64url(claims.to_string()),
        );
        let mut signature = vec![0; self.key.public_modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                signed.as_bytes(),
                &mut signature,
            )
            .expect("the key signs");
        format!("Bearer {signed}.{}", base64url(signature))
    }

    /// The modulus of the key and its exponent, 65537, big-endian.
    fn public_key(&self) -> (&[u8], [u8; 3]) {
        // The public key is a DER sequence of the two integers. With 2048 bits,
        // the modulus comes after four bytes for the sequence, four for the
        // integer, and a zero that keeps it positive.
        let der = self.key.public_key().as_ref();
        (&der[9..9 + self.key.public_modulus_len()], [1, 0, 1])
    }
}

/// The same as [`new`](PushSigner::new).
impl Default for PushSigner {
    fn default() -> Self {
        Self::new()
    }
}

/// Answers each request with the public key.
impl Transport for PushSigner {
    fn send(&self, _: Request<Vec<u8>>) -> TransportFuture<'_> {
        let (modulus, exponent) = self.public_key();
        let keys = json!({
            "keys": [{
                "kty": "RSA",
                "alg": "RS256",
                "use": "sig",
                "kid": KEY_ID,
                "n": base64url(modulus),
                "e": base64url(exponent),
            }],
        });
        let answer = Response::new(ResponseBody::from(keys.to_string().into_bytes()));
        Box::pin(std::future::ready(Ok(answer)))
    }
}

/// Leaves out the key.
impl fmt::Debug for PushSigner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("PushSigner").finish_non_exhaustive()
    }
}

fn base64url(bytes: impl AsRef<[u8]>) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}
