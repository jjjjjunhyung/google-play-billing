# live-check

`live-check` runs the crate against the real Google Play Developer API and the
real-time developer notifications of a test app. It fetches each answer twice,
as Google sends it and through the crate, and reports as a finding a member or
a constant that the API revision of the crate does not have, a member the
crate does not keep, and a call that fails. A run with findings exits with
status 1. One member is noted and is no finding: `latestOrderId` of a
subscription, which Google still sends and no longer documents. The output
names no purchase token, order ID, product ID or account, so it can be shared
as it is.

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
   that need it, and `GPB_CONSUME` names the one-time products to consume.
   `GPB_DECLINE_REFUNDS=true` answers refund reviews. Ctrl-C ends the run
   early, with its summary:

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

### What to try

License testers get test cards that behave in a certain way
([one-time products][test-one-time], [subscriptions][test-subscriptions]).
Look at the payment method before each purchase: an account that is not among
the license testers pays for real. A monthly test subscription renews every
five minutes, up to six times, and a test purchase nobody acknowledges is
refunded after five minutes.

The device is needed to buy a one-time product, and a subscription the first
time. The subscriptions page of the Play Store on the web changes the card of
a test subscription, pauses it, cancels it and restores it. For one that has
expired, open the page with `?sku=PRODUCT_ID&package=APPLICATION_ID` to
subscribe again.

What each case gave, and the version of the crate it was last tried with. A run
prints that version first, and the API revision the crate mirrors:

| Case | How to make it | What has to come out | What came | Last tried |
| --- | --- | --- | --- | --- |
| Product bought | Test card that always approves | `ONE_TIME_PRODUCT_PURCHASED`, purchased; consumed after `GPB_CONSUME` | As expected | 0.3.1, 2026-12-23 |
| Several bought at once | Let users buy more than one in Play Console, and buy three with the test card that always approves | Purchased, with a quantity of 3 and as many left | As expected. After `refund_and_revoke` none was left, and the entry on the list of voided purchases had no quantity | 0.3.2, 2026-12-25 |
| Part of the price refunded | A third of the price of those three, in Play Console | The refund on the order | As expected. Still purchased, with all three left, and neither a notification nor a voided purchase. Play Console takes a product back only with a refund of all that is left | 0.3.2, 2026-12-25 |
| Slow payment, approved | Slow test card that approves | Pending without access, then purchased | As expected. No notification while it is pending | 0.2.12, 2026-12-22 |
| Slow payment, declined | Slow test card that declines | `ONE_TIME_PRODUCT_CANCELED` | As expected. Not on the list of voided purchases | 0.2.12, 2026-12-22 |
| Not acknowledged | Leave a purchase alone | Voided after five minutes | As expected, with Google as the source | 0.2.12, 2026-12-22 |
| Chargeback | Test card that approves, then charges back, with `GPB_DECLINE_REFUNDS=true` | A refund review with its token, and an answer Google Play accepts | As expected. The review came two minutes after the purchase, and the refund five minutes after the review, whatever the answer said | 0.2.12, 2026-12-22 |
| Product from a promo code | Redeem a code for it in the Play Store on the web | `ONE_TIME_PRODUCT_PURCHASED`, purchased, without an order ID | As expected, and acknowledged already. It is not marked as a test purchase. A second request to consume it was refused with a `400` | 0.3.2, 2026-12-25 |
| Subscription bought | `watch` with `GPB_ACKNOWLEDGE=true` | `SUBSCRIPTION_PURCHASED`, active, acknowledged | As expected | 0.3.1, 2026-12-23 |
| Subscription with a promo code | Redeem a code for it there, then subscribe in the app with a test card | `SUBSCRIPTION_PURCHASED`, active, in a free trial | As expected, with an order. The trial was as long as the code says, and not cut to minutes. Google Play revoked it when nobody had acknowledged it for five minutes | 0.3.2, 2026-12-25 |
| Renewed | Wait five minutes | `SUBSCRIPTION_RENEWED`, a later expiry, a new order | As expected | 0.2.12, 2026-12-22 |
| Payment problem | Change the card to the one that always declines, and back | Grace period with access, hold without, then recovered | As expected. After its sixth renewal a subscription just expires | 0.3.1, 2026-12-23 |
| Cancelled and restored | In the Play Store | `SUBSCRIPTION_CANCELED` with access, `SUBSCRIPTION_RESTARTED` | As expected | 0.2.12, 2026-12-22 |
| Cancelled by the backend | `act cancel` | Cancelled, with access until it expires | As expected. The user can restore it | 0.3.2, 2026-12-25 |
| Resubscribed | After it expired, in the Play Store | `outOfAppPurchaseContext` until acknowledged, and then the account IDs | As expected, under a new token without a linked one | 0.2.12, 2026-12-22 |
| Paused | In the Play Store | `SUBSCRIPTION_PAUSED` without access | As expected. `pausedStateContext` is there from the moment the pause is asked for, and `SUBSCRIPTION_RECOVERED` comes when it ends by itself | 0.3.1, 2026-12-23 |
| Deferred | `act defer` | A later expiry | As expected | 0.3.1, 2026-12-23 |
| Revoked | `act revoke` | `SUBSCRIPTION_REVOKED`, expired, the refund on the order | As expected. No voided purchase | 0.3.1, 2026-12-23 |
| Refunded | `act refund` | The refund on the order | As expected. No notification and no voided purchase | 0.2.12, 2026-12-22 |
| Refunded and revoked | `act refund-and-revoke` | A voided purchase, the refund on the order | As expected | 0.3.1, 2026-12-23 |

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

[test-one-time]: https://developer.android.com/google/play/billing/test/one-time
[test-subscriptions]: https://developer.android.com/google/play/billing/test/subscriptions
[getting-ready]: https://developer.android.com/google/play/billing/getting-ready
[license-testing]: https://support.google.com/googleplay/android-developer/answer/6062777
[test-setup]: https://developer.android.com/google/play/billing/test/setup
[getting-started]: https://developers.google.com/android-publisher/getting_started
[generate-access-token]: https://cloud.google.com/iam/docs/reference/credentials/rest/v1/projects.serviceAccounts/generateAccessToken
