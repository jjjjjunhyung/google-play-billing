//! Serde helpers shared by the wire types.

use std::fmt;

use serde::de::{self, Deserializer, Unexpected, Visitor};

/// Reads an integer that arrives either as a JSON integer or as a decimal string.
///
/// Google encodes 64-bit integers as strings, while its reference documentation
/// types the same fields as numbers, so both forms are accepted.
///
/// A number `serde_json` reads as a float is rejected, whatever its value: by
/// then the parser may have rounded it, so `4.00000000000000001` would pass for
/// the integer `4`. That covers fractions and exponents. Nothing is promised
/// for the number `-0`: `serde_json` hands it over as an integer or as a float
/// depending on its version, its features and the entry point.
pub(crate) fn lenient_i64<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    deserializer.deserialize_any(LenientI64)
}

/// Same as [`lenient_i64`], for values that must fit in 32 bits.
pub(crate) fn lenient_i32<'de, D>(deserializer: D) -> Result<i32, D::Error>
where
    D: Deserializer<'de>,
{
    let value = lenient_i64(deserializer)?;
    i32::try_from(value)
        .map_err(|_| de::Error::invalid_value(Unexpected::Signed(value), &"a 32-bit integer"))
}

struct LenientI64;

impl Visitor<'_> for LenientI64 {
    type Value = i64;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an integer or a string holding an integer")
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<i64, E> {
        Ok(value)
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<i64, E> {
        i64::try_from(value).map_err(|_| E::invalid_value(Unexpected::Unsigned(value), &self))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<i64, E> {
        value
            .trim()
            .parse()
            .map_err(|_| E::invalid_value(Unexpected::Str(value), &self))
    }
}

/// A point in time carried as milliseconds since the Unix epoch.
pub(crate) mod millis {
    use chrono::{DateTime, Utc};
    use serde::de::{self, Deserializer};
    use serde::ser::Serializer;

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<DateTime<Utc>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let millis = super::lenient_i64(deserializer)?;
        DateTime::from_timestamp_millis(millis)
            .ok_or_else(|| de::Error::custom(format_args!("timestamp {millis} ms is out of range")))
    }

    // Written as a string because that is the form Google sends.
    pub(crate) fn serialize<S>(time: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.collect_str(&time.timestamp_millis())
    }
}

/// Defines an enum for a field Google encodes as an integer code.
///
/// Codes this crate does not know are kept in an `Unknown` variant instead of
/// failing, because Google adds new codes without notice. The variant holds an
/// opaque [`UnknownCode`](crate::UnknownCode) tied to the enum, so a known code
/// has exactly one representation: its named variant.
macro_rules! int_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident = $code:literal => $wire_name:literal,
            )+
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        $vis enum $name {
            $(
                $(#[$variant_meta])*
                $variant,
            )+
            /// A code this version of the crate does not know.
            ///
            /// Match on it only to log or skip: a later release may give the
            /// same code a named variant.
            Unknown($crate::UnknownCode<$name>),
        }

        impl $name {
            /// The integer code Google Play sends for this value.
            pub const fn code(self) -> i32 {
                match self {
                    $( Self::$variant => $code, )+
                    Self::Unknown(code) => code.get(),
                }
            }

            /// The constant name Google's documentation uses, if the code is known.
            pub const fn name(self) -> Option<&'static str> {
                match self {
                    $( Self::$variant => Some($wire_name), )+
                    Self::Unknown(_) => None,
                }
            }
        }

        impl From<i32> for $name {
            fn from(code: i32) -> Self {
                match code {
                    $( $code => Self::$variant, )+
                    other => Self::Unknown($crate::UnknownCode::new(other)),
                }
            }
        }

        impl From<$name> for i32 {
            fn from(value: $name) -> Self {
                value.code()
            }
        }

        /// The value used when the field is absent: code `0`.
        impl Default for $name {
            fn default() -> Self {
                Self::from(0)
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                match self.name() {
                    Some(name) => formatter.write_str(name),
                    None => write!(formatter, "UNKNOWN({})", self.code()),
                }
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: ::serde::Serializer,
            {
                serializer.serialize_i32(self.code())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: ::serde::Deserializer<'de>,
            {
                $crate::serde_util::lenient_i32(deserializer).map(Self::from)
            }
        }
    };
}

pub(crate) use int_enum;
