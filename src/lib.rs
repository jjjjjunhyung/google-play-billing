//! Unofficial server-side library for [Google Play Billing].
//!
//! This crate is for backends that sell subscriptions or one-time products
//! through Google Play. It is not affiliated with or endorsed by Google.
//!
//! # What is here
//!
//! - [`rtdn`]: parsing of real-time developer notifications, the Cloud Pub/Sub
//!   messages Google Play sends when a purchase changes.
//!
//! A client for the purchases part of the Google Play Developer API is being
//! built on top of this and will land before the first release.
//!
//! # Compatibility
//!
//! Google extends its formats without notice. Types that mirror them are
//! `#[non_exhaustive]`, and values this crate does not know parse to an
//! `Unknown` variant instead of an error.
//!
//! [Google Play Billing]: https://developer.android.com/google/play/billing

#![cfg_attr(docsrs, feature(doc_cfg))]

pub mod rtdn;
mod serde_util;
mod unknown;

pub use unknown::UnknownCode;

// Compiles the code blocks of the README as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
