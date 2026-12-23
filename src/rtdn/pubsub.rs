use std::collections::HashMap;

use jiff::Timestamp;
use serde::Deserialize;

use super::{DeveloperNotification, ParseError, is_known};
use crate::conceal::debug_concealing;
use crate::json;

/// The JSON body Cloud Pub/Sub posts to a push endpoint.
///
/// This is the default, wrapped delivery format. If the push subscription
/// unwraps the payload, the request body is the notification itself: parse it
/// with [`DeveloperNotification::from_slice`] instead.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "WireEnvelope")]
#[non_exhaustive]
pub struct PushEnvelope {
    /// The delivered message.
    pub message: PubsubMessage,
    /// Full name of the Pub/Sub subscription that delivered the message.
    pub subscription: Option<String>,
    /// Number of delivery attempts, present when the subscription has a
    /// dead-letter topic.
    pub delivery_attempt: Option<i32>,
}

/// A Cloud Pub/Sub message as delivered to a push endpoint.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PubsubMessage {
    /// The payload, base64-encoded.
    pub data: String,
    /// ID Pub/Sub assigned to the message. Never empty.
    ///
    /// Pub/Sub may deliver a message more than once. Store the IDs you have
    /// handled if a repeated delivery would be harmful.
    pub message_id: String,
    /// When Pub/Sub received the message.
    pub publish_time: Option<Timestamp>,
    /// Attributes the publisher set on the message.
    pub attributes: HashMap<String, String>,
    /// Ordering key, if the publisher set one.
    pub ordering_key: Option<String>,
}

debug_concealing! {
    PubsubMessage {
        data => "[notification]",
        message_id,
        publish_time,
        attributes => "[value]",
        ordering_key => "[ordering key]",
    }
}

impl PushEnvelope {
    /// Parses the body of a push request.
    ///
    /// # Errors
    ///
    /// [`ParseError::Envelope`] if the body is not a push envelope, also for
    /// one whose message has no ID: Pub/Sub always assigns one, and without
    /// it repeated deliveries could not be told apart.
    pub fn from_slice(body: &[u8]) -> Result<Self, ParseError> {
        let wire: WireEnvelope = json::read(body, is_known)
            .map_err(|error| ParseError::Envelope(error.describe("the push envelope").into()))?;
        wire.try_into()
            .map_err(|why: &str| ParseError::Envelope(why.into()))
    }

    /// Decodes the developer notification the message carries.
    ///
    /// # Errors
    ///
    /// Those of [`DeveloperNotification::from_base64`] for the data of the
    /// message.
    pub fn notification(&self) -> Result<DeveloperNotification, ParseError> {
        DeveloperNotification::from_base64(&self.message.data)
    }
}

impl std::str::FromStr for PushEnvelope {
    type Err = ParseError;

    fn from_str(body: &str) -> Result<Self, Self::Err> {
        Self::from_slice(body.as_bytes())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireEnvelope {
    message: WireMessage,
    #[serde(default)]
    subscription: Option<String>,
    #[serde(default)]
    delivery_attempt: Option<i32>,
}

// Pub/Sub writes the ID and the publish time twice, in camelCase and in
// snake_case. A serde alias would reject that as a duplicate field. The two
// carry the same value; camelCase, the documented JSON name, is read first.
#[derive(Deserialize)]
struct WireMessage {
    #[serde(default)]
    data: Option<String>,
    #[serde(default, rename = "messageId")]
    message_id_camel: Option<String>,
    #[serde(default, rename = "message_id")]
    message_id_snake: Option<String>,
    #[serde(default, rename = "publishTime")]
    publish_time_camel: Option<Timestamp>,
    #[serde(default, rename = "publish_time")]
    publish_time_snake: Option<Timestamp>,
    #[serde(default)]
    attributes: Option<HashMap<String, String>>,
    #[serde(default, rename = "orderingKey")]
    ordering_key: Option<String>,
}

impl TryFrom<WireEnvelope> for PushEnvelope {
    type Error = &'static str;

    fn try_from(wire: WireEnvelope) -> Result<Self, Self::Error> {
        let message = wire.message;
        let message_id = [message.message_id_camel, message.message_id_snake]
            .into_iter()
            .flatten()
            .find(|id| !id.is_empty())
            .ok_or("Pub/Sub message has no message ID")?;
        Ok(Self {
            message: PubsubMessage {
                data: message.data.unwrap_or_default(),
                message_id,
                publish_time: message.publish_time_camel.or(message.publish_time_snake),
                attributes: message.attributes.unwrap_or_default(),
                ordering_key: message.ordering_key,
            },
            subscription: wire.subscription,
            delivery_attempt: wire.delivery_attempt,
        })
    }
}
