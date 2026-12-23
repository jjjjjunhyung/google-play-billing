//! The spans and events of the `tracing` feature.
//!
//! Each request gets a span named `request`, at the level `DEBUG`, with the
//! operation it calls and the status of the answer. An event ends it: `done`;
//! `refused`, with Google's name for the status of an error answer; or
//! `failed`, with what kept an answer from coming. Each says how long the
//! request took. Before `done`, an event `skipped` at the level `WARN` names
//! each detail that a purchase was read without.
//!
//! What they hold comes from this crate, not from the answer: the name of the
//! status only if it is one of Google's canonical codes, and no URL, body,
//! message or token. The URL of a purchase holds its purchase token, and an
//! error answer can quote what the request carried in a spelling the client
//! does not blot out.

use std::future::Future;

use tokio::time::Instant;
use tracing::{Instrument as _, Span};

use super::{Error, Operation, TransportError};

/// The canonical codes of `google.rpc.Code`, by the names Google's error
/// answers give them.
const CANONICAL_CODES: [&str; 17] = [
    "OK",
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "UNAUTHENTICATED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
];

/// The span of one request. It takes the status of the answer as soon as the
/// head of the answer arrives, so that a request the caller drops while the
/// body is on its way keeps it.
pub(crate) struct Request(Span);

impl Request {
    /// The span of a request that calls `operation`.
    pub(crate) fn new(operation: Operation) -> Self {
        Self(tracing::debug_span!(
            "request",
            operation = operation.id(),
            status = tracing::field::Empty,
        ))
    }

    /// Records the status of the answer on this span, not on the current
    /// one: with this span disabled, the current one is the caller's.
    pub(crate) fn note(&self, status: u16) {
        self.0.record("status", status);
    }
}

/// Runs `run`, a request of the client, in the span of `request`.
pub(crate) async fn client_request<T>(
    request: &Request,
    run: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    let span = &request.0;
    let started = Instant::now();
    let result = run.instrument(span.clone()).await;
    let elapsed_ms = millis_since(started);
    match &result {
        Ok(_) => tracing::debug!(parent: span, elapsed_ms, "done"),
        Err(Error::Api(error)) => tracing::debug!(
            parent: span,
            elapsed_ms,
            status_name = canonical(error.status_name.as_deref()),
            "refused"
        ),
        Err(error) => tracing::debug!(parent: span, elapsed_ms, error = kind(error), "failed"),
    }
    result
}

/// Runs `run`, a fetch of the push verifier, in the span of `request`.
#[cfg(feature = "push-auth")]
pub(crate) async fn fetch<T>(
    request: &Request,
    run: impl Future<Output = Result<T, crate::BoxError>>,
) -> Result<T, crate::BoxError> {
    let span = &request.0;
    let started = Instant::now();
    let result = run.instrument(span.clone()).await;
    let elapsed_ms = millis_since(started);
    match &result {
        Ok(_) => tracing::debug!(parent: span, elapsed_ms, "done"),
        Err(error) => {
            // What is not the transport's is the answer: its status or its
            // keys.
            let error = error
                .downcast_ref::<TransportError>()
                .map_or("answer", transport_kind);
            tracing::debug!(parent: span, elapsed_ms, error, "failed");
        }
    }
    result
}

/// Tells of a detail that a purchase was read without. It is named by the way
/// to it, which holds only member names this crate knows.
pub(crate) fn skipped(detail: &str) {
    tracing::warn!(detail, "skipped");
}

/// The name of a canonical code as this crate spells it, or nothing for a
/// name that is not one.
fn canonical(name: Option<&str>) -> &'static str {
    name.and_then(|name| CANONICAL_CODES.into_iter().find(|&code| code == name))
        .unwrap_or_default()
}

/// What kept a request of the client from an answer, in a word.
fn kind(error: &Error) -> &'static str {
    match error {
        Error::Configuration(_) => "configuration",
        Error::InvalidArgument(_) => "argument",
        Error::Auth(_) => "auth",
        Error::Transport(error) => transport_kind(error),
        Error::Api(_) => "status",
        Error::Decode(_) => "decode",
    }
}

fn transport_kind(error: &TransportError) -> &'static str {
    if error.is_connect() {
        "connect"
    } else if error.is_timeout() {
        "timeout"
    } else {
        "transport"
    }
}

fn millis_since(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
