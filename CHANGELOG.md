# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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

[Unreleased]: https://github.com/jjjjjunhyung/google-play-billing/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/jjjjjunhyung/google-play-billing/releases/tag/v0.1.0
