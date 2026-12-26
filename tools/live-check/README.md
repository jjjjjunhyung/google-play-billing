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
   that need it, and `GPB_CONSUME` names the one-time products to consume. A
   purchase of several is consumed if all of its products are named.
   `GPB_DECLINE_REFUNDS=true` answers refund reviews. Ctrl-C ends the run
   early, with its summary:

   ```sh
   GPB_ACKNOWLEDGE=true cargo run --locked -- watch 30
   ```

2. `inspect` checks again what the subscription holds, and the purchases that
   `GPB_SUBSCRIPTION_TOKENS` and `GPB_PRODUCT_TOKENS` name.

3. `act` changes the purchase whose fingerprint `GPB_ACT_PURCHASE` gives, as
   `watch` and `inspect` print it, and checks what became of it. `--help` lists
   the changes it makes. `target-offer` and `withdraw-offer` want the ID of the
   offer in `GPB_ACT_OFFER`. `act` takes neither `GPB_ACKNOWLEDGE` nor
   `GPB_CONSUME`, so give those to `watch` and `inspect` alone, as above:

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

What each case gave, and the release it was last tried for. The cases marked
1.0.0 were tried while that release was being made, before `ReqwestTransport`
got its builder. Once it had it, test purchases were acknowledged, consumed,
deferred, cancelled, revoked and refunded again, and nothing failed. A run
prints the version of the crate first, and the API revision the crate mirrors.

| Case | How to make it | What has to come out | What came | Last tried |
| --- | --- | --- | --- | --- |
| Product bought | Test card that always approves | `ONE_TIME_PRODUCT_PURCHASED`, purchased; consumed after `GPB_CONSUME` | As expected | 1.0.0, 2026-12-25 |
| Rented, or with a discount | Another purchase option of the product, and an offer | The ID of the purchase option and of the offer | As expected. `rentOfferDetails` is there and says nothing, so how long the rental lasts is yours to know | 1.0.0, 2026-12-25 |
| Several bought at once | Let users buy more than one in Play Console, and buy three with the test card that always approves | Purchased, with a quantity of 3 and as many left | As expected. After `refund_and_revoke` none was left, and the entry on the list of voided purchases had no quantity | 1.0.0, 2026-12-25 |
| Several products in one purchase | Collect them in the test app, and buy them together | Purchased, with a line item for each | As expected. The notification names no product. One request, with the ID of either, acknowledges or consumes the whole purchase | 1.0.0, 2026-12-25 |
| Product that Google Play recommends | Start a purchase in the app, leave it, and buy what Google Play shows then | `ONE_TIME_PRODUCT_PURCHASED`, purchased | As expected, acknowledged already, and without the account and profile IDs that the app sets | 1.0.0, 2026-12-25 |
| Reward | In Play Billing Lab, for a product with a Play Games reward offer | `ONE_TIME_PRODUCT_REWARDED`, purchased, without an order ID | As expected, and without the account and profile IDs that the app sets. The app listed it only some minutes later | 1.0.0, 2026-12-25 |
| Part of the price refunded | A third of the price of those three, in Play Console | The refund on the order | As expected. Still purchased, with all three left, and neither a notification nor a voided purchase. Play Console takes a product back only with a refund of all that is left | 1.0.0, 2026-12-25 |
| Slow payment, approved | Slow test card that approves | Pending without access, then purchased | As expected. No notification while it is pending | 1.0.0, 2026-12-25 |
| Slow payment, declined or cancelled | Slow test card that declines, or cancel the pending purchase in the Play Store | `ONE_TIME_PRODUCT_CANCELED` | As expected. Not on the list of voided purchases | 1.0.0, 2026-12-25 |
| Not acknowledged | Leave a purchase alone | Voided after five minutes | As expected, with Google as the source | 1.0.0, 2026-12-25 |
| Chargeback | Test card that approves, then charges back, with `GPB_DECLINE_REFUNDS=true` | A refund review with its token, and an answer Google Play accepts | As expected. The review came two minutes after the purchase, and the order said by then that it was refunded. The purchase was voided five minutes after the review, whatever the answer said | 1.0.0, 2026-12-25 |
| Chargeback of a subscription | The same card | The same, and the subscription ends | As expected, with a review for each order. After five minutes came `SUBSCRIPTION_REVOKED`, a voided purchase and `SUBSCRIPTION_EXPIRED`. The purchase says that the user cancelled it | 1.0.0, 2026-12-25 |
| Product from a promo code | Redeem a code for it in the Play Store on the web | `ONE_TIME_PRODUCT_PURCHASED`, purchased, without an order ID | As expected, and acknowledged already. It is not marked as a test purchase. A second request to consume it was refused with a `400` | 1.0.0, 2026-12-25 |
| Subscription bought | `watch` with `GPB_ACKNOWLEDGE=true` | `SUBSCRIPTION_PURCHASED`, active, acknowledged | As expected | 1.0.0, 2026-12-25 |
| Subscription with a promo code | Redeem a code for it there, then subscribe in the app with a test card | `SUBSCRIPTION_PURCHASED`, active, in a free trial | As expected, with an order. The trial was as long as the code says, and not cut to minutes. Google Play revoked it when nobody had acknowledged it for five minutes | 1.0.0, 2026-12-25 |
| Trial and lower price | Subscribe with an offer that has both, in South Korea | `offerPhase`, and the consent to each higher price | As expected. The consent was pending, confirmed and completed, with `SUBSCRIPTION_PRICE_STEP_UP_CONSENT_UPDATED` | 1.0.0, 2026-12-25 |
| Renewed | Wait five minutes | `SUBSCRIPTION_RENEWED`, a later expiry, a new order | As expected. While it was being renewed, for up to three minutes, each answer had another expiry time | 1.0.0, 2026-12-25 |
| Payment problem | Change the card to the one that always declines, and back | Grace period with access, hold without, then recovered | As expected. After its sixth renewal a subscription just expires | 1.0.0, 2026-12-25 |
| Cancelled and restored | In the Play Store | `SUBSCRIPTION_CANCELED` with access, `SUBSCRIPTION_RESTARTED` | As expected, with the reason the user gave | 1.0.0, 2026-12-25 |
| Cancelled by the backend | `act cancel` | Cancelled, with access until it expires | As expected. The user can restore it. One that is paused or on hold expires at once. Of one that the user had cancelled in the Play Store, the reason they gave there was gone | 1.0.0, 2026-12-25 |
| Offer to stay | `act target-offer`, then cancel in the Play Store and take the offer | `planTransitionDetails` with `SUBSCRIPTION_PLAN_TRANSITION_UPDATED`, and the lower price from the next renewal | As expected | 1.0.0, 2026-12-25 |
| Resubscribed | After it expired, in the Play Store | `outOfAppPurchaseContext` until acknowledged, and then the account IDs | As expected, under a new token without a linked one | 1.0.0, 2026-12-25 |
| Paused | In the Play Store | `SUBSCRIPTION_PAUSED` without access | As expected. `pausedStateContext` is there from the moment the pause is asked for, and `SUBSCRIPTION_RECOVERED` comes when it ends by itself | 1.0.0, 2026-12-25 |
| Price lowered | A lower price for the subscription, in Play Billing Lab | `priceChangeDetails` with `SUBSCRIPTION_PRICE_CHANGE_UPDATED`, and the new price from the next renewal | As expected. Confirmed at once | 1.0.0, 2026-12-25 |
| Price raised | A higher price there, accepted in the Play Store | The same, and nothing changes before the user accepts it | As expected: outstanding, confirmed, then applied. `SUBSCRIPTION_PRICE_CHANGE_CONFIRMED`, which Google calls deprecated, came too. Where the payment of the higher price was declined, the change was applied all the same, and the grace period began | 1.0.0, 2026-12-26 |
| Price raised, not accepted | The same, left alone | The subscription ends | As expected, at the renewal the new price would have started with. The price change stayed outstanding | 1.0.0, 2026-12-25 |
| Price raised and taken back | A higher price for the base plan in Play Console, applied to existing subscribers, and then the same with the old price | Outstanding, then cancelled, and the old price at the next renewal | As expected, with `SUBSCRIPTION_PRICE_CHANGE_UPDATED` for each. The subscription had no `priceChangeDetails` for two hours, while its next payment was a day or more away. They came within seconds once Play Billing Lab renewed it | 1.0.0, 2026-12-26 |
| Installments | A base plan with installments, and Brazil as the country in Play Billing Lab | `installmentDetails`, with one payment fewer to come after each renewal | As expected. After the last one that the user is committed to, it was absent. Where the commitment starts again, it stayed, with no payment to come, and the next payment began to count anew | 1.0.0, 2026-12-25 |
| Installments, cancelled | `act cancel`, or in the Play Store | `SUBSCRIPTION_CANCELLATION_SCHEDULED`, and `pendingCancellation` on a purchase that stays active until all of them are paid | As expected. The user can take it back. Between the last payment and the end, nothing in the purchase told of the cancellation, unless the commitment starts again: then it stayed pending. With no payment to come it was not pending but `SUBSCRIPTION_CANCELED`, with access until it expires | 1.0.0, 2026-12-25 |
| Deferred | `act defer` | A later expiry | As expected. The time expected for a higher price moved to the later payment, and the price change stayed outstanding | 1.0.0, 2026-12-26 |
| Revoked | `act revoke`, also after a cancellation | `SUBSCRIPTION_REVOKED`, expired, the refund on the order | As expected. No voided purchase. Google Play does not refund only the time that was left while the subscription is paused, on hold or in its grace period, so `act revoke` refunds it in full then. Nor does it once the latest order was refunded in full, or once only the time that `act defer` added is left. `act revoke` asks for it all the same and fails, where a revocation with a full refund works | 1.0.0, 2026-12-26 |
| Refunded | `act refund` | The refund on the order | As expected. No notification and no voided purchase | 1.0.0, 2026-12-25 |
| Refunded and revoked | `act refund-and-revoke` | A voided purchase, the refund on the order | As expected | 1.0.0, 2026-12-25 |
| Two subscriptions in one purchase | Collect them in the test app, and buy them together | One purchase with a line item for each | As expected. They renew with one order, and `act defer` and `act cancel` cover both | 1.0.0, 2026-12-25 |
| Item added | Collect the item that stays and the new one, as a change with `KEEP_EXISTING` | A new purchase with both, and an order for the new item until the renewal | As expected | 1.0.0, 2026-12-25 |
| Item removed | The same change with the item that stays alone | `deferredItemRemoval` on the other item, which gives access until the renewal | As expected, under a new token. `SUBSCRIPTION_ITEMS_CHANGED` came with the renewal, and the removed item stayed on the list, expired | 1.0.0, 2026-12-25 |
| Item taken back | `act revoke-item` | The item gives no access, and the others do | As expected, with `SUBSCRIPTION_ITEMS_CHANGED` and the refund of the item on the order. After five minutes came a voided purchase with the refund type `3`, which Google's reference does not list, so `watch` calls it a finding. A second item that was paid for with the same order went on, though Google Play accepted the request for it | 1.0.0, 2026-12-25 |
| Changed at once | `Change` in the test app, with each replacement mode that takes effect at once | The old purchase has expired, and the new one names it | As expected | 1.0.0, 2026-12-25 |
| Changed at the renewal | The same with `DEFERRED` | A new purchase with both items, and `SUBSCRIPTION_RENEWED` once the change takes effect | As expected. The new item has neither an expiry time nor an order until then. For some seconds after the old item had expired it still had none, and the purchase was active | 1.0.0, 2026-12-25 |
| Moved to another plan | `act schedule-transition`, for a base plan with a transition to another one | `planTransitionDetails` with `SUBSCRIPTION_PLAN_TRANSITION_UPDATED`, then the other plan | As expected, except that `offerDetails` goes on naming the old plan. When it came in progress, its time moved by one renewal, and at that one it was completed. From then on the price and the order are those of the new plan. A transition that cannot be cancelled went the same way. One to a plan of another product added an item for that product when the old one expired, and `offerDetails` of the new item names its plan | 1.0.0, 2026-12-25 |
| Change not paid for | The slow test card that declines, for a change to a prepaid plan or a top-up, or cancel a pending top-up in the Play Store | `SUBSCRIPTION_PENDING_PURCHASE_CANCELED`, a purchase that gives no access, and the old subscription goes on | As expected. The new purchase was active for some seconds and then expired, without a start time. `SUBSCRIPTION_STATE_PENDING_PURCHASE_CANCELED` never came | 1.0.0, 2026-12-25 |
| Prepaid plan | Buy one, and buy it again as a change with `CHARGE_FULL_PRICE` | `prepaidPlan`, then a new purchase that expires later | As expected. Google Play refuses to cancel a prepaid plan, and to revoke it with a refund of the time that was left. `act revoke` refunds it in full, and then a voided purchase comes | 1.0.0, 2026-12-25 |

Some of what the crate can read came in none of these cases, so nothing above
speaks for it:

- a pre-order, an external transaction that Google Play accepts, and a purchase
  with Subscribe with Google, as the app takes part in none of the programs they
  need. An external transaction with a made-up token was refused, and so was a
  refund of it;
- an order made on a PC or outside the Play Store, paid for with Google Play
  Points, or for a paid app;
- the ID of an account that was linked during the purchase, and a custom promo
  code, which the payment sheet of a license tester has no field for;
- a refund of some of several by their number, which Play Console does not
  offer;
- a refund that is still pending;
- `SUBSCRIPTION_STATE_PENDING_PURCHASE_CANCELED`, as told above.

`push-token` needs none of this: it checks a token Google signed for a service
account, as Pub/Sub sends with each push of an authenticated push
subscription.

## On GitHub Actions

`.github/workflows/live-check.yml` runs `inspect`, `watch` or `act` when
started by hand, and `.github/workflows/test-app.yml` builds a signed bundle
for Google Play and an APK for a device. Both read from the environment
`live-check`:

- the checker: the secrets `GPB_PACKAGE_NAME`, `GPB_SERVICE_ACCOUNT_KEY`,
  `GPB_PUBSUB_SUBSCRIPTION` and `GPB_ACT_PURCHASE`, and the variables
  `GPB_ACT_OFFER` and `GPB_CONSUME`, the one-time products that `inspect` and
  `watch` consume whatever their input `acknowledge` says. A purchase that also
  holds another product is left to that input;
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
