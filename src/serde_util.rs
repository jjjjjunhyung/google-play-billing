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
    use jiff::Timestamp;
    use serde::de::{self, Deserializer};
    use serde::ser::Serializer;

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<Timestamp, D::Error>
    where
        D: Deserializer<'de>,
    {
        let millis = super::lenient_i64(deserializer)?;
        Timestamp::from_millisecond(millis)
            .map_err(|_| de::Error::custom(format_args!("timestamp {millis} ms is out of range")))
    }

    // Written as a string because that is the form Google sends.
    pub(crate) fn serialize<S>(time: &Timestamp, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        // Rounded down, also before 1970, where `as_millisecond` rounds up.
        serializer.collect_str(&time.as_nanosecond().div_euclid(1_000_000))
    }
}

/// A point in time carried as milliseconds since the Unix epoch, in a field
/// Google may leave out.
pub(crate) mod option_millis {
    use jiff::Timestamp;
    use serde::de::Deserializer;
    use serde::ser::Serializer;
    use serde::{Deserialize, Serialize};

    #[derive(Serialize, Deserialize)]
    #[serde(transparent)]
    struct Millis(#[serde(with = "super::millis")] Timestamp);

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<Option<Timestamp>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(Option::<Millis>::deserialize(deserializer)?.map(|millis| millis.0))
    }

    pub(crate) fn serialize<S>(time: &Option<Timestamp>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        time.map(Millis).serialize(serializer)
    }
}

/// Writes a point in time the way Google does: RFC 3339 in UTC, with no
/// fractional digits or with three, six or nine of them.
pub(crate) fn google_datetime<S>(
    time: &Option<jiff::Timestamp>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    struct GoogleDatetime(jiff::Timestamp);

    impl serde::Serialize for GoogleDatetime {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.collect_str(self)
        }
    }

    impl fmt::Display for GoogleDatetime {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            // `Timestamp` writes as few fractional digits as the value needs.
            let text = self.0.to_string();
            let fraction = text.strip_suffix('Z').and_then(|rest| rest.split_once('.'));
            match fraction {
                Some((whole, fraction)) => {
                    let width = fraction.len().div_ceil(3) * 3;
                    write!(formatter, "{whole}.{fraction:0<width$}Z")
                }
                None => formatter.write_str(&text),
            }
        }
    }

    match time {
        Some(time) => serializer.serialize_some(&GoogleDatetime(*time)),
        None => serializer.serialize_none(),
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

/// A 64-bit integer Google writes as a decimal string.
pub(crate) mod int64_string {
    use serde::de::Deserializer;
    use serde::ser::Serializer;

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<i64, D::Error>
    where
        D: Deserializer<'de>,
    {
        super::lenient_i64(deserializer)
    }

    pub(crate) fn serialize<S>(value: &i64, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.collect_str(value)
    }
}

/// A 64-bit integer Google writes as a decimal string, in a field it may
/// leave out.
pub(crate) mod option_int64_string {
    use serde::de::Deserializer;
    use serde::ser::Serializer;
    use serde::{Deserialize, Serialize};

    #[derive(Serialize, Deserialize)]
    #[serde(transparent)]
    struct Int64(#[serde(with = "super::int64_string")] i64);

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(Option::<Int64>::deserialize(deserializer)?.map(|value| value.0))
    }

    pub(crate) fn serialize<S>(value: &Option<i64>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        value.map(Int64).serialize(serializer)
    }
}

/// A length of time Google writes as seconds that end in `s`, such as
/// `"3.5s"`, in a field it may leave out.
pub(crate) mod option_google_duration {
    use std::fmt;
    use std::time::Duration;

    use serde::de::{self, Deserializer, Unexpected, Visitor};
    use serde::ser::Serializer;
    use serde::{Deserialize, Serialize};

    struct GoogleDuration(Duration);

    /// Reads the seconds, with up to nine fractional digits. A negative
    /// length, which Google's format allows, has no place in a `Duration`.
    fn parse(text: &str) -> Option<Duration> {
        fn all_digits(text: &str) -> bool {
            !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
        }

        let seconds = text.strip_suffix('s')?;
        let (whole, fraction) = match seconds.split_once('.') {
            Some((whole, fraction)) => (whole, Some(fraction)),
            None => (seconds, None),
        };
        if !all_digits(whole) {
            return None;
        }
        let nanos = match fraction {
            Some(fraction) if all_digits(fraction) && fraction.len() <= 9 => {
                format!("{fraction:0<9}").parse().ok()?
            }
            Some(_) => return None,
            None => 0,
        };
        Some(Duration::new(whole.parse().ok()?, nanos))
    }

    // Written the way Google does: with no fractional digits or with three,
    // six or nine of them.
    impl fmt::Display for GoogleDuration {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            let seconds = self.0.as_secs();
            let fraction = format!("{:09}", self.0.subsec_nanos());
            let width = fraction.trim_end_matches('0').len().div_ceil(3) * 3;
            if width == 0 {
                write!(formatter, "{seconds}s")
            } else {
                write!(formatter, "{seconds}.{}s", &fraction[..width])
            }
        }
    }

    impl Serialize for GoogleDuration {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.collect_str(self)
        }
    }

    impl<'de> Deserialize<'de> for GoogleDuration {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct SecondsVisitor;

            impl Visitor<'_> for SecondsVisitor {
                type Value = GoogleDuration;

                fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    formatter.write_str(
                        "a length of time in seconds that is not negative and ends in `s`, \
                         such as `3.5s`",
                    )
                }

                fn visit_str<E: de::Error>(self, value: &str) -> Result<GoogleDuration, E> {
                    parse(value)
                        .map(GoogleDuration)
                        .ok_or_else(|| E::invalid_value(Unexpected::Str(value), &self))
                }
            }

            deserializer.deserialize_str(SecondsVisitor)
        }
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<Option<Duration>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(Option::<GoogleDuration>::deserialize(deserializer)?.map(|duration| duration.0))
    }

    pub(crate) fn serialize<S>(
        duration: &Option<Duration>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        duration.map(GoogleDuration).serialize(serializer)
    }
}

/// Whether a value is the one Google leaves out of its JSON.
pub(crate) fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// Defines an enum for a field Google encodes as a string constant.
///
/// The first variant is the one Google uses for "unspecified" and is the value
/// of a field that is absent. Values this crate does not know are kept in an
/// `Unknown` variant, as in [`int_enum`].
macro_rules! string_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $(#[$first_meta:meta])*
            $first:ident => $first_wire_name:literal,
            $(
                $(#[$variant_meta:meta])*
                $variant:ident => $wire_name:literal,
            )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        $vis enum $name {
            $(#[$first_meta])*
            $first,
            $(
                $(#[$variant_meta])*
                $variant,
            )*
            /// A value this version of the crate does not know.
            ///
            /// Match on it only to log or skip: a later release may give the
            /// same value a named variant.
            Unknown($crate::UnknownValue<$name>),
        }

        impl $name {
            /// The constant Google Play sends for this value.
            pub fn as_str(&self) -> &str {
                match self {
                    Self::$first => $first_wire_name,
                    $( Self::$variant => $wire_name, )*
                    Self::Unknown(value) => value.as_str(),
                }
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                match value {
                    $first_wire_name => Self::$first,
                    $( $wire_name => Self::$variant, )*
                    other => Self::Unknown($crate::UnknownValue::new(other)),
                }
            }
        }

        /// The value of a field that is absent.
        impl Default for $name {
            fn default() -> Self {
                Self::$first
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                formatter.write_str(self.as_str())
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: ::serde::Serializer,
            {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: ::serde::Deserializer<'de>,
            {
                struct ConstantVisitor;

                impl ::serde::de::Visitor<'_> for ConstantVisitor {
                    type Value = $name;

                    fn expecting(
                        &self,
                        formatter: &mut ::std::fmt::Formatter<'_>,
                    ) -> ::std::fmt::Result {
                        formatter.write_str("a string")
                    }

                    fn visit_str<E>(self, value: &str) -> Result<$name, E>
                    where
                        E: ::serde::de::Error,
                    {
                        Ok($name::from(value))
                    }
                }

                deserializer.deserialize_str(ConstantVisitor)
            }
        }
    };
}

pub(crate) use string_enum;

#[cfg(test)]
mod tests {
    use std::fmt;

    use serde::Serialize;
    use serde::ser::{self, Impossible, Serializer};

    use super::google_datetime;

    /// A format that, unlike JSON, writes a value that is there differently
    /// from a bare value. It reports which of the two it was given.
    struct TellsSomeApart;

    #[derive(Debug)]
    struct NotWritten;

    impl fmt::Display for NotWritten {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("not written by this format")
        }
    }

    impl std::error::Error for NotWritten {}

    impl ser::Error for NotWritten {
        fn custom<T: fmt::Display>(_: T) -> Self {
            Self
        }
    }

    macro_rules! not_written {
        ($($method:ident($($argument:ty),*) -> $ok:ty;)*) => {
            $(
                fn $method(self $(, _: $argument)*) -> Result<$ok, NotWritten> {
                    Err(NotWritten)
                }
            )*
        };
    }

    impl Serializer for TellsSomeApart {
        type Ok = &'static str;
        type Error = NotWritten;
        type SerializeSeq = Impossible<&'static str, NotWritten>;
        type SerializeTuple = Impossible<&'static str, NotWritten>;
        type SerializeTupleStruct = Impossible<&'static str, NotWritten>;
        type SerializeTupleVariant = Impossible<&'static str, NotWritten>;
        type SerializeMap = Impossible<&'static str, NotWritten>;
        type SerializeStruct = Impossible<&'static str, NotWritten>;
        type SerializeStructVariant = Impossible<&'static str, NotWritten>;

        fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<&'static str, NotWritten> {
            Ok("a value that is there")
        }

        fn serialize_none(self) -> Result<&'static str, NotWritten> {
            Ok("no value")
        }

        fn serialize_str(self, _: &str) -> Result<&'static str, NotWritten> {
            Ok("a bare string")
        }

        fn serialize_newtype_struct<T: Serialize + ?Sized>(
            self,
            _: &'static str,
            _: &T,
        ) -> Result<&'static str, NotWritten> {
            Err(NotWritten)
        }

        fn serialize_newtype_variant<T: Serialize + ?Sized>(
            self,
            _: &'static str,
            _: u32,
            _: &'static str,
            _: &T,
        ) -> Result<&'static str, NotWritten> {
            Err(NotWritten)
        }

        not_written! {
            serialize_bool(bool) -> &'static str;
            serialize_i8(i8) -> &'static str;
            serialize_i16(i16) -> &'static str;
            serialize_i32(i32) -> &'static str;
            serialize_i64(i64) -> &'static str;
            serialize_u8(u8) -> &'static str;
            serialize_u16(u16) -> &'static str;
            serialize_u32(u32) -> &'static str;
            serialize_u64(u64) -> &'static str;
            serialize_f32(f32) -> &'static str;
            serialize_f64(f64) -> &'static str;
            serialize_char(char) -> &'static str;
            serialize_bytes(&[u8]) -> &'static str;
            serialize_unit() -> &'static str;
            serialize_unit_struct(&'static str) -> &'static str;
            serialize_unit_variant(&'static str, u32, &'static str) -> &'static str;
            serialize_seq(Option<usize>) -> Self::SerializeSeq;
            serialize_tuple(usize) -> Self::SerializeTuple;
            serialize_tuple_struct(&'static str, usize) -> Self::SerializeTupleStruct;
            serialize_tuple_variant(&'static str, u32, &'static str, usize) -> Self::SerializeTupleVariant;
            serialize_map(Option<usize>) -> Self::SerializeMap;
            serialize_struct(&'static str, usize) -> Self::SerializeStruct;
            serialize_struct_variant(&'static str, u32, &'static str, usize) -> Self::SerializeStructVariant;
        }
    }

    #[test]
    fn writes_a_time_that_is_there_as_one() {
        let time = jiff::Timestamp::from_millisecond(1_500).unwrap();

        assert_eq!(
            google_datetime(&Some(time), TellsSomeApart).unwrap(),
            "a value that is there"
        );
        assert_eq!(google_datetime(&None, TellsSomeApart).unwrap(), "no value");
    }
}
