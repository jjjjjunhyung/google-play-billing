//! Checks the `google-play-billing` crate against the real Google Play
//! Developer API. `main.rs` says how it is run.
//!
//! What it prints is meant to be readable by anyone, for example in the log
//! of a public CI run: names of methods and members, constants and counts,
//! and never what a purchase says.

pub mod check;
pub mod config;
pub mod google;
pub mod push;
pub mod report;
pub mod shape;
