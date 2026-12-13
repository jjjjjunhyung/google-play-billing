# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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

[Unreleased]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.1.1...HEAD
[0.1.1]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/jjjjjunhyung/google-play-billing/releases/tag/v0.1.0
