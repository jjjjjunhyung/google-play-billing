# live-check

`live-check` runs the crate against the real Google Play Developer API and the
real-time developer notifications of a test app. It fetches each answer twice,
as Google sends it and through the crate, and reports as a finding a member or
a constant that the API revision of the crate does not have, a member the
crate does not keep, and a call that fails. A run with findings exits with
status 1. The output names no purchase token, order ID, product ID or account,
so it can be shared as it is.

Run it from this directory. `--help` prints the modes and the settings:

```sh
cargo run --locked -- --help
```

## What a run needs

1. **A test app.** `tools/test-app` is an app that does nothing but buy.
   Build it with an application ID of your own, and publish it to a testing
   track such as internal testing: Google Play turns on billing for an app
   once a version with the Google Play Billing Library is published to any
   track ([Getting ready][getting-ready]). From this directory:

   ```sh
   gradle -p ../test-app assembleDebug -PapplicationId=com.yourname.billingtest
   ```

   `bundleRelease` makes the bundle for Google Play, signed with the key that
   the properties `keystoreFile`, `keystorePassword`, `keyAlias` and
   `keyPassword` name. Gradle also reads each property from a variable named
   `ORG_GRADLE_PROJECT_` and the name of the property, which keeps the
   passwords off the command line. `.github/workflows/test-app.yml` builds the
   bundle and an APK for a device (below).

2. **Products.** A subscription and a one-time product, published: products
   can be tested only once they are published
   ([License testing][license-testing]).

3. **License testers.** The Google account of the device among the license
   testers of the developer account ([License testing][license-testing]).
   License testers buy with test payment methods, which charge them nothing
   ([Set up for testing][test-setup]).

4. **Real-time developer notifications.** A Cloud Pub/Sub topic on which
   `google-play-developer-notifications@system.gserviceaccount.com` has the
   role Pub/Sub Publisher, entered in the **Default topic name** field under
   **Monetize with Play > Monetization setup** ([Getting ready][getting-ready]).
   If the app sends the notifications of license test purchases to a test
   topic of its own, the test purchases are announced there.

5. **A pull subscription** of the checker's own to the topic the test
   purchases are announced on, without a dead-letter policy
   (`GPB_PUBSUB_SUBSCRIPTION`). The checker leases the messages while a run
   lasts and acknowledges none, so a later run can read them again. To be
   sure a run comes across a purchase, name its token in
   `GPB_SUBSCRIPTION_TOKENS` or `GPB_PRODUCT_TOKENS` as well.

6. **A service account**, invited on the **Users and permissions** page of the
   Play Console with the permissions *View financial data, orders, and
   cancellation survey responses* and *Manage orders and subscriptions*
   ([Getting started][getting-started]), and allowed to pull from the
   subscription and to see its settings.

## Credentials

The checker signs in as the service account in one of two ways:

- `GPB_SERVICE_ACCOUNT_KEY`: the JSON text of a key of the service account.
- `GPB_ACCESS_TOKEN`: an access token of the service account, which needs no
  key. The IAM Service Account Credentials API makes one for an account that
  may act as the service account, that is, one with the permission
  `iam.serviceAccounts.getAccessToken` on it, which the role Service Account
  Token Creator has ([generateAccessToken][generate-access-token]). Your own
  token goes to curl on its standard input, so that it does not show among
  the arguments of a process:

  ```sh
  export GPB_ACCESS_TOKEN="$(
    gcloud auth print-access-token |
      sed 's/^/Authorization: Bearer /' |
      curl -sS --fail -X POST -H @- \
        -H "Content-Type: application/json" \
        -d '{"scope": ["https://www.googleapis.com/auth/androidpublisher", "https://www.googleapis.com/auth/pubsub"]}' \
        "https://iamcredentials.googleapis.com/v1/projects/-/serviceAccounts/SERVICE_ACCOUNT_EMAIL:generateAccessToken" |
      jq -r .accessToken
  )"
  ```

  The token lasts an hour, and the checker uses it for the whole run: make a
  new one for each run, and keep a `watch` shorter than what is left of it.

`GPB_API_BASE_URL` and `GPB_PUBSUB_BASE_URL` send the requests, credentials
included, to other servers, for tests. Leave them unset for a real run.

## A run

With `GPB_PACKAGE_NAME`, the credentials and `GPB_PUBSUB_SUBSCRIPTION` set:

1. Start `watch`, and make the test purchases on the device while it runs: a
   subscription and a one-time product. Each purchase is checked as its
   notification arrives. `GPB_ACKNOWLEDGE=true` acknowledges the purchases
   that need it, and `GPB_CONSUME` names the one-time products to consume:

   ```sh
   GPB_ACKNOWLEDGE=true cargo run --locked -- watch 30
   ```

2. `inspect` checks again what the subscription holds, and the purchases that
   `GPB_SUBSCRIPTION_TOKENS` and `GPB_PRODUCT_TOKENS` name.

3. `act` changes the purchase whose fingerprint `GPB_ACT_PURCHASE` gives, as
   `watch` and `inspect` print it, and checks what became of it: `cancel`,
   `revoke`, `defer`, `refund` or `refund-and-revoke`. It takes neither
   `GPB_ACKNOWLEDGE` nor `GPB_CONSUME`, so give those to `watch` and
   `inspect` alone, as above:

   ```sh
   GPB_ACT_PURCHASE=FINGERPRINT cargo run --locked -- act cancel
   ```

`push-token` needs none of this: it checks a token Google signed for a service
account, as Pub/Sub sends with each push of an authenticated push
subscription.

## On GitHub Actions

`.github/workflows/live-check.yml` runs `inspect`, `watch` or `act` when
started by hand, and `.github/workflows/test-app.yml` builds a signed bundle
for Google Play and an APK for a device. Both read from the environment
`live-check`:

- the checker: the secrets `GPB_PACKAGE_NAME`, `GPB_SERVICE_ACCOUNT_KEY`,
  `GPB_PUBSUB_SUBSCRIPTION` and `GPB_ACT_PURCHASE`, and the variable
  `GPB_CONSUME`, the one-time products that `inspect` and `watch` consume
  whatever their input `acknowledge` says;
- the app: the secrets `TEST_APP_KEYSTORE` (the upload keystore in base64),
  `TEST_APP_KEYSTORE_PASSWORD`, `TEST_APP_KEY_ALIAS` and
  `TEST_APP_KEY_PASSWORD`, and the variable `TEST_APP_ID`, the application ID.

[getting-ready]: https://developer.android.com/google/play/billing/getting-ready
[license-testing]: https://support.google.com/googleplay/android-developer/answer/6062777
[test-setup]: https://developer.android.com/google/play/billing/test/setup
[getting-started]: https://developers.google.com/android-publisher/getting_started
[generate-access-token]: https://cloud.google.com/iam/docs/reference/credentials/rest/v1/projects.serviceAccounts/generateAccessToken
