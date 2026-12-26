# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.0.0] - 2026-12-26

Code written for 0.3.1 builds without a change, unless it uses
`ReqwestTransport::from_builder` or `client::reqwest`. From here on, code that
builds against 1.0 builds against every later 1.x release.

The release was tried against Google Play with the purchases of a test app:
one-time products, rewards, subscriptions, add-ons, prepaid and installment
plans, changes of plan and of price, refunds, revocations and promo codes.

### Added

- `ReqwestTransport::builder` makes the transport of the `reqwest` feature with a
  proxy, with root certificates beside those of the system, with a time limit for
  connecting, or with pings at another pace.
- `ProductPurchaseV2::needs_consumption` tells whether a purchase of what can be
  bought again is still to be consumed, also when it is acknowledged already: by
  the app itself, or by Google Play for a product that it recommended to the user
  and for a promo code redeemed in the Play Store. The README and the
  documentation go by it: they went by `needs_acknowledgement`, and left such a
  purchase unconsumed, so that the user could not buy the product again.
- `test_util::PushSigner`, with the features `test-util` and `push-auth`, signs
  pushes with a key of its own and gives a `PushVerifier` that key in place of
  Google's. An endpoint can be tested with the check of its pushes turned on.
- `PushVerifierBuilder::audiences` takes the audiences of several push
  subscriptions, for one endpoint that all of them push to.

### Changed

- With `ClientBuilder::fetch_retries`, a fetch whose access token Google refuses
  is sent again once, if the `TokenSource` then gives another token. It failed
  at once before.
- The transport of the `reqwest` feature pings the server on an HTTP/2 connection
  that has been silent for 10 seconds, and gives the connection up if the answer
  takes another 10. Requests, retries too, went on running into their time limit
  on a dead connection. `ReqwestTransport::builder` sets other times.
- After a fetch of Google's keys that took 10 seconds to fail, a `PushVerifier`
  fetches none for the next 10 seconds, as it did after one that ran into the
  time limit. Pushes that need a fetch fail at once until then.
- The documentation of `Transport` says that a transport of your own keeps what it
  adds to a request, such as the password of a proxy, out of the answers.
- The documentation of `rtdn` and the `push_endpoint` example say how to answer
  a push before Pub/Sub sends it again.
- The documentation of `purchases` says how to give a one-time product and take it
  back once for each refund, what to do with a purchase you refuse, and how to
  keep both kinds of purchase in SQL tables.
- The README and the documentation of `rtdn` say to fetch the purchase on a
  notification of a voided one, and not to go by the notification alone. So does
  the documentation of `VoidedPurchases::pages` for an entry of the list. The
  `push_endpoint` example fetches it. Of a one-time product, the example prints
  as many as `refundable_quantity` says are left.
- The `reconcile_orders` example prints all voided purchases, also those without
  an order ID and those of orders it was not given.
- The table of what Google Play answers has the same request sent twice, or with
  an outdated `etag`, the revocation of one item, purchases of several products,
  prepaid plans, pending payments, the plan transitions, the offers for one user
  and the external transactions.
- The documentation of `Subscriptions::cancel` says that a second cancellation
  takes the place of the first. After one in the Play Store, the reason that the
  user gave there was gone.
- The documentation of `Subscriptions::revoke` and `RevocationContext` says what
  Google Play leaves undone or refuses. Of two items paid for with one order it
  revoked only the first, though it answered the request for the second with a
  success too. For a subscription that was paused, on hold or in its grace period,
  or that had only the time left which a deferral had added, it took no request
  but one with a full refund.
- The documentation of `VoidedRefundType` names a value that Google's reference
  does not list. It is `3`, and came for an order of which one item had been
  revoked.
- The documentation of `purchases` says how a purchase looks whose payment is
  pending, or was declined or cancelled, and that the expiry time moves on while
  Google Play renews a subscription.
- The documentation of `purchases` says how a price change, a plan transition and
  an installment plan show from one renewal to the next, when a price change is
  cancelled, and that a reward comes without the account ID of the app.
- `SECURITY.md` says that fixes come out for the latest minor version only.

### Removed

- `ReqwestTransport::from_builder`, and the re-export `client::reqwest`. They
  tied the API to `reqwest` 0.13: a move to 0.14 would have broken it.
  `ReqwestTransport::builder` sets a proxy, root certificates and the times. For
  any other setting, write a `Transport` around a `reqwest` client of your own.

### Fixed

- The README and the documentation of `Products::consume` settle a purchase of
  several products with one request. They sent one for each product. Google Play
  consumes all of them with the first, also one that the user is to keep, and
  refuses the next. `ProductPurchaseV2::needs_consumption` is false for a purchase
  that holds a product to keep.
- A change of plan or a top-up that was never paid for replaces nothing and gives
  no access. After its payment was declined or cancelled, Google Play called the
  new purchase active for some seconds and then expired, and the old subscription
  went on. `SubscriptionPurchaseV2::replaced_purchase_token` named the old one, so
  that a backend which goes by it took away what the user had paid for, and
  `grants_access`, `items_granting_access` and the methods like them gave the user
  the new product for those seconds. They go by the `startTime` now, which Google
  Play sends once a subscription is granted. So a purchase you make up for a test
  needs one next to its `linkedPurchaseToken`. Where a purchase looks unpaid only
  because `ClientBuilder::skip_unreadable_details` skipped its `startTime` or its
  `deferredItemReplacement`, the fetch fails.
- `SubscriptionPurchaseV2::items_granting_access`, and `grants_access_to` with
  it, keep the old item while a deferred change of plan takes effect. For some
  seconds Google Play called the purchase active, its old item expired and its
  new one not the user's yet, and no item gave access.
- `ApiError::is_invalid_purchase_token` knows the reason that Google Play gives
  for a subscription which expired too long ago. It is
  `subscriptionPurchaseNoLongerAvailable`, and not the one that the reference of
  the API names.
- A subscription without an order gives access. Google says that a purchase with
  a promo code has none, and an active subscription without one had no
  `items_granting_access`, so it was not to be acknowledged either. If another
  item has an order, an item without one still gives none.
- A `403` that says that a quota ran out, such as `rateLimitExceeded`, is
  `is_retryable`, and `fetch_retries` tries the fetch again. It is not
  `is_permission_denied` any more, which it was if Google named it
  `PERMISSION_DENIED`.
- The client reads the reason and the domain of an `ErrorInfo` also where they
  stand before its type. Without them, a quota that ran out could count as
  `is_permission_denied`.
- The transport of the `reqwest` feature uses `rustls`, as its documentation
  says, whatever other crates in the build ask of `reqwest`. One that turned on
  its `native-tls` feature switched the transport over to that.
- The error of a request whose HTTP/2 connection the server closed does not
  repeat the text the server sent along. It could quote the path of a request,
  and with it a purchase token. The error says why the connection was closed.
- An error does not repeat the password of a proxy that the environment names.
  With a `base_url` that uses `http`, a request that goes through the proxy tells
  it the password, and the proxy could quote that in its answer. The error of such
  a request has no message and no domain, and of the status names and the reasons
  only those that this crate knows.
- With `ClientBuilder::fetch_retries`, an error does not repeat an access token
  that an earlier try of the call sent. Only the last one was left out.
- The errors of `Subscriptions::acknowledge_with` do not repeat the account ID,
  the profile ID and the developer payload. Those of `Orders::review_refund`
  have no message and no domain if the request lists usage events, and of the
  status names and the reasons only those that this crate knows.
- A request fails with an error, and does not panic any more, if the token server
  answers with a lifetime that the clock cannot count, or if Google refuses it
  while the clock of the system is set beyond the year 9999. Nor does
  `application_default_credentials` panic on such a lifetime. A program built
  with `panic = "abort"` still ends on one, as the panic is that of a dependency.

## [0.3.1] - 2026-12-24

Code written for 0.3.0 builds without a change, and the options that this
release adds are off until you set them. It was tried with test purchases on an
Android device: a subscription went through a failed payment, a pause, a
deferral and a revocation, and a one-time product was consumed and refunded.

### Added

- `ApiError::operation` tells which method of the API answered with the error.
- `SubscriptionPurchaseV2::items_granting_access` returns the items that give
  the user access now, by the rules of `grants_access_to`: what to store for the
  user. It reads the clock, so it is not there on `wasm32-unknown-unknown`.
- `SubscriptionPurchaseV2::grants_access_to_at` tells whether a subscription gives
  the user one product at a time you name. The expiry time decides there for an
  active subscription too, so it tells when an answer you kept is out of date.
- `ClientBuilder::fetch_retries` has the client try a fetch again after a failure
  that may pass, as often as you say, with a wait in between. It is off unless
  you set it, and a request that changes something is never sent again.
- `VoidedPurchases::pages` goes through the pages of the voided purchases.
- `ClientBuilder::skip_unreadable_details` has the client read a purchase also
  when a detail of it cannot be read, such as the time a pause ends.
  `RawResponse::skipped_details` names what was left out. Without it such a
  purchase is an error, as before.
- The `test-util` feature, for the tests of code that uses this crate: a stand-in
  for Google Play that gives the answers a test sets and keeps the requests, and
  functions that make purchases, notifications and the pushes that bring them.
- `TokenSource::discard_access_token` is called with an access token that Google
  refused, so that a source of your own can drop it.
- The example `reconcile_orders` finds the refunds among the orders on record,
  also those that no notification tells of.
- "Storing a subscription" in the documentation of `purchases` says what to keep
  of a purchase, and each method of the client that sends a request has an
  example.

### Changed

- `PushVerifier` renews public keys that are good for more than two hours, as
  Google's are, in their last hour. When Google cannot be reached then, pushes
  still check out until those keys run out. One push at a time renews the keys,
  and waits for three seconds at most.
- Once three fetches of those keys in a row have failed, the pushes of the next
  ten seconds that need them fail at once. Each sent Google one more request.
- With the credentials of the `gcp-auth` feature, the request after a `401` asks
  for a new access token, unless the account lacks a permission. The client used
  the token Google had refused until it expired.
- `serde_path_to_error` is a dependency without the `client` feature too.

### Fixed

- `ApiError::is_invalid_purchase_token` is true only for an error of
  `subscriptions().get` or `products().get`. It went by the reason alone, and an
  order that does not exist has the same one. The `push_endpoint` example drops
  a notification only when the fetch by its own token says so.
- `Orders::batch_get` takes 1000 orders, as it says. With more than about 470 the
  URL was longer than Google takes, and the call failed with `400` and a page of
  HTML. From about 230 orders on, the request is now a `POST` that has the order
  IDs in its body and the header `x-http-method-override: GET`, as Google's own
  libraries send it. A transport of your own gets it that way.
- `ParseError` does not quote what it could not parse, neither in its `Debug`
  output nor in its source. A purchase token could end up in a log that way. For
  JSON that could not be read, the source names the member, the line and the
  column instead.
- The examples in the README and the documentation stored whether a subscription
  gives access, and not to which product. The one in the README acknowledged
  only the product it looked for, so that Google Play would have refunded a
  purchase of any other. They store each product with its expiry time now, also
  when none is left, and acknowledge with a product ID of the purchase.
- The documentation of plan transitions says how soon a license tester can
  schedule one, and until when cancel it.

## [0.3.0] - 2026-12-23

This release follows a round of test purchases on an Android device, in which
0.2.12 read every answer and every notification that Google Play sent. What
Google Play does and its reference does not say is in the documentation now.
Code written for 0.2.12 builds without a change. What is new about the `Debug`
output and the checks of the arguments shows when it runs.

### Added

- `ApiError::is_invalid_purchase_token` tells that Google Play has no purchase
  under a purchase token. For a token that was made up it answers `400`, not
  `404`.
- `SubscriptionPurchaseV2::grants_access_to` tells whether a subscription gives
  the user one product. `grants_access` is true for a purchase of any of them.
  It reads the clock, so it is not there on `wasm32-unknown-unknown`.
- `ApiError::reasons` also holds what an `ErrorInfo` among the details of an
  error names, after the entries of the error list.

### Changed

- The `Debug` output of a purchase, an order, a notification and the requests
  about them leaves out purchase tokens, refund tokens, external transaction
  tokens, account and profile IDs, the values of the attributes of a Pub/Sub
  message, and the name, email, IP address and address of the buyer, but for the
  country. It still shows which of them are there. The fields and the serialized
  form hold them as before.
- `ApiError::is_permission_denied` also counts the reason `permissionDenied`,
  which Google Play gives with `401` and no name for an account that the Play
  Console does not let do what it asked. It was false for those before.
- `ApiError::is_concurrent_update` and `is_permission_denied` look at every
  reason Google gives, not at the first alone, and so does `is_retryable`.
- `Orders::batch_get` refuses more than 1000 order IDs and an ID given twice,
  the calls for offer targeting an empty offer ID, and `acknowledge_with` an ID
  longer than 64 characters, before anything is sent. Google Play takes none of
  them.
- After a fetch of Google's keys that ran into the time limit, `PushVerifier`
  fails the pushes of the next ten seconds that need the keys at once. Before,
  each of them waited as long as that fetch had.
- The examples say what to do with voided purchases and refund reviews, and
  acknowledge a subscription. The documentation of `TokenSource` shows how to
  use Workload Identity Federation.
- The documentation lists what Google Play answers to wrong and repeated
  requests, and says which refunds and revocations come with a notification or
  a voided purchase.

### Fixed

- The push endpoint example drops a notification whose purchase token was made
  up. It asked Pub/Sub to send it again each time.
- `SubscriptionPurchaseV2::paused_state_context` was documented as present only
  while the subscription is paused. It is there from the moment the user asks
  for the pause.

## [0.2.12] - 2026-12-22

### Added

- `Subscriptions::acknowledge_with` acknowledges a subscription and tells
  Google Play the obfuscated IDs of the user it belongs to, which Google Play
  takes for a resubscription made in the Play Store. Its request is
  `SubscriptionPurchasesAcknowledgeRequest`, with `ExternalAccountIds`.
- `OneTimeProductNotificationType::Rewarded`: the user was given a one-time
  product as a Play Games reward. The code, 3, parsed to `Unknown` before.
- `ApiError::is_concurrent_update` tells that something else was changing the
  purchase at the same time.

### Changed

- `ApiError::is_retryable` counts a concurrent update too: Google says to send
  such a request again. Other conflicts are still not counted.
- `ApiError::is_permission_denied` also counts the reason
  `userInsufficientPermission`, which Google's reference lists for
  subscriptions.
- The types and requests are held to revision 20261216 of the API, which
  changes nothing in them, and the notification codes to Google's reference of
  the notifications.
- The example of retrying a call waits before every new attempt, also when no
  connection could be made. Where Google names no wait, a part of it is left
  to chance.
- The documentation says that a purchase still reads as purchased once it is
  consumed, that a purchase can be of several units of a product, which
  purchases have no order, and that the `gcp-auth` feature gets access tokens
  without a proxy, unless the `gcloud` tool gets them.

## [0.2.11] - 2026-12-22

### Changed

- The README is less than a third of its length. Its first example verifies a
  purchase by the token the app sends, which it did not show before, and the
  longer guides are left to the API documentation. A drawing shows where the
  crate sits between an app, its backend and Google Play.
- The API documentation takes over the examples only the README had: retrying a
  call, revoking a subscription, refunding an order, answering a refund review,
  reporting an external transaction, and storing a purchase for its user before
  it is acknowledged.
- The documentation of `Subscriptions::cancel` says that it stops the next
  renewal, and that the type of the cancellation decides whether the commitment
  of an installment plan is still charged. It said that all payments stop.
- The crate description names in-app purchases as IAP too, and the validation
  of receipts, as other stores call it.

## [0.2.10] - 2026-12-22

### Changed

- The crates.io keywords keep together the words searched for together:
  `android-iap`, `android-subscription` and `purchase-validation` take the
  place of `google-play`, `android` and `iap`.

## [0.2.9] - 2026-12-21

### Changed

- The crates.io keywords take `android` back, in place of `subscription`.

## [0.2.8] - 2026-12-21

### Added

- `SECURITY.md`: how to report a vulnerability privately.

### Changed

- The README says what the crate takes care of that a client written by hand
  has to, that it runs on the server, and that it covers Google Play only. The
  crate documentation says the same in short.
- The crates.io keywords take `receipt-validation` in place of `android`, and
  the crate is also in the `finance` category.
- The documentation of `ApiError::status_name`, `ApiError::is_already_exists`
  and `ApiError::is_permission_denied` says that the Google Play Developer
  API gives some errors of its own without a name for the status, such as
  `404` with the reason `applicationNotFound` for an unknown package, and
  that the two checks do not count those.
- Every public function that returns a `Result` says in an `# Errors`
  section what makes it fail, and clippy's `missing_errors_doc` keeps it so.

## [0.2.7] - 2026-12-21

### Added

- `purchases`: `SubscriptionPurchaseV2::items_granting_access_at`, the line
  items that entitle the user at a given time, product by product, as for a
  subscription with add-ons: those the user owns and that have not expired,
  while the purchase is active, in its grace period or cancelled.
- `client`: `ApiError::is_permission_denied` tells an error whose status
  Google names `PERMISSION_DENIED`: the caller may not do what it asked, such
  as a service account the Play Console has not given what the method needs.
- Feature `tracing`: a span at the level `DEBUG` for each request of the
  client and of `rtdn::PushVerifier`, with the operation it calls and the
  status of the answer, ended by an event `done`, `refused` or `failed` with
  how long it took. None of them holds the URL, a body or a token. Turns
  `client` on.

## [0.2.6] - 2026-12-21

### Added

- `client`: `ApiError::is_already_exists` tells an error whose status Google
  names `ALREADY_EXISTS`: what the request was to create exists already, such
  as a transaction under the ID of a report. A `409 Conflict` of another name,
  such as `ABORTED`, does not count.
- Documentation: in the README, reporting an external transaction again after
  an attempt that got no answer, or that Google Play turned away because it
  has a transaction under the ID. In `rtdn`, the `is_test_purchase` attribute
  that tells the notifications of test purchases once the app has a test
  topic.

### Changed

- `client`: `ExternalTransactions::create` refuses a transaction that is
  neither one-time nor recurring, before sending it. What ties a report to its
  purchase sits in one of the two: the external transaction token, the ID of
  the first transaction of a series, or the program of a subscription reported
  by hand before.

## [0.2.5] - 2026-12-21

### Changed

- The README status, and the documentation of `Call::raw` and of the integer
  fields of notifications, are reworded. The API and its behaviour are
  unchanged.

## [0.2.4] - 2026-12-21

### Changed

- The crate description, the README and the crate overview are reworded.
  The README status adds that `PushVerifier` has checked a real token signed
  by Google.

## [0.2.3] - 2026-12-21

### Added

- `external_transactions`: the external transaction resource, and the
  report, the price, the address, the one-time and recurring kinds, the
  details of the external offers and external content links programs, and
  full and partial refunds, with constructors for what Google Play requires.
- `client`: `App::external_transactions`, with `create`, `get` and `refund`
  (`externaltransactions.createexternaltransaction`,
  `getexternaltransaction`, `refundexternaltransaction`), for apps with
  alternative billing or external offers, which report each transaction
  within 24 hours. `create` and `refund` report done on a success status, as
  the other methods that change something do. `create` refuses an ID Google
  Play does not take (1 to 63 letters, digits, `_` and `-`), a transaction
  that is both one-time and recurring, and one of the external offers
  program with a transaction program code, and leaves out of the report the
  members Google Play sets. The errors of a report leave out its external
  transaction token, as those of a refund review leave out the refund token.
- `purchases`: `SubscriptionPurchaseV2::account_identifiers` and
  `earlier_purchase_token`, which find the user of a purchase also when it is
  a resubscription made in the Play Store, and `replaced_purchase_token`,
  the purchase this one took the place of, which is `None` while it waits for
  its payment and when that payment was cancelled.

## [0.2.2] - 2026-12-20

### Added

- Feature `push-auth`: `rtdn::PushVerifier` checks the token Pub/Sub sends
  with each push of a push subscription that has authentication turned on:
  that one of Google's public keys signed it with RS256, that Google issued
  it, that its audience and its service account are those of the
  subscription, and that it is valid now, with a minute for the clocks to be
  apart. It fetches Google's public keys through a transport and keeps them
  for what is left of the `max-age` of Google's answer, from a minute to a
  day: for a minute if the answer says not to keep them, and for an hour if
  it gives no `max-age`. For a key it does not have it fetches them again at
  most once a minute. `PushAuthError::is_rejection` tells a push it
  turned away from one it could not check.
- `examples/push_endpoint.rs`: a push endpoint on axum that checks the token,
  parses the notification and fetches the purchase. It only reads, and leaves
  recording and acknowledging the purchase to a store of your own.

## [0.2.1] - 2026-12-19

### Added

- `client`: every request a transport is handed carries an `Operation`
  among its extensions: the ID of the method it calls, its path with
  placeholders in place of the values of the request, and whether the
  method changes something. Logs and metrics can name a request by it
  rather than by its URL, which holds the purchase token, and a transport
  can tell a request it may send again.
- `client`: `Client::with_transport` starts building a client that sends its
  requests through the given transport.
- `client`: `ReqwestTransport::from_builder` makes the default transport from
  a `reqwest` client builder set up for a proxy, the pool of connections or
  TLS. Whatever the builder says, the transport follows no redirect, logs no
  bytes of its connections and sends each request once. `client::reqwest`
  re-exports `reqwest`.
- Documentation: authenticating the pushes of a push subscription, handling
  a notification twice, and sending requests again, inside a transport and
  around a call.

### Deprecated

- `client`: without the `reqwest` feature, `Client::builder`, in favor of
  `Client::with_transport`. A client without a transport then shows when
  the code is compiled instead of when the client is built.

## [0.2.0] - 2026-12-19

### Added

- `client`: the client sends its requests through a `Transport`, which
  `ClientBuilder::transport` sets: an HTTP client of the caller's own,
  middleware that logs, measures or retries requests, or canned responses in
  tests. The trait takes and gives back the types of the `http` crate, which
  `client::http` re-exports, and hands back the head of a response with a
  `ResponseBody` that reads the rest. `ReqwestTransport` is the transport a
  client uses unless it is given another, and another transport can wrap it.
- `client`: `Call::raw` hands back the body of an answer as Google sent it,
  with what the crate makes of it, whether the body decodes or not.
- `client`: `ClientBuilder::token_timeout` limits the time getting an access
  token may take, 30 seconds unless it says otherwise.
- `client`: `Error::is_timeout` and `Error::is_connect` tell a request that
  took too long and one that was not sent because no connection was made.
- `client`: `ApiError::retry_after` says how long to wait before trying
  again, read from the `Retry-After` header or from a `RetryInfo` among the
  details of the error.
- Feature `reqwest`, on by default: the transport built on `reqwest`.

### Changed

- `client`: the methods that answer with a resource (`Subscriptions::get`,
  `Subscriptions::defer`, `Subscriptions::schedule_plan_transition`,
  `Products::get`, `VoidedPurchases::list`, `Orders::get` and
  `Orders::batch_get`) return a `Call`, which is awaited as before. Code that
  hands the result to a function that takes a `Future` calls
  `IntoFuture::into_future` on it first, or takes an `IntoFuture`.
- `client`: `Error::Transport` holds a `TransportError` instead of a boxed
  error.
- `client`: the time limit of `ClientBuilder::timeout` is kept by the
  client, for the head and the body of a response together, whatever the
  transport. Getting the access token has a limit of its own where it had
  none. A limit of more than thirty years is no limit, where such a limit
  was thirty years.
- `client`: an access token that an HTTP header cannot hold is an
  `Error::Auth`, and a request URL that the `http` crate cannot hold an
  `Error::InvalidArgument`. Both were an `Error::Transport`.
- Feature `client` no longer brings `reqwest`: turn on `reqwest` for the
  transport the client had until now. The default features do.

## [0.1.3] - 2026-12-13

### Changed

- The Status section of the README says what the crate is checked against.

## [0.1.2] - 2026-12-13

### Added

- `client`: `Subscriptions::cancel` and `Subscriptions::revoke` end a
  subscription purchase, with the `CancellationContext` and
  `RevocationContext` of the `purchases` module saying how.
- `client`: `App::voided_purchases` lists the purchases that were voided, as
  a `VoidedPurchasesListResponse` of the `purchases` module. A
  `VoidedPurchasesQuery` narrows the list and pages through it.
- `client`: `App::orders` fetches one order or a batch of them, and refunds
  an order, with or without revoking what was bought.
- `orders` module: the order resource of the Google Play Developer API
  (revision 20261210).
- `client`: `Subscriptions::defer` puts off the renewal of a subscription
  purchase, with a `DeferralContext` of the `purchases` module, and answers
  with the new expiry times.
- `client`: `Subscriptions::schedule_plan_transition` and
  `Subscriptions::cancel_plan_transition` schedule and cancel the move of a
  subscription item to the transition target of its plan.
- `client`: `Subscriptions::activate_offer_targeting` and
  `Subscriptions::deactivate_offer_targeting` make a retention offer
  available to the user of one subscription purchase, and take it back.
- `client`: `Orders::review_refund` tells Google Play what the developer
  makes of a chargeback under review, with an `OrdersReviewRefundRequest` of
  the `orders` module. The refund token is kept out of its errors.

### Changed

- `client`: a method that changes something, such as an acknowledgement, is
  reported as done once Google Play answers with a success status. It used
  to fail when the body that came with the status broke off, though the body
  holds nothing the method needs.

## [0.1.1] - 2026-12-13

### Changed

- Reworded the README, the crate documentation and the package description
  and keywords so that they say what the crate is for: server-side
  verification of in-app purchases and subscriptions. The API and its
  behaviour are unchanged.

## [0.1.0] - 2026-12-12

### Added

- `rtdn` module: parsing of real-time developer notifications and of the Cloud
  Pub/Sub push envelope that carries them.
- `purchases` module: the subscription and one-time product purchase resources
  of the Google Play Developer API (revision 20261210), with `grants_access`
  and `needs_acknowledgement` checks.
- `client` module (feature `client`): fetches subscription and one-time product
  purchases, acknowledges and consumes them.
- Feature `gcp-auth`: access tokens from a service account key or Application
  Default Credentials.

[Unreleased]: https://github.com/jjjjjunhyung/google-play-billing/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.3.1...v1.0.0
[0.3.1]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.2.12...v0.3.0
[0.2.12]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.2.11...v0.2.12
[0.2.11]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.2.10...v0.2.11
[0.2.10]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.2.9...v0.2.10
[0.2.9]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.2.8...v0.2.9
[0.2.8]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.2.7...v0.2.8
[0.2.7]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.2.6...v0.2.7
[0.2.6]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.2.5...v0.2.6
[0.2.5]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.2.4...v0.2.5
[0.2.4]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.2.3...v0.2.4
[0.2.3]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.2.2...v0.2.3
[0.2.2]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.1.3...v0.2.0
[0.1.3]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/jjjjjunhyung/google-play-billing/releases/tag/v0.1.0
